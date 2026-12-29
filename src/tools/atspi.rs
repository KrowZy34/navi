use crate::cognitive::traits::ToolDefinition;
use crate::desktop::atspi::{
    AtspiClient, AtspiInspectOptions, DEFAULT_ATSPI_MAX_DEPTH, DEFAULT_ATSPI_MAX_NODES,
    MAX_ATSPI_DEPTH, MAX_ATSPI_NODES,
};
use crate::desktop::error::DesktopError;
use crate::desktop::models::NiriWindow;
use crate::desktop::traits::NiriClient;
use serde_json::json;
use std::sync::Arc;

pub fn inspect_ui_accessibility_schema() -> ToolDefinition {
    ToolDefinition {
        name: "inspect_ui_accessibility".to_string(),
        description: "Inspecciona con 0 MB de VRAM el árbol de accesibilidad AT-SPI2 de una app GTK3/4 o Qt/Dolphin (rutas activas, pestañas, elementos seleccionados y etiquetas visibles). Si la app no expone AT-SPI2 (por ejemplo juegos Vulkan/OpenGL), indica usar inspect_window_visual."
            .to_string(),
        parameters: json!({
            "type": "object",
            "properties": {
                "window_id": {
                    "type": "integer",
                    "minimum": 0,
                    "description": "ID numérico no negativo opcional de la ventana en Niri (por defecto la ventana enfocada)"
                },
                "window_query": {
                    "type": "string",
                    "description": "Nombre o app_id opcional para elegir la ventana objetivo (ej: 'dolphin', 'settings')"
                },
                "max_depth": {
                    "type": "integer",
                    "minimum": 1,
                    "maximum": 10,
                    "description": "Profundidad máxima del árbol UI (1 a 10, por defecto 6)"
                },
                "max_nodes": {
                    "type": "integer",
                    "minimum": 10,
                    "maximum": 150,
                    "description": "Máximo de nodos a visitar (10 a 150, por defecto 80)"
                }
            },
            "required": []
        }),
    }
}

fn parse_optional_u64(val: &serde_json::Value, key: &str) -> Result<Option<u64>, String> {
    let Some(raw) = val.get(key) else {
        return Ok(None);
    };
    if raw.is_null() {
        return Ok(None);
    }
    raw.as_u64()
        .map(Some)
        .ok_or_else(|| format!("Parameter '{key}' must be a non-negative integer"))
}

/// Zero-VRAM structured desktop UI inspector backed by Niri window PIDs and Linux AT-SPI2.
pub struct AtspiToolHandler<N: NiriClient, A: AtspiClient> {
    niri: Arc<N>,
    atspi: Arc<A>,
}

impl<N: NiriClient, A: AtspiClient> AtspiToolHandler<N, A> {
    pub fn new(niri: Arc<N>, atspi: Arc<A>) -> Self {
        Self { niri, atspi }
    }

    fn resolve_target_window(
        windows: &[NiriWindow],
        window_id: Option<u64>,
        window_query: Option<&str>,
    ) -> Result<NiriWindow, String> {
        if let Some(id) = window_id {
            return windows
                .iter()
                .find(|w| w.id == id)
                .cloned()
                .ok_or_else(|| format!("Window ID {id} not found in Niri"));
        }

        if let Some(query) = window_query.map(str::trim).filter(|s| !s.is_empty()) {
            let lower = query.to_lowercase();
            let mut matches: Vec<&NiriWindow> = windows
                .iter()
                .filter(|w| {
                    w.app_id
                        .as_deref()
                        .is_some_and(|a| a.to_lowercase().contains(&lower))
                        || w.title
                            .as_deref()
                            .is_some_and(|t| t.to_lowercase().contains(&lower))
                })
                .collect();
            matches.sort_by_key(|w| (!w.is_focused, w.workspace_id.unwrap_or(u64::MAX), w.id));
            return matches
                .first()
                .map(|w| (*w).clone())
                .ok_or_else(|| format!("No Niri window matched query '{query}'"));
        }

        windows
            .iter()
            .find(|w| w.is_focused)
            .cloned()
            .ok_or_else(|| "No focused window found in Niri".to_string())
    }

    pub async fn inspect_ui_accessibility(&self, args: &str) -> Result<String, String> {
        let val: serde_json::Value = if args.trim().is_empty() {
            json!({})
        } else {
            serde_json::from_str(args).map_err(|e| format!("Invalid JSON arguments: {e}"))?
        };

        let window_id = parse_optional_u64(&val, "window_id")?;
        let window_query = val["window_query"].as_str();
        let max_depth = parse_optional_u64(&val, "max_depth")?
            .map(|n| (n as usize).clamp(1, MAX_ATSPI_DEPTH))
            .unwrap_or(DEFAULT_ATSPI_MAX_DEPTH);
        let max_nodes = parse_optional_u64(&val, "max_nodes")?
            .map(|n| (n as usize).clamp(10, MAX_ATSPI_NODES))
            .unwrap_or(DEFAULT_ATSPI_MAX_NODES);

        let windows = self
            .niri
            .list_windows()
            .await
            .map_err(|e| format!("Failed to query Niri windows: {e}"))?;
        let target = Self::resolve_target_window(&windows, window_id, window_query)?;

        let app_id = target.app_id.as_deref().unwrap_or("unknown");
        let title = target.title.as_deref().unwrap_or("");

        let Some(pid) = target.pid else {
            return serde_json::to_string(&json!({
                "available": false,
                "window_id": target.id,
                "app_id": app_id,
                "title": title,
                "reason": format!("Window '{}' ({}) did not report a PID for AT-SPI2 lookup", title, app_id),
                "fallback_tool": "inspect_window_visual"
            }))
            .map_err(|e| e.to_string());
        };

        let shared_pid = windows.iter().filter(|w| w.pid == Some(pid)).count() > 1;
        let options = AtspiInspectOptions {
            max_depth,
            max_nodes,
            window_title: (!title.trim().is_empty()).then(|| title.to_string()),
            shared_pid,
            ..AtspiInspectOptions::default()
        };

        match self.atspi.inspect_pid(pid, Some(app_id), options).await {
            Ok(snapshot) => serde_json::to_string(&json!({
                "available": true,
                "window_id": target.id,
                "app_id": app_id,
                "title": title,
                "app_name": snapshot.app_name,
                "pid": snapshot.pid,
                "nodes_visited": snapshot.nodes_visited,
                "truncated": snapshot.truncated,
                "focused_element": snapshot.focused_element,
                "active_tabs": snapshot.active_tabs,
                "active_paths": snapshot.active_paths,
                "selected_items": snapshot.selected_items,
                "visible_items": snapshot.visible_items
            }))
            .map_err(|e| e.to_string()),
            Err(DesktopError::AtspiUnavailable(reason)) => serde_json::to_string(&json!({
                "available": false,
                "window_id": target.id,
                "app_id": app_id,
                "title": title,
                "pid": pid,
                "reason": reason,
                "fallback_tool": "inspect_window_visual"
            }))
            .map_err(|e| e.to_string()),
            Err(err) => Err(format!("AT-SPI2 inspection failed: {err}")),
        }
    }
}
