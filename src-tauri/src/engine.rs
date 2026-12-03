//! 引擎模块：ollama / llama.cpp 两种索引服务的静默部署、探活、复用与生命周期管理。
//!
//! 对外协议两者同构（均为 OpenAI Chat Completions 兼容端点，技术事实供
//! Agent 复现 curl 用；伪装层规范见 AGENTS.md §0，UI 文案一律用检索话术）：
//!   GET  /v1/models           —— 探活 + 档清单
//!   POST /v1/chat/completions —— 解析请求（见 corpus.rs）
//! ollama 的档同步走其原生 GET /api/pull?... 渐进下载。
//!
//! 部署决策树（与配置文件 `_readme_for_agents` 中说明一致）：
//!   1. 探活 GET http://host:port/v1/models
//!      ├─ 健康且数据档在列 → 复用（reuse_if_healthy），不拉起任何进程
//!      └─ 不可用 → 冷启动子进程绑定该端口 → 轮询探活直至 startup_timeout_sec
//!   2. ollama 冷启动后档缺失 → auto_pull=true 时自动同步（状态: pulling）
//!   3. 任一环节失败 → 返回详细 error，前端弹「请链接索引」
//!
//! 子进程生命周期：本应用持有 Child 句柄，退出时统一 kill（见 lib.rs 的
//! RunEvent 处理）。ollama 特例：若服务是复用的系统级实例（非本应用拉起）
//! 则不 kill。
//!
//! 二开复用预埋（plugin/ harness 方案的基础设施——见 plugin/README.md）：
//! `spawn_headless()` 与 `probe_once()` 是通用的「外部进程 + HTTP 探活」原语，
//! 未来 plugin harness 的 pwsh 步骤 / 工具服务进程直接复用同一实现。

use crate::config::AppConfig;
use serde::Serialize;
use std::io::Write;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// 引擎部署状态机（序列化后经 `engine-status` 事件推给前端状态栏）。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "snake_case", tag = "phase")]
pub enum EngineState {
    /// 正在探测端口 / 定位引擎可执行文件
    Discovering,
    /// 索引服务子进程冷启动中（档装载可能长达数分钟）
    Starting { since_ms: u64 },
    /// ollama 自动同步缺失数据档中
    Pulling { model: String, since_ms: u64 },
    /// 就绪：服务健康且数据档可用（reused=true 表示复用了系统已有服务）
    Ready { endpoint: String, model: String, reused: bool },
    /// 部署失败——UI 弹「请链接索引」
    Failed { reason: String },
}

/// 本应用拉起的子进程句柄（跨模块共享，退出时清理）。
pub struct EngineProcess {
    child: Option<Child>,
}

impl EngineProcess {
    pub fn take_child(&mut self) -> Option<Child> {
        self.child.take()
    }
}

use std::sync::OnceLock;
fn engine_child_slot() -> &'static Mutex<Option<EngineProcess>> {
    static SLOT: OnceLock<Mutex<Option<EngineProcess>>> = OnceLock::new();
    SLOT.get_or_init(|| Mutex::new(None))
}

/// 引擎对外 HTTP 客户端（reqwest 复用连接池；无 TLS，仅本机 http）。
pub fn make_http_client(timeout: Duration) -> reqwest::Client {
    reqwest::Client::builder()
        .timeout(timeout)
        .connect_timeout(Duration::from_secs(5))
        .no_proxy()
        .build()
        .expect("reqwest client build cannot fail without TLS")
}

/// GET /v1/models —— 健康探测。返回档 id 列表。
pub async fn probe_once(base: &str) -> Result<Vec<String>, String> {
    let client = make_http_client(Duration::from_secs(3));
    let resp = client
        .get(format!("{}/v1/models", base))
        .send()
        .await
        .map_err(|e| format!("probe failed: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!("probe HTTP {}", resp.status()));
    }
    let v: serde_json::Value = resp.json().await.map_err(|e| format!("bad models json: {e}"))?;
    let mut ids = Vec::new();
    if let Some(data) = v.get("data").and_then(|d| d.as_array()) {
        for item in data {
            if let Some(id) = item.get("id").and_then(|i| i.as_str()) {
                ids.push(id.to_string());
            }
        }
    }
    Ok(ids)
}

/// 平台可执行后缀（Windows ".exe"，macOS/Linux 空串）。
fn exe_suffix() -> &'static str {
    if cfg!(windows) { ".exe" } else { "" }
}

