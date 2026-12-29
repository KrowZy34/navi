use crate::cognitive::traits::ChatMessage;
use crate::memory::error::MemoryError;
use crate::memory::traits::MemoryStore;
use crate::memory::vault::{NaviVault, VaultDiskEntry, content_hash, parse_markdown};
use crate::tools::traits::ToolSecurity;
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::sync::Mutex;

const MAX_FTS_QUERY_TERMS: usize = 16;

/// Summary returned after incrementally synchronizing `~/NaviVault` into SQLite FTS5.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct VaultSyncReport {
    pub added: usize,
    pub updated: usize,
    pub removed: usize,
    pub unchanged: usize,
}

/// Ranked FTS5 search hit returned from `SqliteMemoryStore::search_vault`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VaultSearchHit {
    pub path: String,
    pub title: String,
    pub tags: Vec<String>,
    pub snippet: String,
    pub score: f64,
}

struct StoredVaultRow {
    id: i64,
    mtime_secs: i64,
    mtime_nanos: u32,
    file_size: u64,
    content_hash: String,
}

/// Extracts safe alphanumeric query terms for SQLite FTS5, stripping operators and punctuation.
pub fn sanitize_fts5_terms(raw: &str) -> Vec<String> {
    let mut terms = Vec::new();
    let mut seen = HashSet::new();
    for part in raw.split(|c: char| !c.is_alphanumeric()) {
        if part.is_empty() {
            continue;
        }
        let lowered = part.to_lowercase();
        if seen.insert(lowered.clone()) {
            terms.push(lowered);
            if terms.len() >= MAX_FTS_QUERY_TERMS {
                break;
            }
        }
    }
    terms
}

/// Formats sanitized terms into an injection-safe FTS5 `MATCH` expression joined by `AND` or `OR`.
pub fn build_fts5_match_expr(terms: &[String], operator: &str) -> Option<String> {
    if terms.is_empty() {
        return None;
    }
    let formatted: Vec<String> = terms
        .iter()
        .map(|term| {
            if term.chars().count() >= 3 {
                format!("\"{term}\"*")
            } else {
                format!("\"{term}\"")
            }
        })
        .collect();
    Some(formatted.join(&format!(" {operator} ")))
}

fn normalize_folder_prefix(folder: Option<&str>) -> Result<Option<String>, MemoryError> {
    let Some(raw) = folder else {
        return Ok(None);
    };
    let normalized = raw.trim().replace('\\', "/");
    if normalized.is_empty() {
        return Ok(None);
    }
    if normalized.starts_with('/') {
        return Err(MemoryError::VaultError(format!(
            "Invalid vault folder filter '{raw}'"
        )));
    }
    let trimmed = normalized.trim_end_matches('/');
    if trimmed.is_empty()
        || trimmed
            .split('/')
            .any(|seg| seg.is_empty() || seg == "." || seg == ".." || seg.starts_with('.'))
    {
        return Err(MemoryError::VaultError(format!(
            "Invalid vault folder filter '{raw}'"
        )));
    }
    Ok(Some(format!("{trimmed}/")))
}

fn fallback_snippet(content: &str, max_chars: usize) -> String {
    let compact: String = content.split_whitespace().collect::<Vec<_>>().join(" ");
    if compact.chars().count() <= max_chars {
        compact
    } else {
        let prefix: String = compact.chars().take(max_chars).collect();
        format!("{prefix}...")
    }
}

pub struct SqliteMemoryStore {
    conn: Mutex<Connection>,
}

impl SqliteMemoryStore {
    pub fn new(path: &str) -> Result<Self, MemoryError> {
        let conn = Connection::open(path).map_err(|e| MemoryError::StorageError(e.to_string()))?;
        let store = Self {
            conn: Mutex::new(conn),
        };
        store.run_migrations()?;
        Ok(store)
    }

    pub fn in_memory() -> Result<Self, MemoryError> {
        let conn =
            Connection::open_in_memory().map_err(|e| MemoryError::StorageError(e.to_string()))?;
        let store = Self {
            conn: Mutex::new(conn),
        };
        store.run_migrations()?;
        Ok(store)
    }

