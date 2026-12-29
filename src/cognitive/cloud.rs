use crate::cognitive::error::CognitiveError;
use crate::cognitive::ollama::{OllamaLlmClient, parse_tool_calls};
use crate::cognitive::traits::{ChatMessage, LlmClient, ToolCall, ToolDefinition};
use crate::cognitive::vision::VisionClient;
use reqwest::Client;
use serde_json::json;
use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use tokio::sync::mpsc;

const CLOUD_VISION_SYSTEM_PROMPT: &str = "\
You are Navi's multimodal visual inspection module on Nobara Linux. \
Answer the user's question concisely and factually in Spanish based strictly on what is visible in the provided image(s). \
Do not invent text or UI elements that are not clearly legible.";

const DEFAULT_CLOUD_TIMEOUT: Duration = Duration::from_secs(45);
const MAX_ERROR_BODY_CHARS: usize = 300;

fn build_cloud_http_client(timeout: Duration) -> Client {
    // Disable HTTP redirects so sensitive chat/image payloads and Bearer tokens can never
    // be redirected across hosts or downgraded from HTTPS to plaintext HTTP.
    Client::builder()
        .timeout(timeout)
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap_or_default()
}

/// Validates an OpenAI-compatible cloud endpoint base URL.
///
/// Permits `https://` for remote hosts and `http://` strictly for loopback hosts
/// (`localhost`, `127.0.0.1`, `[::1]`) so Bearer API keys are never transmitted in cleartext
/// over untrusted networks.
pub fn validate_cloud_base_url(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("Cloud LLM base_url must not be empty".to_string());
    }
    if trimmed
        .chars()
        .any(|c| c.is_control() || c.is_ascii_whitespace())
    {
        return Err("Cloud LLM base_url must not contain whitespace or control chars".to_string());
    }

    if let Some(rest) = trimmed.strip_prefix("https://") {
        let authority = rest.split('/').next().unwrap_or("");
        if authority.is_empty() || authority.starts_with(':') || authority.contains('@') {
            return Err("Cloud LLM https:// base_url must specify a valid host".to_string());
        }
        return Ok(trimmed.trim_end_matches('/').to_string());
    }

    if let Some(rest) = trimmed.strip_prefix("http://") {
        let authority = rest.split('/').next().unwrap_or("");
        if is_loopback_authority(authority) {
            return Ok(trimmed.trim_end_matches('/').to_string());
        }
        return Err(
            "Cloud LLM base_url must use https:// (plaintext http:// is permitted only for loopback hosts)"
                .to_string(),
        );
    }

    Err("Cloud LLM base_url must start with https:// (or loopback http://)".to_string())
}

fn is_valid_optional_port(port_suffix: &str) -> bool {
    if port_suffix.is_empty() {
        return true;
    }
    let Some(port_str) = port_suffix.strip_prefix(':') else {
        return false;
    };
    !port_str.is_empty() && port_str.parse::<u16>().is_ok_and(|p| p > 0)
}

fn is_loopback_authority(authority: &str) -> bool {
    if authority.is_empty() || authority.contains('@') {
        return false;
    }
    if let Some(after_ipv6) = authority.strip_prefix("[::1]") {
        return is_valid_optional_port(after_ipv6);
    }
    let (host, port_suffix) = match authority.find(':') {
        Some(idx) => (&authority[..idx], &authority[idx..]),
        None => (authority, ""),
    };
    (host.eq_ignore_ascii_case("localhost") || host == "127.0.0.1")
        && is_valid_optional_port(port_suffix)
}

fn detect_base64_image_mime(b64: &str) -> &'static str {
    let trimmed = b64.trim();
    if trimmed.starts_with("iVBORw0KGgo") {
        "image/png"
    } else if trimmed.starts_with("/9j/") {
        "image/jpeg"
    } else if trimmed.starts_with("UklGR") {
        "image/webp"
    } else {
        "image/png"
    }
}

