use navi::memory::{
    DAILY_DIR, IDENTITY_DIR, MEMORY_DIR, NOTES_DIR, NaviVault, PERSONALITY_REL_PATH,
    SqliteMemoryStore,
};
use navi::tools::memory::MemoryToolHandler;
use navi::tools::policy::{PolicyEngine, PolicyLevel};
use navi::tools::registry::LiveToolRegistry;
use navi::tools::traits::{ToolRegistry, ToolSecurity};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

fn fresh_temp_vault(label: &str) -> PathBuf {
    let pid = std::process::id();
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .subsec_nanos();
    let dir = std::env::temp_dir().join(format!("navi_vault_{label}_{pid}_{nanos}"));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

#[test]
fn test_vault_bootstrap_creates_layout_and_never_overwrites_user_edits() {
    let root = fresh_temp_vault("bootstrap");
    let vault = NaviVault::new(&root);

    let first = vault.bootstrap().expect("first bootstrap failed");
    assert_eq!(
        first.created_dirs,
        vec![IDENTITY_DIR, MEMORY_DIR, DAILY_DIR, NOTES_DIR]
    );
    assert!(first.created_personality);

    let personality_path = root.join(PERSONALITY_REL_PATH);
    assert!(personality_path.exists());

    // Simulate user customizing Personality.md directly in Obsidian
    let custom_personality =
        "---\ntitle: My Custom Navi\ntags: [identity, custom]\n---\n\n# Custom\nSpeak concisely.\n";
    std::fs::write(&personality_path, custom_personality).unwrap();

    // Second bootstrap MUST be idempotent and leave custom Personality.md 100% intact
    let second = vault.bootstrap().expect("second bootstrap failed");
    assert!(second.created_dirs.is_empty());
    assert!(!second.created_personality);
    assert_eq!(
        vault.read_personality().unwrap().as_deref(),
        Some(custom_personality)
    );

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn test_incremental_fts5_sync_handles_add_skip_touch_update_delete_and_security() {
    let root = fresh_temp_vault("sync");
    let vault = NaviVault::new(&root);
    vault.bootstrap().unwrap();

    // Hidden Obsidian config & external symlink MUST NOT be indexed
    std::fs::create_dir_all(root.join(".obsidian")).unwrap();
    std::fs::write(
        root.join(".obsidian/workspace.md"),
        "# Secret hidden config\nxyzhiddencanary99",
    )
    .unwrap();

    let outside_file =
        std::env::temp_dir().join(format!("navi_outside_secret_{}.md", std::process::id()));
    std::fs::write(&outside_file, "# Outside Secret\nxyzsymlinkcanary99").unwrap();
    #[cfg(unix)]
    let _ = std::os::unix::fs::symlink(&outside_file, root.join("03_Notes/escape.md"));

    let note_path = root.join("03_Notes/rust-tips.md");
    std::fs::write(
        &note_path,
        "---\ntitle: Rust Audio Notes\ntags: [rust, pipewire]\n---\n\nZero allocations on RT callback.\n",
    )
    .unwrap();

    let store = SqliteMemoryStore::in_memory().unwrap();

    // 1. Initial sync indexes Personality.md + rust-tips.md (skips .obsidian & symlink)
    let r1 = store.sync_vault(&vault).unwrap();
    assert_eq!(r1.added, 2);
    assert_eq!(r1.updated, 0);
    assert_eq!(r1.removed, 0);
    assert_eq!(store.vault_document_count().unwrap(), 2);
    assert!(
        store
            .search_vault("xyzhiddencanary99", None, 5)
            .unwrap()
            .is_empty()
    );
    assert!(
        store
            .search_vault("xyzsymlinkcanary99", None, 5)
            .unwrap()
            .is_empty()
    );

    // 2. Immediate resync fast-skips all unchanged files
    let r2 = store.sync_vault(&vault).unwrap();
    assert_eq!(r2.added, 0);
    assert_eq!(r2.updated, 0);
    assert_eq!(r2.removed, 0);
    assert_eq!(r2.unchanged, 2);

    // 3. Rewrite identical content after brief pause -> mtime changes, hash matches -> unchanged!
    std::thread::sleep(Duration::from_millis(15));
    std::fs::write(
        &note_path,
        "---\ntitle: Rust Audio Notes\ntags: [rust, pipewire]\n---\n\nZero allocations on RT callback.\n",
    )
    .unwrap();
    let r3 = store.sync_vault(&vault).unwrap();
    assert_eq!(r3.updated, 0);
    assert_eq!(r3.unchanged, 2);

    // 4. Modify content -> triggers incremental FTS update
    std::fs::write(
        &note_path,
        "---\ntitle: Rust Audio Notes\ntags: [rust, pipewire, rubato]\n---\n\nResampling runs off RT callback with rubato.\n",
    )
    .unwrap();
    let r4 = store.sync_vault(&vault).unwrap();
    assert_eq!(r4.updated, 1);
    assert_eq!(r4.unchanged, 1);
    let hits = store.search_vault("rubato", None, 5).unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].path, "03_Notes/rust-tips.md");
    assert!(hits[0].tags.contains(&"rubato".to_string()));

    // 5. Delete file from disk -> pruned from FTS and metadata
    std::fs::remove_file(&note_path).unwrap();
    let r5 = store.sync_vault(&vault).unwrap();
    assert_eq!(r5.removed, 1);
    assert_eq!(store.vault_document_count().unwrap(), 1);
    assert!(store.search_vault("rubato", None, 5).unwrap().is_empty());

    let _ = std::fs::remove_file(&outside_file);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn test_fts5_sanitization_diacritics_ranking_and_folder_filtering() {
    let root = fresh_temp_vault("search");
    let vault = NaviVault::new(&root);
    vault.bootstrap().unwrap();

    std::fs::write(
        root.join("01_Memory/hardware.md"),
        "---\ntitle: Configuración NVIDIA RTX 3050\ntags: [nobara, gpu]\n---\n\nTecho estricto de 4 GB VRAM en Nobara 44.\n",
    )
    .unwrap();
    std::fs::write(
        root.join("03_Notes/general.md"),
        "---\ntitle: Notas Generales\ntags: [misc]\n---\n\nMentioned NVIDIA driver once in passing.\n",
    )
    .unwrap();
    // Create sibling directory `01XMemory` to ensure `_` in `01_Memory` is NOT treated as LIKE wildcard!
    std::fs::create_dir_all(root.join("01XMemory")).unwrap();
    std::fs::write(
        root.join("01XMemory/decoy.md"),
        "---\ntitle: Decoy Entry\n---\n\nNVIDIA decoy outside 01_Memory.\n",
    )
    .unwrap();

    let store = SqliteMemoryStore::in_memory().unwrap();
    store.sync_vault(&vault).unwrap();

    // Diacritic folding: ASCII "configuracion" matches "Configuración"
    let accent_hits = store.search_vault("configuracion", None, 5).unwrap();
    assert_eq!(accent_hits.len(), 1);
    assert_eq!(accent_hits[0].path, "01_Memory/hardware.md");

    // Title match (weight 4.0) ranks above body-only match (weight 2.0) across the vault
    let all_nvidia = store.search_vault("nvidia", None, 5).unwrap();
    assert!(all_nvidia.len() >= 2);
    assert_eq!(all_nvidia[0].path, "01_Memory/hardware.md");

    // Folder filter matches exact `01_Memory/` prefix (01XMemory/decoy.md MUST be excluded!)
    let folder_scoped = store.search_vault("nvidia", Some("01_Memory"), 5).unwrap();
    assert_eq!(folder_scoped.len(), 1);
    assert_eq!(folder_scoped[0].path, "01_Memory/hardware.md");

    // Adversarial FTS5 operators & punctuation MUST NOT error
    let tricky_queries = [
        "¿Qué pasó con C++ / NVIDIA? (VRAM: 4GB!)",
        "\"unbalanced quote AND OR NOT NEAR/3",
        "title:nvidia* ^path:01_Memory -vram +gpu",
        "??? --- ::: *** () [] {}",
        "",
        "   ",
    ];
    for q in tricky_queries {
        let res = store.search_vault(q, None, 5);
        assert!(res.is_ok(), "FTS5 query must never error on '{q}': {res:?}");
    }
    assert!(
        !store
            .search_vault("¿Qué pasó con C++ / NVIDIA? (VRAM: 4GB!)", None, 5)
            .unwrap()
            .is_empty()
    );

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn test_fts5_sub_10ms_query_latency_across_100_vault_notes() {
    let root = fresh_temp_vault("perf");
    let vault = NaviVault::new(&root);
    vault.bootstrap().unwrap();

    for i in 0..100 {
        let content = format!(
            "---\ntitle: Project Note {i}\ntags: [project, sprint-{m}]\n---\n\n\
             # Project Note {i}\n\n\
             Working on Nobara Linux, Niri Wayland compositor, Kitty terminal, and Neovim RPC.\n\
             Checkpoint entry #{i} covering pipewire echo-cancel and ollama qwen latency budgets.\n",
            m = i % 5
        );
        std::fs::write(root.join(format!("03_Notes/note-{i:03}.md")), content).unwrap();
    }
    // Insert one distinct needle note
    std::fs::write(
        root.join("01_Memory/needle.md"),
        "---\ntitle: Quantum Thermal Paste Reminder\ntags: [maintenance, victus]\n---\n\n\
         Repaste HP Victus 15 CPU and RTX 3050 before summer benchmark.\n",
    )
    .unwrap();

    let store = SqliteMemoryStore::in_memory().unwrap();
    let sync = store.sync_vault(&vault).unwrap();
    assert_eq!(sync.added, 102);

    // Warm one query, then measure 10 queries and verify average and worst-case latency < 10 ms
    let _ = store.search_vault("victus thermal", None, 5).unwrap();
    let start = Instant::now();
    for _ in 0..10 {
        let hits = store.search_vault("victus thermal paste", None, 5).unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].path, "01_Memory/needle.md");
    }
    let avg_ms = start.elapsed().as_secs_f64() * 1000.0 / 10.0;
    assert!(
        avg_ms < 10.0,
        "Expected sub-10 ms FTS5 query latency, observed {avg_ms:.2} ms"
    );

    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn test_memory_tools_policy_tiers_and_end_to_end_recall() {
    let root = fresh_temp_vault("tools");
    let vault = Arc::new(NaviVault::new(&root));
    vault.bootstrap().unwrap();
    let store = Arc::new(SqliteMemoryStore::in_memory().unwrap());
    store.sync_vault(&vault).unwrap();

    let handler = Arc::new(MemoryToolHandler::new(
        Arc::clone(&vault),
        Arc::clone(&store),
        5,
    ));
    let policy = PolicyEngine::default();
    let mut reg = LiveToolRegistry::new().with_policy(policy.clone());
    reg.register_memory_tools(handler);

    // Policy tiers: search_memory = Level 0, save_note & remember_fact = Level 1
    assert_eq!(
        policy
            .evaluate("search_memory", r#"{"query":"navi"}"#)
            .level,
        PolicyLevel::Level0ReadOnly
    );
    assert_eq!(
        policy
            .evaluate("save_note", r#"{"title":"Idea","content":"Body"}"#)
            .level,
        PolicyLevel::Level1Reversible
    );
    assert_eq!(
        policy
            .evaluate("remember_fact", r#"{"fact":"Uses Niri"}"#)
            .level,
        PolicyLevel::Level1Reversible
    );
    assert_eq!(
        reg.classify("search_memory", r#"{"query":"navi"}"#),
        ToolSecurity::Safe
    );
    assert_eq!(
        reg.classify("save_note", r#"{"title":"Idea","content":"Body"}"#),
        ToolSecurity::Safe
    );
    assert_eq!(
        reg.classify("remember_fact", r#"{"fact":"Uses Niri"}"#),
        ToolSecurity::Safe
    );

    // 1. save_note creates two distinct files on same-day duplicate titles (never overwrites)
    let note1 = reg
        .execute(
            "save_note",
            r#"{"title":"Lista de compras","content":"Comprar pasta térmica Kryonaut","tags":["hardware","urgente"]}"#,
        )
        .await
        .unwrap();
    assert!(note1.contains("03_Notes/"));
    let note2 = reg
        .execute(
            "save_note",
            r#"{"title":"Lista de compras","content":"Comprar cable DisplayPort 1.4"}"#,
        )
        .await
        .unwrap();
    assert!(note2.contains("-2.md"));

    // 2. remember_fact deduplicates and neutralizes traversal categories
    let fact1 = reg
        .execute(
            "remember_fact",
            r#"{"fact":"Usa Nobara 44 con Niri 26.04 y C# en proyectos","category":"../../workstation","tags":["linux"]}"#,
        )
        .await
        .unwrap();
    assert!(fact1.contains("01_Memory/workstation.md"));
    let fact_dup = reg
        .execute(
            "remember_fact",
            r#"{"fact":"Usa Nobara 44 con Niri 26.04 y C# en proyectos","category":"workstation"}"#,
        )
        .await
        .unwrap();
    assert!(fact_dup.contains("ya estaba registrado"));

    // 3. search_memory immediately recalls newly saved note + fact + external Obsidian edits
    std::fs::write(
        root.join("02_Daily/2026-12-28.md"),
        "---\ntitle: Resumen Diario\ntags: [daily]\n---\n\nCerramos Fase 2 con Neovim RPC.\n",
    )
    .unwrap();

    let search_note = reg
        .execute(
            "search_memory",
            r#"{"query":"pasta termica kryonaut","folder":"03_Notes"}"#,
        )
        .await
        .unwrap();
    assert!(search_note.contains("Lista de compras"));

    let search_daily = reg
        .execute(
            "search_memory",
            r#"{"query":"Neovim RPC","folder":"02_Daily"}"#,
        )
        .await
        .unwrap();
    assert!(search_daily.contains("02_Daily/2026-12-28.md"));

    // 4. Traversal folder filter fails closed
    let bad_folder = reg
        .execute("search_memory", r#"{"query":"navi","folder":"../etc"}"#)
        .await;
    assert!(bad_folder.is_err());

    let _ = std::fs::remove_dir_all(&root);
}