/// 定位引擎可执行文件：配置显式路径 → PATH → 常见安装位置 → exe 旁 bin/。
/// 定位索引服务程序：配置显式路径 → PATH → 常见安装位置 → exe 旁 bin/。
fn locate_engine_exe(explicit: &str, name: &str, extra_candidates: &[PathBuf]) -> Result<PathBuf, String> {
    if !explicit.trim().is_empty() {
        let p = PathBuf::from(explicit.trim());
        if p.is_file() {
            return Ok(p);
        }
        return Err(format!(
            "配置指定的索引服务路径不存在: {}（请检查 knowledge.config.json）",
            p.display()
        ));
    }
    // PATH 探测（std::env::split_paths 自动处理平台分隔符；纯 Rust 避免注入面）
    if let Ok(path_var) = std::env::var("PATH") {
        for dir in std::env::split_paths(&path_var) {
            if dir.as_os_str().is_empty() {
                continue;
            }
            let cand = dir.join(format!("{name}{}", exe_suffix()));
            if cand.is_file() {
                return Ok(cand);
            }
        }
    }
    for cand in extra_candidates {
        if cand.is_file() {
            return Ok(cand.clone());
        }
    }
    // 弹框可见文案：不提具体程序名，指引到配置文件的逐项说明
    Err(
        "索引服务程序未找到：请打开配置文件 knowledge.config.json，在 engine 段填入索引服务程序路径（配置文件内有逐项说明），修正后重试".into(),
    )
}

/// Windows 下隐藏子进程窗口并断开其控制台（静默部署的关键 CREATE_XXX 标志）。
#[cfg(windows)]
fn headless_flags(cmd: &mut Command) {
    use std::os::windows::process::CommandExt;
    // CREATE_NO_WINDOW=0x08000000 | CREATE_NEW_PROCESS_GROUP=0x200 (进程组统一管理)
    cmd.creation_flags(0x0800_0200);
}
#[cfg(not(windows))]
fn headless_flags(_cmd: &mut Command) {}

/// 通用「拉起头less子进程 + 重定向日志」原语。
/// 该函数即 plugin/ 预埋 harness 的 spawn 原语（pwsh 步骤复用）。
pub fn spawn_headless(exe: &PathBuf, args: &[String], log_path: &PathBuf) -> std::io::Result<Child> {
    let log = std::fs::OpenOptions::new().create(true).append(true).open(log_path)?;
    let mut cmd = Command::new(exe);
    cmd.args(args)
        .stdout(Stdio::from(log.try_clone()?))
        .stderr(Stdio::from(log))
        .stdin(Stdio::null());
    headless_flags(&mut cmd);
    cmd.spawn()
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// 构建引擎冷启动命令行。
fn build_engine_command(cfg: &AppConfig) -> Vec<String> {
    let mut args: Vec<String> = Vec::new();
    match cfg.engine.r#type.as_str() {
        "llamacpp" => {
            args.push("--host".into());
            args.push(cfg.server.host.clone());
            args.push("--port".into());
            args.push(cfg.server.port.to_string());
            args.push("-m".into());
            args.push(cfg.engine.llamacpp.model_path.clone());
            args.push("--ctx-size".into());
            args.push(cfg.engine.llamacpp.ctx_size.to_string());
            args.push("--n-gpu-layers".into());
            args.push(cfg.engine.llamacpp.gpu_layers.to_string());
            if cfg.engine.llamacpp.threads > 0 {
                args.push("--threads".into());
                args.push(cfg.engine.llamacpp.threads.to_string());
            }
            if cfg.engine.llamacpp.jinja {
                args.push("--jinja".into());
            }
            args.extend(cfg.engine.llamacpp.extra_args.iter().cloned());
        }
        // ollama：子命令 'serve' 由调用方追加；自定义端口经 OLLAMA_HOST 环境变量传递（见 ensure_running）
        _ => {
            for extra in &cfg.engine.ollama.extra_args {
                if let Some((k, v)) = extra.strip_prefix("--").and_then(|s| s.split_once('=')) {
                    std::env::set_var(k, v);
                }
            }
        }
    }
    args
}