fn truncate_error_body(raw: &str) -> String {
    let compact: String = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    if compact.chars().count() <= MAX_ERROR_BODY_CHARS {
        compact
    } else {
        let prefix: String = compact.chars().take(MAX_ERROR_BODY_CHARS).collect();
        format!("{prefix}…")
    }
}

fn extract_message_content(msg_val: &serde_json::Value) -> Option<String> {
    if let Some(text) = msg_val["content"].as_str() {
        let trimmed = text.trim();
        if !trimmed.is_empty() {
            return Some(text.to_string());
        }
        return None;
    }
    if let Some(parts) = msg_val["content"].as_array() {
        let joined: String = parts
            .iter()
            .filter_map(|p| {
                if p["type"].as_str() == Some("text") {
                    p["text"].as_str()
                } else {
                    None
                }
            })
            .collect::<Vec<_>>()
            .join("");
        if !joined.trim().is_empty() {
            return Some(joined);
        }
    }
    None
}

#[derive(Default)]
struct PartialStreamToolCall {
    id: Option<String>,
    name: String,
    arguments: String,
}

/// OpenAI-compatible chat & multimodal vision client for optional Phase 4 cloud escalation.
///
/// The API key is read strictly from the configured environment variable (`api_key_env`) at
/// request time, is never persisted in configuration or git, and is redacted from `Debug` logs.
#[derive(Clone)]
pub struct OpenAiCompatLlmClient {
    endpoint: String,
    model: String,
    api_key_env: String,
    temperature: f32,
    max_tokens: Option<u32>,
    client: Client,
}

impl std::fmt::Debug for OpenAiCompatLlmClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OpenAiCompatLlmClient")
            .field("endpoint", &self.endpoint)
            .field("model", &self.model)
            .field("api_key_env", &self.api_key_env)
            .field("temperature", &self.temperature)
            .field("max_tokens", &self.max_tokens)
            .finish()
    }
}

impl OpenAiCompatLlmClient {
    pub fn new(
        base_url: impl Into<String>,
        model: impl Into<String>,
        api_key_env: impl Into<String>,
    ) -> Result<Self, CognitiveError> {
        let raw_base = base_url.into();
        let validated =
            validate_cloud_base_url(&raw_base).map_err(CognitiveError::ServiceUnavailable)?;
        let model = model.into().trim().to_string();
        if model.is_empty() {
            return Err(CognitiveError::ServiceUnavailable(
                "Cloud LLM model must not be empty".to_string(),
            ));
        }
        let api_key_env = api_key_env.into().trim().to_string();
        if api_key_env.is_empty() {
            return Err(CognitiveError::ServiceUnavailable(
                "Cloud LLM api_key_env must not be empty".to_string(),
            ));
        }
        let endpoint = if validated.ends_with("/chat/completions") {
            validated
        } else {
            format!("{validated}/chat/completions")
        };

        Ok(Self {
            endpoint,
            model,
            api_key_env,
            temperature: 0.3,
            max_tokens: None,
            client: build_cloud_http_client(DEFAULT_CLOUD_TIMEOUT),
        })
    }

    pub fn with_temperature(mut self, temperature: f32) -> Self {
        self.temperature = temperature.clamp(0.0, 2.0);
        self
    }

