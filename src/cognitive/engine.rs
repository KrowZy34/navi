use crate::cognitive::error::CognitiveError;
use crate::cognitive::prompt::{PromptProvider, StaticPromptProvider};
use crate::cognitive::traits::{ChatMessage, LlmClient, ToolDefinition};
use crate::memory::traits::MemoryStore;
use crate::tools::policy::{
    ConfirmationGate, ConfirmationOutcome, PendingConfirmation, PolicyEngine, PolicyLevel,
};
use crate::tools::traits::{ToolRegistry, ToolSecurity};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use tokio::sync::mpsc;

pub const DEFAULT_NAVI_SYSTEM_PROMPT: &str = "\
Eres Navi, un asistente y compañero de voz en español para Nobara Linux, Niri y Kitty. \
Responde de forma clara, natural y concisa (máximo 2 oraciones salvo que se pida detalle), adecuada para síntesis de voz.";

pub const MAX_TOOL_RECURSION: usize = 5;

/// Accumulates streamed LLM tokens and yields complete speakable sentences for low-latency TTS.
#[derive(Debug, Default)]
pub struct SentenceChunker {
    buffer: String,
    min_sentence_len: usize,
}

impl SentenceChunker {
    pub fn new(min_sentence_len: usize) -> Self {
        Self {
            buffer: String::new(),
            min_sentence_len,
        }
    }

    /// Appends a streamed token delta and returns any completed sentences ready for TTS.
    pub fn push(&mut self, delta: &str) -> Vec<String> {
        self.buffer.push_str(delta);
        let mut ready = Vec::new();

        while let Some(split_pos) = self.find_sentence_boundary() {
            let chunk: String = self.buffer.drain(..split_pos).collect();
            let trimmed = chunk.trim();
            if !trimmed.is_empty() {
                ready.push(trimmed.to_string());
            }
        }

        ready
    }

    /// Flushes any trailing buffered text at end of stream.
    pub fn flush(&mut self) -> Option<String> {
        let trimmed = self.buffer.trim().to_string();
        self.buffer.clear();
        (!trimmed.is_empty()).then_some(trimmed)
    }

    fn find_sentence_boundary(&self) -> Option<usize> {
        let bytes = self.buffer.as_bytes();
        for (idx, ch) in self.buffer.char_indices() {
            let end = idx + ch.len_utf8();
            if ch == '\n' {
                if self.buffer[..idx].trim().len() >= self.min_sentence_len {
                    return Some(end);
                }
                continue;
            }
            if matches!(ch, '.' | '!' | '?') {
                // Avoid splitting inside decimals like "3.14" or before trailing whitespace arrives
                let prev_is_digit = idx > 0 && bytes[idx - 1].is_ascii_digit();
                let next_byte = bytes.get(end).copied();
                if ch == '.' && prev_is_digit && next_byte.is_some_and(|b| b.is_ascii_digit()) {
                    continue;
                }
                let followed_by_space = next_byte.is_some_and(|b| b.is_ascii_whitespace());
                if followed_by_space && self.buffer[..end].trim().len() >= self.min_sentence_len {
                    return Some(end);
                }
            }
        }
        None
    }
}

pub struct CognitiveEngine<L: LlmClient, T: ToolRegistry> {
    llm: L,
    tools: T,
    policy: PolicyEngine,
    prompt_provider: Arc<dyn PromptProvider>,
    confirmation_gate: Option<Arc<dyn ConfirmationGate>>,
    memory_audit: Option<Arc<dyn MemoryStore>>,
}

impl<L: LlmClient, T: ToolRegistry> CognitiveEngine<L, T> {
    pub fn new(llm: L, tools: T) -> Self {
        Self {
            llm,
            tools,
            policy: PolicyEngine::default(),
            prompt_provider: Arc::new(StaticPromptProvider::default()),
            confirmation_gate: None,
            memory_audit: None,
        }
    }

    pub fn with_policy(mut self, policy: PolicyEngine) -> Self {
        self.policy = policy;
        self
    }