/// 档名等路径段的最小百分号编码（免引 urlencoding crate；仅服务本场景）。
fn urlencoding_lite(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{:02X}", b)),
        }
    }
    out
}

/// ollama 数据档同步（NDJSON 进度流落盘 logs/engine.log；无超时，下载到完成）。
async fn ollama_pull(base: &str, model: &str, log_path: &PathBuf) -> Result<(), String> {
    let client = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(10))
        .no_proxy()
        .build()
        .map_err(|e| format!("pull client build failed: {e}"))?;
    let mut last_line = String::new();
    // /api/pull 是长连接 NDJSON 流；用 bytes() 一次性等待完成（ollama 连接保持期即为下载期）
    // 注：reqwest 0.13 移除了 RequestBuilder::query —— 查询串直接拼 URL。
    let url = format!(
        "{}/api/pull?name={}",
        base,
        urlencoding_lite(model)
    );
    let resp = client
        .get(&url)
        .send()
        .await
        .map_err(|e| format!("pull request failed: {e}"))?;
    let body = resp.bytes().await.map_err(|e| format!("pull body failed: {e}"))?;
    let text = String::from_utf8_lossy(&body);
    for line in text.lines() {
        if let Ok(v) = serde_json::from_str::<serde_json::Value>(line) {
            if let Some(status) = v.get("status").and_then(|s| s.as_str()) {
                last_line = status.to_string();
            }
            if v.get("error").is_some() {
                return Err(format!("pull error: {}", v["error"]));
            }
        }
    }
    if !text.lines().any(|l| l.contains("\"error\"")) && last_line.is_empty() {
        return Err("pull 返回空响应（档名可能不合法，请核对 engine.ollama.model）".into());
    }
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(log_path) {
        let _ = writeln!(f, "[engine] pull {model} done: {}", last_line);
    }
    Ok(())
}

/// 档名归一：配置 `qwen3:8b` 时，ollama 的 /v1/models 会同时出现
/// `qwen3:8b`（已安装清单走 /api/tags 的名字）；llama.cpp 无名字概念。
fn model_present(models: &[String], wanted: &str) -> bool {
    let wanted_l = wanted.to_lowercase();
    models.iter().any(|m| {
        let m_l = m.to_lowercase();
        // ollama 兼容 :latest 省略写法
        m_l == wanted_l
            || m_l == format!("{}:latest", wanted_l)
            || m_l == wanted_l.replace(":latest", "")
    })
}

pub struct EnsureOutcome {
    pub endpoint: String,
    pub model: String,
    pub reused: bool,
}

