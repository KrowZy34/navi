use crate::cognitive::traits::ToolDefinition;
use crate::desktop::disambiguate::TerminalDisambiguator;
use crate::desktop::error::DesktopError;
use crate::desktop::neovim::{NeovimClient, NeovimScopedEdit};
use crate::desktop::traits::{KittyClient, NiriClient};
use serde_json::json;
use std::path::PathBuf;
use std::sync::Arc;

pub const DEFAULT_NEOVIM_CONTEXT_LINES: usize = 30;

pub fn read_neovim_buffer_schema() -> ToolDefinition {
    ToolDefinition {
        name: "read_neovim_buffer".to_string(),
        description: "Lee el archivo activo, lenguaje, cursor, diagnósticos LSP y líneas alrededor del cursor en Neovim vía RPC"
            .to_string(),
        parameters: json!({
            "type": "object",
            "properties": {
                "context": {
                    "type": "string",
                    "description": "Contexto opcional de proyecto/terminal para elegir la instancia de Neovim"
                },
                "socket_path": {
                    "type": "string",
                    "description": "Ruta explícita opcional al socket RPC de Neovim"
                },
                "context_lines": {
                    "type": "integer",
                    "description": "Cantidad de líneas antes y después del cursor (por defecto 30)"
                }
            },
            "required": []
        }),
    }
}

pub fn edit_neovim_buffer_schema() -> ToolDefinition {
    ToolDefinition {
        name: "edit_neovim_buffer".to_string(),
        description: "Aplica un reemplazo acotado de líneas en el buffer activo de Neovim preservando el historial de deshacer (:u). Requiere confirmación del usuario."
            .to_string(),
        parameters: json!({
            "type": "object",
            "properties": {
                "start_line": {
                    "type": "integer",
                    "description": "Línea inicial 1-based inclusiva a reemplazar"
                },
                "end_line": {
                    "type": "integer",
                    "description": "Línea final 1-based inclusiva (usa start_line - 1 para insertar sin borrar)"
                },
                "replacement_lines": {
                    "type": "array",
                    "items": { "type": "string" },
                    "description": "Nuevas líneas que reemplazarán el rango especificado"
                },
                "expected_file": {
                    "type": "string",
                    "description": "Nombre o ruta esperada del archivo activo (obligatorio; usar file_path de read_neovim_buffer o '[No Name]')"
                },
                "context": {
                    "type": "string",
                    "description": "Contexto opcional de proyecto/terminal para elegir la instancia de Neovim"
                },
                "socket_path": {
                    "type": "string",
                    "description": "Ruta al socket RPC devuelta por read_neovim_buffer para fijar la instancia exacta"
                }
            },
            "required": ["start_line", "end_line", "replacement_lines", "expected_file"]
        }),
    }
}

pub struct NeovimToolHandler<V: NeovimClient, N: NiriClient, K: KittyClient> {
    neovim: Arc<V>,
    disambiguator: Arc<TerminalDisambiguator<N, K>>,
}

impl<V: NeovimClient, N: NiriClient, K: KittyClient> NeovimToolHandler<V, N, K> {
    pub fn new(neovim: Arc<V>, disambiguator: Arc<TerminalDisambiguator<N, K>>) -> Self {
        Self {
            neovim,
            disambiguator,
        }
    }

