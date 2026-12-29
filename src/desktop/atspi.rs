use crate::desktop::error::DesktopError;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Mutex;
use std::time::{Duration, Instant};

pub const DEFAULT_ATSPI_MAX_DEPTH: usize = 6;
pub const MAX_ATSPI_DEPTH: usize = 10;
pub const DEFAULT_ATSPI_MAX_NODES: usize = 80;
pub const MAX_ATSPI_NODES: usize = 150;
pub const DEFAULT_ATSPI_MAX_SUMMARY_CHARS: usize = 2400;
pub const MAX_ATSPI_CHILDREN_PER_NODE: usize = 40;
pub const MAX_ATSPI_NODE_TEXT_CHARS: usize = 240;
const MAX_ATSPI_CACHE_TEXT_HYDRATIONS: usize = 24;

const ATSPI_REGISTRY_DEST: &str = "org.a11y.atspi.Registry";
const ATSPI_ROOT_PATH: &str = "/org/a11y/atspi/accessible/root";
const ATSPI_CACHE_PATH: &str = "/org/a11y/atspi/cache";
const ATSPI_ACCESSIBLE_IFACE: &str = "org.a11y.atspi.Accessible";
const ATSPI_CACHE_IFACE: &str = "org.a11y.atspi.Cache";
const ATSPI_TEXT_IFACE: &str = "org.a11y.atspi.Text";
const DBUS_PROPS_IFACE: &str = "org.freedesktop.DBus.Properties";

const CACHE_SIG_ATSPI_2_58: &str = "a((so)(so)(so)iiassusau)";
const CACHE_SIG_LEGACY_QT: &str = "a((so)(so)(so)a(so)assusau)";

// Verified AT-SPI2 AtspiStateType bit indices (at-spi2-core 2.x on Fedora/Nobara 44)
const STATE_ACTIVE: u32 = 1;
const STATE_CHECKED: u32 = 4;
const STATE_EDITABLE: u32 = 7;
const STATE_EXPANDED: u32 = 10;
const STATE_FOCUSED: u32 = 12;
const STATE_SELECTED: u32 = 23;
const STATE_SHOWING: u32 = 25;
const STATE_VISIBLE: u32 = 30;

/// Bounded inspection limits and target-window identity hints preventing prompt flooding
/// and cross-window misattribution when multiple windows share a PID.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AtspiInspectOptions {
    pub max_depth: usize,
    pub max_nodes: usize,
    pub max_summary_chars: usize,
    /// Optional Niri window title used to select the matching top-level accessible frame/dialog.
    pub window_title: Option<String>,
    /// True when multiple Niri windows share the target PID, requiring unambiguous window match.
    pub shared_pid: bool,
}

impl Default for AtspiInspectOptions {
    fn default() -> Self {
        Self {
            max_depth: DEFAULT_ATSPI_MAX_DEPTH,
            max_nodes: DEFAULT_ATSPI_MAX_NODES,
            max_summary_chars: DEFAULT_ATSPI_MAX_SUMMARY_CHARS,
            window_title: None,
            shared_pid: false,
        }
    }
}

impl AtspiInspectOptions {
    pub fn clamped(mut self) -> Self {
        self.max_depth = self.max_depth.clamp(1, MAX_ATSPI_DEPTH);
        self.max_nodes = self.max_nodes.clamp(10, MAX_ATSPI_NODES);
        self.max_summary_chars = self.max_summary_chars.clamp(400, 4000);
        self.window_title = self
            .window_title
            .map(|t| t.trim().to_string())
            .filter(|t| !t.is_empty());
        self
    }
}

/// Decoded AT-SPI2 boolean state flags from the 64-bit `GetState()` bitfield (`[lo, hi]`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct AtspiStates {
    pub active: bool,
    pub checked: bool,
    pub editable: bool,
    pub expanded: bool,
    pub focused: bool,
    pub selected: bool,
    pub showing: bool,
    pub visible: bool,
}

fn has_state_bit(words: &[u32], bit: u32) -> bool {
    let idx = (bit / 32) as usize;
    let shift = bit % 32;
    words
        .get(idx)
        .is_some_and(|word| (word & (1u32 << shift)) != 0)
}

/// Decodes an AT-SPI2 `au` state bitmask into typed boolean flags.
pub fn decode_atspi_state_bits(words: &[u32]) -> AtspiStates {
    AtspiStates {
        active: has_state_bit(words, STATE_ACTIVE),
        checked: has_state_bit(words, STATE_CHECKED),
        editable: has_state_bit(words, STATE_EDITABLE),
        expanded: has_state_bit(words, STATE_EXPANDED),
        focused: has_state_bit(words, STATE_FOCUSED),
        selected: has_state_bit(words, STATE_SELECTED),
        showing: has_state_bit(words, STATE_SHOWING),
        visible: has_state_bit(words, STATE_VISIBLE),
    }
}

/// Maps numeric AT-SPI2 `AtspiRole` IDs (used in `Cache.GetItems`) to canonical role names.
pub fn role_id_to_name(role_id: u32) -> &'static str {
    match role_id {
        0 => "invalid",
        2 => "alert",
        7 => "check-box",
        8 => "check-menu-item",
        10 => "column-header",
        11 => "combo-box",
        16 => "dialog",
        17 => "directory-pane",
        19 => "file-chooser",
        23 => "frame",
        26 => "icon",
        29 => "label",
        31 => "list",
        32 => "list-item",
        33 => "menu",
        34 => "menu-bar",
        35 => "menu-item",
        37 => "page-tab",
        38 => "page-tab-list",
        39 => "panel",
        40 => "password-text",
        43 => "button",
        44 => "radio-button",
        45 => "radio-menu-item",
        51 => "slider",
        52 => "spin-button",
        54 => "status-bar",
        55 => "table",
        56 => "table-cell",
        60 => "terminal",
        61 => "text",
        62 => "toggle-button",
        63 => "tool-bar",
        65 => "tree",
        66 => "tree-table",
        67 => "unknown",
        69 => "window",
        73 => "paragraph",
        75 => "application",
        76 => "autocomplete",
        77 => "editbar",
        79 => "entry",
        81 => "caption",
        82 => "document-frame",
        83 => "heading",
        85 => "section",
        88 => "link",
        90 => "table-row",
        91 => "tree-item",
        94 => "document-text",
        95 => "document-web",
        98 => "list-box",
        101 => "notification",
        102 => "info-bar",
        104 => "title-bar",
        116 => "static",
        130 => "switch",
        _ => "unknown",
    }
}

fn is_priority_text_role(norm_role: &str) -> bool {
    matches!(
        norm_role,
        "entry"
            | "text"
            | "editbar"
            | "spin-button"
            | "combo-box"
            | "autocomplete"
            | "document-text"
            | "paragraph"
            | "terminal"
    )
}

/// Returns `true` for password input roles whose contents MUST always be redacted.
pub fn is_password_role(role: &str) -> bool {
    let norm = role.trim().to_lowercase().replace('_', "-");
    norm == "password-text" || norm == "password text"
}

/// Single accessibility node captured from a GTK3/4 or Qt/KDE application tree.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AtspiNode {
    pub depth: usize,
    pub role: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(default)]
    pub focused: bool,
    #[serde(default)]
    pub selected: bool,
    #[serde(default)]
    pub active: bool,
    #[serde(default)]
    pub showing: bool,
    #[serde(default)]
    pub checked: bool,
}

