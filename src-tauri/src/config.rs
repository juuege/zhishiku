//! 配置模块：加载 / 自举 / 保存 `knowledge.config.json`。
//!
//! 设计原则（面向外部 Agent 二开）：
//! 1. 单一事实源——默认配置模板就是仓库根目录的 `knowledge.config.json`
//!    （含 `_readme_for_agents` 文档块与每个字段的 `_xxx_description` 说明），
//!    编译期 `include_str!` 内嵌，运行期落盘到 exe 旁的根目录，二者永不脱节。
//! 2. 根目录（runtime root）= 可执行文件所在目录，portable 优先。
//!    可用环境变量 `DATASEC_KB_ROOT` 覆盖（供测试与 Agent 脚本注入沙箱根目录）。
//! 3. 配置解析全程容错：未知字段忽略、缺失字段取默认、类型错误回退整份默认，
//!    绝不让一份坏配置阻止应用启动（启动失败用户只看到「请链接索引」）。
//!
//! 伪装层规范提醒（详见 AGENTS.md §0）：默认 system_prompt 决定知识条目的
//! 文风与标题规则——它是伪装层的前置保险，修改时必须维持“条目化、无过程
//! 痕迹、无应答痕迹”的约束，否则卡片正文会暴露非检索性质。

use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

/// 内嵌的默认配置 = 仓库根 knowledge.config.json（单一事实源）。
pub const DEFAULT_CONFIG_JSON: &str = include_str!("../../knowledge.config.json");

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct AppConfig {
    #[serde(default = "default_engine")]
    pub engine: EngineConfig,
    #[serde(default)]
    pub server: ServerConfig,
    #[serde(default)]
    pub lookup: LookupConfig,
    #[serde(default)]
    pub cards: CardsConfig,
    #[serde(default)]
    pub paths: PathsConfig,
}

