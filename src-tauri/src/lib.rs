//! 数安知识库 — Tauri 2 应用装配（完整实现）。
//!
//! 伪装层规范（AGENTS.md §0）：本应用对外人格是「本地知识库检索工具」。
//! 注释/文档/日志同 UI 一样使用检索话术（检索/索引/知识源/收录），
//! 不使用任何会暴露非检索性质的叙事词。
//!
//! IPC 契约（前端 ↔ 后端，同时是 plugin/ harness 复用面）：
//!
//! | Command            | 参数             | 返回 / 事件                                |
//! |--------------------|------------------|--------------------------------------------|
//! | app_init           | —                | {root, config}                              |
//! | engine_ensure      | reset_config:bool| via `engine-status` 事件逐阶段推送          |
//! | lookup             | query: String    | {card, preview} 或 Err（离线时 Err 带指引） |
//! | list_cards         | terms: String    | Vec<CardInfo>                               |
//! | open_card          | path: String     | —（系统默认程序打开）                       |
//! | open_config_file   | —                | —（资源管理器定位 knowledge.config.json）   |
//! | stop_engine        | —                | 杈限点：停掉本应用拉起的索引服务子进程      |
//!
//! 事件（后端 → 前端）：
//!   engine-status   : EngineState（discovering/starting/pulling/ready/failed）
//!   search-progress : { scanned, elapsed_ms } —— Everything 式「搜索中」心跳
//!
//! 「静默部署」时序：app_init → engine_ensure（后台任务）→ ready 后搜索框
//! 可用；failed 则前端弹「请链接索引」模态框（文案与重试入口）。

pub mod cards;
pub mod config;
pub mod corpus;
pub mod engine;
pub mod util;

use serde::Serialize;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::RwLock;
use std::time::Instant;
use tauri::{AppHandle, Emitter, Manager, RunEvent, State};

/// 全局应用上下文（Tauri managed state）。
pub struct AppCtx {
    pub root: PathBuf,
    pub config: RwLock<config::AppConfig>,
    pub endpoint_model: RwLock<String>,
    pub engine_busy: AtomicBool,
    /// 引擎最新状态快照（事件机制的双保险：后端事件可能早于前端 listen
    /// 注册发出，启动竞态导致丢事件；前端 init 时主动拉取本快照对齐）。
    pub last_engine_state: RwLock<Option<serde_json::Value>>,
}

impl AppCtx {
    fn new() -> Self {
        let (root, cfg) = config::bootstrap();
        Self {
            root,
            config: RwLock::new(cfg),
            endpoint_model: RwLock::new(String::new()),
            engine_busy: AtomicBool::new(false),
            last_engine_state: RwLock::new(None),
        }
    }

    /// 重新从磁盘读取配置（重试 / 用户改完配置文件后调用）。
    pub fn reload_config(&self) {
        let path = config::AppConfig::file_path(&self.root);
        match std::fs::read_to_string(&path) {
            Ok(raw) if !raw.trim().is_empty() => {
                if let Ok(mut guard) = self.config.write() {
                    *guard = config::AppConfig::from_json(&raw);
                }
            }
            _ => {
                if let Ok(mut guard) = self.config.write() {
                    *guard = config::AppConfig::default();
                }
            }
        }
    }
}

#[derive(Serialize)]
struct InitInfo {
    root: String,
    cards_dir: String,
    server_port: u16,
    engine_type: String,
}

/// 引擎当前状态快照（防启动竞态：事件早于前端 listen 时，前端 init 主动拉）。
#[tauri::command]
fn engine_current_state(ctx: State<'_, AppCtx>) -> Option<serde_json::Value> {
    ctx.last_engine_state.read().unwrap().clone()
}

#[tauri::command]
fn app_init(ctx: State<'_, AppCtx>) -> InitInfo {
    let cfg = ctx.config.read().unwrap();
    InitInfo {
        root: ctx.root.to_string_lossy().to_string(),
        cards_dir: ctx.root.join(&cfg.cards.dir).to_string_lossy().to_string(),
        server_port: cfg.server.port,
        engine_type: cfg.engine.r#type.clone(),
    }
}

