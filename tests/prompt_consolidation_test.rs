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
