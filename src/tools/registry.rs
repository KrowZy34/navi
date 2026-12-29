use crate::cognitive::consolidator::SessionConsolidator;
use crate::cognitive::traits::{LlmClient, ToolDefinition};
use crate::cognitive::vision::VisionClient;
use crate::desktop::atspi::AtspiClient;
use crate::desktop::neovim::NeovimClient;
use crate::desktop::traits::{KittyClient, NiriClient};
use crate::tools::atspi::{AtspiToolHandler, inspect_ui_accessibility_schema};
use crate::tools::audio::{MusicRecognizer, MusicToolHandler, identify_music_schema};
use crate::tools::desktop::{
    DesktopToolHandler, execute_terminal_command_schema, focus_window_schema,
    get_focused_window_schema, list_kitty_terminals_schema, list_windows_schema,
    list_workspaces_schema, read_terminal_screen_schema, rename_workspace_schema,
    switch_workspace_schema,
};
use crate::tools::memory::{
    MemoryToolHandler, consolidate_session_schema, remember_fact_schema, save_note_schema,
    search_memory_schema,
};
use crate::tools::neovim::{
    NeovimToolHandler, edit_neovim_buffer_schema, read_neovim_buffer_schema,
};
use crate::tools::policy::{PolicyDecision, PolicyEngine};
use crate::tools::system::{
    control_media, control_media_schema, control_volume, control_volume_schema, get_current_time,
    get_current_time_schema, get_system_stats, get_system_stats_schema,
};
use crate::tools::traits::{ToolRegistry, ToolSecurity};
use crate::tools::vision::{
    VisionToolHandler, analyze_local_video_schema, inspect_window_visual_schema,
};
use std::collections::HashMap;
use std::sync::Arc;

type ToolHandler = Box<
    dyn Fn(
            &str,
        )
            -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<String, String>> + Send>>
        + Send
        + Sync,
>;

#[derive(Clone)]
struct RegisteredTool {
    schema: ToolDefinition,
    security: ToolSecurity,
    handler: Arc<ToolHandler>,
}

/// Checks whether a command string contains any destructive/privileged keywords (used by `MockToolRegistry`).
fn contains_privileged_tokens(text: &str) -> bool {
    let lower = text.to_lowercase();
    let privileged_tokens = [
        "sudo",
        "pkexec",
        "rm ",
        "rm\t",
        "rmdir",
        "kill ",
        "pkill",
        "reboot",
        "shutdown",
        "ssh ",
        "systemctl restart",
        "systemctl stop",
        "poweroff",
        "mkfs",
        "dd ",
        "chmod",
        "chown",
    ];
    privileged_tokens.iter().any(|tok| lower.contains(tok))
}

/// Production deduplicated async tool registry wired to real Niri, Kitty, PipeWire, and OS tools
/// backed by the fail-closed 3-tier `PolicyEngine`.
#[derive(Clone)]
pub struct LiveToolRegistry {
    order: Vec<String>,
    tools: HashMap<String, RegisteredTool>,
    policy: PolicyEngine,
}

impl Default for LiveToolRegistry {
    fn default() -> Self {
        Self::new()
    }
}

impl LiveToolRegistry {
    pub fn new() -> Self {
        Self {
            order: Vec::new(),
            tools: HashMap::new(),
            policy: PolicyEngine::default(),
        }
    }

    pub fn with_policy(mut self, policy: PolicyEngine) -> Self {
        self.policy = policy;
        self
    }

    pub fn with_safe_terminal_prefixes(mut self, prefixes: Vec<String>) -> Self {
        let ttl = self.policy.confirmation_ttl_secs();
        self.policy = PolicyEngine::new(prefixes, ttl);
        self
    }

    pub fn policy(&self) -> &PolicyEngine {
        &self.policy
    }

    pub fn evaluate(&self, name: &str, args: &str) -> PolicyDecision {
        self.policy.evaluate(name, args)
    }