/// Compact, bounded UI summary extracted from an application's AT-SPI2 accessibility tree.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AtspiWindowSnapshot {
    pub app_name: String,
    pub pid: i32,
    pub nodes_visited: usize,
    pub truncated: bool,
    pub focused_element: Option<String>,
    pub active_tabs: Vec<String>,
    pub active_paths: Vec<String>,
    pub selected_items: Vec<String>,
    pub visible_items: Vec<String>,
}

impl AtspiWindowSnapshot {
    /// Total characters across all textual summary fields (bounded by `max_summary_chars`).
    pub fn total_summary_chars(&self) -> usize {
        let focused_len = self
            .focused_element
            .as_ref()
            .map(|s| s.chars().count())
            .unwrap_or(0);
        let tabs_len: usize = self.active_tabs.iter().map(|s| s.chars().count()).sum();
        let paths_len: usize = self.active_paths.iter().map(|s| s.chars().count()).sum();
        let sel_len: usize = self.selected_items.iter().map(|s| s.chars().count()).sum();
        let vis_len: usize = self.visible_items.iter().map(|s| s.chars().count()).sum();
        focused_len + tabs_len + paths_len + sel_len + vis_len
    }
}

fn normalize_role(role: &str) -> String {
    role.trim().to_lowercase().replace([' ', '_'], "-")
}

fn sanitize_ui_text(raw: &str, max_chars: usize) -> String {
    let compact: String = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    if compact.chars().count() <= max_chars {
        compact
    } else {
        let prefix: String = compact.chars().take(max_chars).collect();
        format!("{prefix}…")
    }
}

fn looks_like_path(text: &str) -> bool {
    let trimmed = text.trim();
    if trimmed.len() < 2 || trimmed.len() > 260 {
        return false;
    }
    if trimmed.starts_with("file://") || trimmed.starts_with("~/") {
        return true;
    }
    if trimmed.starts_with('/') && !trimmed.contains('\n') {
        return trimmed[1..]
            .chars()
            .any(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | '.'));
    }
    false
}

fn is_container_noise_role(norm_role: &str) -> bool {
    matches!(
        norm_role,
        "panel"
            | "filler"
            | "scroll-pane"
            | "split-pane"
            | "viewport"
            | "layered-pane"
            | "root-pane"
            | "glass-pane"
            | "separator"
            | "grouping"
            | "unknown"
    )
}

fn try_consume_budget(used: &mut usize, limit: usize, item_chars: usize) -> bool {
    if used.saturating_add(item_chars) <= limit {
        *used += item_chars;
        true
    } else {
        false
    }
}

/// Picks the single matching top-level window index among `candidates` `(Option<name>, active_or_focused)`.
///
/// Fails closed whenever candidate enumeration is incomplete (`candidates_incomplete == true` or any
/// candidate's title failed to read):
/// - For `shared_pid == true`, returns `Err(DesktopError::AtspiUnavailable)` so an unread or omitted
///   duplicate window can never cause another window's subtree to be returned as "unique".
/// - For `shared_pid == false`, returns `Ok(None)` so bounded unscoped traversal proceeds with truncation.
fn pick_top_level_window_index(
    candidates: &[(Option<String>, bool)],
    candidates_incomplete: bool,
    window_title: Option<&str>,
    shared_pid: bool,
    pid: i32,
) -> Result<Option<usize>, DesktopError> {
    let any_unresolved = candidates_incomplete || candidates.iter().any(|(name, _)| name.is_none());

    if candidates.is_empty() {
        if shared_pid {
            return Err(DesktopError::AtspiUnavailable(format!(
                "Multiple windows share PID {pid} and AT-SPI2 exposed no top-level window candidates for '{}'",
                window_title.unwrap_or("unknown")
            )));
        }
        return Ok(None);
    }
    if any_unresolved {
        if shared_pid {
            return Err(DesktopError::AtspiUnavailable(format!(
                "Multiple windows share PID {pid} and top-level AT-SPI2 window candidates were incomplete for '{}'",
                window_title.unwrap_or("unknown")
            )));
        }
        return Ok(None);
    }
    if candidates.len() == 1 && !shared_pid {
        return Ok(Some(0));
    }

    if let Some(title) = window_title.map(str::trim).filter(|t| !t.is_empty()) {
        let q = title.to_lowercase();

        // Tier 1: Unique exact case-insensitive match
        let exact: Vec<usize> = candidates
            .iter()
            .enumerate()
            .filter(|(_, (name, _))| {
                name.as_deref()
                    .is_some_and(|n| n.trim().to_lowercase() == q)
            })
            .map(|(i, _)| i)
            .collect();
        if exact.len() == 1 {
            return Ok(Some(exact[0]));
        }
        if exact.len() > 1 && shared_pid {
            return Err(DesktopError::AtspiUnavailable(format!(
                "Multiple windows share PID {pid} with duplicate AT-SPI2 title '{}'",
                title
            )));
        }

        // Tier 2: Unique substring match in either direction (only when there were no exact matches)
        if exact.is_empty() {
            let sub: Vec<usize> = candidates
                .iter()
                .enumerate()
                .filter(|(_, (name, _))| {
                    name.as_deref().is_some_and(|raw| {
                        let n = raw.trim().to_lowercase();
                        !n.is_empty() && (n.contains(&q) || q.contains(&n))
                    })
                })
                .map(|(i, _)| i)
                .collect();
            if sub.len() == 1 {
                return Ok(Some(sub[0]));
            }
        }
    }

    // Tier 3: Unique active/focused window when title wasn't sufficient and PID is not shared
    if !shared_pid {
        let active: Vec<usize> = candidates
            .iter()
            .enumerate()
            .filter(|(_, (_, is_active))| *is_active)
            .map(|(i, _)| i)
            .collect();
        if active.len() == 1 {
            return Ok(Some(active[0]));
        }
        return Ok(None);
    }

    Err(DesktopError::AtspiUnavailable(format!(
        "Multiple windows share PID {pid} and target window '{}' could not be unambiguously matched in AT-SPI2",
        window_title.unwrap_or("unknown")
    )))
}

fn select_window_subtree_range<T, FDepth, FName, FActive>(
    items: &[T],
    window_title: Option<&str>,
    shared_pid: bool,
    pid: i32,
    get_depth: FDepth,
    get_name: FName,
    is_active: FActive,
) -> Result<Option<(usize, usize)>, DesktopError>
where
    FDepth: Fn(&T) -> usize,
    FName: Fn(&T) -> String,
    FActive: Fn(&T) -> bool,
{
    let top_level_indices: Vec<usize> = items
        .iter()
        .enumerate()
        .filter(|(_, item)| get_depth(item) == 1)
        .map(|(i, _)| i)
        .collect();

    if top_level_indices.is_empty() {
        if shared_pid {
            return Err(DesktopError::AtspiUnavailable(format!(
                "Multiple windows share PID {pid} and AT-SPI2 exposed no top-level window subtree for '{}'",
                window_title.unwrap_or("unknown")
            )));
        }
        return Ok(None);
    }
    if top_level_indices.len() == 1 && !shared_pid {
        return Ok(None);
    }

    let candidates: Vec<(Option<String>, bool)> = top_level_indices
        .iter()
        .map(|&idx| {
            let item = &items[idx];
            (Some(get_name(item)), is_active(item))
        })
        .collect();

    let Some(chosen_pos) =
        pick_top_level_window_index(&candidates, false, window_title, shared_pid, pid)?
    else {
        return Ok(None);
    };

    let start_idx = top_level_indices[chosen_pos];
    let end_idx = top_level_indices
        .get(chosen_pos + 1)
        .copied()
        .unwrap_or(items.len());
    Ok(Some((start_idx, end_idx)))
}

