use crate::cognitive::traits::ChatMessage;
use crate::memory::error::MemoryError;
use crate::tools::traits::ToolSecurity;

pub trait MemoryStore: Send + Sync {
    fn add_turn(&self, session: &str, role: &str, text: &str) -> Result<i64, MemoryError>;
    fn log_tool(
        &self,
        turn_id: Option<i64>,
        tool: &str,
        args: &str,
        out: &str,
        sec: ToolSecurity,
        confirmed: bool,
    ) -> Result<(), MemoryError>;
    fn get_turns(&self, session: &str, limit: usize) -> Result<Vec<ChatMessage>, MemoryError>;
}
