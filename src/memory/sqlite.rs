use crate::cognitive::traits::ChatMessage;
use crate::memory::error::MemoryError;
use crate::memory::traits::MemoryStore;
use crate::tools::traits::ToolSecurity;
use rusqlite::{Connection, params};
use std::sync::Mutex;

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
            ",
        )
        .map_err(|e| MemoryError::MigrationError(e.to_string()))?;

        Ok(())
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

        // Verify record in tool_executions table directly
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
}