/// Filters a flat pre-order application tree (`depth == 0` app root, `depth == 1` top-level windows)
/// strictly to the target window subtree when multiple windows exist or `shared_pid` is set.
pub fn filter_window_subtree(
    nodes: &[AtspiNode],
    window_title: Option<&str>,
    shared_pid: bool,
    pid: i32,
) -> Result<Vec<AtspiNode>, DesktopError> {
    let Some((start_idx, end_idx)) = select_window_subtree_range(
        nodes,
        window_title,
        shared_pid,
        pid,
        |n| n.depth,
        |n| n.name.clone(),
        |n| n.active || n.focused,
    )?
    else {
        return Ok(nodes.to_vec());
    };

    let mut filtered = Vec::with_capacity((end_idx - start_idx) + 1);
    if let Some(root) = nodes.first()
        && root.depth == 0
    {
        filtered.push(root.clone());
    }
    filtered.extend_from_slice(&nodes[start_idx..end_idx]);
    Ok(filtered)
}

#[derive(Debug, Clone)]
struct CachedAtspiEntry {
    bus: String,
    object_path: String,
    role_id: u32,
    has_text_iface: bool,
    node: AtspiNode,
}

fn filter_cached_window_subtree(
    entries: &[CachedAtspiEntry],
    window_title: Option<&str>,
    shared_pid: bool,
    pid: i32,
) -> Result<Vec<CachedAtspiEntry>, DesktopError> {
    let Some((start_idx, end_idx)) = select_window_subtree_range(
        entries,
        window_title,
        shared_pid,
        pid,
        |e| e.node.depth,
        |e| e.node.name.clone(),
        |e| e.node.active || e.node.focused,
    )?
    else {
        return Ok(entries.to_vec());
    };

    let mut filtered = Vec::with_capacity((end_idx - start_idx) + 1);
    if let Some(root) = entries.first()
        && root.node.depth == 0
    {
        filtered.push(root.clone());
    }
    filtered.extend_from_slice(&entries[start_idx..end_idx]);
    Ok(filtered)
}

/// Condenses raw AT-SPI2 nodes into a bounded, password-redacted summary strictly enforcing
/// ONE shared character budget (`max_summary_chars`) across ALL returned summary fields.
pub fn summarize_atspi_nodes(
    app_name: impl Into<String>,
    pid: i32,
    nodes: &[AtspiNode],
    upstream_truncated: bool,
    options: &AtspiInspectOptions,
) -> AtspiWindowSnapshot {
    let opts = options.clone().clamped();
    let mut truncated = upstream_truncated;
    let mut focused_element: Option<String> = None;
    let mut active_tabs = Vec::new();
    let mut active_paths = Vec::new();
    let mut selected_items = Vec::new();
    let mut visible_items = Vec::new();

    let mut seen_tabs = HashSet::new();
    let mut seen_paths = HashSet::new();
    let mut seen_selected = HashSet::new();
    let mut seen_visible = HashSet::new();

    let mut visited = 0usize;
    let mut used_chars = 0usize;

    for node in nodes {
        if node.depth > opts.max_depth {
            truncated = true;
            continue;
        }
        if visited >= opts.max_nodes {
            truncated = true;
            break;
        }
        visited += 1;

        let norm_role = normalize_role(&node.role);
        let password = is_password_role(&norm_role);

        let label = if password {
            "[REDACTED]".to_string()
        } else {
            let primary = sanitize_ui_text(&node.name, MAX_ATSPI_NODE_TEXT_CHARS);
            let text_val = node
                .text
                .as_deref()
                .map(|t| sanitize_ui_text(t, MAX_ATSPI_NODE_TEXT_CHARS))
                .unwrap_or_default();
            let desc = sanitize_ui_text(&node.description, 120);

            if !primary.is_empty() && !text_val.is_empty() && primary != text_val {
                sanitize_ui_text(&format!("{primary}: {text_val}"), MAX_ATSPI_NODE_TEXT_CHARS)
            } else if !text_val.is_empty() {
                text_val
            } else if !primary.is_empty() {
                primary
            } else {
                desc
            }
        };

        if label.is_empty() {
            continue;
        }

        if node.focused && focused_element.is_none() {
            let entry = format!("[{norm_role}] {label}");
            if try_consume_budget(
                &mut used_chars,
                opts.max_summary_chars,
                entry.chars().count(),
            ) {
                focused_element = Some(entry);
            } else {
                truncated = true;
            }
        }

        if !password {
            // Detect filesystem paths strictly on SHOWING, focused, or active controls (never hidden tabs)
            if node.showing || node.focused || node.active || norm_role == "frame" {
                let candidates = [
                    node.text.as_deref().unwrap_or(""),
                    node.name.as_str(),
                    node.description.as_str(),
                ];
                for cand in candidates {
                    let c = cand.trim();
                    if looks_like_path(c)
                        && active_paths.len() < 8
                        && seen_paths.insert(c.to_string())
                    {
                        if try_consume_budget(
                            &mut used_chars,
                            opts.max_summary_chars,
                            c.chars().count(),
                        ) {
                            active_paths.push(c.to_string());
                        } else {
                            truncated = true;
                        }
                    }
                }
            }

            if norm_role == "page-tab"
                && (node.selected || node.active || node.focused)
                && active_tabs.len() < 8
                && seen_tabs.insert(label.clone())
            {
                if try_consume_budget(
                    &mut used_chars,
                    opts.max_summary_chars,
                    label.chars().count(),
                ) {
                    active_tabs.push(label.clone());
                } else {
                    truncated = true;
                }
            }

            let selectable_role = matches!(
                norm_role.as_str(),
                "list-item"
                    | "tree-item"
                    | "table-cell"
                    | "menu-item"
                    | "check-box"
                    | "radio-button"
                    | "toggle-button"
            );
            if selectable_role
                && (node.selected || node.checked)
                && (node.showing || node.focused || node.active)
                && selected_items.len() < 20
                && seen_selected.insert(label.clone())
            {
                if try_consume_budget(
                    &mut used_chars,
                    opts.max_summary_chars,
                    label.chars().count(),
                ) {
                    selected_items.push(label.clone());
                } else {
                    truncated = true;
                }
            }
        }

        // Skip hidden/non-showing nodes and unnamed container noise unless focused or active
        let include_in_visible = (node.showing || node.focused || node.active)
            && (!is_container_noise_role(&norm_role) || node.focused);
        if !include_in_visible {
            continue;
        }

        let indent = "  ".repeat(node.depth.min(4));
        let mut flags = Vec::new();
        if node.focused {
            flags.push("focused");
        }
        if node.selected {
            flags.push("selected");
        }
        if node.checked {
            flags.push("checked");
        }
        let flag_suffix = if flags.is_empty() {
            String::new()
        } else {
            format!(" ({})", flags.join(","))
        };
        let line = format!("{indent}[{norm_role}] {label}{flag_suffix}");

        let dedup_key = format!("{norm_role}:{label}");
        if !seen_visible.insert(dedup_key) {
            continue;
        }

        if try_consume_budget(
            &mut used_chars,
            opts.max_summary_chars,
            line.chars().count(),
        ) {
            visible_items.push(line);
        } else {
            truncated = true;
            break;
        }
    }

    AtspiWindowSnapshot {
        app_name: app_name.into(),
        pid,
        nodes_visited: visited,
        truncated,
        focused_element,
        active_tabs,
        active_paths,
        selected_items,
        visible_items,
    }
}