    pub fn run_migrations(&self) -> Result<(), MemoryError> {
        let conn = self
            .conn
            .lock()
            .map_err(|e| MemoryError::StorageError(e.to_string()))?;

        conn.execute_batch(
            "
            PRAGMA foreign_keys = ON;
            PRAGMA busy_timeout = 3000;

            CREATE TABLE IF NOT EXISTS conversation_turns (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                session_id TEXT NOT NULL,
                role TEXT NOT NULL,
                content TEXT NOT NULL,
                created_at DATETIME DEFAULT CURRENT_TIMESTAMP
            );

            CREATE TABLE IF NOT EXISTS tool_executions (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                turn_id INTEGER REFERENCES conversation_turns(id),
                tool_name TEXT NOT NULL,
                arguments TEXT NOT NULL,
                result TEXT NOT NULL,
                security_level TEXT NOT NULL,
                confirmed BOOLEAN NOT NULL,
                created_at DATETIME DEFAULT CURRENT_TIMESTAMP
            );

            CREATE TABLE IF NOT EXISTS vault_documents (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                path TEXT NOT NULL UNIQUE,
                title TEXT NOT NULL,
                tags TEXT NOT NULL,
                content TEXT NOT NULL,
                mtime_secs INTEGER NOT NULL,
                mtime_nanos INTEGER NOT NULL,
                file_size INTEGER NOT NULL,
                content_hash TEXT NOT NULL,
                indexed_at DATETIME DEFAULT CURRENT_TIMESTAMP
            );

            CREATE VIRTUAL TABLE IF NOT EXISTS vault_fts USING fts5(
                path,
                title,
                tags,
                content,
                tokenize = 'unicode61 remove_diacritics 2'
            );

            CREATE TABLE IF NOT EXISTS consolidation_checkpoints (
                session_id TEXT PRIMARY KEY,
                last_turn_id INTEGER NOT NULL,
                updated_at DATETIME DEFAULT CURRENT_TIMESTAMP
            );
            ",
        )
        .map_err(|e| MemoryError::MigrationError(e.to_string()))?;

        Ok(())
    }