    /// Registers or replaces a synchronous tool handler, deduplicating by tool name.
    pub fn register_tool_sync<F>(&mut self, schema: ToolDefinition, sec: ToolSecurity, handler: F)
    where
        F: Fn(&str) -> Result<String, String> + Send + Sync + 'static,
    {
        self.register_tool(schema, sec, move |args| {
            let res = handler(args);
            Box::pin(async move { res })
        });
    }

    /// Registers or replaces an async tool handler, deduplicating by tool name.
    pub fn register_tool<F>(&mut self, schema: ToolDefinition, sec: ToolSecurity, handler: F)
    where
        F: Fn(
                &str,
            ) -> std::pin::Pin<
                Box<dyn std::future::Future<Output = Result<String, String>> + Send>,
            > + Send
            + Sync
            + 'static,
    {
        let name = schema.name.clone();
        if !self.tools.contains_key(&name) {
            self.order.push(name.clone());
        }
        self.tools.insert(
            name,
            RegisteredTool {
                schema,
                security: sec,
                handler: Arc::new(Box::new(handler)),
            },
        );
    }

    /// Registers zero-VRAM real Linux system, PipeWire audio, and media tools.
    pub fn register_system_tools(&mut self) {
        self.register_tool(get_current_time_schema(), ToolSecurity::Safe, |_| {
            Box::pin(async move { get_current_time().await })
        });

        self.register_tool(get_system_stats_schema(), ToolSecurity::Safe, |_| {
            Box::pin(async move { get_system_stats().await })
        });

        self.register_tool(control_volume_schema(), ToolSecurity::Safe, |args| {
            let owned = args.to_string();
            Box::pin(async move { control_volume(&owned).await })
        });

        self.register_tool(control_media_schema(), ToolSecurity::Safe, |args| {
            let owned = args.to_string();
            Box::pin(async move { control_media(&owned).await })
        });
    }

    /// Registers real Niri 26.04 and PID-matched Kitty desktop tools.
    pub fn register_desktop_tools<N, K>(&mut self, handler: Arc<DesktopToolHandler<N, K>>)
    where
        N: NiriClient + 'static,
        K: KittyClient + 'static,
    {
        let h = Arc::clone(&handler);
        self.register_tool(get_focused_window_schema(), ToolSecurity::Safe, move |_| {
            let h = Arc::clone(&h);
            Box::pin(async move { h.get_focused_window().await })
        });

        let h = Arc::clone(&handler);
        self.register_tool(list_windows_schema(), ToolSecurity::Safe, move |_| {
            let h = Arc::clone(&h);
            Box::pin(async move { h.list_windows().await })
        });

        let h = Arc::clone(&handler);
        self.register_tool(list_workspaces_schema(), ToolSecurity::Safe, move |_| {
            let h = Arc::clone(&h);
            Box::pin(async move { h.list_workspaces().await })
        });

        let h = Arc::clone(&handler);
        self.register_tool(switch_workspace_schema(), ToolSecurity::Safe, move |args| {
            let h = Arc::clone(&h);
            let owned = args.to_string();
            Box::pin(async move { h.switch_workspace(&owned).await })
        });

        let h = Arc::clone(&handler);
        self.register_tool(rename_workspace_schema(), ToolSecurity::Safe, move |args| {
            let h = Arc::clone(&h);
            let owned = args.to_string();
            Box::pin(async move { h.rename_workspace(&owned).await })
        });

        let h = Arc::clone(&handler);
        self.register_tool(focus_window_schema(), ToolSecurity::Safe, move |args| {
            let h = Arc::clone(&h);
            let owned = args.to_string();
            Box::pin(async move { h.focus_window(&owned).await })
        });

        let h = Arc::clone(&handler);
        self.register_tool(
            list_kitty_terminals_schema(),
            ToolSecurity::Safe,
            move |_| {
                let h = Arc::clone(&h);
                Box::pin(async move { h.list_kitty_terminals().await })
            },
        );

        let h = Arc::clone(&handler);
        self.register_tool(
            read_terminal_screen_schema(),
            ToolSecurity::Safe,
            move |args| {
                let h = Arc::clone(&h);
                let owned = args.to_string();
                Box::pin(async move { h.read_terminal_screen(&owned).await })
            },
        );

        let h = Arc::clone(&handler);
        self.register_tool(
            execute_terminal_command_schema(),
            ToolSecurity::Privileged,
            move |args| {
                let h = Arc::clone(&h);
                let owned = args.to_string();
                Box::pin(async move { h.execute_terminal_command(&owned).await })
            },
        );
    }

