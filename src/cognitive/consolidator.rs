use crate::cognitive::error::CognitiveError;
use crate::cognitive::prompt::truncate_to_token_budget;
use crate::cognitive::traits::{ChatMessage, LlmClient};
use crate::memory::{NaviVault, PERSONALITY_REL_PATH, SqliteMemoryStore, strip_yaml_frontmatter};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::{Arc, Mutex as StdMutex};
use tokio::sync::Mutex;

pub const MAX_CONSOLIDATION_TURNS: usize = 24;
pub const MAX_FACTS_PER_SESSION: usize = 5;
pub const MAX_LEARNED_TRAITS: usize = 8;

const CONSOLIDATOR_SYSTEM_PROMPT: &str = "\
You consolidate a completed voice companion session into durable Obsidian vault notes. \
Respond ONLY with a single valid JSON object (no prose outside JSON) matching this schema:\n\
{\n\
  \"daily_summary\": \"1-3 concise sentences summarizing what was worked on or decided\",\n\
  \"facts\": [{\"fact\": \"durable user fact or preference\", \"category\": \"projects|preferences|hardware|facts\"}],\n\
  \"personality_traits\": [\"short optional communication/workflow trait learned from this session (max 120 chars)\"]\n\
}\n\
Rules: keep arrays empty if nothing truly durable emerged; never invent facts; keep daily_summary concise.";

#[derive(Debug, Clone, Deserialize)]
struct ConsolidationFactPayload {
    fact: String,
    #[serde(default)]
    category: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
struct ConsolidationPayload {
    #[serde(default)]
    daily_summary: String,
    #[serde(default)]
    facts: Vec<ConsolidationFactPayload>,
    #[serde(default)]
    personality_traits: Vec<String>,
}

/// Summary of vault updates persisted at the end of a session consolidation pass.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConsolidationResult {
    pub daily_path: Option<String>,
    pub daily_summary: String,
    pub facts_added: usize,
    pub traits_added: usize,
    pub consolidated_up_to_turn_id: i64,
}

/// Extracts the outermost balanced JSON object `{ ... }` from an LLM reply, tolerating
/// optional Markdown code fences or leading/trailing text emitted by small local models.
pub fn extract_json_object(raw: &str) -> Option<&str> {
    let trimmed = raw.trim();
    let start = trimmed.find('{')?;
    let mut depth = 0usize;
    let mut in_string = false;
    let mut escaped = false;

    for (offset, ch) in trimmed[start..].char_indices() {
        if in_string {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_string = false;
            }
            continue;
        }
        match ch {
            '"' => in_string = true,
            '{' => depth += 1,
            '}' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    let end = start + offset + ch.len_utf8();
                    return Some(&trimmed[start..end]);
                }
            }
            _ => {}
        }
    }
    None
}

/// Post-session reflection and consolidation engine updating `02_Daily/`, `01_Memory/`,
/// and bounded `## Learned Context` traits in `00_Identity/Personality.md`.
pub struct SessionConsolidator<L: LlmClient> {
    llm: L,
    vault: Arc<NaviVault>,
    store: Arc<SqliteMemoryStore>,
    max_learned_traits: usize,
    watermarks: StdMutex<HashMap<String, i64>>,
    run_lock: Mutex<()>,
}

impl<L: LlmClient> SessionConsolidator<L> {
    pub fn new(llm: L, vault: Arc<NaviVault>, store: Arc<SqliteMemoryStore>) -> Self {
        Self {
            llm,
            vault,
            store,
            max_learned_traits: MAX_LEARNED_TRAITS,
            watermarks: StdMutex::new(HashMap::new()),
            run_lock: Mutex::new(()),
        }
    }

    pub fn with_max_learned_traits(mut self, max_traits: usize) -> Self {
        self.max_learned_traits = max_traits.max(1);
        self
    }

    pub fn last_consolidated_turn_id(&self, session_id: &str) -> i64 {
        self.watermarks
            .lock()
            .ok()
            .and_then(|map| map.get(session_id).copied())
            .unwrap_or(0)
    }