    /// Incrementally synchronizes all `.md` files in `vault` into `vault_documents` and `vault_fts`
    /// using `(mtime_secs, mtime_nanos, file_size)` fast-skip and 128-bit FNV-1a hash deduplication.
    pub fn sync_vault(&self, vault: &NaviVault) -> Result<VaultSyncReport, MemoryError> {
        let disk_entries = vault.scan_markdown_files()?;
        let mut conn = self
            .conn
            .lock()
            .map_err(|e| MemoryError::StorageError(e.to_string()))?;

        let tx = conn
            .transaction()
            .map_err(|e| MemoryError::StorageError(e.to_string()))?;

        let mut existing: HashMap<String, StoredVaultRow> = HashMap::new();
        {
            let mut stmt = tx
                .prepare(
                    "SELECT id, path, mtime_secs, mtime_nanos, file_size, content_hash
                     FROM vault_documents",
                )
                .map_err(|e| MemoryError::StorageError(e.to_string()))?;
            let rows = stmt
                .query_map([], |row| {
                    Ok((
                        row.get::<_, String>(1)?,
                        StoredVaultRow {
                            id: row.get(0)?,
                            mtime_secs: row.get(2)?,
                            mtime_nanos: row.get::<_, i64>(3)? as u32,
                            file_size: row.get::<_, i64>(4)? as u64,
                            content_hash: row.get(5)?,
                        },
                    ))
                })
                .map_err(|e| MemoryError::StorageError(e.to_string()))?;
            for row in rows {
                let (path, meta) = row.map_err(|e| MemoryError::StorageError(e.to_string()))?;
                existing.insert(path, meta);
            }
        }

        let mut report = VaultSyncReport::default();
        let mut seen_paths = HashSet::with_capacity(disk_entries.len());

        for entry in &disk_entries {
            if let Some(prev) = existing.get(&entry.rel_path) {
                if prev.mtime_secs == entry.mtime_secs
                    && prev.mtime_nanos == entry.mtime_nanos
                    && prev.file_size == entry.file_size
                {
                    seen_paths.insert(entry.rel_path.clone());
                    report.unchanged += 1;
                    continue;
                }

                let bytes = match std::fs::read(&entry.abs_path) {
                    Ok(bytes) => bytes,
                    Err(err) if err.kind() == std::io::ErrorKind::NotFound => continue,
                    Err(_) => {
                        seen_paths.insert(entry.rel_path.clone());
                        continue;
                    }
                };
                seen_paths.insert(entry.rel_path.clone());
                let digest = content_hash(&bytes);
                if digest == prev.content_hash {
                    tx.execute(
                        "UPDATE vault_documents
                         SET mtime_secs = ?2, mtime_nanos = ?3, file_size = ?4
                         WHERE id = ?1",
                        params![
                            prev.id,
                            entry.mtime_secs,
                            entry.mtime_nanos as i64,
                            entry.file_size as i64
                        ],
                    )
                    .map_err(|e| MemoryError::StorageError(e.to_string()))?;
                    report.unchanged += 1;
                    continue;
                }

                let text = String::from_utf8_lossy(&bytes);
                let parsed = parse_markdown(&entry.rel_path, &text);
                let tags_joined = parsed.tags.join(" ");
                tx.execute(
                    "UPDATE vault_documents
                     SET title = ?2, tags = ?3, content = ?4,
                         mtime_secs = ?5, mtime_nanos = ?6, file_size = ?7,
                         content_hash = ?8, indexed_at = CURRENT_TIMESTAMP
                     WHERE id = ?1",
                    params![
                        prev.id,
                        parsed.title,
                        tags_joined,
                        parsed.content,
                        entry.mtime_secs,
                        entry.mtime_nanos as i64,
                        entry.file_size as i64,
                        digest
                    ],
                )
                .map_err(|e| MemoryError::StorageError(e.to_string()))?;
                tx.execute("DELETE FROM vault_fts WHERE rowid = ?1", params![prev.id])
                    .map_err(|e| MemoryError::StorageError(e.to_string()))?;
                tx.execute(
                    "INSERT INTO vault_fts (rowid, path, title, tags, content)
                     VALUES (?1, ?2, ?3, ?4, ?5)",
                    params![
                        prev.id,
                        entry.rel_path,
                        parsed.title,
                        tags_joined,
                        parsed.content
                    ],
                )
                .map_err(|e| MemoryError::StorageError(e.to_string()))?;
                report.updated += 1;
            } else {
                let Ok(bytes) = std::fs::read(&entry.abs_path) else {
                    continue;
                };
                seen_paths.insert(entry.rel_path.clone());
                insert_vault_entry(&tx, entry, &bytes)?;
                report.added += 1;
            }
        }

        for (path, prev) in existing {
            if !seen_paths.contains(&path) {
                tx.execute("DELETE FROM vault_fts WHERE rowid = ?1", params![prev.id])
                    .map_err(|e| MemoryError::StorageError(e.to_string()))?;
                tx.execute(
                    "DELETE FROM vault_documents WHERE id = ?1",
                    params![prev.id],
                )
                .map_err(|e| MemoryError::StorageError(e.to_string()))?;
                report.removed += 1;
            }
        }

        tx.commit()
            .map_err(|e| MemoryError::StorageError(e.to_string()))?;
        Ok(report)
    }