    pub fn with_max_tokens(mut self, max_tokens: u32) -> Self {
        self.max_tokens = Some(max_tokens.max(64));
        self
    }

    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        let safe_timeout = timeout.max(Duration::from_millis(50));
        self.client = build_cloud_http_client(safe_timeout);
        self
    }

    pub fn endpoint(&self) -> &str {
        &self.endpoint
    }

    pub fn model(&self) -> &str {
        &self.model
    }

    pub fn api_key_env(&self) -> &str {
        &self.api_key_env
    }

    /// Reads the Bearer API key strictly from the configured environment variable.
    pub fn resolve_api_key(&self) -> Result<String, CognitiveError> {
        let raw = std::env::var(&self.api_key_env).map_err(|_| {
            CognitiveError::ServiceUnavailable(format!(
                "Cloud LLM API key environment variable '{}' is not set",
                self.api_key_env
            ))
        })?;
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Err(CognitiveError::ServiceUnavailable(format!(
                "Cloud LLM API key environment variable '{}' is empty",
                self.api_key_env
            )));
        }
        Ok(trimmed.to_string())
    }

    pub fn build_chat_request_body(
        &self,
        msgs: &[ChatMessage],
        tools: &[ToolDefinition],
        stream: bool,
    ) -> serde_json::Value {
        let messages_payload: Vec<serde_json::Value> = msgs
            .iter()
            .map(|m| {
                let mut obj = serde_json::Map::new();
                obj.insert("role".to_string(), json!(m.role));

                match (&m.content, &m.tool_calls) {
                    (Some(text), _) => {
                        obj.insert("content".to_string(), json!(text));
                    }
                    (None, Some(_)) => {
                        obj.insert("content".to_string(), serde_json::Value::Null);
                    }
                    (None, None) => {
                        obj.insert("content".to_string(), json!(""));
                    }
                }

                if let Some(ref call_id) = m.tool_call_id {
                    obj.insert("tool_call_id".to_string(), json!(call_id));
                }

                if let Some(ref tcs) = m.tool_calls {
                    let tool_calls_json: Vec<serde_json::Value> = tcs
                        .iter()
                        .map(|tc| {
                            json!({
                                "id": tc.id,
                                "type": "function",
                                "function": {
                                    "name": tc.name,
                                    "arguments": tc.arguments
                                }
                            })
                        })
                        .collect();
                    obj.insert("tool_calls".to_string(), json!(tool_calls_json));
                }

                serde_json::Value::Object(obj)
            })
            .collect();

        let mut body = json!({
            "model": self.model,
            "messages": messages_payload,
            "stream": stream,
            "temperature": self.temperature
        });

        if let Some(max_tok) = self.max_tokens {
            body["max_tokens"] = json!(max_tok);
        }

        if !tools.is_empty() {
            let tools_json: Vec<serde_json::Value> = tools
                .iter()
                .map(|t| {
                    json!({
                        "type": "function",
                        "function": {
                            "name": t.name,
                            "description": t.description,
                            "parameters": t.parameters
                        }
                    })
                })
                .collect();
            body["tools"] = json!(tools_json);
        }

        body
    }

    pub fn build_vision_request_body(
        &self,
        prompt: &str,
        images_base64: &[String],
    ) -> serde_json::Value {
        let mut user_parts = Vec::with_capacity(images_base64.len() + 1);
        user_parts.push(json!({
            "type": "text",
            "text": prompt
        }));
        for b64 in images_base64 {
            let mime = detect_base64_image_mime(b64);
            user_parts.push(json!({
                "type": "image_url",
                "image_url": {
                    "url": format!("data:{mime};base64,{b64}")
                }
            }));
        }

        let mut body = json!({
            "model": self.model,
            "messages": [
                {
                    "role": "system",
                    "content": CLOUD_VISION_SYSTEM_PROMPT
                },
                {
                    "role": "user",
                    "content": user_parts
                }
            ],
            "stream": false,
            "temperature": 0.2
        });
        if let Some(max_tok) = self.max_tokens {
            body["max_tokens"] = json!(max_tok);
        }
        body
    }

    async fn process_sse_line(
        raw_line: &str,
        full_content: &mut String,
        partial_calls: &mut BTreeMap<usize, PartialStreamToolCall>,
        saw_finish_reason: &mut bool,
        token_tx: &mpsc::Sender<String>,
    ) -> Result<bool, CognitiveError> {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() || trimmed.starts_with(':') {
            return Ok(false);
        }
        let Some(data) = trimmed.strip_prefix("data:") else {
            return Ok(false);
        };
        let payload = data.trim();
        if payload.is_empty() {
            return Ok(false);
        }
        if payload == "[DONE]" {
            return Ok(true);
        }

        let val: serde_json::Value = serde_json::from_str(payload)
            .map_err(|e| CognitiveError::InvalidResponse(format!("Malformed SSE JSON: {e}")))?;

        // Detect streaming API error payloads before inspecting choices so mid-stream failures
        // never resolve as successful partial completions.
        if let Some(err_val) = val.get("error")
            && !err_val.is_null()
        {
            let err_msg = err_val["message"]
                .as_str()
                .map(str::to_string)
                .unwrap_or_else(|| err_val.to_string());
            return Err(CognitiveError::ServiceUnavailable(format!(
                "Cloud SSE error: {}",
                truncate_error_body(&err_msg)
            )));
        }

        let Some(choice) = val["choices"].as_array().and_then(|c| c.first()) else {
            return Ok(false);
        };
        if choice["finish_reason"]
            .as_str()
            .is_some_and(|r| !r.trim().is_empty())
        {
            *saw_finish_reason = true;
        }
        let delta = &choice["delta"];

        if let Some(text) = delta["content"].as_str()
            && !text.is_empty()
        {
            full_content.push_str(text);
            let _ = token_tx.send(text.to_string()).await;
        }

        if let Some(tcs) = delta["tool_calls"].as_array() {
            for (pos, tc) in tcs.iter().enumerate() {
                let idx = tc["index"].as_u64().map(|n| n as usize).unwrap_or(pos);
                let entry = partial_calls.entry(idx).or_default();
                if let Some(id) = tc["id"].as_str()
                    && !id.is_empty()
                {
                    entry.id = Some(id.to_string());
                }
                if let Some(name) = tc["function"]["name"].as_str()
                    && !name.is_empty()
                {
                    entry.name.push_str(name);
                }
                if let Some(args) = tc["function"]["arguments"].as_str() {
                    entry.arguments.push_str(args);
                } else if tc["function"]["arguments"].is_object() {
                    entry.arguments = tc["function"]["arguments"].to_string();
                }
            }
        }

        Ok(false)
    }
}

