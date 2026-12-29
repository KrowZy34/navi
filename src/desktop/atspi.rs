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

const ATSPI_REGISTRY_DEST: &str = "org.a11y.atspi.Registry";
const ATSPI_ROOT_PATH: &str = "/org/a11y/atspi/accessible/root";
const ATSPI_CACHE_PATH: &str = "/org/a11y/atspi/cache";
const ATSPI_ACCESSIBLE_IFACE: &str = "org.a11y.atspi.Accessible";
const ATSPI_CACHE_IFACE: &str = "org.a11y.atspi.Cache";
const ATSPI_TEXT_IFACE: &str = "org.a11y.atspi.Text";
const DBUS_PROPS_IFACE: &str = "org.freedesktop.DBus.Properties";

// Verified AT-SPI2 AtspiStateType bit indices (at-spi2-core 2.x on Fedora/Nobara 44)
const STATE_ACTIVE: u32 = 1;
const STATE_CHECKED: u32 = 4;
const STATE_EDITABLE: u32 = 7;
const STATE_EXPANDED: u32 = 10;
const STATE_FOCUSED: u32 = 12;
const STATE_SELECTED: u32 = 23;
const STATE_SHOWING: u32 = 25;
const STATE_VISIBLE: u32 = 30;

/// Bounded inspection limits preventing prompt flooding on `num_ctx = 4096` hardware.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AtspiInspectOptions {
    pub max_depth: usize,
    pub max_nodes: usize,
    pub max_summary_chars: usize,
}

impl Default for AtspiInspectOptions {
    fn default() -> Self {
        Self {
            max_depth: DEFAULT_ATSPI_MAX_DEPTH,
            max_nodes: DEFAULT_ATSPI_MAX_NODES,
            max_summary_chars: DEFAULT_ATSPI_MAX_SUMMARY_CHARS,
        }
    }
}

impl AtspiInspectOptions {
    pub fn clamped(self) -> Self {
        Self {
            max_depth: self.max_depth.clamp(1, MAX_ATSPI_DEPTH),
            max_nodes: self.max_nodes.clamp(10, MAX_ATSPI_NODES),
            max_summary_chars: self.max_summary_chars.clamp(400, 4000),
        }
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
        7 => "check-box",
        11 => "combo-box",
        16 => "dialog",
        23 => "frame",
        29 => "label",
        31 => "list",
        32 => "list-item",
        35 => "menu-item",
        37 => "page-tab",
        38 => "page-tab-list",
        39 => "panel",
        40 => "password-text",
        44 => "radio-button",
        54 => "status-bar",
        56 => "table-cell",
        61 => "text",
        62 => "toggle-button",
        63 => "tool-bar",
        65 => "tree",
        75 => "application",
        79 => "entry",
        83 => "heading",
        88 => "link",
        91 => "tree-item",
        95 => "document-web",
        _ => "unknown",
    }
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
        // Require at least one path segment character after `/`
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

/// Condenses raw AT-SPI2 nodes into a bounded, password-redacted summary safe for `num_ctx = 4096`.
pub fn summarize_atspi_nodes(
    app_name: impl Into<String>,
    pid: i32,
    nodes: &[AtspiNode],
    upstream_truncated: bool,
    options: AtspiInspectOptions,
) -> AtspiWindowSnapshot {
    let opts = options.clamped();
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
            focused_element = Some(format!("[{norm_role}] {label}"));
        }

        if !password {
            // Detect filesystem paths only on visible/active/focused controls (avoid hidden tabs)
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
                        active_paths.push(c.to_string());
                    }
                }
            }

            if norm_role == "page-tab"
                && (node.selected || node.active || node.focused)
                && active_tabs.len() < 8
                && seen_tabs.insert(label.clone())
            {
                active_tabs.push(label.clone());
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
                && selected_items.len() < 20
                && seen_selected.insert(label.clone())
            {
                selected_items.push(label.clone());
            }
        }

        // Skip unnamed/noisy structural containers unless explicitly focused or active
        let include_in_visible = (node.showing || node.focused || node.selected || node.active)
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

        let line_len = line.chars().count() + 1;
        if used_chars + line_len > opts.max_summary_chars {
            truncated = true;
            break;
        }
        used_chars += line_len;
        visible_items.push(line);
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
pub fn parse_busctl_accessible_props(raw: &str) -> (String, String, i32) {
    let Ok(val) = serde_json::from_str::<serde_json::Value>(raw) else {
        return (String::new(), String::new(), 0);
    };
    let Some(map) = val["data"]
        .as_array()
        .and_then(|a| a.first())
        .and_then(|v| v.as_object())
    else {
        return (String::new(), String::new(), 0);
    };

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

    (name, description, child_count)
}

