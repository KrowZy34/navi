use crate::memory::error::MemoryError;
use std::collections::{HashMap, HashSet};
use std::fs::OpenOptions;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

/// Process-wide per-vault write mutex keyed by vault root so concurrent callers — even across
/// independent `NaviVault` or `SessionConsolidator` instances — serialize daily and personality writes.
fn vault_write_lock(root: &Path) -> Arc<Mutex<()>> {
    static LOCKS: OnceLock<Mutex<HashMap<PathBuf, Arc<Mutex<()>>>>> = OnceLock::new();
    let key = std::fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    let map = LOCKS.get_or_init(|| Mutex::new(HashMap::new()));
    let mut guard = map.lock().unwrap_or_else(|e| e.into_inner());
    Arc::clone(guard.entry(key).or_insert_with(|| Arc::new(Mutex::new(()))))
}

pub const IDENTITY_DIR: &str = "00_Identity";
pub const MEMORY_DIR: &str = "01_Memory";
pub const DAILY_DIR: &str = "02_Daily";
pub const NOTES_DIR: &str = "03_Notes";
pub const PERSONALITY_REL_PATH: &str = "00_Identity/Personality.md";

/// Maximum Markdown file size indexed from the vault (1 MiB) to bound memory usage.
pub const MAX_INDEXED_MARKDOWN_BYTES: u64 = 1024 * 1024;

pub const DEFAULT_PERSONALITY_MD: &str = r#"---
title: Navi Personality Profile
tags: [identity, personality]
---

# Navi — Living Personality Profile

This file is directly inspectable and editable in Obsidian. Navi uses it as a compact companion identity layer (~150–300 tokens) and updates it gradually from real work sessions.

## Core Traits
- Concise, direct, and grounded in technical clarity.
- Proactive with helpful observations, never intrusive or verbose.
- Adapts tone naturally to the user's ongoing projects and habits.

## Communication Preferences
- Default spoken language: Spanish (match the user's register naturally).
- Keep voice responses short and actionable unless deeper detail is requested.
- Ask before executing risky or irreversible desktop actions.

## Learned Context
- No consolidated session traits recorded yet.
"#;

/// Summary of directories and starter files created during `NaviVault::bootstrap`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct VaultBootstrapReport {
    pub root: PathBuf,
    pub created_dirs: Vec<String>,
    pub created_personality: bool,
}

/// Metadata of a single Markdown file discovered on disk inside `NaviVault`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VaultDiskEntry {
    pub rel_path: String,
    pub abs_path: PathBuf,
    pub mtime_secs: i64,
    pub mtime_nanos: u32,
    pub file_size: u64,
}

/// Extracted metadata and body text from a Markdown document.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedMarkdown {
    pub title: String,
    pub tags: Vec<String>,
    pub content: String,
}

/// Manages the dedicated Obsidian companion vault (`~/NaviVault`) on disk.
#[derive(Debug, Clone)]
pub struct NaviVault {
    root: PathBuf,
}

impl NaviVault {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Creates the `~/NaviVault` layout (`00_Identity`, `01_Memory`, `02_Daily`, `03_Notes`)
    /// and seeds `00_Identity/Personality.md` ONLY if absent, never overwriting user edits.
    pub fn bootstrap(&self) -> Result<VaultBootstrapReport, MemoryError> {
        std::fs::create_dir_all(&self.root).map_err(|e| {
            MemoryError::VaultError(format!(
                "Failed to create vault root '{}': {e}",
                self.root.display()
            ))
        })?;

        let mut report = VaultBootstrapReport {
            root: self.root.clone(),
            created_dirs: Vec::new(),
            created_personality: false,
        };

        for subdir in [IDENTITY_DIR, MEMORY_DIR, DAILY_DIR, NOTES_DIR] {
            let dir_path = self.root.join(subdir);
            if !dir_path.exists() {
                std::fs::create_dir_all(&dir_path).map_err(|e| {
                    MemoryError::VaultError(format!(
                        "Failed to create vault directory '{}': {e}",
                        dir_path.display()
                    ))
                })?;
                report.created_dirs.push(subdir.to_string());
            }
        }

        let personality_path = self.root.join(PERSONALITY_REL_PATH);
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&personality_path)
        {
            Ok(mut file) => {
                file.write_all(DEFAULT_PERSONALITY_MD.as_bytes())
                    .map_err(|e| {
                        MemoryError::VaultError(format!(
                            "Failed to write starter Personality.md '{}': {e}",
                            personality_path.display()
                        ))
                    })?;
                report.created_personality = true;
            }
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(err) => {
                return Err(MemoryError::VaultError(format!(
                    "Failed to create Personality.md '{}': {err}",
                    personality_path.display()
                )));
            }
        }