/// Parses `{"type":"s","data":["..."]}` returned by `busctl --json=short`.
pub fn parse_busctl_string(raw: &str) -> Option<String> {
    let val: serde_json::Value = serde_json::from_str(raw).ok()?;
    val["data"]
        .as_array()?
        .first()?
        .as_str()
        .map(str::to_string)
}

/// Parses `{"type":"u","data":[1234]}` returned by `busctl --json=short`.
pub fn parse_busctl_u32(raw: &str) -> Option<u32> {
    let val: serde_json::Value = serde_json::from_str(raw).ok()?;
    val["data"].as_array()?.first()?.as_u64().map(|n| n as u32)
}

/// Parses `{"type":"a(so)","data":[[[":1.2","/org/..."], ...]]}` returned by `GetChildren`.
pub fn parse_busctl_children(raw: &str) -> Vec<(String, String)> {
    let Ok(val) = serde_json::from_str::<serde_json::Value>(raw) else {
        return Vec::new();
    };
    let Some(outer) = val["data"].as_array().and_then(|a| a.first()) else {
        return Vec::new();
    };
    let Some(entries) = outer.as_array() else {
        return Vec::new();
    };
    entries
        .iter()
        .filter_map(|pair| {
            let arr = pair.as_array()?;
            let bus = arr.first()?.as_str()?.to_string();
            let path = arr.get(1)?.as_str()?.to_string();
            Some((bus, path))
        })
        .collect()
}

/// Parses `{"type":"au","data":[[lo, hi]]}` returned by `GetState`.
pub fn parse_busctl_state_bits(raw: &str) -> Vec<u32> {
    let Ok(val) = serde_json::from_str::<serde_json::Value>(raw) else {
        return Vec::new();
    };
    let Some(arr) = val["data"]
        .as_array()
        .and_then(|a| a.first())
        .and_then(|v| v.as_array())
    else {
        return Vec::new();
    };
    arr.iter()
        .filter_map(|n| n.as_u64().map(|v| v as u32))
        .collect()
}

/// Parses `{"type":"as","data":[["org.a11y.atspi.Accessible", ...]]}` returned by `GetInterfaces`.
pub fn parse_busctl_string_array(raw: &str) -> Vec<String> {
    let Ok(val) = serde_json::from_str::<serde_json::Value>(raw) else {
        return Vec::new();
    };
    let Some(arr) = val["data"]
        .as_array()
        .and_then(|a| a.first())
        .and_then(|v| v.as_array())
    else {
        return Vec::new();
    };
    arr.iter()
        .filter_map(|s| s.as_str().map(str::to_string))
        .collect()
}

/// Parses `{"type":"a{sv}","data":[{"Name":{"type":"s","data":"..."}, ...}]}` returned by `Properties.GetAll`.
pub fn parse_busctl_accessible_props(raw: &str) -> Option<(String, String, i32)> {
    let val = serde_json::from_str::<serde_json::Value>(raw).ok()?;
    let map = val["data"]
        .as_array()
        .and_then(|a| a.first())
        .and_then(|v| v.as_object())?;

    let name = map
        .get("Name")
        .and_then(|v| v["data"].as_str())
        .unwrap_or("")
        .to_string();
    let description = map
        .get("Description")
        .and_then(|v| v["data"].as_str())
        .unwrap_or("")
        .to_string();
    let child_count = map
        .get("ChildCount")
        .and_then(|v| v["data"].as_i64())
        .unwrap_or(0) as i32;

    Some((name, description, child_count))
}

/// Decodes `org.a11y.atspi.Cache.GetItems` supporting BOTH documented AT-SPI2 signatures:
/// - AT-SPI2 2.58+ (`a((so)(so)(so)iiassusau)` — field 5 interfaces, fields 6..=9 name/role/desc/states)
/// - Legacy Qt (`a((so)(so)(so)a(so)assusau)` — field 4 interfaces, fields 5..=8 name/role/desc/states)
///
/// Retains `(bus, object_path, role_id, has_text_iface)` so the fast path can hydrate `Text.GetText`
/// values for bounded non-password controls. Rejects unsupported or malformed payloads cleanly by
/// returning an empty `Vec` so BFS fallback executes.
fn parse_busctl_cache_entries(raw: &str, target_bus: &str) -> Vec<CachedAtspiEntry> {
    let Ok(val) = serde_json::from_str::<serde_json::Value>(raw) else {
        return Vec::new();
    };
    let (min_fields, ifaces_idx, name_idx, role_idx, desc_idx, state_idx) =
        match val["type"].as_str() {
            Some(CACHE_SIG_ATSPI_2_58) => (10usize, 5usize, 6usize, 7usize, 8usize, 9usize),
            Some(CACHE_SIG_LEGACY_QT) => (9usize, 4usize, 5usize, 6usize, 7usize, 8usize),
            _ => return Vec::new(),
        };

    let Some(items) = val["data"]
        .as_array()
        .and_then(|a| a.first())
        .and_then(|v| v.as_array())
    else {
        return Vec::new();
    };

    let mut parent_map: HashMap<String, String> = HashMap::new();
    let mut children_map: HashMap<String, Vec<String>> = HashMap::new();
    let mut entry_map: HashMap<String, CachedAtspiEntry> = HashMap::new();
    let mut order: Vec<String> = Vec::new();

    for item in items {
        let Some(fields) = item.as_array() else {
            return Vec::new();
        };
        if fields.len() < min_fields {
            return Vec::new();
        }
        let Some(node_pair) = fields[0].as_array() else {
            return Vec::new();
        };
        let bus = node_pair.first().and_then(|v| v.as_str()).unwrap_or("");
        let path = node_pair.get(1).and_then(|v| v.as_str()).unwrap_or("");
        if bus != target_bus || path.is_empty() {
            continue;
        }

        // Fail closed on malformed numeric role IDs so password-text can never be misclassified.
        let Some(role_id) = fields[role_idx].as_u64().map(|v| v as u32) else {
            return Vec::new();
        };

        if let Some(parent_pair) = fields[2].as_array()
            && let Some(parent_path) = parent_pair.get(1).and_then(|v| v.as_str())
            && !parent_path.is_empty()
            && parent_path != path
        {
            parent_map.insert(path.to_string(), parent_path.to_string());
            children_map
                .entry(parent_path.to_string())
                .or_default()
                .push(path.to_string());
        }

        let has_text_iface = fields[ifaces_idx]
            .as_array()
            .is_some_and(|arr| arr.iter().any(|v| v.as_str() == Some(ATSPI_TEXT_IFACE)));
        let name = fields[name_idx].as_str().unwrap_or("").to_string();
        let role = role_id_to_name(role_id).to_string();
        let description = fields[desc_idx].as_str().unwrap_or("").to_string();
        let state_words: Vec<u32> = fields[state_idx]
            .as_array()
            .map(|arr| {
                arr.iter()
                    .filter_map(|v| v.as_u64().map(|n| n as u32))
                    .collect()
            })
            .unwrap_or_default();
        let states = decode_atspi_state_bits(&state_words);

        if !entry_map.contains_key(path) {
            order.push(path.to_string());
        }
        entry_map.insert(
            path.to_string(),
            CachedAtspiEntry {
                bus: bus.to_string(),
                object_path: path.to_string(),
                role_id,
                has_text_iface,
                node: AtspiNode {
                    depth: 0,
                    role,
                    name,
                    description,
                    text: None,
                    focused: states.focused,
                    selected: states.selected,
                    active: states.active,
                    // Strictly preserve SHOWING (do not conflate VISIBLE with SHOWING!)
                    showing: states.showing,
                    checked: states.checked,
                },
            },
        );
    }

    // Reconstruct pre-order DFS traversal from root(s) so depth-1 window subtrees remain contiguous
    let roots: Vec<String> = order
        .iter()
        .filter(|p| {
            parent_map
                .get(*p)
                .is_none_or(|parent| !entry_map.contains_key(parent))
        })
        .cloned()
        .collect();

    let mut result = Vec::with_capacity(entry_map.len());
    let mut visited = HashSet::new();
    let mut stack: Vec<(String, usize)> = roots.into_iter().rev().map(|r| (r, 0)).collect();

    while let Some((path, depth)) = stack.pop() {
        if !visited.insert(path.clone()) {
            continue;
        }
        if let Some(mut entry) = entry_map.remove(&path) {
            entry.node.depth = depth.min(MAX_ATSPI_DEPTH + 1);
            result.push(entry);
        }
        if let Some(kids) = children_map.get(&path) {
            for kid in kids.iter().rev() {
                if !visited.contains(kid) {
                    stack.push((kid.clone(), depth + 1));
                }
            }
        }
    }

    result
}