    /// Immediately indexes or updates a single vault Markdown file (bypassing mtime fast-skip).
    pub fn upsert_vault_file(&self, vault: &NaviVault, rel_path: &str) -> Result<(), MemoryError> {
        let entry = vault.resolve_relative_markdown(rel_path)?;
        let bytes = std::fs::read(&entry.abs_path).map_err(|e| {
            MemoryError::VaultError(format!(
                "Failed to read '{}': {e}",
                entry.abs_path.display()
            ))
        })?;

        let mut conn = self
            .conn
            .lock()
            .map_err(|e| MemoryError::StorageError(e.to_string()))?;
        let tx = conn
            .transaction()
            .map_err(|e| MemoryError::StorageError(e.to_string()))?;

        let existing_id: Option<i64> = tx
            .query_row(
                "SELECT id FROM vault_documents WHERE path = ?1",
                params![entry.rel_path],
                |row| row.get(0),
            )
            .optional()
            .map_err(|e| MemoryError::StorageError(e.to_string()))?;

        if let Some(id) = existing_id {
            let digest = content_hash(&bytes);
            let text = String::from_utf8_lossy(&bytes);
            let parsed = parse_markdown(&entry.rel_path, &text);
            let tags_joined = parsed.tags.join(" ");
            tx.execute(
                "UPDATE vault_documents
                 SET title = ?2, tags = ?3, content = ?4,
                     mtime_secs = ?5, mtime_nanos = ?6, file_size = ?7,
                     content_hash = ?8, indexed_at = CURRENT_TIMESTAMP
                 WHERE id = ?1",
                params![
                    id,
                    parsed.title,
                    tags_joined,
                    parsed.content,
                    entry.mtime_secs,
                    entry.mtime_nanos as i64,
                    entry.file_size as i64,
                    digest
                ],
            )
            .map_err(|e| MemoryError::StorageError(e.to_string()))?;
            tx.execute("DELETE FROM vault_fts WHERE rowid = ?1", params![id])
                .map_err(|e| MemoryError::StorageError(e.to_string()))?;
            tx.execute(
                "INSERT INTO vault_fts (rowid, path, title, tags, content)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![
                    id,
                    entry.rel_path,
                    parsed.title,
                    tags_joined,
                    parsed.content
                ],
            )
            .map_err(|e| MemoryError::StorageError(e.to_string()))?;
        } else {
            insert_vault_entry(&tx, &entry, &bytes)?;
        }