    pub fn with_prompt_provider(mut self, provider: Arc<dyn PromptProvider>) -> Self {
        self.prompt_provider = provider;
        self
    }

    pub fn with_confirmation_gate(mut self, gate: Arc<dyn ConfirmationGate>) -> Self {
        self.confirmation_gate = Some(gate);
        self
    }

    pub fn with_memory_audit(mut self, memory: Arc<dyn MemoryStore>) -> Self {
        self.memory_audit = Some(memory);
        self
    }

    pub fn llm(&self) -> &L {
        &self.llm
    }

    /// Evaluates dialogue context and executes tool calling loop until a final text response is produced.
    pub async fn process(
        &self,
        history: &[ChatMessage],
        user_input: &str,
    ) -> Result<String, CognitiveError> {
        self.run_loop(history, user_input, None, None).await
    }

    /// Evaluates dialogue context with an associated SQLite `turn_id` for tool audit correlation.
    pub async fn process_with_turn_id(
        &self,
        history: &[ChatMessage],
        user_input: &str,
        turn_id: Option<i64>,
    ) -> Result<String, CognitiveError> {
        self.run_loop(history, user_input, None, turn_id).await
    }

    /// Streams speakable sentences into `sentence_tx` as tokens arrive from the LLM while still
    /// supporting multi-turn tool calling up to `MAX_TOOL_RECURSION`.
    pub async fn process_streaming(
        &self,
        history: &[ChatMessage],
        user_input: &str,
        sentence_tx: mpsc::Sender<String>,
    ) -> Result<String, CognitiveError> {
        self.run_loop(history, user_input, Some(sentence_tx), None)
            .await
    }

    /// Streams speakable sentences while linking all tool execution audits to `turn_id`.
    pub async fn process_streaming_with_turn_id(
        &self,
        history: &[ChatMessage],
        user_input: &str,
        sentence_tx: mpsc::Sender<String>,
        turn_id: Option<i64>,
    ) -> Result<String, CognitiveError> {
        self.run_loop(history, user_input, Some(sentence_tx), turn_id)
            .await
    }

    fn record_audit(
        &self,
        turn_id: Option<i64>,
        tool: &str,
        args: &str,
        out: &str,
        sec: ToolSecurity,
        confirmed: bool,
    ) {
        if let Some(ref mem) = self.memory_audit {
            let _ = mem.log_tool(turn_id, tool, args, out, sec, confirmed);
        }
    }

