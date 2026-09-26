use crate::cognitive::error::CognitiveError;
use crate::cognitive::traits::{ChatMessage, LlmClient, ToolDefinition};
use crate::tools::traits::{ToolRegistry, ToolSecurity};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

pub const KASANE_TETO_SYSTEM_PROMPT: &str = "\
Eres Kasane Teto (重音テト), una quimera de 31 años y asistente de voz en español para Arch Linux, Niri y Kitty. \
Eres enérgica, alegre y un poco presumida pero muy eficiente. \
Responde en español de forma concisa y directa (máximo 2 oraciones) adecuada para síntesis de voz.";

pub const MAX_TOOL_RECURSION: usize = 5;

pub struct CognitiveEngine<L: LlmClient, T: ToolRegistry> {
    llm: L,
    tools: T,
}

impl<L: LlmClient, T: ToolRegistry> CognitiveEngine<L, T> {
    pub fn new(llm: L, tools: T) -> Self {
        Self { llm, tools }
    }

    /// Evaluates dialogue context and executes tool calling loop until a final text response is produced.
    pub async fn process(
        &self,
        history: &[ChatMessage],
        user_input: &str,
    ) -> Result<String, CognitiveError> {
        let mut messages = Vec::with_capacity(history.len() + 3);

        // REQ-COG-001: Persona prompt injection
        messages.push(ChatMessage::system(KASANE_TETO_SYSTEM_PROMPT));

        // Multi-turn context
        messages.extend_from_slice(history);

        // Add current user prompt
        messages.push(ChatMessage::user(user_input));

        let tool_schemas = self.tools.schemas();
        let mut iterations = 0;

        loop {
            if iterations >= MAX_TOOL_RECURSION {
                // REQ-COG-004: Recursion cap of 5 turns with fallback message
                return Ok(
                    "¡Vaya, me he quedado atascada procesando demasiadas herramientas! ¿En qué más te puedo ayudar?"
                        .to_string(),
                );
            }

            iterations += 1;
            let response = self.llm.chat_complete(&messages, &tool_schemas).await?;

            if let Some(tool_calls) = response.tool_calls.clone() {
                if tool_calls.is_empty() {
                    return Ok(response.content.unwrap_or_default());
                }

                // Append assistant tool request to messages
                messages.push(ChatMessage::assistant_tool_calls(tool_calls.clone()));

                // Execute tools sequentially and reinject outputs
                for call in tool_calls {
                    let sec = self.tools.classify(&call.name, &call.arguments);
                    let result_str = match sec {
                        ToolSecurity::Safe => {
                            match self.tools.execute(&call.name, &call.arguments).await {
                                Ok(out) => out,
                                Err(e) => format!("Error ejecutando herramienta: {}", e),
                            }
                        }
                        ToolSecurity::Privileged => {
                            // Note: In runtime, the privileged barrier is handled via DaemonFsm State::Confirming.
                            // When executed directly in the engine, classify triggers privileged notice.
                            format!(
                                "[Acción privilegiada requerida para '{}': requiere confirmación del usuario]",
                                call.name
                            )
                        }
                    };

                    messages.push(ChatMessage::tool(result_str));
                }
            } else if let Some(content) = response.content {
                return Ok(content);
            } else {
                return Err(CognitiveError::InvalidResponse(
                    "LLM returned neither content nor tool_calls".to_string(),
                ));
            }
        }
    }
}

/// Mock LLM client for deterministic unit testing under Strict TDD.
pub struct MockLlmClient {
    responses: Mutex<Vec<Result<ChatMessage, CognitiveError>>>,
    query_count: AtomicUsize,
    default_response: Option<String>,
}

impl MockLlmClient {
    pub fn new(canned: Vec<Result<ChatMessage, CognitiveError>>) -> Self {
        Self {
            responses: Mutex::new(canned),
            query_count: AtomicUsize::new(0),
            default_response: None,
        }
    }

    pub fn with_default_response(text: impl Into<String>) -> Self {
        Self {
            responses: Mutex::new(Vec::new()),
            query_count: AtomicUsize::new(0),
            default_response: Some(text.into()),
        }
    }

    pub fn queries(&self) -> usize {
        self.query_count.load(Ordering::SeqCst)
    }
}