impl LlmClient for OpenAiCompatLlmClient {
    async fn chat_complete(
        &self,
        msgs: &[ChatMessage],
        tools: &[ToolDefinition],
    ) -> Result<ChatMessage, CognitiveError> {
        let api_key = self.resolve_api_key()?;
        let body = self.build_chat_request_body(msgs, tools, false);

        let resp = self
            .client
            .post(&self.endpoint)
            .bearer_auth(&api_key)
            .json(&body)
            .send()
            .await
            .map_err(|e| {
                CognitiveError::ServiceUnavailable(format!("Cloud request failed: {e}"))
            })?;

        if !resp.status().is_success() {
            let status = resp.status();
            let err_text = truncate_error_body(&resp.text().await.unwrap_or_default());
            return Err(CognitiveError::ServiceUnavailable(format!(
                "Cloud HTTP {status}: {err_text}"
            )));
        }

        let res_json: serde_json::Value = resp
            .json()
            .await
            .map_err(|e| CognitiveError::InvalidResponse(e.to_string()))?;

        let msg_val = res_json["choices"]
            .as_array()
            .and_then(|c| c.first())
            .map(|c| &c["message"])
            .ok_or_else(|| {
                CognitiveError::InvalidResponse(
                    "Cloud response missing choices[0].message".to_string(),
                )
            })?;

        let content = extract_message_content(msg_val);
        let tool_calls = parse_tool_calls(msg_val);

        if content.is_none() && tool_calls.is_none() {
            return Err(CognitiveError::InvalidResponse(
                "Cloud response returned empty content and empty tool_calls".to_string(),
            ));
        }

        Ok(ChatMessage {
            role: "assistant".to_string(),
            content,
            tool_calls,
            tool_call_id: None,
        })
    }