/// Decodes `org.a11y.atspi.Cache.GetItems` supporting BOTH documented AT-SPI2 signatures:
/// - AT-SPI2 2.58+ (`a((so)(so)(so)iiassusau)` — fields 6..=9 for name/role/desc/states)
/// - Legacy Qt (`a((so)(so)(so)a(so)assusau)` — fields 5..=8 for name/role/desc/states)
///
/// Rejects unsupported signatures cleanly by returning an empty `Vec` so BFS fallback executes.
pub fn parse_busctl_cache_items(raw: &str, target_bus: &str) -> Vec<AtspiNode> {
    parse_busctl_cache_entries(raw, target_bus)
        .into_iter()
        .map(|entry| entry.node)
        .collect()
}

/// Checks `/proc/<pid>/stat` parent chain (up to 3 hops) to see if `candidate_pid` is an ancestor
/// or descendant of `target_pid` (handling launcher wrappers cleanly).
fn pid_matches_or_related(candidate_pid: i32, target_pid: i32) -> bool {
    if candidate_pid <= 0 || target_pid <= 0 {
        return false;
    }
    if candidate_pid == target_pid {
        return true;
    }
    is_ancestor_within(candidate_pid, target_pid, 3)
        || is_ancestor_within(target_pid, candidate_pid, 3)
}

fn read_ppid(pid: i32) -> Option<i32> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let after_comm = stat.rsplit_once(')')?.1;
    let mut fields = after_comm.split_whitespace();
    let _state = fields.next()?;
    fields.next()?.parse::<i32>().ok().filter(|&p| p > 0)
}

fn is_ancestor_within(ancestor: i32, mut pid: i32, max_hops: usize) -> bool {
    for _ in 0..max_hops {
        let Some(ppid) = read_ppid(pid) else {
            return false;
        };
        if ppid == ancestor {
            return true;
        }
        if ppid <= 1 || ppid == pid {
            return false;
        }
        pid = ppid;
    }
    false
}

/// Async trait for reading structured UI trees from Linux's AT-SPI2 accessibility bus (`0 MB` VRAM).
pub trait AtspiClient: Send + Sync {
    fn inspect_pid(
        &self,
        pid: i32,
        app_hint: Option<&str>,
        options: AtspiInspectOptions,
    ) -> impl std::future::Future<Output = Result<AtspiWindowSnapshot, DesktopError>> + Send;
}

/// Zero-dependency production AT-SPI2 client backed by systemd's native `busctl --json=short`.
#[derive(Debug, Clone)]
pub struct BusctlAtspiClient {
    busctl_bin: String,
    call_timeout: Duration,
    total_deadline: Duration,
}

impl Default for BusctlAtspiClient {
    fn default() -> Self {
        Self::new()
    }
}

impl BusctlAtspiClient {
    pub fn new() -> Self {
        Self {
            busctl_bin: "busctl".to_string(),
            call_timeout: Duration::from_millis(1200),
            total_deadline: Duration::from_secs(3),
        }
    }

    pub fn with_busctl_bin(mut self, bin: impl Into<String>) -> Self {
        self.busctl_bin = bin.into();
        self
    }

    async fn run_busctl_until(
        &self,
        args: &[&str],
        deadline: Instant,
    ) -> Result<String, DesktopError> {
        let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
            return Err(DesktopError::AtspiFailed(
                "AT-SPI2 inspection deadline exceeded".to_string(),
            ));
        };
        if remaining.is_zero() {
            return Err(DesktopError::AtspiFailed(
                "AT-SPI2 inspection deadline exceeded".to_string(),
            ));
        }

        let effective_timeout = self.call_timeout.min(remaining);
        let mut cmd = tokio::process::Command::new(&self.busctl_bin);
        cmd.args(args).kill_on_drop(true);
        let out = tokio::time::timeout(effective_timeout, cmd.output())
            .await
            .map_err(|_| DesktopError::AtspiFailed("Timed out calling busctl".to_string()))?
            .map_err(|e| {
                DesktopError::AtspiUnavailable(format!(
                    "Failed to invoke '{}' for AT-SPI2: {e}",
                    self.busctl_bin
                ))
            })?;

        if !out.status.success() {
            let stderr = String::from_utf8_lossy(&out.stderr);
            return Err(DesktopError::AtspiFailed(stderr.trim().to_string()));
        }
        Ok(String::from_utf8_lossy(&out.stdout).to_string())
    }

    async fn resolve_a11y_bus_address(&self, deadline: Instant) -> Result<String, DesktopError> {
        let raw = self
            .run_busctl_until(
                &[
                    "--user",
                    "--json=short",
                    "call",
                    "org.a11y.Bus",
                    "/org/a11y/bus",
                    "org.a11y.Bus",
                    "GetAddress",
                ],
                deadline,
            )
            .await
            .map_err(|e| {
                DesktopError::AtspiUnavailable(format!(
                    "AT-SPI2 session accessibility bus is not active ({e})"
                ))
            })?;

        parse_busctl_string(&raw)
            .filter(|s| !s.trim().is_empty())
            .ok_or_else(|| {
                DesktopError::AtspiUnavailable(
                    "AT-SPI2 returned an empty accessibility bus address".to_string(),
                )
            })
    }

    async fn call_a11y_until(
        &self,
        addr_arg: &str,
        args: &[&str],
        deadline: Instant,
    ) -> Result<String, DesktopError> {
        let mut full_args = Vec::with_capacity(args.len() + 3);
        full_args.push(addr_arg);
        full_args.push("--json=short");
        full_args.push("call");
        full_args.extend_from_slice(args);
        self.run_busctl_until(&full_args, deadline).await
    }
}

