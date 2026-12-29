use crate::cognitive::traits::ToolDefinition;
use crate::desktop::disambiguate::TerminalDisambiguator;
use crate::desktop::niri::resolve_workspace;
use crate::desktop::traits::{KittyClient, NiriClient};
use serde_json::json;
use std::sync::Arc;

pub const DEFAULT_TERMINAL_READ_MAX_CHARS: usize = 3500;

pub fn execute_terminal_command_schema() -> ToolDefinition {
    ToolDefinition {
        name: "execute_terminal_command".to_string(),
        description: "Ejecuta un comando en la terminal Kitty correspondiente".to_string(),
        parameters: json!({
            "type": "object",
            "properties": {
                "command": {
                    "type": "string",
                    "description": "Comando a ejecutar en la terminal"
                },
                "context": {
                    "type": "string",
                    "description": "Contexto opcional del proyecto o directorio para desambiguar la terminal"
                }
            },
            "required": ["command"]
        }),
    }
}

pub fn read_terminal_screen_schema() -> ToolDefinition {
    ToolDefinition {
        name: "read_terminal_screen".to_string(),
        description: "Lee el texto visible o salida reciente de una terminal Kitty abierta"
            .to_string(),
        parameters: json!({
            "type": "object",
            "properties": {
                "context": {
                    "type": "string",
                    "description": "Nombre de proyecto, directorio o título para elegir la terminal Kitty"
                },
                "extent": {
                    "type": "string",
                    "enum": ["screen", "all", "last_cmd_output"],
                    "description": "Qué parte leer: 'screen' (visible), 'last_cmd_output' o 'all'"
                }
            },
            "required": []
        }),
    }
}

pub fn list_kitty_terminals_schema() -> ToolDefinition {
    ToolDefinition {
        name: "list_kitty_terminals".to_string(),
        description:
            "Lista las terminales Kitty abiertas con su directorio actual, proceso y workspace"
                .to_string(),
        parameters: json!({
            "type": "object",
            "properties": {},
            "required": []
        }),
    }
}

pub fn get_focused_window_schema() -> ToolDefinition {
    ToolDefinition {
        name: "get_focused_window".to_string(),
        description: "Obtiene información de la ventana actualmente enfocada en el compositor Niri"
            .to_string(),
        parameters: json!({
            "type": "object",
            "properties": {},
            "required": []
        }),
    }
}

pub fn list_windows_schema() -> ToolDefinition {
    ToolDefinition {
        name: "list_windows".to_string(),
        description: "Lista todas las ventanas abiertas en los espacios de trabajo de Niri"
            .to_string(),
        parameters: json!({
            "type": "object",
            "properties": {},
            "required": []
        }),
    }
}

pub fn list_workspaces_schema() -> ToolDefinition {
    ToolDefinition {
        name: "list_workspaces".to_string(),
        description: "Lista todos los workspaces de Niri con su índice, nombre y estado activo"
            .to_string(),
        parameters: json!({
            "type": "object",
            "properties": {},
            "required": []
        }),
    }
}

pub fn switch_workspace_schema() -> ToolDefinition {
    ToolDefinition {
        name: "switch_workspace".to_string(),
        description: "Cambia de workspace en Niri por nombre, índice numérico o aplicación/título que contiene"
            .to_string(),
        parameters: json!({
            "type": "object",
            "properties": {
                "workspace": {
                    "type": "integer",
                    "description": "Número o índice del espacio de trabajo objetivo"
                },
                "query": {
                    "type": "string",
                    "description": "Nombre del workspace, índice o nombre de app/ventana dentro del workspace (ej. 'dev', '2', 'firefox')"
                }
            },
            "required": []
        }),
    }
}

pub fn rename_workspace_schema() -> ToolDefinition {
    ToolDefinition {
        name: "rename_workspace".to_string(),
        description: "Asigna un nombre al workspace actual o al índice indicado en Niri"
            .to_string(),
        parameters: json!({
            "type": "object",
            "properties": {
                "name": {
                    "type": "string",
                    "description": "Nuevo nombre del workspace"
                },
                "workspace": {
                    "type": "integer",
                    "description": "Índice opcional del workspace a renombrar (si se omite, renombra el actual)"
                }
            },
            "required": ["name"]
        }),
    }
}

pub fn focus_window_schema() -> ToolDefinition {
    ToolDefinition {
        name: "focus_window".to_string(),
        description: "Enfoca una ventana específica por su ID en Niri".to_string(),
        parameters: json!({
            "type": "object",
            "properties": {
                "id": {
                    "type": "integer",
                    "description": "ID numérico de la ventana a enfocar"
                }
            },
            "required": ["id"]
        }),
    }
}