    async fn chat_stream(
        &self,
        msgs: &[ChatMessage],
        tools: &[ToolDefinition],
        token_tx: mpsc::Sender<String>,
    ) -> Result<ChatMessage, CognitiveError> {
        let api_key = self.resolve_api_key()?;
        let body = self.build_chat_request_body(msgs, tools, true);

        let mut resp = self
            .client
            .post(&self.endpoint)
            .bearer_auth(&api_key)
            .json(&body)
            .send()
            .await
            .map_err(|e| CognitiveError::ServiceUnavailable(format!("Cloud stream failed: {e}")))?;

        if !resp.status().is_success() {
            let status = resp.status();
            let err_text = truncate_error_body(&resp.text().await.unwrap_or_default());
            return Err(CognitiveError::ServiceUnavailable(format!(
                "Cloud stream HTTP {status}: {err_text}"
            )));
        }

        let mut byte_buf: Vec<u8> = Vec::new();
        let mut full_content = String::new();
        let mut partial_calls: BTreeMap<usize, PartialStreamToolCall> = BTreeMap::new();
        let mut saw_finish_reason = false;
        let mut done = false;

        while let Some(chunk) = resp
            .chunk()
            .await
            .map_err(|e| CognitiveError::ServiceUnavailable(format!("Cloud stream error: {e}")))?
        {
            byte_buf.extend_from_slice(&chunk);
            while let Some(nl_idx) = byte_buf.iter().position(|&b| b == b'\n') {
                let raw_line: Vec<u8> = byte_buf.drain(..=nl_idx).collect();
                let line_str = String::from_utf8_lossy(&raw_line);
                if Self::process_sse_line(
                    &line_str,
                    &mut full_content,
                    &mut partial_calls,
                    &mut saw_finish_reason,
                    &token_tx,
                )
                .await?
                {
                    done = true;
                    break;
                }
            }
            if done {
                break;
            }
        }

        if !done && !byte_buf.is_empty() {
            let line_str = String::from_utf8_lossy(&byte_buf);
            let _ = Self::process_sse_line(
                &line_str,
                &mut full_content,
                &mut partial_calls,
                &mut saw_finish_reason,
                &token_tx,
            )
            .await?;
        }

        // Reject interrupted streams lacking a terminal finish_reason so partial text or
        // truncated tool calls are never executed as complete assistant responses.
        if !saw_finish_reason {
            return Err(CognitiveError::InvalidResponse(
                "Cloud SSE stream terminated before receiving a terminal finish_reason".to_string(),
            ));
        }

        let mut assembled_calls = Vec::new();
        for (idx, tc) in partial_calls {
            let name = tc.name.trim().to_string();
            if name.is_empty() {
                continue;
            }
            let arguments = if tc.arguments.trim().is_empty() {
                "{}".to_string()
            } else {
                serde_json::from_str::<serde_json::Value>(&tc.arguments).map_err(|e| {
                    CognitiveError::InvalidResponse(format!(
                        "Cloud SSE stream emitted invalid JSON arguments for tool '{name}': {e}"
                    ))
                })?;
                tc.arguments
            };
            assembled_calls.push(ToolCall {
                id: tc.id.unwrap_or_else(|| format!("call_{idx}")),
                name,
                arguments,
            });
        }

        let content = (!full_content.is_empty()).then_some(full_content);
        let tool_calls = (!assembled_calls.is_empty()).then_some(assembled_calls);

        if content.is_none() && tool_calls.is_none() {
            return Err(CognitiveError::InvalidResponse(
                "Cloud SSE stream returned empty content and empty tool_calls".to_string(),
            ));
        }

        Ok(ChatMessage {
            role: "assistant".to_string(),
            content,
            tool_calls,
            tool_call_id: None,
        })
    }
}

