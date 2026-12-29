use crate::cognitive::engine::DEFAULT_NAVI_SYSTEM_PROMPT;
use crate::memory::{NaviVault, PERSONALITY_REL_PATH, SqliteMemoryStore, strip_yaml_frontmatter};
use std::sync::Arc;

/// Token ceiling policy keeping injected system prompts compact within `num_ctx = 4096`
/// on 4 GB VRAM hardware (leaving generous headroom for tool schemas, dialogue history, and output).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PromptBudget {
    /// Hard total ceiling for the entire composed system prompt.
    pub total_max_tokens: usize,
    /// Maximum token allocation for `00_Identity/Personality.md` (~150–300 tokens target).
    pub personality_max_tokens: usize,
    /// Maximum token allocation for top-K FTS5 context snippets.
    pub context_max_tokens: usize,
}

impl Default for PromptBudget {
    fn default() -> Self {
        Self {
            total_max_tokens: 900,
            personality_max_tokens: 300,
            context_max_tokens: 450,
        }
    }
}

impl PromptBudget {
    /// Derives a safe prompt budget bounded to at most 25% of `num_ctx` (capped at default ceilings).
    pub fn for_num_ctx(num_ctx: u32) -> Self {
        let total = ((num_ctx as usize) / 4).clamp(160, 900);
        let personality = (total / 3).min(300);
        let context = (total / 2).min(450);
        Self {
            total_max_tokens: total,
            personality_max_tokens: personality,
            context_max_tokens: context,
        }
    }
}

/// Weighted character cost in 1/7-token units providing a conservative upper bound across
/// Latin, Spanish, CJK, and emoji scripts without pulling in a heavy BPE tokenizer crate.
fn char_token_units(ch: char) -> usize {
    let cp = ch as u32;
    if cp <= 0x024F {
        2 // ASCII + Latin Extended (English, Spanish áéíóúñü¿¡): ~3.5 chars/token
    } else if cp <= 0xFFFF {
        10 // CJK, Cyrillic, Arabic, BMP symbols: ~1.43 tokens/char upper bound
    } else {
        21 // Astral plane / emoji (U+10000+): 3.0 tokens/char upper bound
    }
}

/// Conservative zero-dependency multilingual token estimator (upper-bounded for ASCII, Spanish,
/// CJK, and emoji) so hard ceilings never crowd out `num_ctx = 4096`.
pub fn estimate_tokens(text: &str) -> usize {
    let units: usize = text.chars().map(char_token_units).sum();
    units.div_ceil(7)
}

/// Truncates `text` cleanly on Unicode word/character boundaries so `estimate_tokens(&result) <= max_tokens`.
pub fn truncate_to_token_budget(text: &str, max_tokens: usize) -> String {
    let trimmed = text.trim();
    if max_tokens == 0 || trimmed.is_empty() {
        return String::new();
    }
    if estimate_tokens(trimmed) <= max_tokens {
        return trimmed.to_string();
    }

    // `units.div_ceil(7) <= max_tokens` holds iff `units <= max_tokens * 7`.
    let max_units = max_tokens.saturating_mul(7);
    let ellipsis_units = char_token_units('…');
    let use_ellipsis = max_units > ellipsis_units.saturating_add(7);
    let target_units = if use_ellipsis {
        max_units.saturating_sub(ellipsis_units)
    } else {
        max_units
    };

    let mut used_units = 0usize;
    let mut byte_idx = 0usize;
    for (idx, ch) in trimmed.char_indices() {
        let cost = char_token_units(ch);
        if used_units.saturating_add(cost) > target_units {
            break;
        }
        used_units += cost;
        byte_idx = idx + ch.len_utf8();
    }

    let slice = &trimmed[..byte_idx];
    if !use_ellipsis {
        return slice.trim_end().to_string();
    }

    // Prefer snapping back to the last whitespace boundary if it keeps >= 60% of the slice
    let snapped = match slice.rfind(char::is_whitespace) {
        Some(ws) if ws >= (slice.len() * 3) / 5 => slice[..ws].trim_end(),
        _ => slice.trim_end(),
    };

    let mut out = format!("{snapped}…");
    while estimate_tokens(&out) > max_tokens && out.chars().count() > 1 {
        let next_len = out.chars().count().saturating_sub(2);
        let prefix: String = out.chars().take(next_len).collect();
        out = format!("{}…", prefix.trim_end());
    }
    if estimate_tokens(&out) > max_tokens {
        String::new()
    } else {
        out
    }
}