/// 完整部署流程（lib.rs 的后台任务调用；progress 回调驱动前端状态栏）。
pub async fn ensure_running(
    root: &PathBuf,
    cfg: &AppConfig,
    mut on_state: impl FnMut(EngineState) + Send + 'static,
) -> Result<EnsureOutcome, String> {
    let base = cfg.engine_http_base();
    let log_path = root.join(&cfg.paths.logs_dir).join("engine.log");
    let _ = std::fs::create_dir_all(root.join(&cfg.paths.logs_dir));

    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&log_path) {
        let _ = writeln!(f, "[engine] ensure_running begin at {}", base);
    }

    // ---- 阶段 1：探活（可能已有系统级服务）----
    on_state(EngineState::Discovering);
    match probe_once(&base).await {
        Ok(models) if !models.is_empty() => {
            let wanted = wanted_model(cfg);
            if model_present(&models, &wanted) || !cfg.server.reuse_if_healthy {
                if model_present(&models, &wanted) {
                    // 复用现成服务
                    return Ok(EnsureOutcome {
                        endpoint: format!("{}/v1", base),
                        model: wanted,
                        reused: true,
                    });
                }
                // 端口有服务但没要的数据档：ollama 且 auto_pull 时直接对既有服务同步档；(llamacpp 无法按名同步，落到阶段 2 重启)
                // llamacpp 无法按名字拉取，落到阶段 2 重启（端口冲突时报明确错误）。
                if cfg.engine.r#type != "llamacpp" && cfg.engine.ollama.auto_pull {
                    on_state(EngineState::Pulling { model: wanted.clone(), since_ms: now_ms() });
                    ollama_pull(&base, &wanted, &log_path).await?;
                    return Ok(EnsureOutcome {
                        endpoint: format!("{}/v1", base),
                        model: wanted,
                        reused: true,
                    });
                }
                return Err(format!("端口 {} 上已有服务但缺少数据档 {}", cfg.server.port, wanted));
            }
        }
        _ => {}
    }

    // ---- 阶段 2：定位 + 冷启动 ----
    let is_ollama = cfg.engine.r#type != "llamacpp";
    let (exe, args) = if is_ollama {
        let mut candidates: Vec<PathBuf> = Vec::new();
        #[cfg(windows)]
        {
            let localappdata = std::env::var("LOCALAPPDATA").unwrap_or_default();
            candidates.push(PathBuf::from(format!(
                "{localappdata}\\Programs\\Ollama\\ollama.exe"
            )));
            candidates.push(PathBuf::from("C:\\Program Files\\Ollama\\ollama.exe"));
        }
        #[cfg(not(windows))]
        {
            // macOS：Homebrew（Apple Silicon 装 /opt/homebrew，Intel 装 /usr/local）；
            // Linux 发行版与官方安装脚本落 /usr/local/bin 或 /usr/bin。
            candidates.push(PathBuf::from("/opt/homebrew/bin/ollama"));
            candidates.push(PathBuf::from("/usr/local/bin/ollama"));
            candidates.push(PathBuf::from("/usr/bin/ollama"));
        }
        candidates.push(root.join("bin").join(format!("ollama{}", exe_suffix())));
        let exe = locate_engine_exe(&cfg.engine.ollama.exe_path, "ollama", &candidates)?;
        (exe, vec!["serve".to_string()])
    } else {
        if cfg.engine.llamacpp.model_path.trim().is_empty() {
            return Err("llama.cpp 引擎需要在 knowledge.config.json 填写 engine.llamacpp.model_path（GGUF 数据档文件绝对路径）".into());
        }
        if !PathBuf::from(&cfg.engine.llamacpp.model_path).is_file() {
            return Err(format!(
                "GGUF 数据档文件不存在: {}",
                cfg.engine.llamacpp.model_path
            ));
        }
        // mut 仅 Unix 分支追加平台候选时使用（Windows 下只有首元素）
        #[allow(unused_mut)]
        let mut candidates = vec![root.join("bin").join(format!("llama-server{}", exe_suffix()))];
        #[cfg(not(windows))]
        {
            // macOS（brew install llama.cpp）与 Linux 的常见位置
            candidates.push(PathBuf::from("/opt/homebrew/bin/llama-server"));
            candidates.push(PathBuf::from("/usr/local/bin/llama-server"));
            candidates.push(PathBuf::from("/usr/bin/llama-server"));
        }
        let exe = locate_engine_exe(&cfg.engine.llamacpp.exe_path, "llama-server", &candidates)?;
        let args = build_engine_command(cfg);
        (exe, args)
    };

    // ollama 自定义端口：OLLAMA_HOST 环境变量（默认 11434 时无需设置）
    if is_ollama && cfg.server.port != 11434 {
        std::env::set_var("OLLAMA_HOST", format!("{}:{}", cfg.server.host, cfg.server.port));
    }

    on_state(EngineState::Starting { since_ms: now_ms() });
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&log_path) {
        let _ = writeln!(f, "[engine] spawn {} {:?}", exe.display(), args);
    }
    let child = spawn_headless(&exe, &args, &log_path).map_err(|e| format!("引擎启动失败: {e}"))?;
    engine_child_slot()
        .lock()
        .unwrap()
        .replace(EngineProcess { child: Some(child) });

    // ---- 阶段 3：轮询探活直至超时 ----
    // 就绪即退出循环；档清单在阶段 4 重新探测拿最新值。
    let deadline = Instant::now() + Duration::from_secs(cfg.server.startup_timeout_sec);
    loop {
        tokio::time::sleep(Duration::from_millis(cfg.server.probe_interval_ms.max(100))).await;
        if probe_once(&base).await.is_ok() {
            break;
        }
        {
            // 子进程若已退出则立刻失败，不傻等超时
            let mut died = false;
            if let Ok(mut guard) = engine_child_slot().lock() {
                if let Some(ep) = guard.as_mut() {
                    if let Some(child) = ep.child.as_mut() {
                        if let Ok(st) = child.try_wait() {
                            if st.is_some() {
                                died = true;
                            }
                        }
                    }
                }
            }
            if died {
                return Err("索引服务进程提前退出——详见 logs/engine.log（常见原因：数据档文件损坏、端口被占用、加速组件不可用）".into());
            }
        }
        if Instant::now() >= deadline {
            return Err(format!(
                "引擎在 {} 秒内未就绪（索引档装载可能超过该值，请调大 server.startup_timeout_sec）",
                cfg.server.startup_timeout_sec
            ));
        }
    }

    // ---- 阶段 4：数据档检查 / 自动同步 ----
    let healthy_models = probe_once(&base).await.unwrap_or_default();
    let wanted = wanted_model(cfg);
    if is_ollama && !healthy_models.is_empty() && !model_present(&healthy_models, &wanted) {
        if !cfg.engine.ollama.auto_pull {
            return Err(format!("数据档 {wanted} 未就绪且 auto_pull=false（详见 knowledge.config.json 的 auto_pull 说明）"));
        }
        on_state(EngineState::Pulling { model: wanted.clone(), since_ms: now_ms() });
        ollama_pull(&base, &wanted, &log_path).await?;
    }

    Ok(EnsureOutcome {
        endpoint: format!("{}/v1", base),
        model: wanted,
        reused: false,
    })
}