        Ok(report)
    }

    /// Reads `00_Identity/Personality.md` if present.
    pub fn read_personality(&self) -> Result<Option<String>, MemoryError> {
        let path = self.root.join(PERSONALITY_REL_PATH);
        match std::fs::read_to_string(&path) {
            Ok(text) => Ok(Some(text)),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(err) => Err(MemoryError::VaultError(format!(
                "Failed to read '{}': {err}",
                path.display()
            ))),
        }
    }

    /// Appends a timestamped session summary to `02_Daily/YYYY-MM-DD.md` without overwriting
    /// existing entries, returning the vault-relative path.
    pub fn append_daily_summary(&self, summary: &str) -> Result<String, MemoryError> {
        let (path, _) = self.append_daily_summary_with_marker(summary, None)?;
        Ok(path)
    }

    /// Appends a timestamped session summary to `02_Daily/YYYY-MM-DD.md` with optional idempotency
    /// marker (`<!-- navi-batch: <marker> -->`) under a per-vault write lock and atomic file init.
    /// Returns `(vault_relative_path, appended)`.
    pub fn append_daily_summary_with_marker(
        &self,
        summary: &str,
        dedup_marker: Option<&str>,
    ) -> Result<(String, bool), MemoryError> {
        let clean_summary = summary.trim();
        if clean_summary.is_empty() {
            return Err(MemoryError::VaultError(
                "Daily summary must not be empty".to_string(),
            ));
        }

        let daily_dir = self.root.join(DAILY_DIR);
        std::fs::create_dir_all(&daily_dir).map_err(|e| {
            MemoryError::VaultError(format!(
                "Failed to ensure daily directory '{}': {e}",
                daily_dir.display()
            ))
        })?;

        let lock = vault_write_lock(&self.root);
        let _guard = lock
            .lock()
            .map_err(|e| MemoryError::VaultError(format!("Vault write lock poisoned: {e}")))?;

        let date = today_utc_ymd();
        let time_hm = now_utc_hm();
        let rel_path = format!("{DAILY_DIR}/{date}.md");
        let abs_path = daily_dir.join(format!("{date}.md"));

        let marker_comment = dedup_marker
            .map(str::trim)
            .filter(|m| !m.is_empty())
            .map(|m| format!("<!-- navi-batch: {m} -->"));

        let entry_block = match marker_comment {
            Some(ref comment) => {
                format!("## Session ({time_hm} UTC)\n{comment}\n\n{clean_summary}\n")
            }
            None => format!("## Session ({time_hm} UTC)\n\n{clean_summary}\n"),
        };

        if abs_path.exists() {
            let existing = std::fs::read_to_string(&abs_path).map_err(|e| {
                MemoryError::VaultError(format!(
                    "Failed to read daily log '{}': {e}",
                    abs_path.display()
                ))
            })?;

            if let Some(ref comment) = marker_comment
                && existing.contains(comment.as_str())
            {
                return Ok((rel_path, false));
            }

            let separator = if existing.ends_with("\n\n") {
                ""
            } else if existing.ends_with('\n') {
                "\n"
            } else {
                "\n\n"
            };
            let mut file = OpenOptions::new()
                .append(true)
                .open(&abs_path)
                .map_err(|e| {
                    MemoryError::VaultError(format!(
                        "Failed to open daily log '{}' for append: {e}",
                        abs_path.display()
                    ))
                })?;
            file.write_all(format!("{separator}{entry_block}").as_bytes())
                .map_err(|e| {
                    MemoryError::VaultError(format!(
                        "Failed to append daily summary to '{}': {e}",
                        abs_path.display()
                    ))
                })?;
            return Ok((rel_path, true));
        }

        // Write full initial daily note atomically via hidden sibling temp file + rename
        // so no concurrent reader/appender can observe a half-written file.
        let initial = format!(
            "---\ntitle: \"Daily Log {date}\"\ndate: {date}\ntags: [daily, session]\n---\n\n# Daily Log — {date}\n\n{entry_block}"
        );
        atomic_write_file(&abs_path, initial.as_bytes())?;
        Ok((rel_path, true))
    }

    /// Merges bounded, deduplicated traits strictly inside the `## Learned Context` section of
    /// `00_Identity/Personality.md`, preserving YAML frontmatter and all sections before/after it.
    /// Returns `(vault_relative_path, newly_added_count)`.
    pub fn merge_learned_traits(
        &self,
        proposed: &[String],
        max_traits: usize,
    ) -> Result<(String, usize), MemoryError> {
        const PLACEHOLDER: &str = "No consolidated session traits recorded yet.";
        const MAX_TRAIT_CHARS: usize = 140;

        let cap = max_traits.max(1);
        let cleaned_proposed: Vec<String> = proposed
            .iter()
            .map(|raw| sanitize_trait_line(raw, MAX_TRAIT_CHARS))
            .filter(|t| !t.is_empty())
            .collect();
        if cleaned_proposed.is_empty() {
            return Ok((PERSONALITY_REL_PATH.to_string(), 0));
        }

        let lock = vault_write_lock(&self.root);
        let _guard = lock
            .lock()
            .map_err(|e| MemoryError::VaultError(format!("Vault write lock poisoned: {e}")))?;

        let path = self.root.join(PERSONALITY_REL_PATH);
        if !path.exists() {
            self.bootstrap()?;
        }

        let current = std::fs::read_to_string(&path).map_err(|e| {
            MemoryError::VaultError(format!("Failed to read '{}': {e}", path.display()))
        })?;

        // Preserve leading YAML frontmatter byte-for-byte and restrict heading search to body only.
        let (raw_frontmatter, body) = split_frontmatter_raw(&current);
        let lines: Vec<&str> = body.lines().collect();

        // Find `## Learned Context` outside fenced code blocks in the Markdown body
        let mut section_start = None;
        let mut in_fence = false;
        for (idx, line) in lines.iter().enumerate() {
            let trimmed = line.trim();
            if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
                in_fence = !in_fence;
                continue;
            }
            if !in_fence && trimmed.eq_ignore_ascii_case("## Learned Context") {
                section_start = Some(idx);
                break;
            }
        }

        let (before_lines, existing_bullets, after_lines): (Vec<String>, Vec<String>, Vec<String>) =
            if let Some(start_idx) = section_start {
                let mut end_idx = lines.len();
                let mut fence = false;
                for (rel, line) in lines[start_idx + 1..].iter().enumerate() {
                    let trimmed = line.trim();
                    if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
                        fence = !fence;
                        continue;
                    }
                    if !fence && is_h1_or_h2_heading(line) {
                        end_idx = start_idx + 1 + rel;
                        break;
                    }
                }

                let mut bullets = Vec::new();
                for line in &lines[start_idx + 1..end_idx] {
                    let trimmed = line.trim();
                    if let Some(body_txt) = trimmed
                        .strip_prefix("- ")
                        .or_else(|| trimmed.strip_prefix("* "))
                    {
                        let body_txt = body_txt.trim();
                        if !body_txt.is_empty() && !body_txt.eq_ignore_ascii_case(PLACEHOLDER) {
                            bullets.push(body_txt.to_string());
                        }
                    }
                }
                let before = lines[..start_idx]
                    .iter()
                    .map(|s| (*s).to_string())
                    .collect();
                let after = lines[end_idx..].iter().map(|s| (*s).to_string()).collect();
                (before, bullets, after)
            } else {
                let before = lines.iter().map(|s| (*s).to_string()).collect();
                (before, Vec::new(), Vec::new())
            };

        let mut merged = existing_bullets;
        let mut added = 0usize;
        for trait_text in cleaned_proposed {
            let norm = trait_text.to_lowercase();
            if !merged.iter().any(|b| b.to_lowercase() == norm) {
                merged.push(trait_text);
                added += 1;
            }
        }

        if added == 0 {
            return Ok((PERSONALITY_REL_PATH.to_string(), 0));
        }

        if merged.len() > cap {
            let excess = merged.len() - cap;
            merged.drain(..excess);
        }

        let mut rebuilt = String::new();
        rebuilt.push_str(raw_frontmatter);

        let before_trimmed_end = before_lines
            .iter()
            .rposition(|l| !l.trim().is_empty())
            .map(|i| i + 1)
            .unwrap_or(0);
        let before_start = before_lines
            .iter()
            .position(|l| !l.trim().is_empty())
            .unwrap_or(before_trimmed_end);

        if before_start < before_trimmed_end {
            if !raw_frontmatter.is_empty() && !raw_frontmatter.ends_with("\n\n") {
                rebuilt.push('\n');
            }
            for line in &before_lines[before_start..before_trimmed_end] {
                rebuilt.push_str(line);
                rebuilt.push('\n');
            }
        }

        if !rebuilt.is_empty() && !rebuilt.ends_with("\n\n") {
            rebuilt.push('\n');
        }
        rebuilt.push_str("## Learned Context\n");
        for bullet in &merged {
            rebuilt.push_str("- ");
            rebuilt.push_str(bullet);
            rebuilt.push('\n');
        }
        if !after_lines.is_empty() {
            rebuilt.push('\n');
            for line in &after_lines {
                rebuilt.push_str(line);
                rebuilt.push('\n');
            }
        }

        atomic_write_file(&path, rebuilt.as_bytes())?;
        Ok((PERSONALITY_REL_PATH.to_string(), added))
    }

    /// Saves a new voice-dictated Markdown note into `03_Notes/<YYYY-MM-DD>-<slug>.md`
    /// without ever overwriting an existing note, returning its vault-relative path.
    pub fn save_note(
        &self,
        title: &str,
        content: &str,
        tags: &[String],
    ) -> Result<String, MemoryError> {
        let clean_title = sanitize_single_line(title);
        if clean_title.is_empty() {
            return Err(MemoryError::VaultError(
                "Note title must not be empty".to_string(),
            ));
        }
        let clean_content = content.trim();
        if clean_content.is_empty() {
            return Err(MemoryError::VaultError(
                "Note content must not be empty".to_string(),
            ));
        }

        let notes_dir = self.root.join(NOTES_DIR);
        std::fs::create_dir_all(&notes_dir).map_err(|e| {
            MemoryError::VaultError(format!(
                "Failed to ensure notes directory '{}': {e}",
                notes_dir.display()
            ))
        })?;

        let date = today_utc_ymd();
        let slug = slugify(&clean_title, 64, "note");

        let mut normalized_tags = vec!["note".to_string()];
        for raw_tag in tags {
            let tag = sanitize_tag(raw_tag);
            if !tag.is_empty() && !normalized_tags.contains(&tag) {
                normalized_tags.push(tag);
            }
        }

        let yaml_title = escape_yaml_quoted(&clean_title);
        let body = format!(
            "---\ntitle: \"{yaml_title}\"\ndate: {date}\ntags: [{}]\n---\n\n# {clean_title}\n\n{clean_content}\n",
            normalized_tags.join(", ")
        );

        for attempt in 1..=1000u32 {
            let filename = if attempt == 1 {
                format!("{date}-{slug}.md")
            } else {
                format!("{date}-{slug}-{attempt}.md")
            };
            let abs_path = notes_dir.join(&filename);
            match OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&abs_path)
            {
                Ok(mut file) => {
                    file.write_all(body.as_bytes()).map_err(|e| {
                        MemoryError::VaultError(format!(
                            "Failed to write note '{}': {e}",
                            abs_path.display()
                        ))
                    })?;
                    return Ok(format!("{NOTES_DIR}/{filename}"));
                }
                Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(err) => {
                    return Err(MemoryError::VaultError(format!(
                        "Failed to create note '{}': {err}",
                        abs_path.display()
                    )));
                }
            }
        }

        Err(MemoryError::VaultError(
            "Unable to allocate unique note filename after 1000 attempts".to_string(),
        ))
    }

    /// Appends a durable fact to `01_Memory/<category>.md`, creating the category file if absent
    /// and skipping exact duplicate facts. Returns `(vault_relative_path, inserted)`.
    pub fn remember_fact(
        &self,
        fact: &str,
        category: Option<&str>,
        tags: &[String],
    ) -> Result<(String, bool), MemoryError> {
        let clean_fact = sanitize_single_line(fact);
        if clean_fact.is_empty() {
            return Err(MemoryError::VaultError(
                "Fact text must not be empty".to_string(),
            ));
        }

        let cat_slug = slugify(category.unwrap_or("facts"), 40, "facts");
        let memory_dir = self.root.join(MEMORY_DIR);
        std::fs::create_dir_all(&memory_dir).map_err(|e| {
            MemoryError::VaultError(format!(
                "Failed to ensure memory directory '{}': {e}",
                memory_dir.display()
            ))
        })?;

        let lock = vault_write_lock(&self.root);
        let _guard = lock
            .lock()
            .map_err(|e| MemoryError::VaultError(format!("Vault write lock poisoned: {e}")))?;

        let rel_path = format!("{MEMORY_DIR}/{cat_slug}.md");
        let abs_path = memory_dir.join(format!("{cat_slug}.md"));
        let date = today_utc_ymd();

        let mut extra_tags = Vec::new();
        for raw_tag in tags {
            let tag = sanitize_tag(raw_tag);
            if !tag.is_empty() && !extra_tags.contains(&tag) {
                extra_tags.push(tag);
            }
        }
        let inline_tags = if extra_tags.is_empty() {
            String::new()
        } else {
            let formatted: Vec<String> = extra_tags.iter().map(|t| format!("#{t}")).collect();
            format!(" {}", formatted.join(" "))
        };
        let bullet = format!("- [{date}] {clean_fact}{inline_tags}");

        if abs_path.exists() {
            let existing = std::fs::read_to_string(&abs_path).map_err(|e| {
                MemoryError::VaultError(format!(
                    "Failed to read memory file '{}': {e}",
                    abs_path.display()
                ))
            })?;

            let target_norm = clean_fact.to_lowercase();
            let already_present = existing.lines().any(|line| {
                let body = strip_memory_bullet_prefix(line);
                body.to_lowercase() == target_norm
            });
            if already_present {
                return Ok((rel_path, false));
            }

            let prefix = if existing.ends_with('\n') { "" } else { "\n" };
            let mut file = OpenOptions::new()
                .append(true)
                .open(&abs_path)
                .map_err(|e| {
                    MemoryError::VaultError(format!(
                        "Failed to open memory file '{}' for append: {e}",
                        abs_path.display()
                    ))
                })?;
            file.write_all(format!("{prefix}{bullet}\n").as_bytes())
                .map_err(|e| {
                    MemoryError::VaultError(format!(
                        "Failed to append fact to '{}': {e}",
                        abs_path.display()
                    ))
                })?;
            return Ok((rel_path, true));
        }

        let heading_title = title_case_slug(&cat_slug);
        let content = format!(
            "---\ntitle: \"Memory: {heading_title}\"\ntags: [memory, {cat_slug}]\n---\n\n# Memory: {heading_title}\n\n{bullet}\n"
        );
        atomic_write_file(&abs_path, content.as_bytes())?;
        Ok((rel_path, true))
    }

    /// Resolves a vault-relative Markdown path safely, rejecting traversal and escaping symlinks.
    pub fn resolve_relative_markdown(&self, rel_path: &str) -> Result<VaultDiskEntry, MemoryError> {
        let normalized = normalize_rel_path(rel_path).ok_or_else(|| {
            MemoryError::VaultError(format!("Invalid vault-relative path '{rel_path}'"))
        })?;
        let canonical_root = std::fs::canonicalize(&self.root).map_err(|e| {
            MemoryError::VaultError(format!(
                "Failed to canonicalize vault root '{}': {e}",
                self.root.display()
            ))
        })?;
        let abs_path = self.root.join(&normalized);
        let sym_meta = std::fs::symlink_metadata(&abs_path).map_err(|e| {
            MemoryError::VaultError(format!(
                "Failed to inspect vault file '{}': {e}",
                abs_path.display()
            ))
        })?;
        if sym_meta.file_type().is_symlink() {
            return Err(MemoryError::VaultError(format!(
                "Symlink '{}' is not permitted in vault index",
                rel_path
            )));
        }
        let canonical_file = std::fs::canonicalize(&abs_path).map_err(|e| {
            MemoryError::VaultError(format!(
                "Failed to locate vault file '{}': {e}",
                abs_path.display()
            ))
        })?;
        if !canonical_file.starts_with(&canonical_root) {
            return Err(MemoryError::VaultError(format!(
                "Path '{}' escapes vault root",
                rel_path
            )));
        }
        let meta = std::fs::metadata(&canonical_file).map_err(|e| {
            MemoryError::VaultError(format!(
                "Failed to stat vault file '{}': {e}",
                canonical_file.display()
            ))
        })?;
        if !meta.is_file() || meta.len() > MAX_INDEXED_MARKDOWN_BYTES {
            return Err(MemoryError::VaultError(format!(
                "Vault entry '{}' is not an indexable Markdown file",
                normalized
            )));
        }
        let (mtime_secs, mtime_nanos) = extract_mtime(&meta);
        Ok(VaultDiskEntry {
            rel_path: normalized,
            abs_path: canonical_file,
            mtime_secs,
            mtime_nanos,
            file_size: meta.len(),
        })
    }

    /// Recursively discovers all indexable `.md` files inside the vault, skipping hidden paths
    /// (`.obsidian`, `.git`, `.trash`) and any symlinks escaping `vault_root`.
    pub fn scan_markdown_files(&self) -> Result<Vec<VaultDiskEntry>, MemoryError> {
        if !self.root.exists() {
            return Ok(Vec::new());
        }
        let canonical_root = std::fs::canonicalize(&self.root).map_err(|e| {
            MemoryError::VaultError(format!(
                "Failed to canonicalize vault root '{}': {e}",
                self.root.display()
            ))
        })?;

        let mut entries = Vec::new();
        let mut visited_dirs = HashSet::new();
        visited_dirs.insert(canonical_root.clone());
        walk_vault_dir(
            &canonical_root,
            &canonical_root,
            &mut visited_dirs,
            &mut entries,
        )?;
        entries.sort_by(|a, b| a.rel_path.cmp(&b.rel_path));
        Ok(entries)
    }
}

