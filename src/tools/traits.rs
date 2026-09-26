use crate::cognitive::traits::ToolDefinition;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ToolSecurity {
    Safe,
    Privileged,
}

pub trait ToolRegistry: Send + Sync {
    fn schemas(&self) -> Vec<ToolDefinition>;
    fn classify(&self, name: &str, args: &str) -> ToolSecurity;
    fn execute(
        &self,
        name: &str,
        args: &str,
    ) -> impl std::future::Future<Output = Result<String, String>> + Send;
}
