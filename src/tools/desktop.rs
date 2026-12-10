use crate::cognitive::traits::ToolDefinition;
use crate::desktop::disambiguate::TerminalDisambiguator;
use crate::desktop::traits::{KittyClient, NiriClient};
use serde_json::json;
use std::sync::Arc;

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

pub fn switch_workspace_schema() -> ToolDefinition {
    ToolDefinition {
        name: "switch_workspace".to_string(),
        description: "Cambia el espacio de trabajo activo en Niri al ID especificado".to_string(),
        parameters: json!({
            "type": "object",
            "properties": {
                "workspace": {
                    "type": "integer",
                    "description": "Número o ID del espacio de trabajo objetivo"
                }
            },
            "required": ["workspace"]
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

    pub async fn switch_workspace(&self, args: &str) -> Result<String, String> {
        let val: serde_json::Value =
            serde_json::from_str(args).map_err(|e| format!("Invalid JSON arguments: {}", e))?;
        let ws = val["workspace"]
            .as_u64()
            .ok_or_else(|| "Missing required parameter 'workspace'".to_string())?;

        self.niri
            .switch_workspace(ws)
            .await
            .map_err(|e| e.to_string())?;
        Ok(format!("Cambiado al espacio de trabajo {}", ws))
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
    use crate::desktop::models::NiriWindow;
    use crate::desktop::niri::MockNiriClient;

    fn setup_handler() -> DesktopToolHandler<MockNiriClient, MockKittyClient> {
        let windows = vec![
            NiriWindow {
                id: 10,
                title: Some("navi-term".to_string()),
                app_id: Some("kitty".to_string()),
                workspace_id: Some(1),
                is_focused: true,
            },
            NiriWindow {
                id: 20,
                title: Some("Browser".to_string()),
                app_id: Some("firefox".to_string()),
                workspace_id: Some(2),
                is_focused: false,
            },
        ];

        let niri = Arc::new(MockNiriClient::with_windows(windows));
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
    async fn test_switch_workspace() {
        let handler = setup_handler();
        let args = json!({ "workspace": 3 }).to_string();
        let res = handler.switch_workspace(&args).await.unwrap();
        assert_eq!(res, "Cambiado al espacio de trabajo 3");
    }

    #[tokio::test]
    async fn test_focus_window() {
        let handler = setup_handler();
        let args = json!({ "id": 20 }).to_string();
        let res = handler.focus_window(&args).await.unwrap();
        assert_eq!(res, "Ventana 20 enfocada con éxito");
    }
}