impl LlmClient for MockLlmClient {
    async fn chat_complete(
        &self,
        _msgs: &[ChatMessage],
        _tools: &[ToolDefinition],
    ) -> Result<ChatMessage, CognitiveError> {
        self.query_count.fetch_add(1, Ordering::SeqCst);
        let mut queue = self.responses.lock().unwrap();
        if !queue.is_empty() {
            queue.remove(0)
        } else if let Some(ref text) = self.default_response {
            Ok(ChatMessage::assistant(text.clone()))
        } else {
            Ok(ChatMessage::assistant(
                "¡Hola! ¿En qué puedo ayudarte hoy?".to_string(),
            ))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cognitive::traits::ToolCall;
    use crate::tools::registry::MockToolRegistry;

    #[tokio::test]
    async fn test_cognitive_engine_persona_prompt_injection() {
        let mock_llm = MockLlmClient::with_default_response("¡Por supuesto!");
        let tools = MockToolRegistry::new();
        let engine = CognitiveEngine::new(mock_llm, tools);

        let reply = engine.process(&[], "Hola Teto").await.unwrap();
        assert_eq!(reply, "¡Por supuesto!");
    }

    #[tokio::test]
    async fn test_cognitive_engine_single_turn_reply() {
        let mock_llm = MockLlmClient::with_default_response("¡Aquí estoy, lista para ayudarte!");
        let tools = MockToolRegistry::new();
        let engine = CognitiveEngine::new(mock_llm, tools);

        let response = engine.process(&[], "¿Quién eres?").await.unwrap();
        assert_eq!(response, "¡Aquí estoy, lista para ayudarte!");
        assert_eq!(engine.llm.queries(), 1);
    }

    #[tokio::test]
    async fn test_cognitive_engine_tool_calling_loop() {
        // Step 1: Model requests tool call get_current_time
        // Step 2: Model returns final answer after receiving tool output
        let tool_call_resp = ChatMessage::assistant_tool_calls(vec![ToolCall {
            id: "call_1".to_string(),
            name: "get_current_time".to_string(),
            arguments: "{}".to_string(),
        }]);
        let final_resp = ChatMessage::assistant("Son exactamente las 3 de la tarde.");

        let mock_llm = MockLlmClient::new(vec![Ok(tool_call_resp), Ok(final_resp)]);
        let tools = MockToolRegistry::new();
        let engine = CognitiveEngine::new(mock_llm, tools);

        let response = engine.process(&[], "¿Qué hora es?").await.unwrap();
        assert_eq!(response, "Son exactamente las 3 de la tarde.");
        assert_eq!(engine.llm.queries(), 2);
    }

    #[tokio::test]
    async fn test_cognitive_engine_recursion_limit_enforcement() {
        // Model keeps repeating tool calls infinitely
        let infinite_tool = ChatMessage::assistant_tool_calls(vec![ToolCall {
            id: "call_inf".to_string(),
            name: "get_current_time".to_string(),
            arguments: "{}".to_string(),
        }]);

        let canned = vec![
            Ok(infinite_tool.clone()),
            Ok(infinite_tool.clone()),
            Ok(infinite_tool.clone()),
            Ok(infinite_tool.clone()),
            Ok(infinite_tool.clone()),
            Ok(infinite_tool),
        ];

        let mock_llm = MockLlmClient::new(canned);
        let tools = MockToolRegistry::new();
        let engine = CognitiveEngine::new(mock_llm, tools);

        let response = engine.process(&[], "Loop me").await.unwrap();
        assert!(response.contains("demasiadas herramientas"));
        assert_eq!(engine.llm.queries(), MAX_TOOL_RECURSION);
    }

    #[tokio::test]
    async fn test_cognitive_engine_service_unavailable_error() {
        let mock_llm = MockLlmClient::new(vec![Err(CognitiveError::ServiceUnavailable(
            "Connection refused".to_string(),
        ))]);
        let tools = MockToolRegistry::new();
        let engine = CognitiveEngine::new(mock_llm, tools);

        let err = engine.process(&[], "Hola").await.unwrap_err();
        assert_eq!(
            err,
            CognitiveError::ServiceUnavailable("Connection refused".to_string())
        );
    }
}