fn walk_vault_dir(
    canonical_root: &Path,
    dir: &Path,
    visited_dirs: &mut HashSet<PathBuf>,
    out: &mut Vec<VaultDiskEntry>,
) -> Result<(), MemoryError> {
    let read_dir = std::fs::read_dir(dir).map_err(|e| {
        MemoryError::VaultError(format!("Failed to read directory '{}': {e}", dir.display()))
    })?;

    for item in read_dir.flatten() {
        let name = item.file_name();
        let name_str = name.to_string_lossy();
        if name_str.starts_with('.') {
            continue;
        }

        let path = item.path();
        let Ok(sym_meta) = std::fs::symlink_metadata(&path) else {
            continue;
        };
        // Reject symlinks explicitly so external files cannot leak into the companion memory index.
        if sym_meta.file_type().is_symlink() {
            continue;
        }

        if sym_meta.is_dir() {
            let Ok(canonical_dir) = std::fs::canonicalize(&path) else {
                continue;
            };
            if canonical_dir.starts_with(canonical_root) && visited_dirs.insert(canonical_dir) {
                walk_vault_dir(canonical_root, &path, visited_dirs, out)?;
            }
            continue;
        }

        if !sym_meta.is_file() || sym_meta.len() > MAX_INDEXED_MARKDOWN_BYTES {
            continue;
        }

        let is_md = path
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("md"));
        if !is_md {
            continue;
        }

        let Ok(rel) = path.strip_prefix(canonical_root) else {
            continue;
        };
        let rel_path = rel.to_string_lossy().replace('\\', "/");
        let (mtime_secs, mtime_nanos) = extract_mtime(&sym_meta);
        out.push(VaultDiskEntry {
            rel_path,
            abs_path: path,
            mtime_secs,
            mtime_nanos,
            file_size: sym_meta.len(),
        });
    }

    Ok(())
}