impl VisionClient for OpenAiCompatLlmClient {
    async fn analyze_images(
        &self,
        prompt: &str,
        images_base64: &[String],
    ) -> Result<String, CognitiveError> {
        if images_base64.is_empty() {
            return Err(CognitiveError::InvalidResponse(
                "At least one image is required for cloud vision analysis".to_string(),
            ));
        }

        let api_key = self.resolve_api_key()?;
        let body = self.build_vision_request_body(prompt, images_base64);

        let resp = self
            .client
            .post(&self.endpoint)
            .bearer_auth(&api_key)
            .json(&body)
            .send()
            .await
            .map_err(|e| {
                CognitiveError::ServiceUnavailable(format!("Cloud vision request failed: {e}"))
            })?;

        if !resp.status().is_success() {
            let status = resp.status();
            let err_text = truncate_error_body(&resp.text().await.unwrap_or_default());
            return Err(CognitiveError::ServiceUnavailable(format!(
                "Cloud vision HTTP {status}: {err_text}"
            )));
        }

        let res_json: serde_json::Value = resp
            .json()
            .await
            .map_err(|e| CognitiveError::InvalidResponse(e.to_string()))?;

        let msg_val = res_json["choices"]
            .as_array()
            .and_then(|c| c.first())
            .map(|c| &c["message"])
            .ok_or_else(|| {
                CognitiveError::InvalidResponse(
                    "Cloud vision response missing choices[0].message".to_string(),
                )
            })?;

        extract_message_content(msg_val).ok_or_else(|| {
            CognitiveError::InvalidResponse(
                "Cloud vision response missing non-empty message.content".to_string(),
            )
        })
    }

    async fn unload(&self) -> Result<(), CognitiveError> {
        // Cloud inference consumes 0 MB local GPU VRAM.
        Ok(())
    }
}

fn is_escalatable_error(err: &CognitiveError) -> bool {
    matches!(
        err,
        CognitiveError::ServiceUnavailable(_) | CognitiveError::InvalidResponse(_)
    )
}

/// Local-first hybrid LLM client: executes `primary` (e.g., local Ollama) first and escalates
/// automatically to `fallback` (e.g., OpenAI-compatible cloud) only when primary fails before
/// emitting output.
#[derive(Debug, Clone)]
pub struct HybridLlmClient<P: LlmClient, F: LlmClient> {
    primary: P,
    fallback: Option<F>,
}

impl<P: LlmClient, F: LlmClient> HybridLlmClient<P, F> {
    pub fn new(primary: P, fallback: Option<F>) -> Self {
        Self { primary, fallback }
    }

    pub fn primary(&self) -> &P {
        &self.primary
    }

    pub fn has_fallback(&self) -> bool {
        self.fallback.is_some()
    }
}

impl<P: LlmClient, F: LlmClient> LlmClient for HybridLlmClient<P, F> {
    async fn chat_complete(
        &self,
        msgs: &[ChatMessage],
        tools: &[ToolDefinition],
    ) -> Result<ChatMessage, CognitiveError> {
        match self.primary.chat_complete(msgs, tools).await {
            Ok(reply) => Ok(reply),
            Err(primary_err) => {
                let Some(ref fallback) = self.fallback else {
                    return Err(primary_err);
                };
                if !is_escalatable_error(&primary_err) {
                    return Err(primary_err);
                }
                tracing::warn!(
                    "Primary LLM failed ({primary_err}); escalating turn to [llm.cloud_fallback]"
                );
                fallback.chat_complete(msgs, tools).await.map_err(|fb_err| {
                    CognitiveError::ServiceUnavailable(format!(
                        "Primary LLM failed ({primary_err}) and cloud fallback failed ({fb_err})"
                    ))
                })
            }
        }
    }

    async fn chat_stream(
        &self,
        msgs: &[ChatMessage],
        tools: &[ToolDefinition],
        token_tx: mpsc::Sender<String>,
    ) -> Result<ChatMessage, CognitiveError> {
        let Some(ref fallback) = self.fallback else {
            return self.primary.chat_stream(msgs, tools, token_tx).await;
        };

        let (fwd_tx, mut fwd_rx) = mpsc::channel::<String>(32);
        let emitted_any = Arc::new(AtomicBool::new(false));
        let emitted_flag = Arc::clone(&emitted_any);
        let upstream_tx = token_tx.clone();

        let forwarder = tokio::spawn(async move {
            while let Some(tok) = fwd_rx.recv().await {
                if !tok.is_empty() {
                    emitted_flag.store(true, Ordering::SeqCst);
                    let _ = upstream_tx.send(tok).await;
                }
            }
        });

        let primary_res = self.primary.chat_stream(msgs, tools, fwd_tx).await;
        let _ = forwarder.await;

        match primary_res {
            Ok(reply) => Ok(reply),
            Err(primary_err) => {
                // Never splice a second cloud stream onto tokens already emitted to TTS.
                if !is_escalatable_error(&primary_err) || emitted_any.load(Ordering::SeqCst) {
                    return Err(primary_err);
                }
                tracing::warn!(
                    "Primary LLM stream failed before first token ({primary_err}); escalating to [llm.cloud_fallback]"
                );
                fallback
                    .chat_stream(msgs, tools, token_tx)
                    .await
                    .map_err(|fb_err| {
                        CognitiveError::ServiceUnavailable(format!(
                            "Primary LLM stream failed ({primary_err}) and cloud fallback failed ({fb_err})"
                        ))
                    })
            }
        }
    }
}