    async fn run_loop(
        &self,
        history: &[ChatMessage],
        user_input: &str,
        sentence_tx: Option<mpsc::Sender<String>>,
        turn_id: Option<i64>,
    ) -> Result<String, CognitiveError> {
        let mut messages = Vec::with_capacity(history.len() + 3);

        // REQ-COG-001: Dynamic companion prompt injection (base rules + Personality.md + top-K FTS5)
        let system_prompt = self.prompt_provider.build_system_prompt(user_input);
        messages.push(ChatMessage::system(system_prompt));

        // Multi-turn context (prior turns only; caller must fetch history BEFORE storing current turn)
        messages.extend_from_slice(history);

        // Add current user prompt
        messages.push(ChatMessage::user(user_input));

        let tool_schemas = self.tools.schemas();
        let mut iterations = 0;

        loop {
            if iterations >= MAX_TOOL_RECURSION {
                let fallback = "¡Vaya, me he quedado atascada procesando demasiadas herramientas! ¿En qué más te puedo ayudar?".to_string();
                if let Some(ref tx) = sentence_tx {
                    let _ = tx.send(fallback.clone()).await;
                }
                return Ok(fallback);
            }

            iterations += 1;

            let response = if let Some(ref stx) = sentence_tx {
                let (tok_tx, mut tok_rx) = mpsc::channel::<String>(64);
                let out_tx = stx.clone();
                let chunker_task = tokio::spawn(async move {
                    let mut chunker = SentenceChunker::new(12);
                    while let Some(delta) = tok_rx.recv().await {
                        for sentence in chunker.push(&delta) {
                            let _ = out_tx.send(sentence).await;
                        }
                    }
                    if let Some(tail) = chunker.flush() {
                        let _ = out_tx.send(tail).await;
                    }
                });

                let resp = self.llm.chat_stream(&messages, &tool_schemas, tok_tx).await;
                let _ = chunker_task.await;
                resp?
            } else {
                self.llm.chat_complete(&messages, &tool_schemas).await?
            };

            if let Some(tool_calls) = response.tool_calls.clone() {
                if tool_calls.is_empty() {
                    return Ok(response.content.unwrap_or_default());
                }

                messages.push(ChatMessage::assistant_tool_calls(tool_calls.clone()));

                for call in tool_calls {
                    let decision = self.policy.evaluate(&call.name, &call.arguments);
                    let registry_sec = self.tools.classify(&call.name, &call.arguments);
                    let requires_confirm = decision.level == PolicyLevel::Level2ConfirmRequired
                        || registry_sec == ToolSecurity::Privileged;

                    let result_str = if !requires_confirm {
                        let out = match self.tools.execute(&call.name, &call.arguments).await {
                            Ok(out) => out,
                            Err(e) => format!("Error ejecutando herramienta: {}", e),
                        };
                        self.record_audit(
                            turn_id,
                            &call.name,
                            &call.arguments,
                            &out,
                            ToolSecurity::Safe,
                            false,
                        );
                        out
                    } else if let Some(ref gate) = self.confirmation_gate {
                        let pending = PendingConfirmation::new(
                            &call.name,
                            &call.arguments,
                            &decision,
                            self.policy.confirmation_ttl_secs(),
                        );
                        match gate.request_confirmation(pending).await {
                            ConfirmationOutcome::Approved { .. } => {
                                let out =
                                    match self.tools.execute(&call.name, &call.arguments).await {
                                        Ok(out) => out,
                                        Err(e) => format!("Error ejecutando herramienta: {}", e),
                                    };
                                self.record_audit(
                                    turn_id,
                                    &call.name,
                                    &call.arguments,
                                    &out,
                                    ToolSecurity::Privileged,
                                    true,
                                );
                                out
                            }
                            ConfirmationOutcome::Rejected { reason } => {
                                let audit_out = format!("Rejected: {reason}");
                                self.record_audit(
                                    turn_id,
                                    &call.name,
                                    &call.arguments,
                                    &audit_out,
                                    ToolSecurity::Privileged,
                                    false,
                                );
                                let msg = format!(
                                    "Acción '{}' cancelada por seguridad.",
                                    decision.command_preview
                                );
                                if let Some(ref tx) = sentence_tx {
                                    let _ = tx.send(msg.clone()).await;
                                }
                                return Ok(msg);
                            }
                            ConfirmationOutcome::TimedOut => {
                                self.record_audit(
                                    turn_id,
                                    &call.name,
                                    &call.arguments,
                                    "Timed out (fail-closed)",
                                    ToolSecurity::Privileged,
                                    false,
                                );
                                let msg = format!(
                                    "Confirmación expirada; acción '{}' cancelada por seguridad.",
                                    decision.command_preview
                                );
                                if let Some(ref tx) = sentence_tx {
                                    let _ = tx.send(msg.clone()).await;
                                }
                                return Ok(msg);
                            }
                        }
                    } else {
                        let out = format!(
                            "[Acción privilegiada requerida para '{}': requiere confirmación del usuario]",
                            call.name
                        );
                        self.record_audit(
                            turn_id,
                            &call.name,
                            &call.arguments,
                            &out,
                            ToolSecurity::Privileged,
                            false,
                        );
                        out
                    };

                    messages.push(ChatMessage::tool_with_id(call.id, result_str));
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
    seen_requests: Mutex<Vec<Vec<ChatMessage>>>,
    query_count: AtomicUsize,
    default_response: Option<String>,
}

impl MockLlmClient {
    pub fn new(canned: Vec<Result<ChatMessage, CognitiveError>>) -> Self {
        Self {
            responses: Mutex::new(canned),
            seen_requests: Mutex::new(Vec::new()),
            query_count: AtomicUsize::new(0),
            default_response: None,
        }
    }

    pub fn with_default_response(text: impl Into<String>) -> Self {
        Self {
            responses: Mutex::new(Vec::new()),
            seen_requests: Mutex::new(Vec::new()),
            query_count: AtomicUsize::new(0),
            default_response: Some(text.into()),
        }
    }

    pub fn queries(&self) -> usize {
        self.query_count.load(Ordering::SeqCst)
    }

    pub fn recorded_requests(&self) -> Vec<Vec<ChatMessage>> {
        self.seen_requests.lock().unwrap().clone()
    }
}

impl LlmClient for MockLlmClient {
    async fn chat_complete(
        &self,
        msgs: &[ChatMessage],
        _tools: &[ToolDefinition],
    ) -> Result<ChatMessage, CognitiveError> {
        self.query_count.fetch_add(1, Ordering::SeqCst);
        self.seen_requests.lock().unwrap().push(msgs.to_vec());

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

    #[test]
    fn test_sentence_chunker_splits_cleanly_and_preserves_decimals() {
        let mut chunker = SentenceChunker::new(12);
        assert!(chunker.push("La versión es 3.").is_empty());
        assert!(
            chunker
                .push("14 y ya está lista. ")
                .eq(&vec!["La versión es 3.14 y ya está lista.".to_string()])
        );
        assert!(
            chunker
                .push("¿Seguimos trabajando? ")
                .eq(&vec!["¿Seguimos trabajando?".to_string()])
        );
        assert_eq!(chunker.push("Claro que sí"), Vec::<String>::new());
        assert_eq!(chunker.flush(), Some("Claro que sí".to_string()));
        assert_eq!(chunker.flush(), None);
    }

    #[tokio::test]
    async fn test_cognitive_engine_persona_prompt_injection() {
        let mock_llm = MockLlmClient::with_default_response("¡Por supuesto!");
        let tools = MockToolRegistry::new();
        let engine = CognitiveEngine::new(mock_llm, tools);

        let reply = engine.process(&[], "Hola Navi").await.unwrap();
        assert_eq!(reply, "¡Por supuesto!");

        // Verify user message is sent exactly once (no duplication)
        let reqs = engine.llm.recorded_requests();
        assert_eq!(reqs.len(), 1);
        let user_msgs: Vec<_> = reqs[0].iter().filter(|m| m.role == "user").collect();
        assert_eq!(user_msgs.len(), 1);
        assert_eq!(user_msgs[0].content.as_deref(), Some("Hola Navi"));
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
    async fn test_cognitive_engine_tool_calling_loop_propagates_tool_call_id() {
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

        let reqs = engine.llm.recorded_requests();
        let tool_msg = reqs[1].iter().find(|m| m.role == "tool").unwrap();
        assert_eq!(tool_msg.tool_call_id.as_deref(), Some("call_1"));
    }

    #[tokio::test]
    async fn test_cognitive_engine_streaming_emits_sentences() {
        let mock_llm = MockLlmClient::with_default_response(
            "Primera oración lista para hablar. Segunda oración de prueba!",
        );
        let tools = MockToolRegistry::new();
        let engine = CognitiveEngine::new(mock_llm, tools);

        let (tx, mut rx) = mpsc::channel(8);
        let full = engine
            .process_streaming(&[], "Cuéntame algo", tx)
            .await
            .unwrap();
        assert_eq!(
            full,
            "Primera oración lista para hablar. Segunda oración de prueba!"
        );

        let mut sentences = Vec::new();
        while let Some(s) = rx.recv().await {
            sentences.push(s);
        }
        assert_eq!(
            sentences,
            vec![
                "Primera oración lista para hablar.".to_string(),
                "Segunda oración de prueba!".to_string()
            ]
        );
    }

    #[tokio::test]
    async fn test_cognitive_engine_recursion_limit_enforcement() {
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