impl AtspiClient for BusctlAtspiClient {
    async fn inspect_pid(
        &self,
        pid: i32,
        app_hint: Option<&str>,
        options: AtspiInspectOptions,
    ) -> Result<AtspiWindowSnapshot, DesktopError> {
        let opts = options.clamped();
        let deadline = Instant::now() + self.total_deadline;

        let bus_address = self.resolve_a11y_bus_address(deadline).await?;
        let addr_arg = format!("--address={bus_address}");

        let apps_raw = self
            .call_a11y_until(
                &addr_arg,
                &[
                    ATSPI_REGISTRY_DEST,
                    ATSPI_ROOT_PATH,
                    ATSPI_ACCESSIBLE_IFACE,
                    "GetChildren",
                ],
                deadline,
            )
            .await
            .map_err(|e| {
                DesktopError::AtspiUnavailable(format!("Failed to list AT-SPI2 apps: {e}"))
            })?;

        let registered_apps = parse_busctl_children(&apps_raw);
        if registered_apps.is_empty() {
            return Err(DesktopError::AtspiUnavailable(
                "No applications are currently registered on the AT-SPI2 bus".to_string(),
            ));
        }

        // Match exact PID first, then parent/child related PID (never fall back to unrelated apps)
        let mut exact_match: Option<(String, String, i32)> = None;
        let mut related_match: Option<(String, String, i32)> = None;

        for (bus_name, root_path) in registered_apps {
            if Instant::now() >= deadline {
                break;
            }
            let pid_raw = self
                .call_a11y_until(
                    &addr_arg,
                    &[
                        "org.freedesktop.DBus",
                        "/org/freedesktop/DBus",
                        "org.freedesktop.DBus",
                        "GetConnectionUnixProcessID",
                        "s",
                        &bus_name,
                    ],
                    deadline,
                )
                .await;
            let Ok(pid_json) = pid_raw else {
                continue;
            };
            let Some(app_pid) = parse_busctl_u32(&pid_json).map(|p| p as i32) else {
                continue;
            };
            if app_pid == pid {
                exact_match = Some((bus_name, root_path, app_pid));
                break;
            }
            if related_match.is_none() && pid_matches_or_related(app_pid, pid) {
                related_match = Some((bus_name, root_path, app_pid));
            }
        }

        let Some((target_bus, target_root, matched_pid)) = exact_match.or(related_match) else {
            return Err(DesktopError::AtspiUnavailable(format!(
                "Application '{}' (PID {pid}) does not expose an AT-SPI2 accessibility tree",
                app_hint.unwrap_or("unknown")
            )));
        };

        // Propagate root property read failure instead of returning an empty `available: true` tree.
        let root_props_raw = self
            .call_a11y_until(
                &addr_arg,
                &[
                    &target_bus,
                    &target_root,
                    DBUS_PROPS_IFACE,
                    "GetAll",
                    "s",
                    ATSPI_ACCESSIBLE_IFACE,
                ],
                deadline,
            )
            .await?;
        let (root_name, root_desc, root_child_count) =
            parse_busctl_accessible_props(&root_props_raw).ok_or_else(|| {
                DesktopError::AtspiFailed(
                    "Malformed root Accessible properties from AT-SPI2".to_string(),
                )
            })?;
        let app_name = if !root_name.is_empty() {
            root_name.clone()
        } else {
            app_hint.unwrap_or("unknown").to_string()
        };

        // Fast path: query the matched APPLICATION's Cache.GetItems (`target_bus`) supporting both
        // signatures, scope to the target window, and hydrate bounded non-password `Text.GetText` values.
        if let Ok(cache_raw) = self
            .call_a11y_until(
                &addr_arg,
                &[&target_bus, ATSPI_CACHE_PATH, ATSPI_CACHE_IFACE, "GetItems"],
                deadline,
            )
            .await
        {
            let cached_entries = parse_busctl_cache_entries(&cache_raw, &target_bus);
            let cache_usable =
                cached_entries.len() > 1 || (cached_entries.len() == 1 && root_child_count == 0);
            if cache_usable {
                let mut scoped_entries = filter_cached_window_subtree(
                    &cached_entries,
                    opts.window_title.as_deref(),
                    opts.shared_pid,
                    matched_pid,
                )?;

                let mut priority_indices = Vec::new();
                let mut secondary_indices = Vec::new();
                let mut visitable = 0usize;
                for (idx, entry) in scoped_entries.iter().enumerate() {
                    if entry.node.depth > opts.max_depth {
                        continue;
                    }
                    if visitable >= opts.max_nodes {
                        break;
                    }
                    visitable += 1;

                    // Fail closed: NEVER call Text.GetText on password, invalid, or unknown roles.
                    let role_safe_for_text = entry.role_id != 0
                        && entry.role_id != 40
                        && entry.role_id != 67
                        && !is_password_role(&entry.node.role);
                    if !entry.has_text_iface
                        || !role_safe_for_text
                        || !(entry.node.showing || entry.node.focused || entry.node.active)
                    {
                        continue;
                    }

                    let norm_role = normalize_role(&entry.node.role);
                    if entry.node.focused || is_priority_text_role(&norm_role) {
                        priority_indices.push(idx);
                    } else {
                        secondary_indices.push(idx);
                    }
                }

                let mut cache_truncated = false;
                let cap_str = MAX_ATSPI_NODE_TEXT_CHARS.to_string();
                for (hydrated, idx) in priority_indices
                    .into_iter()
                    .chain(secondary_indices)
                    .enumerate()
                {
                    if hydrated >= MAX_ATSPI_CACHE_TEXT_HYDRATIONS || Instant::now() >= deadline {
                        cache_truncated = true;
                        break;
                    }
                    let bus = scoped_entries[idx].bus.clone();
                    let obj_path = scoped_entries[idx].object_path.clone();
                    match self
                        .call_a11y_until(
                            &addr_arg,
                            &[
                                &bus,
                                &obj_path,
                                ATSPI_TEXT_IFACE,
                                "GetText",
                                "ii",
                                "0",
                                &cap_str,
                            ],
                            deadline,
                        )
                        .await
                    {
                        Ok(text_raw) => {
                            scoped_entries[idx].node.text =
                                parse_busctl_string(&text_raw).filter(|t| !t.trim().is_empty());
                        }
                        Err(_) => {
                            cache_truncated = true;
                        }
                    }
                }

                let scoped_nodes: Vec<AtspiNode> =
                    scoped_entries.into_iter().map(|entry| entry.node).collect();
                return Ok(summarize_atspi_nodes(
                    app_name,
                    matched_pid,
                    &scoped_nodes,
                    cache_truncated,
                    &opts,
                ));
            }
        }

        // Bounded BFS traversal over `org.a11y.atspi.Accessible` with per-window disambiguation
        let root_children_raw = if root_child_count != 0 {
            self.call_a11y_until(
                &addr_arg,
                &[
                    &target_bus,
                    &target_root,
                    ATSPI_ACCESSIBLE_IFACE,
                    "GetChildren",
                ],
                deadline,
            )
            .await?
        } else {
            String::new()
        };
        let top_level_children = if root_children_raw.is_empty() {
            Vec::new()
        } else {
            parse_busctl_children(&root_children_raw)
        };

        let mut collected = vec![AtspiNode {
            depth: 0,
            role: "application".to_string(),
            name: root_name,
            description: root_desc,
            text: None,
            focused: false,
            selected: false,
            active: false,
            showing: true,
            checked: false,
        }];
        let mut queue = VecDeque::new();
        let mut visited_paths = HashSet::new();
        visited_paths.insert((target_bus.clone(), target_root.clone()));
        let mut truncated = false;

        // Check candidate completeness BEFORE applying MAX_ATSPI_CHILDREN_PER_NODE so we never
        // infer false title uniqueness or lose truncation tracking on apps with > 40 windows.
        let top_level_exceeded_limit = top_level_children.len() > MAX_ATSPI_CHILDREN_PER_NODE;
        if top_level_exceeded_limit {
            if opts.shared_pid {
                return Err(DesktopError::AtspiUnavailable(format!(
                    "Application PID {matched_pid} exposes {} top-level AT-SPI2 windows (exceeds limit {MAX_ATSPI_CHILDREN_PER_NODE}); cannot reliably verify uniqueness for '{}'",
                    top_level_children.len(),
                    opts.window_title.as_deref().unwrap_or("unknown")
                )));
            }
            truncated = true;
        }

        let inspected_top: Vec<(String, String)> = top_level_children
            .into_iter()
            .take(MAX_ATSPI_CHILDREN_PER_NODE)
            .collect();

        // Disambiguate top-level window when multiple frames exist or multiple Niri windows share PID.
        // Skip candidate probing when top-level children already exceeded the cap (!shared_pid),
        // since incomplete candidates cannot prove uniqueness and unscoped traversal already runs.
        let selected_top_level: Vec<(String, String)> = if !top_level_exceeded_limit
            && (inspected_top.len() > 1 || opts.shared_pid)
        {
            let mut candidates = Vec::with_capacity(inspected_top.len());
            let mut candidates_incomplete = false;
            for (cbus, cpath) in &inspected_top {
                let cname = self
                    .call_a11y_until(
                        &addr_arg,
                        &[
                            cbus,
                            cpath,
                            DBUS_PROPS_IFACE,
                            "GetAll",
                            "s",
                            ATSPI_ACCESSIBLE_IFACE,
                        ],
                        deadline,
                    )
                    .await
                    .ok()
                    .and_then(|r| parse_busctl_accessible_props(&r))
                    .map(|(n, _, _)| n);
                if cname.is_none() {
                    if opts.shared_pid {
                        return Err(DesktopError::AtspiUnavailable(format!(
                            "Failed to read top-level AT-SPI2 window title for shared PID {matched_pid}; cannot verify uniqueness for '{}'",
                            opts.window_title.as_deref().unwrap_or("unknown")
                        )));
                    }
                    candidates_incomplete = true;
                    truncated = true;
                }
                let cstates = self
                    .call_a11y_until(
                        &addr_arg,
                        &[cbus, cpath, ATSPI_ACCESSIBLE_IFACE, "GetState"],
                        deadline,
                    )
                    .await
                    .ok()
                    .map(|r| decode_atspi_state_bits(&parse_busctl_state_bits(&r)))
                    .unwrap_or_default();
                candidates.push((cname, cstates.active || cstates.focused));
            }
            match pick_top_level_window_index(
                &candidates,
                candidates_incomplete,
                opts.window_title.as_deref(),
                opts.shared_pid,
                matched_pid,
            )? {
                Some(idx) => vec![inspected_top[idx].clone()],
                None => inspected_top,
            }
        } else {
            inspected_top
        };

        for (cbus, cpath) in selected_top_level {
            if visited_paths.insert((cbus.clone(), cpath.clone())) {
                queue.push_back((cbus, cpath, 1usize));
            }
        }

        while let Some((bus, obj_path, depth)) = queue.pop_front() {
            if collected.len() >= opts.max_nodes || Instant::now() >= deadline {
                truncated = true;
                break;
            }

            // Fail-closed: resolve role FIRST; if role cannot be determined, skip node entirely
            // so a password-text control can never bypass redaction or invoke Text.GetText!
            let Some(role) = self
                .call_a11y_until(
                    &addr_arg,
                    &[&bus, &obj_path, ATSPI_ACCESSIBLE_IFACE, "GetRoleName"],
                    deadline,
                )
                .await
                .ok()
                .and_then(|r| parse_busctl_string(&r))
                .filter(|r| !r.trim().is_empty())
            else {
                truncated = true;
                continue;
            };

            let Some((name, description, child_count)) = self
                .call_a11y_until(
                    &addr_arg,
                    &[
                        &bus,
                        &obj_path,
                        DBUS_PROPS_IFACE,
                        "GetAll",
                        "s",
                        ATSPI_ACCESSIBLE_IFACE,
                    ],
                    deadline,
                )
                .await
                .ok()
                .and_then(|r| parse_busctl_accessible_props(&r))
            else {
                truncated = true;
                continue;
            };

            let states = match self
                .call_a11y_until(
                    &addr_arg,
                    &[&bus, &obj_path, ATSPI_ACCESSIBLE_IFACE, "GetState"],
                    deadline,
                )
                .await
            {
                Ok(raw) => decode_atspi_state_bits(&parse_busctl_state_bits(&raw)),
                Err(_) => {
                    truncated = true;
                    AtspiStates::default()
                }
            };

            // Never invoke Text.GetText on password fields!
            let mut text = None;
            if !is_password_role(&role)
                && Instant::now() < deadline
                && let Ok(ifaces_raw) = self
                    .call_a11y_until(
                        &addr_arg,
                        &[&bus, &obj_path, ATSPI_ACCESSIBLE_IFACE, "GetInterfaces"],
                        deadline,
                    )
                    .await
            {
                let ifaces = parse_busctl_string_array(&ifaces_raw);
                if ifaces.iter().any(|i| i == ATSPI_TEXT_IFACE) {
                    let cap_str = MAX_ATSPI_NODE_TEXT_CHARS.to_string();
                    match self
                        .call_a11y_until(
                            &addr_arg,
                            &[
                                &bus,
                                &obj_path,
                                ATSPI_TEXT_IFACE,
                                "GetText",
                                "ii",
                                "0",
                                &cap_str,
                            ],
                            deadline,
                        )
                        .await
                    {
                        Ok(text_raw) => {
                            text = parse_busctl_string(&text_raw).filter(|t| !t.trim().is_empty());
                        }
                        Err(_) => {
                            truncated = true;
                        }
                    }
                }
            }

            collected.push(AtspiNode {
                depth,
                role,
                name,
                description,
                text,
                focused: states.focused,
                selected: states.selected,
                active: states.active,
                // Strictly preserve SHOWING (do not conflate VISIBLE with SHOWING!)
                showing: states.showing,
                checked: states.checked,
            });

            if depth >= opts.max_depth {
                if child_count > 0 {
                    truncated = true;
                }
                continue;
            }
            if child_count == 0 {
                continue;
            }

            match self
                .call_a11y_until(
                    &addr_arg,
                    &[&bus, &obj_path, ATSPI_ACCESSIBLE_IFACE, "GetChildren"],
                    deadline,
                )
                .await
            {
                Ok(children_raw) => {
                    let children = parse_busctl_children(&children_raw);
                    if children.len() > MAX_ATSPI_CHILDREN_PER_NODE {
                        truncated = true;
                    }
                    for (child_bus, child_path) in
                        children.into_iter().take(MAX_ATSPI_CHILDREN_PER_NODE)
                    {
                        if visited_paths.insert((child_bus.clone(), child_path.clone())) {
                            queue.push_back((child_bus, child_path, depth + 1));
                        }
                    }
                }
                Err(_) => {
                    truncated = true;
                }
            }
        }

        Ok(summarize_atspi_nodes(
            app_name,
            matched_pid,
            &collected,
            truncated,
            &opts,
        ))
    }
}