pub struct DesktopToolHandler<N: NiriClient, K: KittyClient> {
    disambiguator: Arc<TerminalDisambiguator<N, K>>,
    niri: Arc<N>,
}

impl<N: NiriClient, K: KittyClient> DesktopToolHandler<N, K> {
    pub fn new(disambiguator: Arc<TerminalDisambiguator<N, K>>, niri: Arc<N>) -> Self {
        Self {
            disambiguator,
            niri,
        }
    }

    pub async fn execute_terminal_command(&self, args: &str) -> Result<String, String> {
        let val: serde_json::Value =
            serde_json::from_str(args).map_err(|e| format!("Invalid JSON arguments: {}", e))?;
        let cmd = val["command"]
            .as_str()
            .ok_or_else(|| "Missing required parameter 'command'".to_string())?;
        let ctx = val["context"].as_str();

        self.disambiguator
            .execute_command(cmd, ctx)
            .await
            .map_err(|e| e.to_string())
    }

    pub async fn read_terminal_screen(&self, args: &str) -> Result<String, String> {
        let val: serde_json::Value = if args.trim().is_empty() {
            json!({})
        } else {
            serde_json::from_str(args).map_err(|e| format!("Invalid JSON arguments: {}", e))?
        };
        let ctx = val["context"].as_str();
        let extent = val["extent"].as_str().unwrap_or("screen");

        self.disambiguator
            .read_screen(ctx, extent, DEFAULT_TERMINAL_READ_MAX_CHARS)
            .await
            .map_err(|e| e.to_string())
    }

    pub async fn list_kitty_terminals(&self) -> Result<String, String> {
        let terminals = self
            .disambiguator
            .list_terminals()
            .await
            .map_err(|e| e.to_string())?;
        serde_json::to_string(&terminals).map_err(|e| e.to_string())
    }

    pub async fn get_focused_window(&self) -> Result<String, String> {
        let windows = self.niri.list_windows().await.map_err(|e| e.to_string())?;
        if let Some(focused) = windows.into_iter().find(|w| w.is_focused) {
            serde_json::to_string(&focused).map_err(|e| e.to_string())
        } else {
            Ok("No hay ninguna ventana enfocada actualmente".to_string())
        }
    }

    pub async fn list_windows(&self) -> Result<String, String> {
        let windows = self.niri.list_windows().await.map_err(|e| e.to_string())?;
        serde_json::to_string(&windows).map_err(|e| e.to_string())
    }

    pub async fn list_workspaces(&self) -> Result<String, String> {
        let workspaces = self
            .niri
            .list_workspaces()
            .await
            .map_err(|e| e.to_string())?;
        serde_json::to_string(&workspaces).map_err(|e| e.to_string())
    }

    pub async fn switch_workspace(&self, args: &str) -> Result<String, String> {
        let val: serde_json::Value =
            serde_json::from_str(args).map_err(|e| format!("Invalid JSON arguments: {}", e))?;

        if let Some(ws) = val["workspace"].as_u64() {
            self.niri
                .switch_workspace(ws)
                .await
                .map_err(|e| e.to_string())?;
            return Ok(format!("Cambiado al espacio de trabajo {}", ws));
        }

        let query = val["query"]
            .as_str()
            .or_else(|| val["workspace"].as_str())
            .ok_or_else(|| "Missing required parameter 'workspace' or 'query'".to_string())?;

        let workspaces = self
            .niri
            .list_workspaces()
            .await
            .map_err(|e| e.to_string())?;
        let windows = self.niri.list_windows().await.map_err(|e| e.to_string())?;

        if let Some(matched) = resolve_workspace(&workspaces, &windows, query) {
            if let Some(ref name) = matched.workspace.name
                && matched.matched_by == "name"
            {
                self.niri
                    .focus_workspace_by_name(name)
                    .await
                    .map_err(|e| e.to_string())?;
                return Ok(format!(
                    "Cambiado al espacio de trabajo '{}' (índice {}, resuelto por {})",
                    name, matched.workspace.idx, matched.matched_by
                ));
            }
            self.niri
                .switch_workspace(matched.workspace.idx as u64)
                .await
                .map_err(|e| e.to_string())?;
            return Ok(format!(
                "Cambiado al espacio de trabajo {} (resuelto por {})",
                matched.workspace.idx, matched.matched_by
            ));
        }

        Err(format!(
            "No se encontró ningún espacio de trabajo para '{}'",
            query
        ))
    }