/// Parses `org.a11y.atspi.Cache.GetItems` (`a((so)(so)(so)a(so)assusau)`) for a target bus name.
pub fn parse_busctl_cache_items(raw: &str, target_bus: &str) -> Vec<AtspiNode> {
    let Ok(val) = serde_json::from_str::<serde_json::Value>(raw) else {
        return Vec::new();
    };
    let Some(items) = val["data"]
        .as_array()
        .and_then(|a| a.first())
        .and_then(|v| v.as_array())
    else {
        return Vec::new();
    };

    let mut parent_map: HashMap<String, String> = HashMap::new();
    let mut raw_nodes: Vec<(String, AtspiNode)> = Vec::new();

    for item in items {
        let Some(fields) = item.as_array() else {
            continue;
        };
        if fields.len() < 9 {
            continue;
        }
        let Some(node_pair) = fields[0].as_array() else {
            continue;
        };
        let bus = node_pair.first().and_then(|v| v.as_str()).unwrap_or("");
        let path = node_pair.get(1).and_then(|v| v.as_str()).unwrap_or("");
        if bus != target_bus || path.is_empty() {
            continue;
        }

        if let Some(parent_pair) = fields[2].as_array()
            && let Some(parent_path) = parent_pair.get(1).and_then(|v| v.as_str())
            && !parent_path.is_empty()
        {
            parent_map.insert(path.to_string(), parent_path.to_string());
        }

        let name = fields[5].as_str().unwrap_or("").to_string();
        let role_id = fields[6].as_u64().unwrap_or(0) as u32;
        let role = role_id_to_name(role_id).to_string();
        let description = fields[7].as_str().unwrap_or("").to_string();
        let state_words: Vec<u32> = fields[8]
            .as_array()
            .map(|arr| {
                arr.iter()
                    .filter_map(|v| v.as_u64().map(|n| n as u32))
                    .collect()
            })
            .unwrap_or_default();
        let states = decode_atspi_state_bits(&state_words);

        raw_nodes.push((
            path.to_string(),
            AtspiNode {
                depth: 0,
                role,
                name,
                description,
                text: None,
                focused: states.focused,
                selected: states.selected,
                active: states.active,
                showing: states.showing || states.visible,
                checked: states.checked,
            },
        ));
    }

    // Compute bounded depths from parent pointers
    raw_nodes
        .into_iter()
        .map(|(path, mut node)| {
            let mut depth = 0usize;
            let mut cur = path.as_str();
            let mut visited = HashSet::new();
            while let Some(parent) = parent_map.get(cur) {
                if !visited.insert(parent.as_str()) || depth > MAX_ATSPI_DEPTH {
                    break;
                }
                depth += 1;
                cur = parent.as_str();
            }
            node.depth = depth;
            node
        })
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

    async fn run_busctl(&self, args: &[&str]) -> Result<String, DesktopError> {
        let mut cmd = tokio::process::Command::new(&self.busctl_bin);
        cmd.args(args).kill_on_drop(true);
        let out = tokio::time::timeout(self.call_timeout, cmd.output())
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

    async fn resolve_a11y_bus_address(&self) -> Result<String, DesktopError> {
        let raw = self
            .run_busctl(&[
                "--user",
                "--json=short",
                "call",
                "org.a11y.Bus",
                "/org/a11y/bus",
                "org.a11y.Bus",
                "GetAddress",
            ])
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

    async fn call_a11y(&self, addr_arg: &str, args: &[&str]) -> Result<String, DesktopError> {
        let mut full_args = Vec::with_capacity(args.len() + 3);
        full_args.push(addr_arg);
        full_args.push("--json=short");
        full_args.push("call");
        full_args.extend_from_slice(args);
        self.run_busctl(&full_args).await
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

        let bus_address = self.resolve_a11y_bus_address().await?;
        let addr_arg = format!("--address={bus_address}");

        let apps_raw = self
            .call_a11y(
                &addr_arg,
                &[
                    ATSPI_REGISTRY_DEST,
                    ATSPI_ROOT_PATH,
                    ATSPI_ACCESSIBLE_IFACE,
                    "GetChildren",
                ],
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
                .call_a11y(
                    &addr_arg,
                    &[
                        "org.freedesktop.DBus",
                        "/org/freedesktop/DBus",
                        "org.freedesktop.DBus",
                        "GetConnectionUnixProcessID",
                        "s",
                        &bus_name,
                    ],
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

        // Read application display name from root Accessible properties
        let root_props_raw = self
            .call_a11y(
                &addr_arg,
                &[
                    &target_bus,
                    &target_root,
                    DBUS_PROPS_IFACE,
                    "GetAll",
                    "s",
                    ATSPI_ACCESSIBLE_IFACE,
                ],
            )
            .await
            .unwrap_or_default();
        let (root_name, _, _) = parse_busctl_accessible_props(&root_props_raw);
        let app_name = if !root_name.is_empty() {
            root_name
        } else {
            app_hint.unwrap_or("unknown").to_string()
        };

        // Fast path: single-call AT-SPI2 Cache.GetItems when populated for this application
        if let Ok(cache_raw) = self
            .call_a11y(
                &addr_arg,
                &[
                    ATSPI_REGISTRY_DEST,
                    ATSPI_CACHE_PATH,
                    ATSPI_CACHE_IFACE,
                    "GetItems",
                ],
            )
            .await
        {
            let cached_nodes = parse_busctl_cache_items(&cache_raw, &target_bus);
            if !cached_nodes.is_empty() {
                return Ok(summarize_atspi_nodes(
                    app_name,
                    matched_pid,
                    &cached_nodes,
                    false,
                    opts,
                ));
            }
        }

        // Bounded BFS traversal over `org.a11y.atspi.Accessible` with strict depth/node/time caps
        let mut queue = VecDeque::new();
        let mut visited_paths = HashSet::new();
        let mut collected = Vec::new();
        let mut truncated = false;

        visited_paths.insert((target_bus.clone(), target_root.clone()));
        queue.push_back((target_bus, target_root, 0usize));

        while let Some((bus, obj_path, depth)) = queue.pop_front() {
            if collected.len() >= opts.max_nodes || Instant::now() >= deadline {
                truncated = true;
                break;
            }

            let props_raw = self
                .call_a11y(
                    &addr_arg,
                    &[
                        &bus,
                        &obj_path,
                        DBUS_PROPS_IFACE,
                        "GetAll",
                        "s",
                        ATSPI_ACCESSIBLE_IFACE,
                    ],
                )
                .await
                .unwrap_or_default();
            let (name, description, child_count) = parse_busctl_accessible_props(&props_raw);

            let role = self
                .call_a11y(
                    &addr_arg,
                    &[&bus, &obj_path, ATSPI_ACCESSIBLE_IFACE, "GetRoleName"],
                )
                .await
                .ok()
                .and_then(|r| parse_busctl_string(&r))
                .unwrap_or_else(|| "unknown".to_string());

            let state_bits = self
                .call_a11y(
                    &addr_arg,
                    &[&bus, &obj_path, ATSPI_ACCESSIBLE_IFACE, "GetState"],
                )
                .await
                .ok()
                .map(|r| parse_busctl_state_bits(&r))
                .unwrap_or_default();
            let states = decode_atspi_state_bits(&state_bits);

            // Never invoke Text.GetText on password fields!
            let mut text = None;
            if !is_password_role(&role) && Instant::now() < deadline {
                let ifaces = self
                    .call_a11y(
                        &addr_arg,
                        &[&bus, &obj_path, ATSPI_ACCESSIBLE_IFACE, "GetInterfaces"],
                    )
                    .await
                    .ok()
                    .map(|r| parse_busctl_string_array(&r))
                    .unwrap_or_default();
                if ifaces.iter().any(|i| i == ATSPI_TEXT_IFACE) {
                    let cap_str = MAX_ATSPI_NODE_TEXT_CHARS.to_string();
                    if let Ok(text_raw) = self
                        .call_a11y(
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
                        )
                        .await
                    {
                        text = parse_busctl_string(&text_raw).filter(|t| !t.trim().is_empty());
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
                showing: states.showing || states.visible,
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

            if let Ok(children_raw) = self
                .call_a11y(
                    &addr_arg,
                    &[&bus, &obj_path, ATSPI_ACCESSIBLE_IFACE, "GetChildren"],
                )
                .await
            {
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
        }

        Ok(summarize_atspi_nodes(
            app_name,
            matched_pid,
            &collected,
            truncated,
            opts,
        ))
    }
}

/// Deterministic mock AT-SPI2 client routing registered per-PID trees through `summarize_atspi_nodes`.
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
        let entry = self.trees.lock().unwrap().get(&pid).cloned();
        match entry {
            Some((app_name, nodes)) => {
                Ok(summarize_atspi_nodes(app_name, pid, &nodes, false, options))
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
            (
                "xdg-desktop-portal-gtk".to_string(),
                "Portal".to_string(),
                2
            )
        );
        assert_eq!(
            parse_busctl_state_bits(r#"{"type":"au","data":[[1073745920,0]]}"#),
            vec![1_073_745_920, 0]
        );
    }

    #[test]
    fn test_parse_busctl_cache_items_reconstructs_tree_depths_and_states() {
        let showing_selected = (1u32 << STATE_SHOWING) | (1u32 << STATE_SELECTED);
        let cache_json = format!(
            r#"{{"type":"a((so)(so)(so)a(so)assusau)","data":[[
                [[":1.9","/org/a11y/atspi/accessible/root"],[":1.9","/org/a11y/atspi/accessible/root"],["",""],[[":1.9","/org/a11y/atspi/accessible/1"]],["org.a11y.atspi.Accessible"],"dolphin",75,"",[0,0]],
                [[":1.9","/org/a11y/atspi/accessible/1"],[":1.9","/org/a11y/atspi/accessible/root"],[":1.9","/org/a11y/atspi/accessible/root"],[],["org.a11y.atspi.Accessible"],"Cargo.toml",32,"",[{showing_selected},0]]
            ]]}}"#
        );
        let nodes = parse_busctl_cache_items(&cache_json, ":1.9");
        assert_eq!(nodes.len(), 2);
        assert_eq!(nodes[0].role, "application");
        assert_eq!(nodes[0].depth, 0);
        assert_eq!(nodes[1].role, "list-item");
        assert_eq!(nodes[1].depth, 1);
        assert!(nodes[1].selected);
        assert!(nodes[1].showing);
    }
}