/// 引擎部署统一入口：无论谁触发（启动自部署 / 前端重试按钮），失败路径
/// 一律发出 Failed 事件 + 状态快照 + 落盘日志。此前 setup 直调 run_ 层时
/// `let _ =` 吞错误导致首启失败不上报——该 bug 的教训固化为架构约束。
async fn engine_ensure_impl(
    app: &AppHandle,
    ctx: &AppCtx,
    reset_config: bool,
) -> Result<serde_json::Value, String> {
    let result = run_engine_ensure(app, ctx, reset_config).await;
    match result {
        Ok(v) => Ok(v),
        Err(e) => {
            log_failure(&ctx.root, &e);
            let failed = engine::EngineState::Failed { reason: e.clone() };
            let _ = app.emit("engine-status", &failed);
            // 同步刷状态快照（事件可能早于前端 listen）
            if let Ok(mut guard) = ctx.last_engine_state.write() {
                *guard = serde_json::to_value(&failed).ok();
            }
            Err(e)
        }
    }
}

/// 引擎部署（后台执行；进度事件 -> engine-status）。
/// reset_config=true 时先重读磁盘配置（配置文件被人工修改后的「重试」路径）。
#[tauri::command]
async fn engine_ensure(
    app: AppHandle,
    ctx: State<'_, AppCtx>,
    reset_config: bool,
) -> Result<serde_json::Value, String> {
    if ctx.engine_busy.swap(true, Ordering::SeqCst) {
        return Err("引擎部署任务正在进行中".into());
    }
    let result = engine_ensure_impl(&app, &ctx, reset_config).await;
    ctx.engine_busy.store(false, Ordering::SeqCst);
    result
}

async fn run_engine_ensure(
    app: &AppHandle,
    ctx: &AppCtx,
    reset_config: bool,
) -> Result<serde_json::Value, String> {
    if reset_config {
        ctx.reload_config();
    }
    let cfg = ctx.config.read().unwrap().clone();
    let app2 = app.clone();
    let root = ctx.root.clone();
    let log_root = ctx.root.clone();
    let outcome = engine::ensure_running(&root, &cfg, move |state| {
        let _ = app2.emit("engine-status", &state);
        // 状态全量落盘（诊断：状态机每次跃迁都可从 logs/engine.log 复原）
        let _ = crate::append_log(
            &log_root,
            "engine.log",
            &format!("[state] {}", serde_json::to_string(&state).unwrap_or_default()),
        );
        // 状态快照（防启动竞态）；handle 直接拿 managed state，无裸指针。
        let value = serde_json::to_value(&state).unwrap_or(serde_json::Value::Null);
        if !value.is_null() {
            if let Some(ctx) = app2.try_state::<AppCtx>() {
                if let Ok(mut guard) = ctx.last_engine_state.write() {
                    *guard = Some(value);
                }
            }
        }
    })
    .await?;

    // 最终 Ready 状态：事件 + 快照 + 日志三同步（与 on_state 回调同语义；
    // 曾经只发事件不写快照，导致启动竞态下前端拿到旧快照）。
    let ready = engine::EngineState::Ready {
        endpoint: format!("{}/v1", cfg.engine_http_base()),
        model: outcome.model.clone(),
        reused: outcome.reused,
    };
    let _ = app.emit("engine-status", &ready);
    let _ = append_log(
        &ctx.root,
        "engine.log",
        &format!("[state] {}", serde_json::to_value(&ready).unwrap_or_default()),
    );
    if let Ok(mut guard) = ctx.last_engine_state.write() {
        *guard = serde_json::to_value(&ready).ok();
    }
    *ctx.endpoint_model.write().unwrap() = outcome.model.clone();

    // 引擎日志留档（供 Agent 诊断「请链接索引」根因）
    let _ = append_log(
        &ctx.root,
        "engine.log",
        &format!(
            "[ensure] ready endpoint={} via={} reused={}",
            outcome.endpoint, outcome.model, outcome.reused
        ),
    );

    Ok(serde_json::json!({
        "endpoint": outcome.endpoint,
        "model": outcome.model,
        "reused": outcome.reused,
    }))
}

