pub mod consolidator;
pub mod engine;
pub mod error;
pub mod ollama;
pub mod prompt;
pub mod traits;

pub use consolidator::{
    ConsolidationResult, MAX_CONSOLIDATION_TURNS, MAX_FACTS_PER_SESSION, MAX_LEARNED_TRAITS,
    SessionConsolidator, extract_json_object,
};
pub use engine::{
    CognitiveEngine, DEFAULT_NAVI_SYSTEM_PROMPT, MAX_TOOL_RECURSION, MockLlmClient, SentenceChunker,
};
pub use error::CognitiveError;
pub use ollama::OllamaLlmClient;
pub use prompt::{
    PromptBudget, PromptProvider, StaticPromptProvider, VaultPromptProvider, estimate_tokens,
    truncate_to_token_budget,
};
pub use traits::{ChatMessage, LlmClient, ToolCall, ToolDefinition};
