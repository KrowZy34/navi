use crate::cognitive::error::CognitiveError;
use crate::cognitive::prompt::{estimate_tokens, truncate_to_token_budget};
use crate::cognitive::traits::{ChatMessage, LlmClient};
use crate::memory::{NaviVault, PERSONALITY_REL_PATH, SqliteMemoryStore, strip_yaml_frontmatter};
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use tokio::sync::Mutex;

pub const MAX_CONSOLIDATION_TURNS: usize = 24;
pub const MAX_BATCHES_PER_RUN: usize = 16;
pub const MAX_TRANSCRIPT_TOKENS: usize = 1200;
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
    pub batches_processed: usize,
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

struct TranscriptBatch {
    text: String,
    first_turn_id: i64,
    last_turn_id: i64,
}

/// Builds a bounded transcript strictly within `max_tokens`, advancing `last_turn_id` ONLY
/// through turns actually included in the LLM payload (never skipping truncated trailing turns).
fn build_bounded_transcript(
    turns: &[(i64, ChatMessage)],
    max_tokens: usize,
) -> Option<TranscriptBatch> {
    if turns.is_empty() {
        return None;
    }

    let first_turn_id = turns[0].0;
    let mut out = String::new();
    let mut last_turn_id = first_turn_id;
    let mut included = 0usize;

    for (id, msg) in turns {
        let Some(ref content) = msg.content else {
            // Still advance across empty/tool-only turns already passed if we have room
            if included == 0 {
                last_turn_id = *id;
            }
            continue;
        };
        let clean = content.trim();
        if clean.is_empty() {
            continue;
        }

        let per_turn_cap = 90.min(max_tokens / 2).max(16);
        let line = format!(
            "{}: {}\n",
            msg.role,
            truncate_to_token_budget(clean, per_turn_cap)
        );
        let candidate_tokens = estimate_tokens(&out) + estimate_tokens(&line);

        if included >= 2 && candidate_tokens > max_tokens {
            break;
        }

        if candidate_tokens > max_tokens {
            let remaining = max_tokens.saturating_sub(estimate_tokens(&out));
            if remaining >= 12 {
                let clipped = truncate_to_token_budget(&line, remaining);
                if !clipped.is_empty() {
                    out.push_str(&clipped);
                    out.push('\n');
                }
            }
            last_turn_id = *id;
            included += 1;
            if included >= 2 {
                break;
            }
            continue;
        }

        out.push_str(&line);
        last_turn_id = *id;
        included += 1;
    }

    if included == 0 {
        return None;
    }

    Some(TranscriptBatch {
        text: out.trim_end().to_string(),
        first_turn_id,
        last_turn_id,
    })
}

/// Post-session reflection and consolidation engine updating `02_Daily/`, `01_Memory/`,
/// and bounded `## Learned Context` traits in `00_Identity/Personality.md`.
///
/// Consolidation watermarks are persisted in SQLite (`consolidation_checkpoints`) so daemon
/// restarts never re-consolidate previously processed turns, and multi-batch sessions drain
/// chronologically without skipping old or truncated turns.
pub struct SessionConsolidator<L: LlmClient> {
    llm: L,
    vault: Arc<NaviVault>,
    store: Arc<SqliteMemoryStore>,
    max_learned_traits: usize,
    max_transcript_tokens: usize,
    run_lock: Mutex<()>,
}

impl<L: LlmClient> SessionConsolidator<L> {
    pub fn new(llm: L, vault: Arc<NaviVault>, store: Arc<SqliteMemoryStore>) -> Self {
        Self {
            llm,
            vault,
            store,
            max_learned_traits: MAX_LEARNED_TRAITS,
            max_transcript_tokens: MAX_TRANSCRIPT_TOKENS,
            run_lock: Mutex::new(()),
        }
    }

    pub fn with_max_learned_traits(mut self, max_traits: usize) -> Self {
        self.max_learned_traits = max_traits.max(1);
        self
    }

    pub fn with_max_transcript_tokens(mut self, max_tokens: usize) -> Self {
        self.max_transcript_tokens = max_tokens.max(64);
        self
    }

    pub fn last_consolidated_turn_id(&self, session_id: &str) -> i64 {
        self.store
            .get_consolidation_watermark(session_id)
            .unwrap_or(0)
    }