/// 应用日志（追加写根目录 logs/）。
fn append_log(root: &PathBuf, name: &str, line: &str) -> std::io::Result<()> {
    use std::io::Write;
    let dir = root.join("logs");
    std::fs::create_dir_all(&dir)?;
    let mut f = std::fs::OpenOptions::new().create(true).append(true).open(dir.join(name))?;
    writeln!(f, "{}", line)
}

/// 引擎失败日志也落在同目录（保持单一 logs 目录）。
fn log_failure(root: &PathBuf, reason: &str) {
    let _ = append_log(root, "engine.log", &format!("[fail] {reason}"));
}

#[derive(Serialize)]
struct LookupResult {
    /// 新收录的卡片信息（Everything 结果列表新行）
    card: cards::CardInfo,
    /// 条目正文开头（前端不需要——内容在卡片里；保留供命令行/Agent 调试）
    preview: String,
}

/// 「回车即检索」主流程：
/// 1. 确认索引服务在线（探活；离线则返回「请链接索引」指引）
/// 2. 向本地知识源发起解析（可能耗时较长）——期间持续推送检索心跳事件
/// 3. 解析产出落盘知识卡片（含 mtime 伪装）
/// 4. 返回新卡片（前端插入结果列表顶部并高亮）
#[tauri::command]
async fn lookup(app: AppHandle, ctx: State<'_, AppCtx>, query: String) -> Result<LookupResult, String> {
    let q = query.trim().to_string();
    if q.is_empty() {
        return Err("空检索词".into());
    }
    let cfg = ctx.config.read().unwrap().clone();
    let base = cfg.engine_http_base();

    // 索引服务在线检查（离线则提示「请链接索引」）
    match engine::probe_once(&base).await {
        Ok(_models) => {
            // 服务在线即可检索；档缺失时解析环节会回明确错误
        }
        Err(e) => {
            return Err(format!("请链接索引：本地索引服务不可达（{e}）。请检查 knowledge.config.json 或点击「重试部署」。"));
        }
    }

    // Everything 式「搜索中」心跳：ticker 每 ~250ms 推一条递增扫描计数
    // （派发用 tauri::async_runtime —— 本 crate 不直接依赖 tokio 运行时）
    let app_tick = app.clone();
    let ticker = tauri::async_runtime::spawn(async move {
        let start = Instant::now();
        let mut scanned: u64 = 800_000 + (std::process::id() as u64 % 40_000);
        loop {
            tokio::time::sleep(std::time::Duration::from_millis(250)).await;
            scanned += 17_000 + (scanned % 13_000);
            let _ = app_tick.emit(
                "search-progress",
                serde_json::json!({
                    "scanned": scanned,
                    "elapsed_ms": start.elapsed().as_millis() as u64,
                }),
            );
        }
    });

    let corpus = {
        let m = ctx.endpoint_model.read().unwrap().clone();
        if m.is_empty() {
            // ensure 未走完就检索：现场兑底解析一次档名
            engine::wanted_model_current(&cfg)
        } else {
            m
        }
    };

    let _ = append_log(
        &ctx.root,
        "lookup.log",
        &format!("[lookup] query={}", q.replace('\n', " ")),
    );

    let entry = corpus::resolve_lookup(&cfg, &corpus, &q).await.map_err(|e| {
        let _ = append_log(&ctx.root, "lookup.log", &format!("[lookup] FAILED: {e}"));
        format!("请链接索引：{e}")
    })?;

    ticker.abort();

    let outcome = cards::write_card(&ctx.root, &cfg, &entry).map_err(|e| format!("知识卡片写入失败: {e}"))?;
    let _ = append_log(
        &ctx.root,
        "lookup.log",
        &format!("[lookup] card={} fake_mtime={}", outcome.file_name, outcome.wrote_fake_mtime),
    );
    // 用写入后的真实 mtime 回填卡片信息（显示伪装过的日期）
    let all = cards::list_all_cards(&ctx.root, &cfg);
    let card = all
        .iter()
        .find(|c| c.file_name == outcome.file_name)
        .cloned()
        .unwrap_or(cards::CardInfo {
            file_stem: outcome.file_name.clone(),
            file_name: outcome.file_name.clone(),
            path: outcome.path.clone(),
            mtime_epoch: 0,
            mtime_display: String::new(),
            size: entry.len() as u64,
            score: 0,
        });

    Ok(LookupResult {
        preview: entry.chars().take(200).collect(),
        card,
    })
}

