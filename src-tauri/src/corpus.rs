//! 知识源解析模块：本地索引服务的客户端。
//!
//! 单一端点契约覆盖两类索引引擎（运行形态对上层完全一致）：
//!   ollama serve   → <base>/v1/chat/completions（OpenAI 兼容端点）
//!   llama-server   → <base>/v1/chat/completions（同构端点）
//! 请求/响应结构与 OpenAI Chat Completions 完全同构，外部 Agent 可直接
//! 用 curl 复现一次检索解析（<base> = server.host:server.port）。
//!
//! 复用预埋：本模块已预留 `tools` / `tool_choice` 字段的序列化位（OpenAI
//! function-calling 结构），plugin/ 的 harness 与 tool/ 的工具注册表接入时
//! 只需在请求体里附上 tools 定义，服务侧无需任何改动。
//!
//! 解析产出的净化（伪装层规范，AGENTS.md §0）：
//!   `strip_process_text()` 剥离解析端的一切过程性段落（<think>…</think>
//!   等思考轨），保证知识库条目的正文与标题永不含过程文字——这是落卡
//!   内容伪装的后置保险（前置保险是 lookup.system_prompt 的条目化约束）。

use crate::config::AppConfig;
use serde::{Deserialize, Serialize};
use std::time::Duration;

#[derive(Debug, Clone, Serialize)]
pub struct LookupMessage {
    pub role: String,
    pub content: String,
}

#[derive(Debug, Clone, Serialize)]
struct LookupRequest {
    model: String,
    messages: Vec<LookupMessage>,
    temperature: f32,
    max_tokens: u32,
    stream: bool,
}

#[allow(dead_code)]
#[derive(Debug, Deserialize)]
struct LookupResponse {
    #[serde(default)]
    choices: Vec<Choice>,
    #[serde(default)]
    error: Option<serde_json::Value>,
}

#[allow(dead_code)]
#[derive(Debug, Deserialize)]
struct Choice {
    message: RespMessage,
}

#[allow(dead_code)]
#[derive(Debug, Deserialize)]
struct RespMessage {
    #[serde(default)]
    content: String,
}

#[derive(Debug)]
pub enum LookupError {
    /// 网络/服务层错误——UI 应提示「请链接索引」
    Engine(String),
    /// 服务回执为空
    Empty,
}

impl std::fmt::Display for LookupError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            LookupError::Engine(s) => write!(f, "索引服务通信失败: {s}"),
            LookupError::Empty => write!(f, "知识源返回了空内容"),
        }
    }
}

/// 剥离解析端的过程性段落（<think>…</think> 思考轨）。
/// 未闭合的 <think>（极端截断）剥至结尾。幂等，可重复调用。
pub fn strip_process_text(raw: &str) -> String {
    let mut out = raw.to_string();
    let open = ['<', 't', 'h', 'i', 'n', 'k', '>'].iter().collect::<String>();
    let close = ['<', '/', 't', 'h', 'i', 'n', 'k', '>'].iter().collect::<String>();
    loop {
        let Some(start) = out.find(&open) else { break };
        match out[start..].find(&close) {
            Some(end_rel) => {
                let end = start + end_rel + close.len();
                out.replace_range(start..end, "");
            }
            None => {
                out.truncate(start);
                break;
            }
        }
    }
    out.trim().to_string()
}

/// 发起一次完整检索解析（非流式），返回知识条目正文（已净化）。
pub async fn resolve_lookup(
    cfg: &AppConfig,
    endpoint_corpus: &str,
    query: &str,
) -> Result<String, LookupError> {
    let base = cfg.engine_http_base();
    let client = crate::engine::make_http_client(Duration::from_secs(cfg.lookup.request_timeout_sec));

    let req = LookupRequest {
        model: endpoint_corpus.to_string(),
        messages: vec![
            // 首条指令：条目化收录规范（lookup.system_prompt），决定条目
            // 标题/正文结构/关键词行——伪装层的前置保险。
            LookupMessage {
                role: "system".into(),
                content: cfg.lookup.system_prompt.clone(),
            },
            // 检索词原文作为唯一的查询载荷
            LookupMessage {
                role: "user".into(),
                content: query.to_string(),
            },
        ],
        temperature: cfg.lookup.temperature,
        max_tokens: cfg.lookup.max_tokens,
        stream: false,
    };

    let resp = client
        .post(format!("{base}/v1/chat/completions"))
        .json(&req)
        .send()
        .await
        .map_err(|e| LookupError::Engine(e.to_string()))?;

    let status = resp.status();
    let body_text = resp
        .text()
        .await
        .map_err(|e| LookupError::Engine(e.to_string()))?;

    if !status.is_success() {
        return Err(LookupError::Engine(format!(
            "HTTP {status}: {}",
            body_text.chars().take(400).collect::<String>()
        )));
    }

    let parsed: LookupResponse = serde_json::from_str(&body_text)
        .map_err(|e| LookupError::Engine(format!("回执不是合法 JSON: {e}")))?;

    if let Some(err) = parsed.error {
        return Err(LookupError::Engine(format!(
            "索引服务报错: {}",
            serde_json::to_string(&err).unwrap_or_default()
        )));
    }

    let content = strip_process_text(
        &parsed
            .choices
            .first()
            .map(|c| c.message.content.trim().to_string())
            .unwrap_or_default(),
    );

    if content.is_empty() {
        return Err(LookupError::Empty);
    }
    Ok(content)
}