    /// Consolidates all pending unconsolidated turns for `session_id` in chronological bounded
    /// batches into `NaviVault` and refreshes FTS5.
    /// Returns `Ok(None)` when fewer than 2 new turns exist since the persisted checkpoint.
    pub async fn consolidate_session(
        &self,
        session_id: &str,
    ) -> Result<Option<ConsolidationResult>, CognitiveError> {
        let _guard = self.run_lock.lock().await;

        let mut total_facts = 0usize;
        let mut total_traits = 0usize;
        let mut batches_processed = 0usize;
        let mut summaries: Vec<String> = Vec::new();
        let mut last_daily_path: Option<String> = None;
        let mut latest_watermark = self
            .store
            .get_consolidation_watermark(session_id)
            .map_err(|e| CognitiveError::InvalidResponse(format!("Checkpoint read failed: {e}")))?;

        for _ in 0..MAX_BATCHES_PER_RUN {
            let turns = self
                .store
                .get_turns_since(session_id, latest_watermark, MAX_CONSOLIDATION_TURNS)
                .map_err(|e| CognitiveError::InvalidResponse(format!("Memory read failed: {e}")))?;

            if turns.len() < 2 {
                break;
            }

            let Some(batch) = build_bounded_transcript(&turns, self.max_transcript_tokens) else {
                break;
            };

            let current_personality = self
                .vault
                .read_personality()
                .ok()
                .flatten()
                .map(|raw| truncate_to_token_budget(strip_yaml_frontmatter(&raw), 220))
                .unwrap_or_default();

            let user_prompt = format!(
                "Current Personality.md excerpt:\n{current_personality}\n\nRecent session transcript:\n{}",
                batch.text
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

            self.vault
                .bootstrap()
                .map_err(|e| CognitiveError::InvalidResponse(e.to_string()))?;

            // 1. Persist up to MAX_FACTS_PER_SESSION durable facts (propagating write failures!)
            let mut batch_facts_added = 0usize;
            let tags = vec!["consolidated".to_string()];
            for item in payload.facts.into_iter().take(MAX_FACTS_PER_SESSION) {
                if item.fact.trim().is_empty() {
                    continue;
                }
                let (rel, inserted) = self
                    .vault
                    .remember_fact(&item.fact, item.category.as_deref(), &tags)
                    .map_err(|e| CognitiveError::InvalidResponse(e.to_string()))?;
                let _ = self.store.upsert_vault_file(&self.vault, &rel);
                if inserted {
                    batch_facts_added += 1;
                }
            }

            // 2. Merge bounded traits into 00_Identity/Personality.md ## Learned Context
            let (pers_rel, batch_traits_added) = self
                .vault
                .merge_learned_traits(&payload.personality_traits, self.max_learned_traits)
                .map_err(|e| CognitiveError::InvalidResponse(e.to_string()))?;
            if batch_traits_added > 0 {
                let _ = self.store.upsert_vault_file(&self.vault, &pers_rel);
            } else if self.vault.root().join(PERSONALITY_REL_PATH).exists() {
                let _ = self
                    .store
                    .upsert_vault_file(&self.vault, PERSONALITY_REL_PATH);
            }

            // 3. Append idempotent daily summary tagged with exact turn range so retries never duplicate
            let clean_summary = payload.daily_summary.trim().to_string();
            if !clean_summary.is_empty() {
                let batch_marker = format!(
                    "{session_id}:{}..={}",
                    batch.first_turn_id, batch.last_turn_id
                );
                let (rel, _) = self
                    .vault
                    .append_daily_summary_with_marker(&clean_summary, Some(&batch_marker))
                    .map_err(|e| CognitiveError::InvalidResponse(e.to_string()))?;
                let _ = self.store.upsert_vault_file(&self.vault, &rel);
                last_daily_path = Some(rel);
                summaries.push(clean_summary);
            }

            // 4. Advance persisted SQLite checkpoint ONLY after all vault writes for this batch succeed
            self.store
                .set_consolidation_watermark(session_id, batch.last_turn_id)
                .map_err(|e| {
                    CognitiveError::InvalidResponse(format!("Checkpoint write failed: {e}"))
                })?;

            latest_watermark = batch.last_turn_id;
            total_facts += batch_facts_added;
            total_traits += batch_traits_added;
            batches_processed += 1;
        }

        if batches_processed == 0 {
            return Ok(None);
        }

        Ok(Some(ConsolidationResult {
            daily_path: last_daily_path,
            daily_summary: summaries.join(" "),
            facts_added: total_facts,
            traits_added: total_traits,
            batches_processed,
            consolidated_up_to_turn_id: latest_watermark,
        }))
    }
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