fn extract_mtime(meta: &std::fs::Metadata) -> (i64, u32) {
    match meta.modified() {
        Ok(ts) => match ts.duration_since(UNIX_EPOCH) {
            Ok(d) => (d.as_secs() as i64, d.subsec_nanos()),
            Err(e) => {
                let d = e.duration();
                (-(d.as_secs() as i64), d.subsec_nanos())
            }
        },
        Err(_) => (0, 0),
    }
}

/// Deterministic 128-bit FNV-1a content digest encoded as 32 lowercase hex characters.
pub fn content_hash(bytes: &[u8]) -> String {
    const FNV_OFFSET: u128 = 0x6c62272e07bb014262b821756295c58d;
    const FNV_PRIME: u128 = 0x0000000001000000000000000000013b;
    let mut hash = FNV_OFFSET;
    for &b in bytes {
        hash ^= u128::from(b);
        hash = hash.wrapping_mul(FNV_PRIME);
    }
    format!("{hash:032x}")
}

/// Extracts title, frontmatter + inline `#tags`, and clean body content from a Markdown document.
pub fn parse_markdown(rel_path: &str, raw: &str) -> ParsedMarkdown {
    let mut fm_title: Option<String> = None;
    let mut tags: Vec<String> = Vec::new();

    let (frontmatter, body) = split_frontmatter(raw);
    if let Some(fm) = frontmatter {
        parse_frontmatter(fm, &mut fm_title, &mut tags);
    }

    let mut heading_title: Option<String> = None;
    let mut in_code_fence = false;

    for line in body.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            in_code_fence = !in_code_fence;
            continue;
        }
        if in_code_fence {
            continue;
        }
        if heading_title.is_none()
            && let Some(rest) = trimmed.strip_prefix("# ")
        {
            let candidate = rest.trim();
            if !candidate.is_empty() {
                heading_title = Some(candidate.to_string());
            }
        }
        extract_inline_tags(trimmed, &mut tags);
    }

    let fallback_stem = Path::new(rel_path)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("Untitled")
        .to_string();

    let title = fm_title
        .filter(|s| !s.is_empty())
        .or(heading_title)
        .unwrap_or(fallback_stem);

    ParsedMarkdown {
        title,
        tags,
        content: body.trim().to_string(),
    }
}

