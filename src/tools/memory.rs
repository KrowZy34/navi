use crate::cognitive::traits::ToolDefinition;
use crate::memory::sqlite::SqliteMemoryStore;
use crate::memory::vault::NaviVault;
use serde_json::json;
use std::sync::Arc;

pub const MAX_SEARCH_LIMIT: usize = 20;

pub fn search_memory_schema() -> ToolDefinition {
    ToolDefinition {
        name: "search_memory".to_string(),
        description: "Busca recuerdos, notas, resúmenes diarios o identidad en el vault de Obsidian (~/NaviVault) usando SQLite FTS5"
            .to_string(),
        parameters: json!({
            "type": "object",
            "properties": {
                "query": {
                    "type": "string",
                    "description": "Texto o palabras clave a buscar en la memoria persistente"
                },
                "folder": {
                    "type": "string",
                    "description": "Carpeta opcional del vault (00_Identity, 01_Memory, 02_Daily o 03_Notes)"
                },
                "limit": {
                    "type": "integer",
                    "description": "Cantidad máxima de resultados a devolver"
                }
            },
            "required": ["query"]
        }),
    }
}

pub fn save_note_schema() -> ToolDefinition {
    ToolDefinition {
        name: "save_note".to_string(),
        description: "Guarda una nota dictada en Markdown dentro de ~/NaviVault/03_Notes sin sobrescribir notas existentes"
            .to_string(),
        parameters: json!({
            "type": "object",
            "properties": {
                "title": {
                    "type": "string",
                    "description": "Título breve de la nota"
                },
                "content": {
                    "type": "string",
                    "description": "Contenido completo de la nota en Markdown o texto plano"
                },
                "tags": {
                    "type": "array",
                    "items": { "type": "string" },
                    "description": "Etiquetas opcionales para indexar y organizar la nota"
                }
            },
            "required": ["title", "content"]
        }),
    }
}

pub fn remember_fact_schema() -> ToolDefinition {
    ToolDefinition {
        name: "remember_fact".to_string(),
        description: "Registra un dato duradero, preferencia o contexto de proyecto en ~/NaviVault/01_Memory para futuras sesiones"
            .to_string(),
        parameters: json!({
            "type": "object",
            "properties": {
                "fact": {
                    "type": "string",
                    "description": "Dato o preferencia concreta a recordar"
                },
                "category": {
                    "type": "string",
                    "description": "Categoría opcional (por ejemplo: preferences, projects, hardware, facts)"
                },
                "tags": {
                    "type": "array",
                    "items": { "type": "string" },
                    "description": "Etiquetas opcionales asociadas al recuerdo"
                }
            },
            "required": ["fact"]
        }),
    }
}

pub fn consolidate_session_schema() -> ToolDefinition {
    ToolDefinition {
        name: "consolidate_session".to_string(),
        description: "Consolida los turnos recientes de la sesión actual en ~/NaviVault/02_Daily, extrae datos duraderos en 01_Memory y actualiza rasgos acotados en 00_Identity/Personality.md"
            .to_string(),
        parameters: json!({
            "type": "object",
            "properties": {},
            "required": []
        }),
    }
}

fn parse_optional_tags(val: &serde_json::Value) -> Result<Vec<String>, String> {
    let Some(raw) = val.get("tags") else {
        return Ok(Vec::new());
    };
    if raw.is_null() {
        return Ok(Vec::new());
    }
    let arr = raw
        .as_array()
        .ok_or_else(|| "Parameter 'tags' must be an array of strings".to_string())?;
    arr.iter()
        .map(|item| {
            item.as_str()
                .map(str::to_string)
                .ok_or_else(|| "All entries in 'tags' must be strings".to_string())
        })
        .collect()
}

fn validate_optional_folder(val: &serde_json::Value) -> Result<Option<String>, String> {
    let Some(raw) = val.get("folder") else {
        return Ok(None);
    };
    if raw.is_null() {
        return Ok(None);
    }
    let folder = raw
        .as_str()
        .ok_or_else(|| "Parameter 'folder' must be a string".to_string())?
        .trim()
        .replace('\\', "/");
    if folder.is_empty() {
        return Ok(None);
    }
    if folder.starts_with('/')
        || folder
            .split('/')
            .any(|seg| seg.is_empty() || seg == "." || seg == ".." || seg.starts_with('.'))
    {
        return Err(format!("Invalid vault folder filter '{folder}'"));
    }
    Ok(Some(folder))
}

/// Tool handler connecting `NaviVault` Markdown storage and `SqliteMemoryStore` FTS5 indexing.
pub struct MemoryToolHandler {
    vault: Arc<NaviVault>,
    store: Arc<SqliteMemoryStore>,
    default_limit: usize,
}

impl MemoryToolHandler {
    pub fn new(vault: Arc<NaviVault>, store: Arc<SqliteMemoryStore>, default_limit: usize) -> Self {
        Self {
            vault,
            store,
            default_limit: default_limit.clamp(1, MAX_SEARCH_LIMIT),
        }
    }

    pub fn search_memory(&self, args: &str) -> Result<String, String> {
        let val: serde_json::Value =
            serde_json::from_str(args).map_err(|e| format!("Invalid JSON arguments: {e}"))?;
        let query = val["query"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| "Missing required non-empty string parameter 'query'".to_string())?;
        let folder = validate_optional_folder(&val)?;
        let limit = val["limit"]
            .as_u64()
            .map(|n| (n as usize).clamp(1, MAX_SEARCH_LIMIT))
            .unwrap_or(self.default_limit);

        // Incremental sync ensures manual Obsidian edits are searchable immediately.
        self.store
            .sync_vault(&self.vault)
            .map_err(|e| e.to_string())?;

        let hits = self
            .store
            .search_vault(query, folder.as_deref(), limit)
            .map_err(|e| e.to_string())?;

        serde_json::to_string(&json!({
            "query": query,
            "folder": folder,
            "count": hits.len(),
            "results": hits
        }))
        .map_err(|e| e.to_string())
    }

    pub fn save_note(&self, args: &str) -> Result<String, String> {
        let val: serde_json::Value =
            serde_json::from_str(args).map_err(|e| format!("Invalid JSON arguments: {e}"))?;
        let title = val["title"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| "Missing required non-empty string parameter 'title'".to_string())?;
        let content = val["content"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| "Missing required non-empty string parameter 'content'".to_string())?;
        let tags = parse_optional_tags(&val)?;

        let rel_path = self
            .vault
            .save_note(title, content, &tags)
            .map_err(|e| e.to_string())?;
        self.store
            .upsert_vault_file(&self.vault, &rel_path)
            .map_err(|e| e.to_string())?;

        Ok(format!(
            "Nota '{title}' guardada e indexada en '{rel_path}'."
        ))
    }

    pub fn remember_fact(&self, args: &str) -> Result<String, String> {
        let val: serde_json::Value =
            serde_json::from_str(args).map_err(|e| format!("Invalid JSON arguments: {e}"))?;
        let fact = val["fact"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| "Missing required non-empty string parameter 'fact'".to_string())?;
        let category = val["category"].as_str();
        let tags = parse_optional_tags(&val)?;

        let (rel_path, inserted) = self
            .vault
            .remember_fact(fact, category, &tags)
            .map_err(|e| e.to_string())?;
        self.store
            .upsert_vault_file(&self.vault, &rel_path)
            .map_err(|e| e.to_string())?;

        if inserted {
            Ok(format!("Dato guardado e indexado en '{rel_path}'."))
        } else {
            Ok(format!("Ese dato ya estaba registrado en '{rel_path}'."))
        }
    }
}