/// Local-first hybrid multimodal vision client: tries local VLM first and optionally escalates
/// to cloud multimodal vision on failure without leaving local VRAM occupied.
#[derive(Debug, Clone)]
pub struct HybridVisionClient<P: VisionClient, F: VisionClient> {
    primary: P,
    fallback: Option<F>,
}

impl<P: VisionClient, F: VisionClient> HybridVisionClient<P, F> {
    pub fn new(primary: P, fallback: Option<F>) -> Self {
        Self { primary, fallback }
    }
}

impl<P: VisionClient, F: VisionClient> VisionClient for HybridVisionClient<P, F> {
    async fn analyze_images(
        &self,
        prompt: &str,
        images_base64: &[String],
    ) -> Result<String, CognitiveError> {
        match self.primary.analyze_images(prompt, images_base64).await {
            Ok(ans) => Ok(ans),
            Err(primary_err) => {
                let Some(ref fallback) = self.fallback else {
                    return Err(primary_err);
                };
                if !is_escalatable_error(&primary_err) {
                    return Err(primary_err);
                }
                let _ = self.primary.unload().await;
                tracing::warn!(
                    "Primary local vision failed ({primary_err}); escalating to multimodal [llm.cloud_fallback]"
                );
                fallback
                    .analyze_images(prompt, images_base64)
                    .await
                    .map_err(|fb_err| {
                        CognitiveError::ServiceUnavailable(format!(
                            "Primary vision failed ({primary_err}) and cloud fallback failed ({fb_err})"
                        ))
                    })
            }
        }
    }

    async fn unload(&self) -> Result<(), CognitiveError> {
        let primary_res = self.primary.unload().await;
        if let Some(ref fallback) = self.fallback {
            let _ = fallback.unload().await;
        }
        primary_res
    }
}

/// Unified daemon LLM handle supporting local-only Ollama, local-first Hybrid cloud escalation,
/// or direct OpenAI-compatible cloud provider without changing downstream consumers.
#[derive(Debug, Clone)]
pub enum ActiveLlmClient {
    Ollama(OllamaLlmClient),
    Hybrid(HybridLlmClient<OllamaLlmClient, OpenAiCompatLlmClient>),
    Cloud(OpenAiCompatLlmClient),
}

impl ActiveLlmClient {
    pub fn local_ollama(&self) -> Option<OllamaLlmClient> {
        match self {
            Self::Ollama(o) => Some(o.clone()),
            Self::Hybrid(h) => Some(h.primary().clone()),
            Self::Cloud(_) => None,
        }
    }

    pub fn set_keep_alive(&self, keep_alive: impl Into<String>) {
        match self {
            Self::Ollama(o) => o.set_keep_alive(keep_alive),
            Self::Hybrid(h) => h.primary().set_keep_alive(keep_alive),
            Self::Cloud(_) => {}
        }
    }

    pub async fn preload(&self, keep_alive: &str) -> Result<(), CognitiveError> {
        match self {
            Self::Ollama(o) => o.preload(keep_alive).await,
            Self::Hybrid(h) => h.primary().preload(keep_alive).await,
            Self::Cloud(_) => Ok(()),
        }
    }

    pub async fn unload(&self) -> Result<(), CognitiveError> {
        match self {
            Self::Ollama(o) => o.unload().await,
            Self::Hybrid(h) => h.primary().unload().await,
            Self::Cloud(_) => Ok(()),
        }
    }
}