fn split_frontmatter(raw: &str) -> (Option<&str>, &str) {
    let normalized = raw.strip_prefix('\u{FEFF}').unwrap_or(raw);
    let Some(after_open) = normalized
        .strip_prefix("---\n")
        .or_else(|| normalized.strip_prefix("---\r\n"))
    else {
        return (None, normalized);
    };

    let mut offset = 0usize;
    for line in after_open.split_inclusive('\n') {
        let trimmed = line.trim();
        if trimmed == "---" || trimmed == "..." {
            let fm = &after_open[..offset];
            let body = &after_open[offset + line.len()..];
            return (Some(fm), body);
        }
        offset += line.len();
    }
    (None, normalized)
}

fn parse_frontmatter(fm: &str, title_out: &mut Option<String>, tags_out: &mut Vec<String>) {
    let mut in_tags_list = false;
    for raw_line in fm.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }

        if in_tags_list {
            if let Some(item) = line.strip_prefix("- ") {
                push_unique_tag(tags_out, item);
                continue;
            }
            in_tags_list = false;
        }

        if let Some((key, val)) = line.split_once(':') {
            let key = key.trim().to_lowercase();
            let val = val.trim();
            match key.as_str() {
                "title" => {
                    let unquoted = strip_quotes(val);
                    if !unquoted.is_empty() {
                        *title_out = Some(unquoted.to_string());
                    }
                }
                "tags" | "tag" => {
                    if val.is_empty() {
                        in_tags_list = true;
                    } else if let Some(inner) =
                        val.strip_prefix('[').and_then(|s| s.strip_suffix(']'))
                    {
                        for piece in inner.split(',') {
                            push_unique_tag(tags_out, piece);
                        }
                    } else {
                        for piece in val.split([',', ' ']) {
                            push_unique_tag(tags_out, piece);
                        }
                    }
                }
                _ => {}
            }
        }
    }
}

