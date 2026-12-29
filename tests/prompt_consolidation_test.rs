use navi::cognitive::{
    ChatMessage, CognitiveEngine, DEFAULT_NAVI_SYSTEM_PROMPT, MockLlmClient, PromptBudget,
    PromptProvider, SessionConsolidator, VaultPromptProvider, estimate_tokens,
};
use navi::memory::{MemoryStore, NaviVault, PERSONALITY_REL_PATH, SqliteMemoryStore};
use navi::tools::policy::{PolicyEngine, PolicyLevel};
use navi::tools::registry::{LiveToolRegistry, MockToolRegistry};
use navi::tools::traits::{ToolRegistry, ToolSecurity};
use std::path::PathBuf;
use std::sync::Arc;

fn fresh_temp_vault(label: &str) -> PathBuf {
    let pid = std::process::id();
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .subsec_nanos();
    let dir = std::env::temp_dir().join(format!("navi_prompt_{label}_{pid}_{nanos}"));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

#[test]
fn test_vault_prompt_provider_composes_personality_and_fts_and_reflects_manual_edits() {
    let root = fresh_temp_vault("compose");
    let vault = Arc::new(NaviVault::new(&root));
    vault.bootstrap().unwrap();
    vault
        .remember_fact(
            "HP Victus 15 runs Nobara 44 with RTX 3050 4 GB VRAM ceiling",
            Some("hardware"),
            &["gpu".to_string()],
        )
        .unwrap();

    let store = Arc::new(SqliteMemoryStore::in_memory().unwrap());
    store.sync_vault(&vault).unwrap();

    let provider = VaultPromptProvider::new(
        Arc::clone(&vault),
        Arc::clone(&store),
        PromptBudget::for_num_ctx(4096),
        5,
    );

    let prompt = provider.build_system_prompt("cuánta VRAM tiene mi RTX 3050 en Nobara?");
    assert!(prompt.contains(DEFAULT_NAVI_SYSTEM_PROMPT));
    assert!(prompt.contains("[Personalidad viva (NaviVault)]"));
    assert!(prompt.contains("Core Traits"));
    assert!(prompt.contains("[Contexto relevante de NaviVault]"));
    assert!(prompt.contains("01_Memory/hardware.md"));
    // Personality.md must NEVER be duplicated inside retrieved FTS context bullets
    assert!(!prompt.contains(&format!("- [{PERSONALITY_REL_PATH}]")));
    assert!(estimate_tokens(&prompt) <= 900);

    // Manual user edit to Personality.md in Obsidian takes effect on the very next turn!
    std::fs::write(
        root.join(PERSONALITY_REL_PATH),
        "---\ntitle: Custom\n---\n\n# Custom\nAlways prefer direct Rioplatense tone.\n",
    )
    .unwrap();
    let updated = provider.build_system_prompt("hola");
    assert!(updated.contains("Always prefer direct Rioplatense tone."));
    assert!(!updated.contains("title: Custom")); // frontmatter stripped

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn test_vault_prompt_provider_enforces_strict_token_budget_on_oversized_vault() {
    let root = fresh_temp_vault("budget");
    let vault = Arc::new(NaviVault::new(&root));
    vault.bootstrap().unwrap();

    // Write a massive 25 KB Personality.md and 10 massive notes matching "rust"
    let giant_personality = format!(
        "---\ntitle: Huge\n---\n\n# Huge Personality\n{}",
        "Prefer concise Rust architecture without speculative abstractions. ".repeat(400)
    );
    std::fs::write(root.join(PERSONALITY_REL_PATH), giant_personality).unwrap();

    for i in 0..10 {
        let body = format!(
            "---\ntitle: Rust Deep Dive {i}\ntags: [rust]\n---\n\n{}",
            "Rust async tokio pipewire audio zero-allocation ring buffer architecture. ".repeat(60)
        );
        std::fs::write(root.join(format!("03_Notes/rust-{i}.md")), body).unwrap();
    }

    let store = Arc::new(SqliteMemoryStore::in_memory().unwrap());
    store.sync_vault(&vault).unwrap();

    // Standard 4096 num_ctx ceiling (<= 900 tokens)
    let budget_4k = PromptBudget::for_num_ctx(4096);
    let provider_4k =
        VaultPromptProvider::new(Arc::clone(&vault), Arc::clone(&store), budget_4k, 10);
    let prompt_4k = provider_4k.build_system_prompt("rust pipewire audio");
    assert!(
        estimate_tokens(&prompt_4k) <= budget_4k.total_max_tokens,
        "4k prompt exceeded ceiling: {} > {}",
        estimate_tokens(&prompt_4k),
        budget_4k.total_max_tokens
    );

    // Tight 200-token ceiling still holds strictly
    let tight = PromptBudget {
        total_max_tokens: 200,
        personality_max_tokens: 80,
        context_max_tokens: 80,
    };
    let provider_tight = VaultPromptProvider::new(Arc::clone(&vault), Arc::clone(&store), tight, 5);
    let prompt_tight = provider_tight.build_system_prompt("rust pipewire audio");
    assert!(
        estimate_tokens(&prompt_tight) <= 200,
        "tight prompt exceeded 200 tokens: {}",
        estimate_tokens(&prompt_tight)
    );

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn test_vault_prompt_provider_graceful_fallback_when_vault_missing_or_empty() {
    let missing_root = fresh_temp_vault("missing");
    let vault = Arc::new(NaviVault::new(&missing_root));
    let store = Arc::new(SqliteMemoryStore::in_memory().unwrap());

    let provider = VaultPromptProvider::new(
        Arc::clone(&vault),
        Arc::clone(&store),
        PromptBudget::default(),
        5,
    );
    let fallback_prompt = provider.build_system_prompt("hola navi");
    assert_eq!(fallback_prompt, DEFAULT_NAVI_SYSTEM_PROMPT);

    // Empty Personality.md (frontmatter only) also falls back cleanly without empty section headers
    vault.bootstrap().unwrap();
    std::fs::write(
        missing_root.join(PERSONALITY_REL_PATH),
        "---\ntitle: Empty\n---\n\n   \n",
    )
    .unwrap();
    let empty_pers = provider.build_system_prompt("hola");
    assert_eq!(empty_pers, DEFAULT_NAVI_SYSTEM_PROMPT);

    let _ = std::fs::remove_dir_all(&missing_root);
}

#[tokio::test]
async fn test_cognitive_engine_injects_dynamic_vault_prompt_into_llm_requests() {
    let root = fresh_temp_vault("engine");
    let vault = Arc::new(NaviVault::new(&root));
    vault.bootstrap().unwrap();
    vault
        .remember_fact(
            "Project Navi uses Niri 26.04 and Kitty remote sockets",
            Some("projects"),
            &[],
        )
        .unwrap();
    let store = Arc::new(SqliteMemoryStore::in_memory().unwrap());
    store.sync_vault(&vault).unwrap();

    let provider: Arc<dyn PromptProvider> = Arc::new(VaultPromptProvider::new(
        vault,
        store,
        PromptBudget::for_num_ctx(4096),
        5,
    ));

    let mock_llm = MockLlmClient::with_default_response("Usás Niri 26.04 con Kitty.");
    let engine =
        CognitiveEngine::new(mock_llm, MockToolRegistry::new()).with_prompt_provider(provider);

    let reply = engine
        .process(&[], "qué compositor uso en Navi?")
        .await
        .unwrap();
    assert_eq!(reply, "Usás Niri 26.04 con Kitty.");

    let reqs = engine.llm().recorded_requests();
    assert_eq!(reqs.len(), 1);
    let sys = reqs[0][0].content.as_deref().unwrap();
    assert!(sys.contains("[Personalidad viva (NaviVault)]"));
    assert!(sys.contains("01_Memory/projects.md"));

    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn test_session_consolidator_updates_daily_memory_and_bounded_personality_preserving_user_sections()
 {
    let root = fresh_temp_vault("consolidate");
    let vault = Arc::new(NaviVault::new(&root));
    vault.bootstrap().unwrap();

    // User adds a custom section AFTER `## Learned Context` to ensure we preserve both sides!
    let custom_personality = "\
---
title: Navi Personality Profile
tags: [identity, personality]
---

# Navi — Living Personality Profile

## Core Traits
- User custom trait kept intact.

## Learned Context
- No consolidated session traits recorded yet.

## User Non-Negotiables
- Never run destructive commands without confirmation.
";
    std::fs::write(root.join(PERSONALITY_REL_PATH), custom_personality).unwrap();

    let store = Arc::new(SqliteMemoryStore::in_memory().unwrap());
    store.sync_vault(&vault).unwrap();

    let sid = "live_test_session";
    store
        .add_turn(sid, "user", "Trabajemos en el indexador FTS5 de NaviVault")
        .unwrap();
    store
        .add_turn(
            sid,
            "assistant",
            "Listo, armamos el esquema FTS5 con unicode61 para tildes.",
        )
        .unwrap();

    let fenced_json = r#"Here is the consolidation:
```json
{
  "daily_summary": "Implemented SQLite FTS5 indexing for NaviVault with Spanish diacritic folding.",
  "facts": [
    { "fact": "NaviVault uses unicode61 remove_diacritics 2 in SQLite FTS5", "category": "projects" }
  ],
  "personality_traits": [
    "Prefers zero-dependency Rust solutions over heavy crates.",
    "Appreciates concise technical verification summaries."
  ]
}
```"#;

    let llm = MockLlmClient::new(vec![Ok(ChatMessage::assistant(fenced_json))]);
    let consolidator = Arc::new(
        SessionConsolidator::new(llm, Arc::clone(&vault), Arc::clone(&store))
            .with_max_learned_traits(3),
    );

    // 1. First consolidation writes daily log, memory fact, bounded traits, and refreshes FTS5
    let res = consolidator
        .consolidate_session(sid)
        .await
        .unwrap()
        .expect("should produce consolidation result");
    let daily_rel = res.daily_path.as_ref().expect("daily_path expected");
    assert!(daily_rel.starts_with("02_Daily/"));
    assert_eq!(res.facts_added, 1);
    assert_eq!(res.traits_added, 2);

    let daily_text = std::fs::read_to_string(root.join(daily_rel)).unwrap();
    assert!(daily_text.contains("Implemented SQLite FTS5 indexing"));

    let pers_text = vault.read_personality().unwrap().unwrap();
    assert!(pers_text.contains("User custom trait kept intact."));
    assert!(pers_text.contains("## User Non-Negotiables"));
    assert!(pers_text.contains("Never run destructive commands without confirmation."));
    assert!(!pers_text.contains("No consolidated session traits recorded yet."));
    assert!(pers_text.contains("- Prefers zero-dependency Rust solutions over heavy crates."));
    assert!(pers_text.contains("- Appreciates concise technical verification summaries."));

    // Newly consolidated daily log + memory fact are immediately indexed in FTS5!
    assert!(
        !store
            .search_vault("unicode61", Some("01_Memory"), 5)
            .unwrap()
            .is_empty()
    );
    assert!(
        !store
            .search_vault("diacritic", Some("02_Daily"), 5)
            .unwrap()
            .is_empty()
    );

    // 2. Calling consolidate again with no new turns is a clean no-op (`Ok(None)`)
    assert!(
        consolidator
            .consolidate_session(sid)
            .await
            .unwrap()
            .is_none()
    );

    // 3. Enforce max_learned_traits = 3 cap when 2 more traits arrive in a second session
    store
        .add_turn(sid, "user", "Sigamos con el PromptProvider")
        .unwrap();
    store
        .add_turn(
            sid,
            "assistant",
            "Agregamos presupuesto estricto de tokens.",
        )
        .unwrap();
    let second_json = r#"{
        "daily_summary": "Added token-budgeted PromptProvider.",
        "facts": [],
        "personality_traits": [
            "Enforces strict 4 GB VRAM context budgets.",
            "Verifies every change with focused automated tests."
        ]
    }"#;
    let llm2 = MockLlmClient::new(vec![Ok(ChatMessage::assistant(second_json))]);
    let consolidator2 = SessionConsolidator::new(llm2, Arc::clone(&vault), Arc::clone(&store))
        .with_max_learned_traits(3);
    let res2 = consolidator2
        .consolidate_session(sid)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(res2.traits_added, 2);

    let pers_capped = vault.read_personality().unwrap().unwrap();
    let learned_bullets: Vec<_> = pers_capped
        .lines()
        .skip_while(|l| l.trim() != "## Learned Context")
        .skip(1)
        .take_while(|l| !l.trim_start().starts_with("## "))
        .filter(|l| l.trim_start().starts_with("- "))
        .collect();
    assert_eq!(learned_bullets.len(), 3);
    assert!(pers_capped.contains("## User Non-Negotiables"));

    // Both session summaries are preserved in 02_Daily/YYYY-MM-DD.md
    let daily_both = std::fs::read_to_string(root.join(daily_rel)).unwrap();
    assert!(daily_both.contains("Implemented SQLite FTS5 indexing"));
    assert!(daily_both.contains("Added token-budgeted PromptProvider."));

    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn test_consolidate_session_tool_wiring_and_malformed_llm_safety() {
    let root = fresh_temp_vault("tool");
    let vault = Arc::new(NaviVault::new(&root));
    vault.bootstrap().unwrap();
    let original_personality = vault.read_personality().unwrap().unwrap();

    let store = Arc::new(SqliteMemoryStore::in_memory().unwrap());
    let sid = "tool_session";
    store.add_turn(sid, "user", "Hola").unwrap();
    store
        .add_turn(sid, "assistant", "Hola, cómo estás?")
        .unwrap();

    // Malformed LLM reply must error cleanly and leave Personality.md untouched
    let bad_llm = MockLlmClient::new(vec![Ok(ChatMessage::assistant("not valid json at all"))]);
    let bad_consolidator = Arc::new(SessionConsolidator::new(
        bad_llm,
        Arc::clone(&vault),
        Arc::clone(&store),
    ));

    let policy = PolicyEngine::default();
    assert_eq!(
        policy.evaluate("consolidate_session", "{}").level,
        PolicyLevel::Level1Reversible
    );

    let mut reg = LiveToolRegistry::new().with_policy(policy);
    reg.register_session_consolidator(bad_consolidator, sid);
    assert_eq!(
        reg.classify("consolidate_session", "{}"),
        ToolSecurity::Safe
    );
    let err = reg.execute("consolidate_session", "{}").await.unwrap_err();
    assert!(err.contains("No se pudo consolidar"));
    assert_eq!(
        vault.read_personality().unwrap().unwrap(),
        original_personality
    );

    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn test_consolidation_checkpoint_persists_across_restarts_and_drains_26_turns_chronologically()
 {
    let root = fresh_temp_vault("persist_batches");
    let vault = Arc::new(NaviVault::new(&root));
    vault.bootstrap().unwrap();

    let db_path = root.join("memory.db");
    let db_str = db_path.to_string_lossy().to_string();
    let store = Arc::new(SqliteMemoryStore::new(&db_str).unwrap());
    let sid = "daemon_session_active";

    // Seed 26 short turns (> MAX_CONSOLIDATION_TURNS = 24) to verify forward chronological paging
    for i in 1..=26 {
        let role = if i % 2 == 1 { "user" } else { "assistant" };
        store
            .add_turn(sid, role, &format!("Turn marker T{i:02}"))
            .unwrap();
    }

    let llm = MockLlmClient::new(vec![
        Ok(ChatMessage::assistant(
            r#"{"daily_summary":"Batch 1 summary.","facts":[],"personality_traits":[]}"#,
        )),
        Ok(ChatMessage::assistant(
            r#"{"daily_summary":"Batch 2 summary.","facts":[],"personality_traits":[]}"#,
        )),
    ]);
    let consolidator = SessionConsolidator::new(llm, Arc::clone(&vault), Arc::clone(&store));

    let res = consolidator
        .consolidate_session(sid)
        .await
        .unwrap()
        .expect("should drain 26 turns in 2 chronological batches");
    assert_eq!(res.batches_processed, 2);
    assert_eq!(res.consolidated_up_to_turn_id, 26);

    let daily_rel = res.daily_path.unwrap();
    let daily_text = std::fs::read_to_string(root.join(&daily_rel)).unwrap();
    assert!(daily_text.contains("Batch 1 summary."));
    assert!(daily_text.contains("Batch 2 summary."));

    // Reopen SQLite + reconstruct a brand-new SessionConsolidator (simulating daemon restart)
    let reopened_store = Arc::new(SqliteMemoryStore::new(&db_str).unwrap());
    assert_eq!(reopened_store.get_consolidation_watermark(sid).unwrap(), 26);
    let restarted_llm = MockLlmClient::with_default_response(
        r#"{"daily_summary":"DUPLICATE MUST NOT RUN","facts":[],"personality_traits":[]}"#,
    );
    let restarted_consolidator =
        SessionConsolidator::new(restarted_llm, Arc::clone(&vault), reopened_store);

    assert!(
        restarted_consolidator
            .consolidate_session(sid)
            .await
            .unwrap()
            .is_none()
    );
    let daily_after_restart = std::fs::read_to_string(root.join(&daily_rel)).unwrap();
    assert!(!daily_after_restart.contains("DUPLICATE MUST NOT RUN"));

    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn test_truncation_safe_batch_watermark_and_idempotent_retry_on_write_failure() {
    let root = fresh_temp_vault("trunc_retry");
    let vault = Arc::new(NaviVault::new(&root));
    vault.bootstrap().unwrap();
    let store = Arc::new(SqliteMemoryStore::in_memory().unwrap());
    let sid = "trunc_session";

    // 6 long turns under a tight 110-token transcript budget MUST split across multiple batches
    // without advancing watermark past turns the LLM never saw!
    for i in 1..=6 {
        let role = if i % 2 == 1 { "user" } else { "assistant" };
        let body = format!(
            "Turn {i} detailed architecture discussion about PipeWire, Niri, and SQLite FTS5. "
        )
        .repeat(6);
        store.add_turn(sid, role, &body).unwrap();
    }

    let llm = MockLlmClient::new(vec![
        Ok(ChatMessage::assistant(
            r#"{"daily_summary":"Part A.","facts":[],"personality_traits":[]}"#,
        )),
        Ok(ChatMessage::assistant(
            r#"{"daily_summary":"Part B.","facts":[],"personality_traits":[]}"#,
        )),
        Ok(ChatMessage::assistant(
            r#"{"daily_summary":"Part C.","facts":[],"personality_traits":[]}"#,
        )),
    ]);
    let consolidator = SessionConsolidator::new(llm, Arc::clone(&vault), Arc::clone(&store))
        .with_max_transcript_tokens(110);
    let res = consolidator
        .consolidate_session(sid)
        .await
        .unwrap()
        .expect("should process multiple bounded batches");
    assert!(res.batches_processed >= 2);
    assert_eq!(res.consolidated_up_to_turn_id, 6);

    // Verify daily summary marker deduplication makes retries 100% idempotent
    let (p1, appended1) = vault
        .append_daily_summary_with_marker("Retry safe summary.", Some("retry_session:1..=2"))
        .unwrap();
    let (p2, appended2) = vault
        .append_daily_summary_with_marker("Rephrased on retry.", Some("retry_session:1..=2"))
        .unwrap();
    assert_eq!(p1, p2);
    assert!(appended1);
    assert!(!appended2);

    // Inject a fact-write failure (`01_Memory/blocked.md` as directory) -> MUST error without
    // advancing checkpoint or appending daily summary!
    let sid_fail = "fail_session";
    store
        .add_turn(sid_fail, "user", "Remember blocked fact")
        .unwrap();
    store
        .add_turn(sid_fail, "assistant", "Will try to save it")
        .unwrap();
    std::fs::create_dir_all(root.join("01_Memory/blocked.md")).unwrap();

    let fail_llm = MockLlmClient::new(vec![Ok(ChatMessage::assistant(
        r#"{"daily_summary":"Should not persist on failure.","facts":[{"fact":"Must not drop","category":"blocked"}],"personality_traits":[]}"#,
    ))]);
    let fail_consolidator =
        SessionConsolidator::new(fail_llm, Arc::clone(&vault), Arc::clone(&store));
    assert!(
        fail_consolidator
            .consolidate_session(sid_fail)
            .await
            .is_err()
    );
    assert_eq!(store.get_consolidation_watermark(sid_fail).unwrap(), 0);
    let daily_text = std::fs::read_to_string(root.join(&p1)).unwrap();
    assert!(!daily_text.contains("Should not persist on failure."));

    // Remove the obstruction and retry -> succeeds cleanly once!
    std::fs::remove_dir(root.join("01_Memory/blocked.md")).unwrap();
    let retry_llm = MockLlmClient::new(vec![Ok(ChatMessage::assistant(
        r#"{"daily_summary":"Succeeded after recovery.","facts":[{"fact":"Must not drop","category":"blocked"}],"personality_traits":[]}"#,
    ))]);
    let retry_consolidator =
        SessionConsolidator::new(retry_llm, Arc::clone(&vault), Arc::clone(&store));
    let ok_res = retry_consolidator
        .consolidate_session(sid_fail)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(ok_res.facts_added, 1);
    assert!(store.get_consolidation_watermark(sid_fail).unwrap() > 0);

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn test_personality_frontmatter_h1_boundary_trait_rejection_and_concurrent_vault_writes() {
    let root = fresh_temp_vault("yaml_h1_conc");
    let vault = NaviVault::new(&root);
    vault.bootstrap().unwrap();

    // Frontmatter contains a literal `## Learned Context` multiline YAML value AND body has `# Private Instructions` (H1) after the real section!
    let tricky_personality = "\
---
title: Tricky Frontmatter
template: |
  ## Learned Context
  Keep this YAML template intact.
---

# Navi Profile

## Learned Context
- Initial trait.

# Private Instructions
Keep this level-1 heading and its prose completely untouched!
";
    std::fs::write(root.join(PERSONALITY_REL_PATH), tricky_personality).unwrap();

    // Propose a frontmatter-prefixed line (`--- title: Custom`) alongside a valid trait
    let (_, added) = vault
        .merge_learned_traits(
            &[
                "--- title: Custom".to_string(),
                "- --- sneaky".to_string(),
                "- Valid concise trait.".to_string(),
            ],
            8,
        )
        .unwrap();
    assert_eq!(added, 1);

    let result = vault.read_personality().unwrap().unwrap();
    assert!(result.contains("Keep this YAML template intact."));
    assert!(result.contains("# Private Instructions"));
    assert!(result.contains("Keep this level-1 heading and its prose completely untouched!"));
    assert!(result.contains("- Valid concise trait."));
    assert!(!result.contains("title: Custom"));
    assert!(!result.contains("sneaky"));

    // Concurrent writes across TWO SEPARATE `NaviVault` instances on the same root must not lose traits or daily entries!
    let root_a = root.clone();
    let root_b = root.clone();
    let t1 = std::thread::spawn(move || {
        let v = NaviVault::new(&root_a);
        v.merge_learned_traits(&["Concurrent trait Alpha.".to_string()], 8)
            .unwrap();
        v.append_daily_summary("Concurrent daily Alpha.").unwrap();
    });
    let t2 = std::thread::spawn(move || {
        let v = NaviVault::new(&root_b);
        v.merge_learned_traits(&["Concurrent trait Beta.".to_string()], 8)
            .unwrap();
        v.append_daily_summary("Concurrent daily Beta.").unwrap();
    });
    t1.join().unwrap();
    t2.join().unwrap();

    let after_conc = vault.read_personality().unwrap().unwrap();
    assert!(after_conc.contains("- Concurrent trait Alpha."));
    assert!(after_conc.contains("- Concurrent trait Beta."));

    let daily_file = root.join(format!("02_Daily/{}.md", navi::memory::today_utc_ymd()));
    let daily_after = std::fs::read_to_string(daily_file).unwrap();
    assert!(daily_after.contains("Concurrent daily Alpha."));
    assert!(daily_after.contains("Concurrent daily Beta."));

    // CJK + emoji oversized Personality.md must stay strictly within 4k prompt budget
    std::fs::write(root.join(PERSONALITY_REL_PATH), "漢字🙂".repeat(1000)).unwrap();
    let store = Arc::new(SqliteMemoryStore::in_memory().unwrap());
    let provider =
        VaultPromptProvider::new(Arc::new(vault), store, PromptBudget::for_num_ctx(4096), 5);
    let cjk_prompt = provider.build_system_prompt("test");
    assert!(estimate_tokens(&cjk_prompt) <= 900);

    let _ = std::fs::remove_dir_all(&root);
}