impl LlmClient for ActiveLlmClient {
    async fn chat_complete(
        &self,
        msgs: &[ChatMessage],
        tools: &[ToolDefinition],
    ) -> Result<ChatMessage, CognitiveError> {
        match self {
            Self::Ollama(o) => o.chat_complete(msgs, tools).await,
            Self::Hybrid(h) => h.chat_complete(msgs, tools).await,
            Self::Cloud(c) => c.chat_complete(msgs, tools).await,
        }
    }

    async fn chat_stream(
        &self,
        msgs: &[ChatMessage],
        tools: &[ToolDefinition],
        token_tx: mpsc::Sender<String>,
    ) -> Result<ChatMessage, CognitiveError> {
        match self {
            Self::Ollama(o) => o.chat_stream(msgs, tools, token_tx).await,
            Self::Hybrid(h) => h.chat_stream(msgs, tools, token_tx).await,
            Self::Cloud(c) => c.chat_stream(msgs, tools, token_tx).await,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_validate_cloud_base_url_enforces_https_or_strict_loopback() {
        assert_eq!(
            validate_cloud_base_url("https://generativelanguage.googleapis.com/v1beta/openai/")
                .unwrap(),
            "https://generativelanguage.googleapis.com/v1beta/openai"
        );
        assert_eq!(
            validate_cloud_base_url("http://127.0.0.1:8080/v1").unwrap(),
            "http://127.0.0.1:8080/v1"
        );
        assert_eq!(
            validate_cloud_base_url("http://localhost:8080/v1").unwrap(),
            "http://localhost:8080/v1"
        );
        assert_eq!(
            validate_cloud_base_url("http://[::1]:8080/v1").unwrap(),
            "http://[::1]:8080/v1"
        );

        // Must reject remote plaintext HTTP and loopback prefix spoofing!
        assert!(validate_cloud_base_url("http://api.openai.com/v1").is_err());
        assert!(validate_cloud_base_url("http://localhost.evil.com/v1").is_err());
        assert!(validate_cloud_base_url("http://127.0.0.1.evil.com/v1").is_err());
        assert!(validate_cloud_base_url("file:///etc/passwd").is_err());
        assert!(validate_cloud_base_url("https://example.com\nX-Inject: 1").is_err());
    }

    #[test]
    fn test_openai_compat_builds_chat_and_multimodal_payloads() {
        let client = OpenAiCompatLlmClient::new(
            "https://generativelanguage.googleapis.com/v1beta/openai",
            "gemini-2.5-flash",
            "NAVI_CLOUD_API_KEY",
        )
        .unwrap()
        .with_temperature(0.2);

        assert_eq!(
            client.endpoint(),
            "https://generativelanguage.googleapis.com/v1beta/openai/chat/completions"
        );

        let msgs = vec![
            ChatMessage::user("Hola"),
            ChatMessage::assistant_tool_calls(vec![ToolCall {
                id: "call_1".to_string(),
                name: "get_current_time".to_string(),
                arguments: "{}".to_string(),
            }]),
            ChatMessage::tool_with_id("call_1", "12:00"),
        ];
        let body = client.build_chat_request_body(&msgs, &[], false);
        assert_eq!(body["model"], "gemini-2.5-flash");
        assert!(body["messages"][1]["content"].is_null());
        assert_eq!(
            body["messages"][1]["tool_calls"][0]["function"]["arguments"],
            "{}"
        );
        assert_eq!(body["messages"][2]["tool_call_id"], "call_1");

        let vision_body = client.build_vision_request_body(
            "¿Qué ves?",
            &["iVBORw0KGgoAAA".to_string(), "/9j/4AAQ".to_string()],
        );
        assert_eq!(
            vision_body["messages"][1]["content"][1]["image_url"]["url"],
            "data:image/png;base64,iVBORw0KGgoAAA"
        );
        assert_eq!(
            vision_body["messages"][1]["content"][2]["image_url"]["url"],
            "data:image/jpeg;base64,/9j/4AAQ"
        );
    }
}