fn extract_inline_tags(line: &str, tags_out: &mut Vec<String>) {
    let bytes = line.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'#' {
            let prev_ok = i == 0 || bytes[i - 1].is_ascii_whitespace() || bytes[i - 1] == b'(';
            if prev_ok && i + 1 < bytes.len() {
                let start = i + 1;
                let mut end = start;
                while end < bytes.len()
                    && (bytes[end].is_ascii_alphanumeric()
                        || matches!(bytes[end], b'_' | b'-' | b'/'))
                {
                    end += 1;
                }
                if end > start {
                    let candidate = &line[start..end];
                    // Ignore pure numbers like `#12` issue references or hex colors `#ff00aa`?
                    // Keep alphanumeric tags containing at least one ASCII letter.
                    if candidate.bytes().any(|b| b.is_ascii_alphabetic()) {
                        push_unique_tag(tags_out, candidate);
                    }
                    i = end;
                    continue;
                }
            }
        }
        i += 1;
    }
}

fn push_unique_tag(tags: &mut Vec<String>, raw: &str) {
    let clean = sanitize_tag(raw);
    if !clean.is_empty() && !tags.contains(&clean) {
        tags.push(clean);
    }
}

fn strip_quotes(val: &str) -> &str {
    val.trim()
        .strip_prefix('"')
        .and_then(|s| s.strip_suffix('"'))
        .or_else(|| {
            val.trim()
                .strip_prefix('\'')
                .and_then(|s| s.strip_suffix('\''))
        })
        .unwrap_or_else(|| val.trim())
}