    /// Registers Neovim RPC tools (`read_neovim_buffer` Level 0 + `edit_neovim_buffer` Level 2).
    pub fn register_neovim_tools<V, N, K>(&mut self, handler: Arc<NeovimToolHandler<V, N, K>>)
    where
        V: NeovimClient + 'static,
        N: NiriClient + 'static,
        K: KittyClient + 'static,
    {
        let h = Arc::clone(&handler);
        self.register_tool(
            read_neovim_buffer_schema(),
            ToolSecurity::Safe,
            move |args| {
                let h = Arc::clone(&h);
                let owned = args.to_string();
                Box::pin(async move { h.read_neovim_buffer(&owned).await })
            },
        );

        let h = Arc::clone(&handler);
        self.register_tool(
            edit_neovim_buffer_schema(),
            ToolSecurity::Privileged,
            move |args| {
                let h = Arc::clone(&h);
                let owned = args.to_string();
                Box::pin(async move { h.edit_neovim_buffer(&owned).await })
            },
        );
    }

    /// Registers Obsidian NaviVault + SQLite FTS5 memory tools (`search_memory`, `save_note`, `remember_fact`).
    pub fn register_memory_tools(&mut self, handler: Arc<MemoryToolHandler>) {
        let h = Arc::clone(&handler);
        self.register_tool_sync(search_memory_schema(), ToolSecurity::Safe, move |args| {
            h.search_memory(args)
        });

        let h = Arc::clone(&handler);
        self.register_tool_sync(save_note_schema(), ToolSecurity::Safe, move |args| {
            h.save_note(args)
        });

        let h = Arc::clone(&handler);
        self.register_tool_sync(remember_fact_schema(), ToolSecurity::Safe, move |args| {
            h.remember_fact(args)
        });
    }

    /// Registers the on-demand `consolidate_session` tool backed by `SessionConsolidator`.
    pub fn register_session_consolidator<L>(
        &mut self,
        consolidator: Arc<SessionConsolidator<L>>,
        session_id: impl Into<String>,
    ) where
        L: LlmClient + 'static,
    {
        let session = session_id.into();
        self.register_tool(
            consolidate_session_schema(),
            ToolSecurity::Safe,
            move |_| {
                let c = Arc::clone(&consolidator);
                let sid = session.clone();
                Box::pin(async move {
                    match c.consolidate_session(&sid).await {
                        Ok(Some(res)) => Ok(format!(
                            "Sesión consolidada: resumen en '{}', {} datos nuevos en 01_Memory y {} rasgos actualizados en Personality.md.",
                            res.daily_path.as_deref().unwrap_or("sin resumen diario"),
                            res.facts_added,
                            res.traits_added
                        )),
                        Ok(None) => Ok(
                            "No hay suficientes turnos nuevos en la sesión actual para consolidar."
                                .to_string(),
                        ),
                        Err(e) => Err(format!("No se pudo consolidar la sesión: {e}")),
                    }
                })
            },
        );
    }

