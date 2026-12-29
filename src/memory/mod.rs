pub mod error;
pub mod sqlite;
pub mod traits;
pub mod vault;

pub use error::MemoryError;
pub use sqlite::{
    SqliteMemoryStore, VaultSearchHit, VaultSyncReport, build_fts5_match_expr, sanitize_fts5_terms,
};
pub use traits::MemoryStore;
pub use vault::{
    DAILY_DIR, DEFAULT_PERSONALITY_MD, IDENTITY_DIR, MEMORY_DIR, NOTES_DIR, NaviVault,
    PERSONALITY_REL_PATH, ParsedMarkdown, VaultBootstrapReport, VaultDiskEntry, content_hash,
    now_utc_hm, parse_markdown, sanitize_tag, slugify, strip_yaml_frontmatter, today_utc_ymd,
};