        tx.commit()
            .map_err(|e| MemoryError::StorageError(e.to_string()))?;
        Ok(())
    }

    /// Queries the FTS5 index safely with BM25 weighting (`title` > `tags` > `content` > `path`).
    /// Attempts high-precision `AND` matching first and falls back to `OR` when multi-term `AND` yields 0 hits.
    pub fn search_vault(
        &self,
        query: &str,
        folder: Option<&str>,
        limit: usize,
    ) -> Result<Vec<VaultSearchHit>, MemoryError> {
        let terms = sanitize_fts5_terms(query);
        if terms.is_empty() || limit == 0 {
            return Ok(Vec::new());
        }

        let folder_prefix = normalize_folder_prefix(folder)?;
        let conn = self
            .conn
            .lock()
            .map_err(|e| MemoryError::StorageError(e.to_string()))?;

        let and_expr = build_fts5_match_expr(&terms, "AND").unwrap();
        let hits = run_fts_query(&conn, &and_expr, folder_prefix.as_deref(), limit)?;
        if !hits.is_empty() || terms.len() == 1 {
            return Ok(hits);
        }

        let or_expr = build_fts5_match_expr(&terms, "OR").unwrap();
        run_fts_query(&conn, &or_expr, folder_prefix.as_deref(), limit)
    }

    /// Returns the total number of indexed Markdown documents in `vault_documents`.
    pub fn vault_document_count(&self) -> Result<usize, MemoryError> {
        let conn = self
            .conn
            .lock()
            .map_err(|e| MemoryError::StorageError(e.to_string()))?;
        let count: i64 = conn
            .query_row("SELECT COUNT(*) FROM vault_documents", [], |row| row.get(0))
            .map_err(|e| MemoryError::StorageError(e.to_string()))?;
        Ok(count as usize)
    }

    /// Returns the persisted last consolidated turn ID for `session` (`0` if never consolidated).
    pub fn get_consolidation_watermark(&self, session: &str) -> Result<i64, MemoryError> {
        let conn = self
            .conn
            .lock()
            .map_err(|e| MemoryError::StorageError(e.to_string()))?;
        let val: Option<i64> = conn
            .query_row(
                "SELECT last_turn_id FROM consolidation_checkpoints WHERE session_id = ?1",
                params![session],
                |row| row.get(0),
            )
            .optional()
            .map_err(|e| MemoryError::StorageError(e.to_string()))?;
        Ok(val.unwrap_or(0))
    }

    /// Persists the monotonic consolidation turn watermark for `session` across daemon restarts.
    pub fn set_consolidation_watermark(
        &self,
        session: &str,
        last_turn_id: i64,
    ) -> Result<(), MemoryError> {
        let conn = self
            .conn
            .lock()
            .map_err(|e| MemoryError::StorageError(e.to_string()))?;
        conn.execute(
            "INSERT INTO consolidation_checkpoints (session_id, last_turn_id, updated_at)
             VALUES (?1, ?2, CURRENT_TIMESTAMP)
             ON CONFLICT(session_id) DO UPDATE SET
               last_turn_id = MAX(consolidation_checkpoints.last_turn_id, excluded.last_turn_id),
               updated_at = CURRENT_TIMESTAMP",
            params![session, last_turn_id],
        )
        .map_err(|e| MemoryError::StorageError(e.to_string()))?;
        Ok(())
    }

    /// Returns up to `limit` oldest unprocessed conversation turns `(turn_id, ChatMessage)` strictly
    /// newer than `after_id` for `session`, ordered chronologically ascending for lossless forward paging.
    pub fn get_turns_since(
        &self,
        session: &str,
        after_id: i64,
        limit: usize,
    ) -> Result<Vec<(i64, ChatMessage)>, MemoryError> {
        if limit == 0 {
            return Ok(Vec::new());
        }
        let conn = self
            .conn
            .lock()
            .map_err(|e| MemoryError::StorageError(e.to_string()))?;

        let mut stmt = conn
            .prepare(
                "SELECT id, role, content FROM conversation_turns
                 WHERE session_id = ?1 AND id > ?2
                 ORDER BY id ASC LIMIT ?3",
            )
            .map_err(|e| MemoryError::StorageError(e.to_string()))?;

        let rows = stmt
            .query_map(params![session, after_id, limit as i64], |row| {
                let id: i64 = row.get(0)?;
                let role: String = row.get(1)?;
                let content: String = row.get(2)?;
                let msg = match role.as_str() {
                    "user" => ChatMessage::user(content),
                    "assistant" => ChatMessage::assistant(content),
                    "system" => ChatMessage::system(content),
                    _ => ChatMessage::tool(content),
                };
                Ok((id, msg))
            })
            .map_err(|e| MemoryError::StorageError(e.to_string()))?;

        let mut turns = Vec::new();
        for row in rows {
            turns.push(row.map_err(|e| MemoryError::StorageError(e.to_string()))?);
        }
        Ok(turns)
    }

    /// Returns recorded tool execution audit entries `(tool_name, result, security_level, confirmed)`
    /// ordered by insertion ID.
    pub fn list_tool_executions(&self) -> Result<Vec<(String, String, String, bool)>, MemoryError> {
        let conn = self
            .conn
            .lock()
            .map_err(|e| MemoryError::StorageError(e.to_string()))?;

        let mut stmt = conn
            .prepare(
                "SELECT tool_name, result, security_level, confirmed
                 FROM tool_executions
                 ORDER BY id ASC",
            )
            .map_err(|e| MemoryError::StorageError(e.to_string()))?;

        let rows = stmt
            .query_map([], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
            })
            .map_err(|e| MemoryError::StorageError(e.to_string()))?;

        let mut audits = Vec::new();
        for row in rows {
            audits.push(row.map_err(|e| MemoryError::StorageError(e.to_string()))?);
        }
        Ok(audits)
    }
}