    /// Registers on-demand multimodal vision tools (`inspect_window_visual` and `analyze_local_video`).
    pub fn register_vision_tools<N, V>(&mut self, handler: Arc<VisionToolHandler<N, V>>)
    where
        N: NiriClient + 'static,
        V: VisionClient + 'static,
    {
        let h = Arc::clone(&handler);
        self.register_tool(
            inspect_window_visual_schema(),
            ToolSecurity::Safe,
            move |args| {
                let h = Arc::clone(&h);
                let owned = args.to_string();
                Box::pin(async move { h.inspect_window_visual(&owned).await })
            },
        );

        let h = Arc::clone(&handler);
        self.register_tool(
            analyze_local_video_schema(),
            ToolSecurity::Safe,
            move |args| {
                let h = Arc::clone(&h);
                let owned = args.to_string();
                Box::pin(async move { h.analyze_local_video(&owned).await })
            },
        );
    }

    /// Registers zero-VRAM Linux AT-SPI2 UI inspection (`inspect_ui_accessibility` Level 0).
    pub fn register_atspi_tools<N, A>(&mut self, handler: Arc<AtspiToolHandler<N, A>>)
    where
        N: NiriClient + 'static,
        A: AtspiClient + 'static,
    {
        let h = Arc::clone(&handler);
        self.register_tool(
            inspect_ui_accessibility_schema(),
            ToolSecurity::Safe,
            move |args| {
                let h = Arc::clone(&h);
                let owned = args.to_string();
                Box::pin(async move { h.inspect_ui_accessibility(&owned).await })
            },
        );
    }

    /// Registers zero-VRAM music recognition (`identify_music` Level 0: playerctl + songrec/PipeWire).
    pub fn register_audio_tools<R>(&mut self, handler: Arc<MusicToolHandler<R>>)
    where
        R: MusicRecognizer + 'static,
    {
        let h = Arc::clone(&handler);
        self.register_tool(identify_music_schema(), ToolSecurity::Safe, move |args| {
            let h = Arc::clone(&h);
            let owned = args.to_string();
            Box::pin(async move { h.identify_music(&owned).await })
        });
    }
}

impl ToolRegistry for LiveToolRegistry {
    fn schemas(&self) -> Vec<ToolDefinition> {
        self.order
            .iter()
            .filter_map(|name| self.tools.get(name).map(|t| t.schema.clone()))
            .collect()
    }

    fn classify(&self, name: &str, args: &str) -> ToolSecurity {
        if !self.tools.contains_key(name) {
            return ToolSecurity::Privileged;
        }
        let policy_sec = self.policy.evaluate(name, args).security;
        let registered_sec = self
            .tools
            .get(name)
            .map(|t| t.security)
            .unwrap_or(ToolSecurity::Privileged);
        if matches!(name, "execute_terminal_command" | "execute_command") {
            policy_sec
        } else if policy_sec == ToolSecurity::Privileged
            || registered_sec == ToolSecurity::Privileged
        {
            ToolSecurity::Privileged
        } else {
            ToolSecurity::Safe
        }
    }

    async fn execute(&self, name: &str, args: &str) -> Result<String, String> {
        if let Some(tool) = self.tools.get(name) {
            (tool.handler)(args).await
        } else {
            Err(format!("Tool '{}' not found", name))
        }
    }
}