/// Deterministic mock AT-SPI2 client routing registered per-PID trees through `filter_window_subtree`
/// and `summarize_atspi_nodes`.
#[derive(Default)]
pub struct MockAtspiClient {
    trees: Mutex<HashMap<i32, (String, Vec<AtspiNode>)>>,
    queried_pids: Mutex<Vec<i32>>,
}

impl MockAtspiClient {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn register_pid_tree(&self, pid: i32, app_name: impl Into<String>, nodes: Vec<AtspiNode>) {
        self.trees
            .lock()
            .unwrap()
            .insert(pid, (app_name.into(), nodes));
    }

    pub fn queried_pids(&self) -> Vec<i32> {
        self.queried_pids.lock().unwrap().clone()
    }
}

impl AtspiClient for MockAtspiClient {
    async fn inspect_pid(
        &self,
        pid: i32,
        app_hint: Option<&str>,
        options: AtspiInspectOptions,
    ) -> Result<AtspiWindowSnapshot, DesktopError> {
        self.queried_pids.lock().unwrap().push(pid);
        let opts = options.clamped();
        let entry = self.trees.lock().unwrap().get(&pid).cloned();
        match entry {
            Some((app_name, nodes)) => {
                let scoped = filter_window_subtree(
                    &nodes,
                    opts.window_title.as_deref(),
                    opts.shared_pid,
                    pid,
                )?;
                Ok(summarize_atspi_nodes(app_name, pid, &scoped, false, &opts))
            }
            None => Err(DesktopError::AtspiUnavailable(format!(
                "Application '{}' (PID {pid}) does not expose an AT-SPI2 accessibility tree",
                app_hint.unwrap_or("unknown")
            ))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_decode_atspi_state_bits_matches_verified_atspi_constants() {
        let mask = (1u32 << STATE_ACTIVE)
            | (1u32 << STATE_FOCUSED)
            | (1u32 << STATE_SELECTED)
            | (1u32 << STATE_SHOWING)
            | (1u32 << STATE_VISIBLE);
        let decoded = decode_atspi_state_bits(&[mask, 0]);
        assert!(decoded.active);
        assert!(decoded.focused);
        assert!(decoded.selected);
        assert!(decoded.showing);
        assert!(decoded.visible);
        assert!(!decoded.checked);
    }

    #[test]
    fn test_busctl_json_parsers_match_live_nobara_wire_format() {
        assert_eq!(
            parse_busctl_string(r#"{"type":"s","data":["unix:path=/run/user/1000/at-spi/bus_0"]}"#),
            Some("unix:path=/run/user/1000/at-spi/bus_0".to_string())
        );
        assert_eq!(
            parse_busctl_u32(r#"{"type":"u","data":[2706]}"#),
            Some(2706)
        );
        assert_eq!(
            parse_busctl_children(
                r#"{"type":"a(so)","data":[[[":1.2","/org/a11y/atspi/accessible/root"],[":1.4","/org/a11y/atspi/accessible/root"]]]}"#
            ),
            vec![
                (
                    ":1.2".to_string(),
                    "/org/a11y/atspi/accessible/root".to_string()
                ),
                (
                    ":1.4".to_string(),
                    "/org/a11y/atspi/accessible/root".to_string()
                ),
            ]
        );
        let props_json = r#"{"type":"a{sv}","data":[{"Name":{"type":"s","data":"xdg-desktop-portal-gtk"},"Description":{"type":"s","data":"Portal"},"ChildCount":{"type":"i","data":2}}]}"#;
        assert_eq!(
            parse_busctl_accessible_props(props_json),
            Some((
                "xdg-desktop-portal-gtk".to_string(),
                "Portal".to_string(),
                2
            ))
        );
        assert_eq!(parse_busctl_accessible_props("not json"), None);
        assert_eq!(
            parse_busctl_state_bits(r#"{"type":"au","data":[[1073745920,0]]}"#),
            vec![1_073_745_920, 0]
        );
    }

    #[test]
    fn test_parse_busctl_cache_items_decodes_both_2_58_and_legacy_qt_and_strict_showing() {
        let showing_selected = (1u32 << STATE_SHOWING) | (1u32 << STATE_SELECTED);
        let visible_only = 1u32 << STATE_VISIBLE;

        // 1. Legacy Qt signature (`a((so)(so)(so)a(so)assusau)`)
        let legacy_json = format!(
            r#"{{"type":"a((so)(so)(so)a(so)assusau)","data":[[
                [[":1.9","/org/a11y/atspi/accessible/root"],[":1.9","/org/a11y/atspi/accessible/root"],["",""],[[":1.9","/org/a11y/atspi/accessible/1"]],["org.a11y.atspi.Accessible"],"dolphin",75,"",[0,0]],
                [[":1.9","/org/a11y/atspi/accessible/1"],[":1.9","/org/a11y/atspi/accessible/root"],[":1.9","/org/a11y/atspi/accessible/root"],[],["org.a11y.atspi.Accessible"],"Cargo.toml",32,"",[{showing_selected},0]],
                [[":1.9","/org/a11y/atspi/accessible/2"],[":1.9","/org/a11y/atspi/accessible/root"],[":1.9","/org/a11y/atspi/accessible/root"],[],["org.a11y.atspi.Accessible"],"HiddenTabItem",32,"",[{visible_only},0]]
            ]]}}"#
        );
        let legacy_nodes = parse_busctl_cache_items(&legacy_json, ":1.9");
        assert_eq!(legacy_nodes.len(), 3);
        assert_eq!(legacy_nodes[1].name, "Cargo.toml");
        assert!(legacy_nodes[1].showing);
        assert!(legacy_nodes[1].selected);
        assert_eq!(legacy_nodes[2].name, "HiddenTabItem");
        // VISIBLE without SHOWING MUST stay showing = false!
        assert!(!legacy_nodes[2].showing);

        // 2. AT-SPI2 2.58+ signature (`a((so)(so)(so)iiassusau)`)
        let modern_json = format!(
            r#"{{"type":"a((so)(so)(so)iiassusau)","data":[[
                [[":1.5","/org/a11y/atspi/accessible/root"],[":1.5","/org/a11y/atspi/accessible/root"],["",""],0,1,["org.a11y.atspi.Accessible"],"gtk-app",75,"",[0,0]],
                [[":1.5","/org/a11y/atspi/accessible/10"],[":1.5","/org/a11y/atspi/accessible/root"],[":1.5","/org/a11y/atspi/accessible/root"],0,0,["org.a11y.atspi.Accessible"],"README.md",32,"",[{showing_selected},0]]
            ]]}}"#
        );
        let modern_nodes = parse_busctl_cache_items(&modern_json, ":1.5");
        assert_eq!(modern_nodes.len(), 2);
        assert_eq!(modern_nodes[0].name, "gtk-app");
        assert_eq!(modern_nodes[1].name, "README.md");
        assert_eq!(modern_nodes[1].role, "list-item");
        assert!(modern_nodes[1].showing);
        assert!(modern_nodes[1].selected);

        // 3. Unsupported cache signature must be rejected cleanly (empty Vec -> triggers BFS)
        let bad_sig = r#"{"type":"a(su)","data":[[["x",1]]]}"#;
        assert!(parse_busctl_cache_items(bad_sig, ":1.5").is_empty());
    }
}
