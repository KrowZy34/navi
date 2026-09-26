use crate::cognitive::error::CognitiveError;
use crate::cognitive::traits::{ChatMessage, LlmClient, ToolCall, ToolDefinition};
use reqwest::Client;
use serde_json::json;
use std::time::Duration;

/// Local LLM client integrating with Ollama (or llama.cpp) via OpenAI-compatible API.
#[derive(Debug, Clone)]
pub struct OllamaLlmClient {
    endpoint: String,
    model: String,
    client: Client,
}

impl OllamaLlmClient {
    pub fn new(base_url: impl Into<String>, model: impl Into<String>) -> Self {
        let base = base_url.into().trim_end_matches('/').to_string();
        Self {
            endpoint: format!("{}/v1/chat/completions", base),
            model: model.into(),
            client: Client::builder()
                .timeout(Duration::from_secs(30))
                .build()
                .unwrap_or_default(),
        }
    }
}

impl LlmClient for OllamaLlmClient {
    async fn chat_complete(
        &self,
        msgs: &[ChatMessage],
        tools: &[ToolDefinition],
    ) -> Result<ChatMessage, CognitiveError> {
        let messages_payload: Vec<serde_json::Value> = msgs
            .iter()
            .map(|m| {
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
                    json!({
                        "role": m.role,
                        "content": m.content.clone().unwrap_or_default(),
                        "tool_calls": tool_calls_json
                    })
                } else {
                    json!({
                        "role": m.role,
                        "content": m.content.clone().unwrap_or_default()
                    })
                }
            })
            .collect();

        let mut body = json!({
            "model": self.model,
            "messages": messages_payload,
            "temperature": 0.2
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

        let choice = res_json["choices"]
            .get(0)
            .ok_or_else(|| CognitiveError::InvalidResponse("No choices returned".to_string()))?;

        let msg_val = &choice["message"];
        let content = msg_val["content"].as_str().map(|s| s.to_string());

        let tool_calls = if let Some(tcs) = msg_val["tool_calls"].as_array() {
            let parsed_calls: Vec<ToolCall> = tcs
                .iter()
                .filter_map(|tc| {
                    let id = tc["id"].as_str()?.to_string();
                    let name = tc["function"]["name"].as_str()?.to_string();
                    let args = tc["function"]["arguments"].as_str()?.to_string();
                    Some(ToolCall {
                        id,
                        name,
                        arguments: args,
                    })
                })
                .collect();
            if parsed_calls.is_empty() {
                None
            } else {
                Some(parsed_calls)
            }
        } else {
            None
        };

        if content.is_none() && tool_calls.is_none() {
            return Err(CognitiveError::InvalidResponse(
                "Choice returned empty content and empty tool_calls".to_string(),
            ));
        }

        Ok(ChatMessage {
            role: "assistant".to_string(),
            content,
            tool_calls,
        })
    }
}