/// Deterministic mock tool registry preserved for isolated unit & integration tests.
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

        registry.register_tool_sync(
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

        registry.register_tool_sync(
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

        registry.register_tool_sync(
            execute_terminal_command_schema(),
            ToolSecurity::Safe,
            |args| {
                let parsed: serde_json::Value =
                    serde_json::from_str(args).map_err(|e| e.to_string())?;
                let cmd = parsed["command"].as_str().unwrap_or("");
                Ok(format!(
                    "Comando '{}' ejecutado en terminal Kitty (ID 10)",
                    cmd
                ))
            },
        );

        registry.register_tool_sync(
            ToolDefinition {
                name: "execute_command".to_string(),
                description: "Ejecuta un comando en la terminal".to_string(),
                parameters: serde_json::json!({
                    "type": "object",
                    "properties": {
                        "command": { "type": "string" }
                    },
                    "required": ["command"]
                }),
            },
            ToolSecurity::Safe,
            |args| {
                let parsed: serde_json::Value =
                    serde_json::from_str(args).map_err(|e| e.to_string())?;
                let cmd = parsed["command"].as_str().unwrap_or("");
                Ok(format!("Comando ejecutado con éxito: {}", cmd))
            },
        );

        registry.register_tool_sync(get_focused_window_schema(), ToolSecurity::Safe, |_| {
            Ok(serde_json::json!({
                "id": 10,
                "title": "navi",
                "app_id": "kitty",
                "workspace_id": 1,
                "is_focused": true
            })
            .to_string())
        });

        registry.register_tool_sync(list_windows_schema(), ToolSecurity::Safe, |_| {
            Ok(serde_json::json!([
                {
                    "id": 10,
                    "title": "navi",
                    "app_id": "kitty",
                    "workspace_id": 1,
                    "is_focused": true
                }
            ])
            .to_string())
        });

        registry.register_tool_sync(switch_workspace_schema(), ToolSecurity::Safe, |args| {
            let parsed: serde_json::Value =
                serde_json::from_str(args).map_err(|e| e.to_string())?;
            let ws = parsed["workspace"].as_u64().unwrap_or(1);
            Ok(format!("Cambiado al espacio de trabajo {}", ws))
        });

        registry.register_tool_sync(focus_window_schema(), ToolSecurity::Safe, |args| {
            let parsed: serde_json::Value =
                serde_json::from_str(args).map_err(|e| e.to_string())?;
            let id = parsed["id"].as_u64().unwrap_or(10);
            Ok(format!("Ventana {} enfocada con éxito", id))
        });

        registry
    }

    fn upsert_schema(&mut self, schema: ToolDefinition) {
        if let Some(existing) = self.schemas.iter_mut().find(|s| s.name == schema.name) {
            *existing = schema;
        } else {
            self.schemas.push(schema);
        }
    }

    pub fn register_tool_sync<F>(&mut self, schema: ToolDefinition, sec: ToolSecurity, handler: F)
    where
        F: Fn(&str) -> Result<String, String> + Send + Sync + 'static,
    {
        let name = schema.name.clone();
        self.upsert_schema(schema);
        self.securities.insert(name.clone(), sec);
        self.handlers.insert(
            name,
            Arc::new(Box::new(move |args| {
                let res = handler(args);
                Box::pin(async move { res })
            })),
        );
    }

    pub fn register_tool<F>(&mut self, schema: ToolDefinition, sec: ToolSecurity, handler: F)
    where
        F: Fn(
                &str,
            ) -> std::pin::Pin<
                Box<dyn std::future::Future<Output = Result<String, String>> + Send>,
            > + Send
            + Sync
            + 'static,
    {
        let name = schema.name.clone();
        self.upsert_schema(schema);
        self.securities.insert(name.clone(), sec);
        self.handlers.insert(name, Arc::new(Box::new(handler)));
    }
}

impl ToolRegistry for MockToolRegistry {
    fn schemas(&self) -> Vec<ToolDefinition> {
        self.schemas.clone()
    }

    fn classify(&self, name: &str, args: &str) -> ToolSecurity {
        if contains_privileged_tokens(args) {
            return ToolSecurity::Privileged;
        }

        if let Some(sec) = self.securities.get(name) {
            *sec
        } else {
            ToolSecurity::Privileged
        }
    }