fn insert_vault_entry(
    tx: &rusqlite::Transaction<'_>,
    entry: &VaultDiskEntry,
    bytes: &[u8],
) -> Result<(), MemoryError> {
    let digest = content_hash(bytes);
    let text = String::from_utf8_lossy(bytes);
    let parsed = parse_markdown(&entry.rel_path, &text);
    let tags_joined = parsed.tags.join(" ");

    tx.execute(
        "INSERT INTO vault_documents (path, title, tags, content, mtime_secs, mtime_nanos, file_size, content_hash)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        params![
            entry.rel_path,
            parsed.title,
            tags_joined,
            parsed.content,
            entry.mtime_secs,
            entry.mtime_nanos as i64,
            entry.file_size as i64,
            digest
        ],
    )
    .map_err(|e| MemoryError::StorageError(e.to_string()))?;

    let rowid = tx.last_insert_rowid();
    tx.execute(
        "INSERT INTO vault_fts (rowid, path, title, tags, content)
         VALUES (?1, ?2, ?3, ?4, ?5)",
        params![
            rowid,
            entry.rel_path,
            parsed.title,
            tags_joined,
            parsed.content
        ],
    )
    .map_err(|e| MemoryError::StorageError(e.to_string()))?;

    Ok(())
}

fn run_fts_query(
    conn: &Connection,
    match_expr: &str,
    folder_prefix: Option<&str>,
    limit: usize,
) -> Result<Vec<VaultSearchHit>, MemoryError> {
    let mut stmt = conn
        .prepare(
            "SELECT
                d.path,
                d.title,
                d.tags,
                snippet(vault_fts, -1, '[', ']', '...', 24) AS excerpt,
                d.content,
                bm25(vault_fts, 1.0, 4.0, 3.0, 2.0) AS rank
             FROM vault_fts
             JOIN vault_documents d ON d.id = vault_fts.rowid
             WHERE vault_fts MATCH ?1
               AND (?2 IS NULL OR substr(d.path, 1, length(?2)) = ?2)
             ORDER BY rank ASC, d.path ASC
             LIMIT ?3",
        )
        .map_err(|e| MemoryError::StorageError(e.to_string()))?;

    let rows = stmt
        .query_map(params![match_expr, folder_prefix, limit as i64], |row| {
            let path: String = row.get(0)?;
            let title: String = row.get(1)?;
            let tags_raw: String = row.get(2)?;
            let excerpt: String = row.get(3)?;
            let content: String = row.get(4)?;
            let rank: f64 = row.get(5)?;
            let tags: Vec<String> = tags_raw.split_whitespace().map(str::to_string).collect();
            let snippet = if excerpt.trim().is_empty() {
                fallback_snippet(&content, 160)
            } else {
                excerpt.trim().to_string()
            };
            Ok(VaultSearchHit {
                path,
                title,
                tags,
                snippet,
                score: rank,
            })
        })
        .map_err(|e| MemoryError::StorageError(e.to_string()))?;

    let mut hits = Vec::new();
    for row in rows {
        hits.push(row.map_err(|e| MemoryError::StorageError(e.to_string()))?);
    }
    Ok(hits)
}

impl MemoryStore for SqliteMemoryStore {
    fn add_turn(&self, session: &str, role: &str, text: &str) -> Result<i64, MemoryError> {
        let conn = self
            .conn
            .lock()
            .map_err(|e| MemoryError::StorageError(e.to_string()))?;

        conn.execute(
            "INSERT INTO conversation_turns (session_id, role, content) VALUES (?1, ?2, ?3)",
            params![session, role, text],
        )
        .map_err(|e| MemoryError::StorageError(e.to_string()))?;

        Ok(conn.last_insert_rowid())
    }

    fn log_tool(
        &self,
        turn_id: Option<i64>,
        tool: &str,
        args: &str,
        out: &str,
        sec: ToolSecurity,
        confirmed: bool,
    ) -> Result<(), MemoryError> {
        let conn = self
            .conn
            .lock()
            .map_err(|e| MemoryError::StorageError(e.to_string()))?;

        let sec_str = match sec {
            ToolSecurity::Safe => "Safe",
            ToolSecurity::Privileged => "Privileged",
        };

        conn.execute(
            "INSERT INTO tool_executions (turn_id, tool_name, arguments, result, security_level, confirmed)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![turn_id, tool, args, out, sec_str, confirmed],
        )
        .map_err(|e| MemoryError::StorageError(e.to_string()))?;

        Ok(())
    }