/// Everything 式卡片查询（分词 AND 过滤；空 terms 返回全部）。
#[tauri::command]
fn list_cards(ctx: State<'_, AppCtx>, terms: String) -> Vec<cards::CardInfo> {
    let cfg = ctx.config.read().unwrap();
    cards::query_cards(&ctx.root, &cfg, &terms)
}

/// 系统默认程序打开卡片（.md 关联编辑器）。
#[tauri::command]
fn open_card(path: String) -> Result<(), String> {
    open_path_in_shell(&path)
}

/// 资源管理器/Finder 定位配置文件。
#[tauri::command]
fn open_config_file(ctx: State<'_, AppCtx>) -> Result<(), String> {
    let p = config::AppConfig::file_path(&ctx.root);
    let s = p.to_string_lossy().to_string();
    #[cfg(windows)]
    {
        // explorer /select 需要反斜杠路径
        let _ = std::process::Command::new("explorer")
            .arg("/select,")
            .arg(&s)
            .spawn();
    }
    #[cfg(target_os = "macos")]
    {
        // Finder 选中定位（-R = reveal）
        let _ = std::process::Command::new("open").arg("-R").arg(&s).spawn();
    }
    #[cfg(all(not(windows), not(target_os = "macos")))]
    {
        let _ = std::process::Command::new("xdg-open").arg(&s).spawn();
    }
    Ok(())
}

fn open_path_in_shell(path: &str) -> Result<(), String> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        std::process::Command::new("cmd")
            .args(["/C", "start", "", path])
            .creation_flags(0x0800_0000) // CREATE_NO_WINDOW
            .spawn()
            .map_err(|e| e.to_string())?;
    }
    #[cfg(target_os = "macos")]
    {
        // macOS 的打开入口（按关联程序）
        std::process::Command::new("open")
            .arg(path)
            .spawn()
            .map_err(|e| e.to_string())?;
    }
    #[cfg(all(not(windows), not(target_os = "macos")))]
    {
        std::process::Command::new("xdg-open")
            .arg(path)
            .spawn()
            .map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// 手动停止本应用拉起的引擎（复用/复位的运维入口）。
#[tauri::command]
fn stop_engine() {
    engine::kill_owned_engine();
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .manage(AppCtx::new())
        .setup(|app| {
            // 启动即静默部署引擎（需求 2：启动软件时）。统一走 engine_ensure_impl，
            // 失败路径与「重试」按钮完全一致（Failed 事件 + 快照 + 日志）。
            let handle = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                let ctx = handle.state::<AppCtx>();
                let _ = engine_ensure_impl(&handle, &ctx, false).await;
            });
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            app_init,
            engine_ensure,
            engine_current_state,
            lookup,
            list_cards,
            open_card,
            open_config_file,
            stop_engine
        ])
        .build(tauri::generate_context!())
        .expect("error while building 数安知识库")
        .run(|_app, event| {
            if let RunEvent::Exit = event {
                engine::kill_owned_engine();
            }
        });
}