fn sanitize_single_line(text: &str) -> String {
    text.replace(['\r', '\n'], " ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn escape_yaml_quoted(text: &str) -> String {
    text.replace('\\', "\\\\").replace('"', "\\\"")
}

/// Normalizes a tag to lowercase `[a-z0-9_/-]` (stripping leading `#` and quotes).
pub fn sanitize_tag(raw: &str) -> String {
    let unquoted = strip_quotes(raw).trim_start_matches('#').trim();
    unquoted
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '/'))
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

/// Converts arbitrary text into a safe ASCII filename slug (`[a-z0-9-]`), strictly free of path separators.
pub fn slugify(input: &str, max_len: usize, fallback: &str) -> String {
    let mut slug = String::new();
    let mut last_dash = false;
    for ch in input.chars() {
        let folded = match ch.to_lowercase().next().unwrap_or(ch) {
            'á' | 'à' | 'ä' | 'â' => 'a',
            'é' | 'è' | 'ë' | 'ê' => 'e',
            'í' | 'ì' | 'ï' | 'î' => 'i',
            'ó' | 'ò' | 'ö' | 'ô' => 'o',
            'ú' | 'ù' | 'ü' | 'û' => 'u',
            'ñ' => 'n',
            other => other,
        };
        if folded.is_ascii_alphanumeric() {
            slug.push(folded);
            last_dash = false;
        } else if !slug.is_empty() && !last_dash {
            slug.push('-');
            last_dash = true;
        }
        if slug.len() >= max_len {
            break;
        }
    }
    let trimmed = slug.trim_matches('-');
    if trimmed.is_empty() {
        fallback.to_string()
    } else {
        trimmed.to_string()
    }
}

