use crate::cognitive::traits::ToolDefinition;
use crate::tools::traits::{ToolRegistry, ToolSecurity};
use std::collections::HashMap;
use std::sync::Arc;

type ToolHandler = Box<dyn Fn(&str) -> Result<String, String> + Send + Sync>;

#[derive(Clone)]
pub struct MockToolRegistry {
    schemas: Vec<ToolDefinition>,
    securities: HashMap<String, ToolSecurity>,
    handlers: HashMap<String, Arc<ToolHandler>>,
}

impl Default for MockToolRegistry {
    fn default() -> Self {
        Self::new()
    }
}

impl MockToolRegistry {
    pub fn new() -> Self {
        let mut registry = Self {
            schemas: Vec::new(),
            securities: HashMap::new(),
            handlers: HashMap::new(),
        };

        // Standard tool: get_current_time (Safe)
        registry.register_tool(
            ToolDefinition {
                name: "get_current_time".to_string(),
                description: "Obtiene la hora actual del sistema".to_string(),
                parameters: serde_json::json!({
                    "type": "object",
                    "properties": {},
                    "required": []
                }),
            },
            ToolSecurity::Safe,
            |_| Ok("15:00:00".to_string()),
        );

        // Standard tool: get_system_stats (Safe)
        registry.register_tool(
            ToolDefinition {
                name: "get_system_stats".to_string(),
                description: "Consulta el estado de CPU, memoria y batería".to_string(),
                parameters: serde_json::json!({
                    "type": "object",
                    "properties": {},
                    "required": []
                }),
            },
            ToolSecurity::Safe,
            |_| Ok("CPU: 12%, RAM: 4.2GB/32GB, Batería: 95%".to_string()),
        );

        // Standard tool: execute_command (Dynamic Security)
        registry.register_tool(
            ToolDefinition {
                name: "execute_command".to_string(),
                description: "Ejecuta un comando en la terminal".to_string(),
                parameters: serde_json::json!({
                    "type": "object",
                    "properties": {
                        "command": { "type": "string", "description": "Comando shell a ejecutar" }
                    },
                    "required": ["command"]
                }),
            },
            ToolSecurity::Safe, // Evaluated dynamically in classify() based on command content
            |args| {
                let parsed: serde_json::Value =
                    serde_json::from_str(args).map_err(|e| e.to_string())?;
                let cmd = parsed["command"].as_str().unwrap_or("");
                Ok(format!("Ejecutado con éxito: {}", cmd))
            },
        );

        registry
    }

    pub fn register_tool<F>(&mut self, schema: ToolDefinition, sec: ToolSecurity, handler: F)
    where
        F: Fn(&str) -> Result<String, String> + Send + Sync + 'static,
    {
        let name = schema.name.clone();
        self.schemas.push(schema);
        self.securities.insert(name.clone(), sec);
        self.handlers.insert(name, Arc::new(Box::new(handler)));
    }
}

impl ToolRegistry for MockToolRegistry {
    fn schemas(&self) -> Vec<ToolDefinition> {
        self.schemas.clone()
    }

    fn classify(&self, name: &str, args: &str) -> ToolSecurity {
        // Evaluate command argument content for privileged indicators
        let args_lower = args.to_lowercase();
        let privileged_tokens = [
            "sudo",
            "rm ",
            "rm\t",
            "rmdir",
            "kill ",
            "pkill",
            "reboot",
            "shutdown",
            "systemctl restart",
            "systemctl stop",
            "poweroff",
            "mkfs",
            "dd ",
        ];

        for token in &privileged_tokens {
            if args_lower.contains(token) {
                return ToolSecurity::Privileged;
            }
        }

        if let Some(sec) = self.securities.get(name) {
            *sec
        } else {
            ToolSecurity::Privileged // Unknown tools default to privileged for defense-in-depth
        }
    }

    async fn execute(&self, name: &str, args: &str) -> Result<String, String> {
        if let Some(handler) = self.handlers.get(name) {
            handler(args)
        } else {
            Err(format!("Tool '{}' not found", name))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_tool_schema_export() {
        let registry = MockToolRegistry::new();
        let schemas = registry.schemas();
        assert!(!schemas.is_empty());
        assert!(schemas.iter().any(|s| s.name == "get_current_time"));
        assert!(schemas.iter().any(|s| s.name == "execute_command"));
    }

    #[test]
    fn test_tool_security_classification_safe() {
        let registry = MockToolRegistry::new();
        assert_eq!(
            registry.classify("get_current_time", "{}"),
            ToolSecurity::Safe
        );
        assert_eq!(
            registry.classify("get_system_stats", "{}"),
            ToolSecurity::Safe
        );
        assert_eq!(
            registry.classify("execute_command", "{\"command\": \"uname -r\"}"),
            ToolSecurity::Safe
        );
    }

    #[test]
    fn test_tool_security_classification_privileged() {
        let registry = MockToolRegistry::new();
        assert_eq!(
            registry.classify("execute_command", "{\"command\": \"sudo pacman -Syu\"}"),
            ToolSecurity::Privileged
        );
        assert_eq!(
            registry.classify("execute_command", "{\"command\": \"rm -rf /tmp/test\"}"),
            ToolSecurity::Privileged
        );
        assert_eq!(
            registry.classify("execute_command", "{\"command\": \"kill -9 1234\"}"),
            ToolSecurity::Privileged
        );
        assert_eq!(
            registry.classify("execute_command", "{\"command\": \"reboot\"}"),
            ToolSecurity::Privileged
        );
    }

    #[tokio::test]
    async fn test_mock_tool_execution_success() {
        let registry = MockToolRegistry::new();
        let out = registry.execute("get_current_time", "{}").await.unwrap();
        assert_eq!(out, "15:00:00");
    }

    #[tokio::test]
    async fn test_mock_tool_unregistered_rejection() {
        let registry = MockToolRegistry::new();
        let err = registry
            .execute("non_existent_tool", "{}")
            .await
            .unwrap_err();
        assert!(err.contains("not found"));
    }
}