/// Dynamic system prompt composer invoked before every LLM turn.
pub trait PromptProvider: Send + Sync {
    fn build_system_prompt(&self, user_input: &str) -> String;
}

/// Static fallback provider preserving backwards-compatible fixed-prompt behavior in isolated tests.
#[derive(Debug, Clone)]
pub struct StaticPromptProvider {
    base_prompt: String,
}

impl Default for StaticPromptProvider {
    fn default() -> Self {
        Self::new(DEFAULT_NAVI_SYSTEM_PROMPT)
    }
}

impl StaticPromptProvider {
    pub fn new(base_prompt: impl Into<String>) -> Self {
        Self {
            base_prompt: base_prompt.into(),
        }
    }
}

impl PromptProvider for StaticPromptProvider {
    fn build_system_prompt(&self, _user_input: &str) -> String {
        self.base_prompt.clone()
    }
}

/// Dynamic companion prompt provider composing `[base rules + Personality.md + top-K FTS5 snippets]`
/// strictly within `PromptBudget`.
pub struct VaultPromptProvider {
    base_prompt: String,
    vault: Arc<NaviVault>,
    store: Arc<SqliteMemoryStore>,
    budget: PromptBudget,
    fts_result_limit: usize,
}

impl VaultPromptProvider {
    pub fn new(
        vault: Arc<NaviVault>,
        store: Arc<SqliteMemoryStore>,
        budget: PromptBudget,
        fts_result_limit: usize,
    ) -> Self {
        Self {
            base_prompt: DEFAULT_NAVI_SYSTEM_PROMPT.to_string(),
            vault,
            store,
            budget,
            fts_result_limit: fts_result_limit.max(1),
        }
    }

    pub fn with_base_prompt(mut self, base_prompt: impl Into<String>) -> Self {
        self.base_prompt = base_prompt.into();
        self
    }

    pub fn budget(&self) -> PromptBudget {
        self.budget
    }
}