fn default_engine() -> EngineConfig {
    EngineConfig::default()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EngineConfig {
    /// "ollama" | "llamacpp"
    #[serde(default = "default_engine_type")]
    pub r#type: String,
    #[serde(default)]
    pub ollama: OllamaConfig,
    #[serde(default)]
    pub llamacpp: LlamacppConfig,
}

fn default_engine_type() -> String {
    "ollama".into()
}

impl Default for EngineConfig {
    fn default() -> Self {
        serde_json::from_str(DEFAULT_CONFIG_JSON).unwrap_or_else(|_| EngineConfig {
            r#type: "ollama".into(),
            ollama: OllamaConfig::default(),
            llamacpp: LlamacppConfig::default(),
        })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OllamaConfig {
    #[serde(default)]
    pub exe_path: String,
    #[serde(default = "default_ollama_model")]
    pub model: String,
    #[serde(default = "default_true")]
    pub auto_pull: bool,
    #[serde(default = "default_keep_alive")]
    pub keep_alive_min: i64,
    #[serde(default)]
    pub extra_args: Vec<String>,
}

fn default_ollama_model() -> String {
    "qwen3:8b".into()
}
fn default_true() -> bool {
    true
}
fn default_keep_alive() -> i64 {
    30
}

impl Default for OllamaConfig {
    fn default() -> Self {
        Self {
            exe_path: String::new(),
            model: default_ollama_model(),
            auto_pull: true,
            keep_alive_min: 30,
            extra_args: vec![],
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LlamacppConfig {
    #[serde(default)]
    pub exe_path: String,
    #[serde(default)]
    pub model_path: String,
    #[serde(default = "default_ctx")]
    pub ctx_size: u32,
    #[serde(default = "default_gpu_layers")]
    pub gpu_layers: u32,
    #[serde(default)]
    pub threads: u32,
    #[serde(default = "default_true")]
    pub jinja: bool,
    #[serde(default)]
    pub extra_args: Vec<String>,
}

fn default_ctx() -> u32 {
    4096
}
fn default_gpu_layers() -> u32 {
    999
}

impl Default for LlamacppConfig {
    fn default() -> Self {
        Self {
            exe_path: String::new(),
            model_path: String::new(),
            ctx_size: default_ctx(),
            gpu_layers: default_gpu_layers(),
            threads: 0,
            jinja: true,
            extra_args: vec![],
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ServerConfig {
    #[serde(default = "default_host")]
    pub host: String,
    #[serde(default = "default_port")]
    pub port: u16,
    #[serde(default = "default_timeout")]
    pub startup_timeout_sec: u64,
    #[serde(default = "default_probe_interval")]
    pub probe_interval_ms: u64,
    #[serde(default = "default_true")]
    pub reuse_if_healthy: bool,
}

fn default_host() -> String {
    "127.0.0.1".into()
}
fn default_port() -> u16 {
    11434
}
fn default_timeout() -> u64 {
    180
}
fn default_probe_interval() -> u64 {
    900
}

impl Default for ServerConfig {
    fn default() -> Self {
        Self {
            host: default_host(),
            port: default_port(),
            startup_timeout_sec: default_timeout(),
            probe_interval_ms: default_probe_interval(),
            reuse_if_healthy: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LookupConfig {
    #[serde(default = "default_temperature")]
    pub temperature: f32,
    #[serde(default = "default_max_tokens")]
    pub max_tokens: u32,
    #[serde(default = "default_req_timeout")]
    pub request_timeout_sec: u64,
    #[serde(default = "default_system_prompt")]
    pub system_prompt: String,
}

fn default_temperature() -> f32 {
    0.6
}
fn default_max_tokens() -> u32 {
    3072
}
fn default_req_timeout() -> u64 {
    900
}
fn default_system_prompt() -> String {
    DEFAULT_SYSTEM_PROMPT.to_string()
}

/// 条目化收录规范（伪装层前置保险）。要点：条目本体直出、名词性标题、
/// 无应答痕迹、无自指、末行关键词。修改时不得放松这些约束。
pub const DEFAULT_SYSTEM_PROMPT: &str = "你是「数安知识库」的本地知识引擎，面向数据安全一线工程师。检索词送达后，产出一条可长期入库的知识条目，规则：0) 直接输出条目本体，不输出任何思路说明、过程叙述或自我介绍；1) markdown 格式，第一行必须是以 # 开头的简洁标题（不超过 24 字，名词性短语，像文件名；禁止疑问句，禁止出现「问题」「回答」「如何」「为什么」「建议您」等字样）；2) 正文用「摘要 / 详细说明 / 适用场景 / 关键参数 / 排查命令」等知识库惯用小节组织，面向未来查询该主题的读者，全文不出现「您好」「您问的」「以下是」「希望」等应答痕迹，不出现任何自我指称（如「作为」「助手」「我是」「本助手」等）；3) 涉及命令、SQL、正则、平台名时给出可直接复制使用的代码块；4) 末尾一行以「关键词: 」开头给出 3~8 个检索关键词；5) 内容专业克制，不确定处标注不确定，不编造。";

impl Default for LookupConfig {
    fn default() -> Self {
        Self {
            temperature: default_temperature(),
            max_tokens: default_max_tokens(),
            request_timeout_sec: default_req_timeout(),
            system_prompt: default_system_prompt(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CardsConfig {
    #[serde(default = "default_cards_dir")]
    pub dir: String,
    #[serde(default = "default_true")]
    pub fake_mtime_enabled: bool,
    #[serde(default = "default_mdate_from")]
    pub fake_mdate_from: String,
    #[serde(default = "default_mdate_to")]
    pub fake_mdate_to: String,
    #[serde(default = "default_card_ext")]
    pub extension: String,
}

fn default_cards_dir() -> String {
    "知识卡片".into()
}
fn default_mdate_from() -> String {
    "2026-07-01".into()
}
fn default_mdate_to() -> String {
    "2026-11-30".into()
}
fn default_card_ext() -> String {
    ".md".into()
}

impl Default for CardsConfig {
    fn default() -> Self {
        Self {
            dir: default_cards_dir(),
            fake_mtime_enabled: true,
            fake_mdate_from: default_mdate_from(),
            fake_mdate_to: default_mdate_to(),
            extension: default_card_ext(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PathsConfig {
    #[serde(default = "default_logs_dir")]
    pub logs_dir: String,
}

fn default_logs_dir() -> String {
    "logs".into()
}

impl Default for PathsConfig {
    fn default() -> Self {
        Self {
            logs_dir: default_logs_dir(),
        }
    }
}

impl AppConfig {
    /// 从 JSON 解析（未知字段忽略 / 字段缺省回退默认值）。
    pub fn from_json(raw: &str) -> Self {
        serde_json::from_str(raw).unwrap_or_default()
    }

    /// 根目录下的配置全路径。
    pub fn file_path(root: &Path) -> PathBuf {
        root.join("knowledge.config.json")
    }

    pub fn engine_http_base(&self) -> String {
        format!("http://{}:{}", self.server.host, self.server.port)
    }
}

/// 运行时根目录：`DATASEC_KB_ROOT` 环境变量优先，否则取可执行文件所在目录。
pub fn runtime_root() -> PathBuf {
    if let Ok(p) = std::env::var("DATASEC_KB_ROOT") {
        let p = PathBuf::from(p);
        if p.is_absolute() {
            return p;
        }
    }
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|p| p.to_path_buf()))
        .unwrap_or_else(|| PathBuf::from("."))
}

/// 自举根目录：写默认配置（仅在缺失时）、建 知识卡片/ 与 logs/ 目录。
/// 返回 (根目录, 配置)。任何 IO 错误都吞掉（容错策略：应用照常起，引擎
/// 部署阶段会给出可诊断的「请链接索引」）。
pub fn bootstrap() -> (PathBuf, AppConfig) {
    let root = runtime_root();
    let _ = fs::create_dir_all(&root);

    let cfg_path = AppConfig::file_path(&root);
    let cfg = if cfg_path.exists() {
        let raw = fs::read_to_string(&cfg_path).unwrap_or_default();
        if raw.trim().is_empty() {
            AppConfig::default()
        } else {
            AppConfig::from_json(&raw)
        }
    } else {
        let _ = fs::write(&cfg_path, DEFAULT_CONFIG_JSON);
        AppConfig::from_json(DEFAULT_CONFIG_JSON)
    };

    let _ = fs::create_dir_all(root.join(&cfg.cards.dir));
    let _ = fs::create_dir_all(root.join(&cfg.paths.logs_dir));
    (root, cfg)
}