fn title_case_slug(slug: &str) -> String {
    slug.split('-')
        .filter(|part| !part.is_empty())
        .map(|part| {
            let mut chars = part.chars();
            match chars.next() {
                Some(first) => format!("{}{}", first.to_ascii_uppercase(), chars.as_str()),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn strip_memory_bullet_prefix(line: &str) -> String {
    let trimmed = line.trim();
    let rest = trimmed
        .strip_prefix("- ")
        .or_else(|| trimmed.strip_prefix("* "))
        .unwrap_or(trimmed);
    let bytes = rest.as_bytes();
    let has_iso_date_prefix = bytes.len() >= 12
        && bytes[0] == b'['
        && bytes[11] == b']'
        && bytes[5] == b'-'
        && bytes[8] == b'-'
        && bytes[1..5].iter().all(u8::is_ascii_digit)
        && bytes[6..8].iter().all(u8::is_ascii_digit)
        && bytes[9..11].iter().all(u8::is_ascii_digit);
    let without_date = if has_iso_date_prefix {
        rest[12..].trim()
    } else {
        rest.trim()
    };
    // Strip only trailing inline `#tags` when comparing duplicates, keeping internal `#` intact.
    let mut tokens: Vec<&str> = without_date.split_whitespace().collect();
    while tokens
        .last()
        .is_some_and(|tok| tok.starts_with('#') && tok.len() > 1)
    {
        tokens.pop();
    }
    tokens.join(" ")
}

fn normalize_rel_path(rel_path: &str) -> Option<String> {
    let trimmed = rel_path.trim().replace('\\', "/");
    if trimmed.is_empty() || trimmed.starts_with('/') {
        return None;
    }
    let mut parts = Vec::new();
    for seg in trimmed.split('/') {
        if seg.is_empty() || seg == "." || seg == ".." || seg.starts_with('.') {
            return None;
        }
        parts.push(seg);
    }
    Some(parts.join("/"))
}

/// Converts Unix timestamp seconds into UTC `(year, month, day)` using Howard Hinnant's civil calendar algorithm.
pub fn civil_from_unix_secs(secs: i64) -> (i32, u32, u32) {
    let days = secs.div_euclid(86_400);
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = (y + if m <= 2 { 1 } else { 0 }) as i32;
    (year, m as u32, d as u32)
}

fn atomic_write_file(target: &Path, bytes: &[u8]) -> Result<(), MemoryError> {
    let file_name = target
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("file");
    let tmp_name = format!(
        ".{file_name}.tmp.{}.{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    );
    let tmp_path = target
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .join(tmp_name);
    std::fs::write(&tmp_path, bytes).map_err(|e| {
        MemoryError::VaultError(format!(
            "Failed to write temporary file '{}': {e}",
            tmp_path.display()
        ))
    })?;
    std::fs::rename(&tmp_path, target).map_err(|e| {
        let _ = std::fs::remove_file(&tmp_path);
        MemoryError::VaultError(format!(
            "Failed to atomically replace '{}': {e}",
            target.display()
        ))
    })
}

fn split_frontmatter_raw(raw: &str) -> (&str, &str) {
    let bom_len = if raw.starts_with('\u{FEFF}') {
        '\u{FEFF}'.len_utf8()
    } else {
        0
    };
    let rest = &raw[bom_len..];
    let open_len = if rest.starts_with("---\n") {
        4
    } else if rest.starts_with("---\r\n") {
        5
    } else {
        return ("", raw);
    };
    let after_open = &rest[open_len..];
    let mut offset = 0usize;
    for line in after_open.split_inclusive('\n') {
        let trimmed = line.trim();
        if trimmed == "---" || trimmed == "..." {
            let split_at = bom_len + open_len + offset + line.len();
            return (&raw[..split_at], &raw[split_at..]);
        }
        offset += line.len();
    }
    ("", raw)
}

fn is_h1_or_h2_heading(line: &str) -> bool {
    let trimmed = line.trim_start();
    trimmed.starts_with("# ") || trimmed.starts_with("## ") || trimmed == "#" || trimmed == "##"
}

/// Strips optional leading YAML frontmatter (`--- ... ---`), returning clean Markdown body text.
pub fn strip_yaml_frontmatter(raw: &str) -> &str {
    split_frontmatter(raw).1.trim()
}

fn sanitize_trait_line(raw: &str, max_chars: usize) -> String {
    let single = sanitize_single_line(raw);
    // Reject YAML frontmatter delimiters or Markdown headings BEFORE removing list bullet prefixes.
    if single.starts_with("---") || single.starts_with("...") || single.starts_with('#') {
        return String::new();
    }
    let stripped = single
        .strip_prefix("- ")
        .or_else(|| single.strip_prefix("* "))
        .or_else(|| single.strip_prefix("• "))
        .unwrap_or(&single)
        .trim();
    if stripped.is_empty()
        || stripped.starts_with('#')
        || stripped.starts_with("---")
        || stripped.starts_with("...")
    {
        return String::new();
    }
    if stripped.chars().count() <= max_chars {
        stripped.to_string()
    } else {
        stripped
            .chars()
            .take(max_chars)
            .collect::<String>()
            .trim_end()
            .to_string()
    }
}

/// Returns current UTC date formatted as `YYYY-MM-DD` without external date crate overhead.
pub fn today_utc_ymd() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let (y, m, d) = civil_from_unix_secs(secs);
    format!("{y:04}-{m:02}-{d:02}")
}

/// Returns current UTC time formatted as `HH:MM`.
pub fn now_utc_hm() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let secs_of_day = secs % 86_400;
    let hour = secs_of_day / 3_600;
    let minute = (secs_of_day % 3_600) / 60;
    format!("{hour:02}:{minute:02}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_civil_from_unix_secs_known_dates() {
        assert_eq!(civil_from_unix_secs(0), (1970, 1, 1));
        // 2024-02-29 leap day
        assert_eq!(civil_from_unix_secs(1_709_164_800), (2024, 2, 29));
        // 2026-12-28
        assert_eq!(civil_from_unix_secs(1_798_416_000), (2026, 12, 28));
    }

    #[test]
    fn test_slugify_handles_accents_and_path_traversal() {
        assert_eq!(
            slugify("Configuración de Audio & PipeWire!", 64, "note"),
            "configuracion-de-audio-pipewire"
        );
        assert_eq!(slugify("../../etc/passwd", 40, "facts"), "etc-passwd");
        assert_eq!(slugify("///...", 40, "facts"), "facts");
    }

    #[test]
    fn test_parse_markdown_extracts_frontmatter_heading_and_inline_tags() {
        let md = r#"---
title: "Nobara Audio Setup"
tags: [nobara, pipewire]
---

# Ignored Because Frontmatter Title Wins

Configured echo-cancel for #navi and #rust/async.
```bash
# not-a-tag-inside-code-fence
echo hi
```
Issue #42 is not a tag.
"#;
        let parsed = parse_markdown("01_Memory/audio.md", md);
        assert_eq!(parsed.title, "Nobara Audio Setup");
        assert_eq!(
            parsed.tags,
            vec!["nobara", "pipewire", "navi", "rust/async"]
        );
        assert!(parsed.content.contains("Configured echo-cancel"));
    }

    #[test]
    fn test_parse_markdown_falls_back_to_heading_then_filename() {
        let with_heading = "# My Heading\n\nBody text";
        assert_eq!(
            parse_markdown("03_Notes/raw.md", with_heading).title,
            "My Heading"
        );

        let no_heading = "Just plain text without heading";
        assert_eq!(
            parse_markdown("03_Notes/2026-12-28-quick.md", no_heading).title,
            "2026-12-28-quick"
        );
    }

    #[test]
    fn test_content_hash_is_deterministic_and_sensitive() {
        let h1 = content_hash(b"hello navi");
        let h2 = content_hash(b"hello navi");
        let h3 = content_hash(b"hello navi!");
        assert_eq!(h1.len(), 32);
        assert_eq!(h1, h2);
        assert_ne!(h1, h3);
    }
}