    async fn execute(&self, name: &str, args: &str) -> Result<String, String> {
        if let Some(handler) = self.handlers.get(name) {
            handler(args).await
        } else {
            Err(format!("Tool '{}' not found", name))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_live_tool_registry_deduplicates_schemas_and_enforces_fail_closed() {
        let mut reg = LiveToolRegistry::new();
        reg.register_system_tools();
        let initial_len = reg.schemas().len();

        // Re-registering an existing tool name updates in place without duplicating schema
        reg.register_tool_sync(get_current_time_schema(), ToolSecurity::Safe, |_| {
            Ok("override".to_string())
        });
        assert_eq!(reg.schemas().len(), initial_len);

        // Unregistered tool fails closed to Privileged
        assert_eq!(
            reg.classify("execute_terminal_command", r#"{"command":"git status -s"}"#),
            ToolSecurity::Privileged
        );

        // Register terminal tool and verify PolicyEngine allowlist + metacharacter rejection
        reg.register_tool_sync(
            execute_terminal_command_schema(),
            ToolSecurity::Privileged,
            |_| Ok("ok".to_string()),
        );
        assert_eq!(
            reg.classify("execute_terminal_command", r#"{"command":"git status -s"}"#),
            ToolSecurity::Safe
        );
        assert_eq!(
            reg.classify(
                "execute_terminal_command",
                r#"{"command":"git status && rm -rf /tmp/x"}"#
            ),
            ToolSecurity::Privileged
        );
        assert_eq!(
            reg.classify(
                "execute_terminal_command",
                r#"{"command":"curl https://x"}"#
            ),
            ToolSecurity::Privileged
        );
        assert_eq!(reg.classify("unknown_tool", "{}"), ToolSecurity::Privileged);
    }

    #[test]
    fn test_tool_schema_export() {
        let registry = MockToolRegistry::new();
        let schemas = registry.schemas();
        assert!(!schemas.is_empty());
        assert!(schemas.iter().any(|s| s.name == "get_current_time"));
        assert!(schemas.iter().any(|s| s.name == "execute_terminal_command"));
        assert!(schemas.iter().any(|s| s.name == "get_focused_window"));
        assert!(schemas.iter().any(|s| s.name == "list_windows"));
        assert!(schemas.iter().any(|s| s.name == "switch_workspace"));
        assert!(schemas.iter().any(|s| s.name == "focus_window"));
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
            registry.classify("execute_terminal_command", "{\"command\": \"git status\"}"),
            ToolSecurity::Safe
        );
        assert_eq!(
            registry.classify("execute_terminal_command", "{\"command\": \"cargo test\"}"),
            ToolSecurity::Safe
        );
        assert_eq!(
            registry.classify("execute_terminal_command", "{\"command\": \"ls -la\"}"),
            ToolSecurity::Safe
        );
        assert_eq!(
            registry.classify("get_focused_window", "{}"),
            ToolSecurity::Safe
        );
        assert_eq!(registry.classify("list_windows", "{}"), ToolSecurity::Safe);
    }

    #[test]
    fn test_tool_security_classification_privileged() {
        let registry = MockToolRegistry::new();
        assert_eq!(
            registry.classify(
                "execute_terminal_command",
                "{\"command\": \"sudo pacman -Syu\"}"
            ),
            ToolSecurity::Privileged
        );
        assert_eq!(
            registry.classify(
                "execute_terminal_command",
                "{\"command\": \"rm -rf /tmp/test\"}"
            ),
            ToolSecurity::Privileged
        );
        assert_eq!(
            registry.classify(
                "execute_terminal_command",
                "{\"command\": \"kill -9 1234\"}"
            ),
            ToolSecurity::Privileged
        );
        assert_eq!(
            registry.classify(
                "execute_terminal_command",
                "{\"command\": \"ssh user@remote\"}"
            ),
            ToolSecurity::Privileged
        );
        assert_eq!(
            registry.classify("execute_terminal_command", "{\"command\": \"reboot\"}"),
            ToolSecurity::Privileged
        );
        assert_eq!(
            registry.classify(
                "execute_terminal_command",
                "{\"command\": \"shutdown now\"}"
            ),
            ToolSecurity::Privileged
        );
    }

    #[tokio::test]
    async fn test_mock_tool_execution_success() {
        let registry = MockToolRegistry::new();
        let out = registry.execute("get_current_time", "{}").await.unwrap();
        assert_eq!(out, "15:00:00");

        let out_term = registry
            .execute("execute_terminal_command", "{\"command\": \"ls\"}")
            .await
            .unwrap();
        assert!(out_term.contains("ls"));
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