    /// Consolidates unconsolidated turns for `session_id` into `NaviVault` and refreshes FTS5.
    /// Returns `Ok(None)` when fewer than 2 new turns exist since the previous consolidation.
    pub async fn consolidate_session(
        &self,
        session_id: &str,
    ) -> Result<Option<ConsolidationResult>, CognitiveError> {
        let _guard = self.run_lock.lock().await;

        let watermark = self.last_consolidated_turn_id(session_id);
        let turns = self
            .store
            .get_turns_since(session_id, watermark, MAX_CONSOLIDATION_TURNS)
            .map_err(|e| CognitiveError::InvalidResponse(format!("Memory read failed: {e}")))?;

        if turns.len() < 2 {
            return Ok(None);
        }

        let max_turn_id = turns.last().map(|(id, _)| *id).unwrap_or(watermark);
        let transcript = format_transcript(&turns);
        let current_personality = self
            .vault
            .read_personality()
            .ok()
            .flatten()
            .map(|raw| truncate_to_token_budget(strip_yaml_frontmatter(&raw), 220))
            .unwrap_or_default();

        let user_prompt = format!(
            "Current Personality.md excerpt:\n{current_personality}\n\nRecent session transcript:\n{transcript}"
        );

        let messages = vec![
            ChatMessage::system(CONSOLIDATOR_SYSTEM_PROMPT),
            ChatMessage::user(user_prompt),
        ];

        let reply = self.llm.chat_complete(&messages, &[]).await?;
        let raw_content = reply.content.unwrap_or_default();
        let json_slice = extract_json_object(&raw_content).ok_or_else(|| {
            CognitiveError::InvalidResponse(
                "Consolidator LLM reply did not contain a JSON object".to_string(),
            )
        })?;

        let payload: ConsolidationPayload = serde_json::from_str(json_slice).map_err(|e| {
            CognitiveError::InvalidResponse(format!("Invalid consolidation JSON payload: {e}"))
        })?;

        // Ensure vault directory layout exists without overwriting user edits
        let _ = self.vault.bootstrap();

        // 1. Append concise session summary to 02_Daily/YYYY-MM-DD.md
        let clean_summary = payload.daily_summary.trim().to_string();
        let daily_path = if !clean_summary.is_empty() {
            let rel = self
                .vault
                .append_daily_summary(&clean_summary)
                .map_err(|e| CognitiveError::InvalidResponse(e.to_string()))?;
            let _ = self.store.upsert_vault_file(&self.vault, &rel);
            Some(rel)
        } else {
            None
        };

        // 2. Persist up to MAX_FACTS_PER_SESSION durable facts in 01_Memory/<category>.md
        let mut facts_added = 0usize;
        let tags = vec!["consolidated".to_string()];
        for item in payload.facts.into_iter().take(MAX_FACTS_PER_SESSION) {
            if item.fact.trim().is_empty() {
                continue;
            }
            if let Ok((rel, inserted)) =
                self.vault
                    .remember_fact(&item.fact, item.category.as_deref(), &tags)
            {
                let _ = self.store.upsert_vault_file(&self.vault, &rel);
                if inserted {
                    facts_added += 1;
                }
            }
        }

        // 3. Merge bounded traits into 00_Identity/Personality.md ## Learned Context
        let (pers_rel, traits_added) = self
            .vault
            .merge_learned_traits(&payload.personality_traits, self.max_learned_traits)
            .map_err(|e| CognitiveError::InvalidResponse(e.to_string()))?;
        if traits_added > 0 {
            let _ = self.store.upsert_vault_file(&self.vault, &pers_rel);
        } else if self.vault.root().join(PERSONALITY_REL_PATH).exists() {
            let _ = self
                .store
                .upsert_vault_file(&self.vault, PERSONALITY_REL_PATH);
        }

        if let Ok(mut map) = self.watermarks.lock() {
            map.insert(session_id.to_string(), max_turn_id);
        }

        Ok(Some(ConsolidationResult {
            daily_path,
            daily_summary: clean_summary,
            facts_added,
            traits_added,
            consolidated_up_to_turn_id: max_turn_id,
        }))
    }
}

fn format_transcript(turns: &[(i64, ChatMessage)]) -> String {
    let mut out = String::new();
    for (_, msg) in turns {
        let Some(ref content) = msg.content else {
            continue;
        };
        let clean = content.trim();
        if clean.is_empty() {
            continue;
        }
        let line = format!("{}: {}\n", msg.role, truncate_to_token_budget(clean, 90));
        out.push_str(&line);
    }
    truncate_to_token_budget(&out, 1200)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_extract_json_object_handles_fences_and_nested_braces() {
        let fenced = "Here is the summary:\n```json\n{\"daily_summary\":\"Worked on {Rust}\",\"facts\":[],\"personality_traits\":[]}\n```\n";
        let extracted = extract_json_object(fenced).expect("should extract JSON");
        let parsed: ConsolidationPayload = serde_json::from_str(extracted).unwrap();
        assert_eq!(parsed.daily_summary, "Worked on {Rust}");
    }

    #[test]
    fn test_extract_json_object_returns_none_on_invalid_text() {
        assert_eq!(extract_json_object("No json here"), None);
        assert_eq!(extract_json_object("{unclosed"), None);
    }
}