    fn get_turns(&self, session: &str, limit: usize) -> Result<Vec<ChatMessage>, MemoryError> {
        let conn = self
            .conn
            .lock()
            .map_err(|e| MemoryError::StorageError(e.to_string()))?;

        let mut stmt = conn
            .prepare(
                "SELECT role, content FROM (
                    SELECT id, role, content FROM conversation_turns
                    WHERE session_id = ?1
                    ORDER BY id DESC LIMIT ?2
                ) ORDER BY id ASC",
            )
            .map_err(|e| MemoryError::StorageError(e.to_string()))?;

        let rows = stmt
            .query_map(params![session, limit as i64], |row| {
                let role: String = row.get(0)?;
                let content: String = row.get(1)?;
                Ok(match role.as_str() {
                    "user" => ChatMessage::user(content),
                    "assistant" => ChatMessage::assistant(content),
                    "system" => ChatMessage::system(content),
                    _ => ChatMessage::tool(content),
                })
            })
            .map_err(|e| MemoryError::StorageError(e.to_string()))?;

        let mut turns = Vec::new();
        for turn in rows {
            turns.push(turn.map_err(|e| MemoryError::StorageError(e.to_string()))?);
        }

        Ok(turns)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_sqlite_memory_store_in_memory_migrations() {
        let store = SqliteMemoryStore::in_memory().expect("In-memory SQLite init failed");
        // Running migrations again should be completely idempotent
        store.run_migrations().expect("Idempotent migration failed");
    }

    #[test]
    fn test_sqlite_memory_store_conversation_turn_persistence() {
        let store = SqliteMemoryStore::in_memory().unwrap();
        let session = "test_session_1";

        let turn1 = store.add_turn(session, "user", "Hola Navi").unwrap();
        assert!(turn1 > 0);
        let turn2 = store
            .add_turn(session, "assistant", "¡Hola! ¿Qué tal?")
            .unwrap();
        assert!(turn2 > turn1);

        let turns = store.get_turns(session, 10).unwrap();
        assert_eq!(turns.len(), 2);
        assert_eq!(turns[0], ChatMessage::user("Hola Navi"));
        assert_eq!(turns[1], ChatMessage::assistant("¡Hola! ¿Qué tal?"));
    }

    #[test]
    fn test_sqlite_memory_store_tool_audit_logging() {
        let store = SqliteMemoryStore::in_memory().unwrap();
        let session = "test_session_2";

        let turn_id = store.add_turn(session, "user", "Reinicia audio").unwrap();
        store
            .log_tool(
                Some(turn_id),
                "systemctl_restart",
                "{\"service\": \"pipewire\"}",
                "Success",
                ToolSecurity::Privileged,
                true,
            )
            .unwrap();

        let conn = store.conn.lock().unwrap();
        let mut stmt = conn
            .prepare("SELECT tool_name, security_level, confirmed FROM tool_executions WHERE turn_id = ?1")
            .unwrap();
        let mut rows = stmt.query(params![turn_id]).unwrap();
        let row = rows.next().unwrap().expect("Row should exist");
        let name: String = row.get(0).unwrap();
        let sec: String = row.get(1).unwrap();
        let conf: bool = row.get(2).unwrap();

        assert_eq!(name, "systemctl_restart");
        assert_eq!(sec, "Privileged");
        assert!(conf);
    }

    #[test]
    fn test_sqlite_memory_store_empty_session_returns_empty() {
        let store = SqliteMemoryStore::in_memory().unwrap();
        let turns = store.get_turns("non_existent_session", 10).unwrap();
        assert!(turns.is_empty());
    }

    #[test]
    fn test_sanitize_fts5_terms_and_match_expr() {
        assert_eq!(
            sanitize_fts5_terms("¿Qué pasó con C++ / Rust? \"unbalanced AND OR NOT *"),
            vec![
                "qué",
                "pasó",
                "con",
                "c",
                "rust",
                "unbalanced",
                "and",
                "or",
                "not"
            ]
        );
        assert!(sanitize_fts5_terms("??? --- ::: ***").is_empty());
        assert_eq!(
            build_fts5_match_expr(&["rust".to_string(), "go".to_string()], "AND"),
            Some("\"rust\"* AND \"go\"".to_string())
        );
    }
}
