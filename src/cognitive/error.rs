use thiserror::Error;

#[derive(Debug, Error, PartialEq, Eq, Clone)]
pub enum CognitiveError {
    #[error("LLM service is unavailable: {0}")]
    ServiceUnavailable(String),

    #[error("Invalid LLM response: {0}")]
    InvalidResponse(String),

    #[error("Tool call recursion limit exceeded ({0} iterations)")]
    RecursionLimitExceeded(usize),

    #[error("Tool execution failed: {0}")]
    ToolExecutionFailed(String),
}
