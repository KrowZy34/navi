use crate::cognitive::error::CognitiveError;
use crate::cognitive::traits::{ChatMessage, LlmClient, ToolCall, ToolDefinition};
use reqwest::Client;
use serde_json::json;
use std::sync::{Arc, RwLock};
use std::time::Duration;
use tokio::sync::mpsc;

/// Native Ollama `/api/chat` client with predictive pre-warming, VRAM eviction (`keep_alive`),
/// structured tool calling (`tool_call_id` + object/string args), and NDJSON token streaming.
#[derive(Debug, Clone)]
pub struct OllamaLlmClient {
    endpoint: String,
    model: String,
    num_ctx: u32,
    temperature: f32,
    keep_alive: Arc<RwLock<String>>,
    client: Client,
}

impl OllamaLlmClient {
    pub fn new(base_url: impl Into<String>, model: impl Into<String>) -> Self {
        let base = base_url.into().trim_end_matches('/').to_string();
        Self {
            endpoint: format!("{}/api/chat", base),
            model: model.into(),
            num_ctx: 4096,
            temperature: 0.3,
            keep_alive: Arc::new(RwLock::new("45s".to_string())),
            client: Client::builder()
                .timeout(Duration::from_secs(45))
                .build()
                .unwrap_or_default(),
        }
    }

    pub fn with_num_ctx(mut self, num_ctx: u32) -> Self {
        self.num_ctx = num_ctx.max(512);
        self
    }

    pub fn with_temperature(mut self, temperature: f32) -> Self {
        self.temperature = temperature.clamp(0.0, 2.0);
        self
    }

    pub fn with_keep_alive(self, keep_alive: impl Into<String>) -> Self {
        self.set_keep_alive(keep_alive);
        self
    }

    /// Updates the default `keep_alive` TTL shared across cloned handles (e.g., Standby <-> Live mode).
    pub fn set_keep_alive(&self, keep_alive: impl Into<String>) {
        if let Ok(mut guard) = self.keep_alive.write() {
            *guard = keep_alive.into();
        }
    }

    pub fn current_keep_alive(&self) -> String {
        self.keep_alive
            .read()
            .map(|g| g.clone())
            .unwrap_or_else(|_| "45s".to_string())
    }

    async fn process_stream_line(
        raw_line: &str,
        full_content: &mut String,
        collected_tool_calls: &mut Vec<ToolCall>,
        token_tx: &mpsc::Sender<String>,
    ) -> Result<(), CognitiveError> {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() {
            return Ok(());
        }

        let val: serde_json::Value = serde_json::from_str(trimmed)
            .map_err(|e| CognitiveError::InvalidResponse(e.to_string()))?;
        let msg_val = &val["message"];

        if let Some(delta) = msg_val["content"].as_str()
            && !delta.is_empty()
        {
            full_content.push_str(delta);
            let _ = token_tx.send(delta.to_string()).await;
        }

        if let Some(tcs) = parse_tool_calls(msg_val) {
            collected_tool_calls.extend(tcs);
        }

        Ok(())
    }

    /// Predictively preloads the model into GPU VRAM without generating tokens.
    pub async fn preload(&self, keep_alive: &str) -> Result<(), CognitiveError> {
        let body = json!({
            "model": self.model,
            "messages": [],
            "keep_alive": keep_alive
        });
        let resp = self
            .client
            .post(&self.endpoint)
            .json(&body)
            .send()
            .await
            .map_err(|e| CognitiveError::ServiceUnavailable(e.to_string()))?;

        if !resp.status().is_success() {
            let status = resp.status();
            let err_text = resp.text().await.unwrap_or_default();
            return Err(CognitiveError::ServiceUnavailable(format!(
                "Preload HTTP {}: {}",
                status, err_text
            )));
        }
        Ok(())
    }

    /// Immediately evicts the model from GPU VRAM (`keep_alive: 0`).
    pub async fn unload(&self) -> Result<(), CognitiveError> {
        let body = json!({
            "model": self.model,
            "messages": [],
            "keep_alive": 0
        });
        let resp = self
            .client
            .post(&self.endpoint)
            .json(&body)
            .send()
            .await
            .map_err(|e| CognitiveError::ServiceUnavailable(e.to_string()))?;

        if !resp.status().is_success() {
            let status = resp.status();
            let err_text = resp.text().await.unwrap_or_default();
            return Err(CognitiveError::ServiceUnavailable(format!(
                "Unload HTTP {}: {}",
                status, err_text
            )));
        }
        Ok(())
    }