impl PromptProvider for VaultPromptProvider {
    fn build_system_prompt(&self, user_input: &str) -> String {
        let mut prompt = truncate_to_token_budget(&self.base_prompt, self.budget.total_max_tokens);
        let mut used = estimate_tokens(&prompt);

        if used >= self.budget.total_max_tokens {
            return prompt;
        }

        // 1. Live Personality layer (~150-300 tokens), re-read dynamically so Obsidian edits apply immediately
        if let Ok(Some(raw_personality)) = self.vault.read_personality() {
            let body = strip_yaml_frontmatter(&raw_personality);
            if !body.is_empty() {
                let header = "\n\n[Personalidad viva (NaviVault)]\n";
                let header_tokens = estimate_tokens(header);
                let remaining = self.budget.total_max_tokens.saturating_sub(used);
                let allowed = self
                    .budget
                    .personality_max_tokens
                    .min(remaining.saturating_sub(header_tokens));

                if allowed >= 16 {
                    let compact_personality = truncate_to_token_budget(body, allowed);
                    if !compact_personality.is_empty() {
                        prompt.push_str(header);
                        prompt.push_str(&compact_personality);
                        used = estimate_tokens(&prompt);
                    }
                }
            }
        }

        // 2. Top-K FTS5 context snippets (incremental sync picks up manual Obsidian edits in <1 ms)
        let remaining_total = self.budget.total_max_tokens.saturating_sub(used);
        if remaining_total < 24 || user_input.trim().is_empty() {
            return truncate_to_token_budget(&prompt, self.budget.total_max_tokens);
        }

        let _ = self.store.sync_vault(&self.vault);
        let fetch_limit = self.fts_result_limit.saturating_add(1);
        let Ok(hits) = self.store.search_vault(user_input, None, fetch_limit) else {
            return truncate_to_token_budget(&prompt, self.budget.total_max_tokens);
        };

        let context_hits: Vec<_> = hits
            .into_iter()
            .filter(|h| h.path != PERSONALITY_REL_PATH)
            .take(self.fts_result_limit)
            .collect();

        if context_hits.is_empty() {
            return truncate_to_token_budget(&prompt, self.budget.total_max_tokens);
        }

        let ctx_header = "\n\n[Contexto relevante de NaviVault]\n";
        let ctx_budget = self
            .budget
            .context_max_tokens
            .min(self.budget.total_max_tokens.saturating_sub(used));
        let mut ctx_block = String::new();

        for hit in context_hits {
            let clean_snippet: String =
                hit.snippet.split_whitespace().collect::<Vec<_>>().join(" ");
            let line = format!("- [{}] {}: {}\n", hit.path, hit.title, clean_snippet);
            let candidate_ctx_tokens =
                estimate_tokens(ctx_header) + estimate_tokens(&ctx_block) + estimate_tokens(&line);
            let candidate_total = estimate_tokens(&prompt) + candidate_ctx_tokens;

            if candidate_ctx_tokens <= ctx_budget && candidate_total <= self.budget.total_max_tokens
            {
                ctx_block.push_str(&line);
            } else {
                // Fit one final truncated snippet if meaningful budget remains
                let avail_ctx = ctx_budget
                    .saturating_sub(estimate_tokens(ctx_header) + estimate_tokens(&ctx_block));
                let avail_total = self.budget.total_max_tokens.saturating_sub(
                    estimate_tokens(&prompt)
                        + estimate_tokens(ctx_header)
                        + estimate_tokens(&ctx_block),
                );
                let avail = avail_ctx.min(avail_total);
                if avail >= 16 {
                    let clipped = truncate_to_token_budget(&line, avail);
                    if !clipped.is_empty() {
                        ctx_block.push_str(&clipped);
                        ctx_block.push('\n');
                    }
                }
                break;
            }
        }

        if !ctx_block.is_empty() {
            prompt.push_str(ctx_header);
            prompt.push_str(ctx_block.trim_end());
        }

        // Final hard ceiling enforcement guarantee
        if estimate_tokens(&prompt) > self.budget.total_max_tokens {
            truncate_to_token_budget(&prompt, self.budget.total_max_tokens)
        } else {
            prompt
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_estimate_tokens_and_truncation_enforce_hard_ceiling_including_cjk_and_emoji() {
        assert_eq!(estimate_tokens(""), 0);
        let long = "Configuración avanzada de Nobara Linux 44 con Niri y PipeWire ".repeat(80);
        for ceiling in [20, 80, 300, 900] {
            let clipped = truncate_to_token_budget(&long, ceiling);
            assert!(
                estimate_tokens(&clipped) <= ceiling,
                "truncated prompt exceeded ceiling {ceiling}: {}",
                estimate_tokens(&clipped)
            );
            assert!(!clipped.is_empty());
        }

        // CJK + emoji must be conservatively upper-bounded so 3,000 chars never pass a 900-token cap
        let cjk_emoji = "漢字🙂".repeat(1000);
        assert!(estimate_tokens(&cjk_emoji) > 900);
        let clipped_cjk = truncate_to_token_budget(&cjk_emoji, 900);
        assert!(estimate_tokens(&clipped_cjk) <= 900);
        assert!(clipped_cjk.chars().count() < 1000);
    }

    #[test]
    fn test_prompt_budget_for_num_ctx_scales_safely() {
        let b4096 = PromptBudget::for_num_ctx(4096);
        assert_eq!(b4096.total_max_tokens, 900);
        assert_eq!(b4096.personality_max_tokens, 300);

        let b1024 = PromptBudget::for_num_ctx(1024);
        assert_eq!(b1024.total_max_tokens, 256);
        assert!(b1024.personality_max_tokens <= 256);
    }
}