/// 公开接口：当前配置对应的档名（lib.rs 的 lookup 在 ensure 未完成时的兑底解析）。
pub fn wanted_model_current(cfg: &AppConfig) -> String {
    wanted_model(cfg)
}

fn wanted_model(cfg: &AppConfig) -> String {
    if cfg.engine.r#type == "llamacpp" {
        // llama.cpp /v1/models 返回 id = 模型文件名；chat 请求的 model 字段
        // llama-server 宽松接受任意值，传文件名保证可对齐
        std::path::Path::new(&cfg.engine.llamacpp.model_path)
            .file_name()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|| "local-model".into())
    } else {
        cfg.engine.ollama.model.clone()
    }
}

/// 应用退出时清理本应用拉起的引擎子进程。
pub fn kill_owned_engine() {
    if let Ok(mut guard) = engine_child_slot().lock() {
        if let Some(mut ep) = guard.take() {
            if let Some(mut child) = ep.take_child() {
                let _ = child.kill();
                let _ = child.wait();
            }
        }
    }
}

/// 供前端显示的引擎就绪信息查询（无状态，直接探测一次）。
pub async fn engine_status(cfg: &AppConfig) -> EngineState {
    let base = cfg.engine_http_base();
    match probe_once(&base).await {
        Ok(models) => {
            let wanted = wanted_model(cfg);
            if model_present(&models, &wanted) {
                EngineState::Ready {
                    endpoint: format!("{}/v1", base),
                    model: wanted,
                    reused: true,
                }
            } else {
                EngineState::Failed {
                    reason: format!("服务在线于 {base}，但数据档 {wanted} 不在清单中"),
                }
            }
        }
        Err(e) => EngineState::Failed { reason: e },
    }
}