    pub async fn rename_workspace(&self, args: &str) -> Result<String, String> {
        let val: serde_json::Value =
            serde_json::from_str(args).map_err(|e| format!("Invalid JSON arguments: {}", e))?;
        let name = val["name"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| "Missing required parameter 'name'".to_string())?;
        let workspace = val["workspace"].as_u64();

        self.niri
            .set_workspace_name(name, workspace)
            .await
            .map_err(|e| e.to_string())?;

        Ok(format!("Workspace renombrado a '{}'", name))
    }

    pub async fn focus_window(&self, args: &str) -> Result<String, String> {
        let val: serde_json::Value =
            serde_json::from_str(args).map_err(|e| format!("Invalid JSON arguments: {}", e))?;
        let id = val["id"]
            .as_u64()
            .ok_or_else(|| "Missing required parameter 'id'".to_string())?;

        self.niri
            .focus_window(id)
            .await
            .map_err(|e| e.to_string())?;
        Ok(format!("Ventana {} enfocada con éxito", id))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::desktop::kitty::MockKittyClient;
    use crate::desktop::models::{NiriWindow, NiriWorkspace};
    use crate::desktop::niri::MockNiriClient;

    fn setup_handler() -> DesktopToolHandler<MockNiriClient, MockKittyClient> {
        let windows = vec![
            NiriWindow {
                id: 10,
                title: Some("navi-term".to_string()),
                app_id: Some("kitty".to_string()),
                pid: Some(4100),
                workspace_id: Some(1),
                is_focused: true,
            },
            NiriWindow {
                id: 20,
                title: Some("Browser".to_string()),
                app_id: Some("firefox".to_string()),
                pid: Some(4200),
                workspace_id: Some(2),
                is_focused: false,
            },
        ];
        let workspaces = vec![
            NiriWorkspace {
                id: 1,
                idx: 1,
                name: Some("dev".to_string()),
                output: Some("eDP-1".to_string()),
                is_active: true,
                is_focused: true,
                active_window_id: Some(10),
            },
            NiriWorkspace {
                id: 2,
                idx: 2,
                name: None,
                output: Some("eDP-1".to_string()),
                is_active: false,
                is_focused: false,
                active_window_id: Some(20),
            },
        ];

        let niri = Arc::new(MockNiriClient::with_state(windows, workspaces));
        let kitty = Arc::new(MockKittyClient::new());
        let disambiguator = Arc::new(TerminalDisambiguator::new(Arc::clone(&niri), kitty));

        DesktopToolHandler::new(disambiguator, niri)
    }

    #[tokio::test]
    async fn test_execute_terminal_command_safe() {
        let handler = setup_handler();
        let args = json!({ "command": "git status" }).to_string();
        let res = handler.execute_terminal_command(&args).await.unwrap();
        assert!(res.contains("git status"));
        assert!(res.contains("10"));
    }

    #[tokio::test]
    async fn test_get_focused_window() {
        let handler = setup_handler();
        let res = handler.get_focused_window().await.unwrap();
        assert!(res.contains("navi-term"));
        assert!(res.contains("kitty"));
    }

    #[tokio::test]
    async fn test_list_windows() {
        let handler = setup_handler();
        let res = handler.list_windows().await.unwrap();
        assert!(res.contains("navi-term"));
        assert!(res.contains("Browser"));
    }

    #[tokio::test]
    async fn test_switch_workspace_numeric_and_semantic() {
        let handler = setup_handler();
        let args = json!({ "workspace": 3 }).to_string();
        let res = handler.switch_workspace(&args).await.unwrap();
        assert_eq!(res, "Cambiado al espacio de trabajo 3");

        let by_name = json!({ "query": "dev" }).to_string();
        let res_name = handler.switch_workspace(&by_name).await.unwrap();
        assert!(res_name.contains("dev"));

        let by_content = json!({ "query": "firefox" }).to_string();
        let res_content = handler.switch_workspace(&by_content).await.unwrap();
        assert!(res_content.contains("2"));
        assert!(res_content.contains("window_content"));
    }

    #[tokio::test]
    async fn test_rename_workspace() {
        let handler = setup_handler();
        let args = json!({ "name": "coding", "workspace": 2 }).to_string();
        let res = handler.rename_workspace(&args).await.unwrap();
        assert!(res.contains("coding"));
    }

    #[tokio::test]
    async fn test_focus_window() {
        let handler = setup_handler();
        let args = json!({ "id": 20 }).to_string();
        let res = handler.focus_window(&args).await.unwrap();
        assert_eq!(res, "Ventana 20 enfocada con éxito");
    }
}