    pub fn build_request_body(
        &self,
        msgs: &[ChatMessage],
        tools: &[ToolDefinition],
        stream: bool,
        keep_alive_override: Option<&str>,
    ) -> serde_json::Value {
        let messages_payload: Vec<serde_json::Value> = msgs
            .iter()
            .map(|m| {
                let mut obj = serde_json::Map::new();
                obj.insert("role".to_string(), json!(m.role));
                obj.insert(
                    "content".to_string(),
                    json!(m.content.clone().unwrap_or_default()),
                );

                if let Some(ref call_id) = m.tool_call_id {
                    obj.insert("tool_call_id".to_string(), json!(call_id));
                }

                if let Some(ref tcs) = m.tool_calls {
                    let tool_calls_json: Vec<serde_json::Value> = tcs
                        .iter()
                        .map(|tc| {
                            let parsed_args: serde_json::Value =
                                serde_json::from_str(&tc.arguments).unwrap_or_else(|_| json!({}));
                            json!({
                                "id": tc.id,
                                "type": "function",
                                "function": {
                                    "name": tc.name,
                                    "arguments": parsed_args
                                }
                            })
                        })
                        .collect();
                    obj.insert("tool_calls".to_string(), json!(tool_calls_json));
                }

                serde_json::Value::Object(obj)
            })
            .collect();

        let effective_keep_alive = keep_alive_override
            .map(str::to_string)
            .unwrap_or_else(|| self.current_keep_alive());

        let mut body = json!({
            "model": self.model,
            "messages": messages_payload,
            "stream": stream,
            "keep_alive": effective_keep_alive,
            "options": {
                "num_ctx": self.num_ctx,
                "temperature": self.temperature
            }
        });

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
}

/// Parses Ollama native `message.tool_calls` supporting both JSON object and JSON string `arguments`.
pub fn parse_tool_calls(msg_val: &serde_json::Value) -> Option<Vec<ToolCall>> {
    let tcs = msg_val["tool_calls"].as_array()?;
    let parsed: Vec<ToolCall> = tcs
        .iter()
        .enumerate()
        .filter_map(|(idx, tc)| {
            let name = tc["function"]["name"].as_str()?.to_string();
            let id = tc["id"]
                .as_str()
                .map(str::to_string)
                .unwrap_or_else(|| format!("call_{idx}"));
            let args_val = &tc["function"]["arguments"];
            let arguments = if let Some(s) = args_val.as_str() {
                s.to_string()
            } else if args_val.is_object() {
                args_val.to_string()
            } else {
                "{}".to_string()
            };
            Some(ToolCall {
                id,
                name,
                arguments,
            })
        })
        .collect();

    if parsed.is_empty() {
        None
    } else {
        Some(parsed)
    }
}

impl LlmClient for OllamaLlmClient {
    async fn chat_complete(
        &self,
        msgs: &[ChatMessage],
        tools: &[ToolDefinition],
    ) -> Result<ChatMessage, CognitiveError> {
        let body = self.build_request_body(msgs, tools, false, None);

        let resp = self
            .client
            .post(&self.endpoint)
            .json(&body)
            .send()
            .await
            .map_err(|e| CognitiveError::ServiceUnavailable(e.to_string()))?;

        if !resp.status().is_success() {
            let status = resp.status();
            let err_text = resp.text().await.unwrap_or_default();
            return Err(CognitiveError::ServiceUnavailable(format!(
                "HTTP {}: {}",
                status, err_text
            )));
        }

        let res_json: serde_json::Value = resp
            .json()
            .await
            .map_err(|e| CognitiveError::InvalidResponse(e.to_string()))?;

        let msg_val = &res_json["message"];
        if msg_val.is_null() {
            return Err(CognitiveError::InvalidResponse(
                "Ollama response missing 'message' object".to_string(),
            ));
        }

        let content = msg_val["content"]
            .as_str()
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let tool_calls = parse_tool_calls(msg_val);

        if content.is_none() && tool_calls.is_none() {
            return Err(CognitiveError::InvalidResponse(
                "Ollama returned empty content and empty tool_calls".to_string(),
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
        let body = self.build_request_body(msgs, tools, true, None);

        let mut resp = self
            .client
            .post(&self.endpoint)
            .json(&body)
            .send()
            .await
            .map_err(|e| CognitiveError::ServiceUnavailable(e.to_string()))?;

        if !resp.status().is_success() {
            let status = resp.status();
            let err_text = resp.text().await.unwrap_or_default();
            return Err(CognitiveError::ServiceUnavailable(format!(
                "HTTP {}: {}",
                status, err_text
            )));
        }

        let mut byte_buf: Vec<u8> = Vec::new();
        let mut full_content = String::new();
        let mut collected_tool_calls: Vec<ToolCall> = Vec::new();

        while let Some(chunk) = resp
            .chunk()
            .await
            .map_err(|e| CognitiveError::ServiceUnavailable(e.to_string()))?
        {
            byte_buf.extend_from_slice(&chunk);

            while let Some(nl_idx) = byte_buf.iter().position(|&b| b == b'\n') {
                let raw_line: Vec<u8> = byte_buf.drain(..=nl_idx).collect();
                let line_str = String::from_utf8_lossy(&raw_line);
                Self::process_stream_line(
                    &line_str,
                    &mut full_content,
                    &mut collected_tool_calls,
                    &token_tx,
                )
                .await?;
            }
        }

        if !byte_buf.is_empty() {
            let line_str = String::from_utf8_lossy(&byte_buf);
            Self::process_stream_line(
                &line_str,
                &mut full_content,
                &mut collected_tool_calls,
                &token_tx,
            )
            .await?;
        }

        let content = (!full_content.is_empty()).then_some(full_content);
        let tool_calls = (!collected_tool_calls.is_empty()).then_some(collected_tool_calls);

        if content.is_none() && tool_calls.is_none() {
            return Err(CognitiveError::InvalidResponse(
                "Ollama stream returned empty content and empty tool_calls".to_string(),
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_ollama_request_body_includes_keep_alive_num_ctx_and_tool_call_id() {
        let client = OllamaLlmClient::new("http://127.0.0.1:11434", "qwen2.5:3b")
            .with_num_ctx(4096)
            .with_temperature(0.25)
            .with_keep_alive("45s");

        let msgs = vec![
            ChatMessage::user("¿Qué hora es?"),
            ChatMessage::assistant_tool_calls(vec![ToolCall {
                id: "call_1".to_string(),
                name: "get_current_time".to_string(),
                arguments: "{}".to_string(),
            }]),
            ChatMessage::tool_with_id("call_1", "21:15"),
        ];

        let body = client.build_request_body(&msgs, &[], true, None);
        assert_eq!(body["model"], "qwen2.5:3b");
        assert_eq!(body["stream"], true);
        assert_eq!(body["keep_alive"], "45s");
        assert_eq!(body["options"]["num_ctx"], 4096);
        assert_eq!(body["messages"][2]["role"], "tool");
        assert_eq!(body["messages"][2]["tool_call_id"], "call_1");
        assert!(body["messages"][1]["tool_calls"][0]["function"]["arguments"].is_object());

        // Dynamic keep_alive toggle propagates across cloned clients (Standby <-> Live)
        let cloned = client.clone();
        client.set_keep_alive("2m");
        let live_body = cloned.build_request_body(&msgs, &[], true, None);
        assert_eq!(live_body["keep_alive"], "2m");
    }

    #[test]
    fn test_parse_tool_calls_accepts_object_and_string_arguments() {
        let msg_obj = json!({
            "tool_calls": [
                {
                    "function": {
                        "name": "set_conversation_mode",
                        "arguments": { "mode": "live" }
                    }
                },
                {
                    "id": "call_explicit",
                    "function": {
                        "name": "focus_window",
                        "arguments": "{\"id\": 24}"
                    }
                }
            ]
        });

        let calls = parse_tool_calls(&msg_obj).expect("must parse both argument shapes");
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[0].id, "call_0");
        assert_eq!(calls[0].name, "set_conversation_mode");
        assert!(calls[0].arguments.contains("\"live\""));
        assert_eq!(calls[1].id, "call_explicit");
        assert_eq!(calls[1].arguments, "{\"id\": 24}");
    }
}