    /// Resolves the best active Neovim RPC socket, prioritizing instances running inside
    /// focused or context-matched Kitty terminals.
    pub async fn resolve_socket(
        &self,
        explicit: Option<&str>,
        context: Option<&str>,
    ) -> Result<PathBuf, DesktopError> {
        if let Some(path) = explicit.map(str::trim).filter(|s| !s.is_empty()) {
            return Ok(PathBuf::from(path));
        }

        let mut preferred_pids = Vec::new();
        if let Ok(terminals) = self.disambiguator.list_terminals().await {
            let ctx_query = context
                .map(|c| c.trim().to_lowercase())
                .filter(|s| !s.is_empty());

            // Extract foreground Neovim process PIDs (not Kitty's own niri_pid) so multiple
            // Kitty tabs sharing one OS window disambiguate cleanly by context and focus.
            let mut candidates: Vec<(bool, bool, Vec<i32>)> = terminals
                .into_iter()
                .filter(|t| {
                    let cmd_l = t.foreground_cmd.to_lowercase();
                    let title_l = t.title.to_lowercase();
                    cmd_l.contains("nvim") || title_l.contains("nvim")
                })
                .map(|t| {
                    let ctx_hit = ctx_query.as_ref().is_some_and(|q| {
                        t.title.to_lowercase().contains(q)
                            || t.cwd.to_lowercase().contains(q)
                            || t.foreground_cmd.to_lowercase().contains(q)
                    });
                    (ctx_hit, t.is_focused, t.foreground_pids)
                })
                .collect();

            candidates.sort_by_key(|(ctx_hit, focused, _)| (!*ctx_hit, !*focused));
            for (_, _, fg_pids) in candidates {
                for pid in fg_pids {
                    if !preferred_pids.contains(&pid) {
                        preferred_pids.push(pid);
                    }
                }
            }
        }

        let sockets = self.neovim.discover_sockets(&preferred_pids);
        sockets.into_iter().next().ok_or_else(|| {
            DesktopError::NeovimNotFound(
                "No active Neovim RPC socket found (start nvim normally or with --listen)"
                    .to_string(),
            )
        })
    }

    pub async fn read_neovim_buffer(&self, args: &str) -> Result<String, String> {
        let val: serde_json::Value = if args.trim().is_empty() {
            json!({})
        } else {
            serde_json::from_str(args).map_err(|e| format!("Invalid JSON arguments: {e}"))?
        };
        let explicit = val["socket_path"].as_str();
        let context = val["context"].as_str();
        let context_lines = val["context_lines"]
            .as_u64()
            .map(|n| n as usize)
            .unwrap_or(DEFAULT_NEOVIM_CONTEXT_LINES);

        let socket = self
            .resolve_socket(explicit, context)
            .await
            .map_err(|e| e.to_string())?;

        let snapshot = self
            .neovim
            .read_active_buffer(&socket, context_lines)
            .await
            .map_err(|e| e.to_string())?;

        serde_json::to_string(&snapshot).map_err(|e| e.to_string())
    }

    pub async fn edit_neovim_buffer(&self, args: &str) -> Result<String, String> {
        let val: serde_json::Value =
            serde_json::from_str(args).map_err(|e| format!("Invalid JSON arguments: {e}"))?;
        let start_line = val["start_line"]
            .as_u64()
            .ok_or_else(|| "Missing required integer parameter 'start_line'".to_string())?
            as usize;
        let end_line = val["end_line"]
            .as_u64()
            .ok_or_else(|| "Missing required integer parameter 'end_line'".to_string())?
            as usize;
        let replacement_lines: Vec<String> = val["replacement_lines"]
            .as_array()
            .ok_or_else(|| "Missing required array parameter 'replacement_lines'".to_string())?
            .iter()
            .map(|item| {
                item.as_str()
                    .map(str::to_string)
                    .ok_or_else(|| "All entries in 'replacement_lines' must be strings".to_string())
            })
            .collect::<Result<Vec<_>, _>>()?;
        let expected_file = val["expected_file"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .ok_or_else(|| {
                "Missing required non-empty parameter 'expected_file' (call read_neovim_buffer first to pin target file)".to_string()
            })?;
        let explicit = val["socket_path"].as_str();
        let context = val["context"].as_str();

        let socket = self
            .resolve_socket(explicit, context)
            .await
            .map_err(|e| e.to_string())?;

        let edit = NeovimScopedEdit {
            start_line,
            end_line,
            replacement_lines,
            expected_file: Some(expected_file),
        };

        let res = self
            .neovim
            .apply_scoped_edit(&socket, &edit)
            .await
            .map_err(|e| e.to_string())?;

        Ok(format!(
            "Buffer '{}' editado en líneas {}..{} ({} líneas insertadas; total {} líneas, reversible con :u)",
            res.file_path,
            res.start_line,
            res.old_end_line,
            res.inserted_lines,
            res.new_total_lines
        ))
    }
}
