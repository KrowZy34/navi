pub mod engine;
pub mod error;
pub mod ollama;
pub mod traits;

pub use engine::{
    CognitiveEngine, DEFAULT_NAVI_SYSTEM_PROMPT, MAX_TOOL_RECURSION, MockLlmClient, SentenceChunker,
};
pub use error::CognitiveError;
pub use ollama::OllamaLlmClient;
pub use traits::{ChatMessage, LlmClient, ToolCall, ToolDefinition};
