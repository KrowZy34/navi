use crate::tools::traits::ToolSecurity;
use serde::{Deserialize, Serialize};
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

static NEXT_ACTION_ID: AtomicU64 = AtomicU64::new(1);

/// Three-tier security classification aligned with ADR-0003.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PolicyLevel {
    /// Immediate read-only operations (inspection, metrics, allowlisted safe queries).
    Level0ReadOnly,
    /// Immediate reversible desktop actions emitting a DMS status indicator.
    Level1Reversible,
    /// Destructive, privileged, arbitrary shell, or unknown actions requiring explicit confirmation.
    Level2ConfirmRequired,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RiskLevel {
    Low,
    Medium,
    High,
    Critical,
}

impl RiskLevel {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Low => "low",
            Self::Medium => "medium",
            Self::High => "high",
            Self::Critical => "critical",
        }
    }
}

/// Evaluated policy verdict for a single tool invocation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PolicyDecision {
    pub level: PolicyLevel,
    pub risk: RiskLevel,
    pub security: ToolSecurity,
    pub reason: String,
    pub command_preview: String,
    pub target: String,
    /// Strictly `false` for privileged/destructive commands (`sudo`, `rm`, `ssh`, `shutdown`, etc.)
    /// or commands with shell metacharacters.
    pub allowlist_eligible: bool,
}

/// Active Level-2 action waiting for explicit user approval or rejection (fail-closed on TTL).
#[derive(Debug, Clone)]
pub struct PendingConfirmation {
    pub action_id: String,
    pub tool: String,
    pub arguments: String,
    pub command: String,
    pub target: String,
    pub risk: RiskLevel,
    pub reason: String,
    pub ttl_secs: u64,
    pub expires_at: Instant,
}

impl PendingConfirmation {
    pub fn new(
        tool: impl Into<String>,
        arguments: impl Into<String>,
        decision: &PolicyDecision,
        ttl_secs: u64,
    ) -> Self {
        let seq = NEXT_ACTION_ID.fetch_add(1, Ordering::Relaxed);
        let ttl = ttl_secs.max(1);
        Self {
            action_id: format!("act-{seq}"),
            tool: tool.into(),
            arguments: arguments.into(),
            command: decision.command_preview.clone(),
            target: decision.target.clone(),
            risk: decision.risk,
            reason: decision.reason.clone(),
            ttl_secs: ttl,
            expires_at: Instant::now() + Duration::from_secs(ttl),
        }
    }

    pub fn is_expired(&self) -> bool {
        Instant::now() >= self.expires_at
    }
}

/// Final outcome returned by a confirmation gate for a Level-2 action.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConfirmationOutcome {
    Approved { source: String },
    Rejected { reason: String },
    TimedOut,
}

impl ConfirmationOutcome {
    pub fn is_approved(&self) -> bool {
        matches!(self, Self::Approved { .. })
    }
}

/// Object-safe async gate pausing `CognitiveEngine` on Level-2 actions until approved, rejected, or expired.
pub trait ConfirmationGate: Send + Sync {
    fn request_confirmation(
        &self,
        pending: PendingConfirmation,
    ) -> Pin<Box<dyn Future<Output = ConfirmationOutcome> + Send + '_>>;
}

/// Verdict produced when parsing spoken user replies while in `State::Confirming`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConfirmationVerdict {
    Approved,
    Rejected,
    /// Ambiguous speech ALWAYS resolves fail-closed to rejection.
    Ambiguous,
}

/// Strictly classifies spoken confirmation phrases; any ambiguity returns `Ambiguous` (fail-closed).
pub fn classify_voice_confirmation(transcript: &str) -> ConfirmationVerdict {
    let cleaned: String = transcript
        .to_lowercase()
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || c.is_whitespace() {
                c
            } else {
                ' '
            }
        })
        .collect();
    let normalized = cleaned
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .replace('á', "a")
        .replace('é', "e")
        .replace('í', "i")
        .replace('ó', "o")
        .replace('ú', "u");

    if normalized.is_empty() {
        return ConfirmationVerdict::Ambiguous;
    }

    let words: Vec<&str> = normalized.split_whitespace().collect();
    let affirmative_words = [
        "si",
        "dale",
        "confirmo",
        "confirmar",
        "apruebo",
        "aprobar",
        "adelante",
        "hazlo",
        "yes",
        "approve",
        "confirm",
    ];
    let negative_words = [
        "no", "cancela", "cancelar", "rechaza", "rechazar", "detente", "para", "cancel", "reject",
        "stop", "abort", "nunca",
    ];

    let has_pos = words.iter().any(|w| affirmative_words.contains(w));
    let has_neg = words.iter().any(|w| negative_words.contains(w));

    // Any contradiction (e.g. "sí pero no") or unrecognized phrasing fails closed as Ambiguous.
    if has_pos && has_neg {
        return ConfirmationVerdict::Ambiguous;
    }
    if has_neg {
        return ConfirmationVerdict::Rejected;
    }
    if has_pos && words.len() <= 4 {
        return ConfirmationVerdict::Approved;
    }

    ConfirmationVerdict::Ambiguous
}

/// Normalizes command text against invisible zero-width chars, fullwidth ASCII, and control-char smuggling.
pub fn normalize_command(raw: &str) -> Result<String, String> {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        // Strip zero-width / soft-hyphen invisible obfuscation characters
        if matches!(
            ch,
            '\u{200B}' | '\u{200C}' | '\u{200D}' | '\u{2060}' | '\u{FEFF}' | '\u{00AD}'
        ) {
            continue;
        }
        // Reject ASCII control characters (including newline/CR smuggling) except space and tab
        if (ch.is_control() && ch != '\t') || ch == '\n' || ch == '\r' {
            return Err("Control character detected in command".to_string());
        }
        // Fold fullwidth ASCII characters (e.g. 'ｓｕｄｏ' -> 'sudo')
        if ('\u{FF01}'..='\u{FF5E}').contains(&ch)
            && let Some(ascii) = char::from_u32((ch as u32) - 0xFEE0)
        {
            out.push(ascii);
            continue;
        }
        // Fold non-ASCII whitespace (NBSP, ideographic space) to regular ASCII space
        if ch.is_whitespace() {
            out.push(' ');
            continue;
        }
        out.push(ch);
    }
    Ok(out.trim().to_string())
}

/// Returns `true` if a command contains shell chaining, piping, redirection, or substitution operators.
pub fn has_shell_metacharacters(cmd: &str) -> bool {
    cmd.contains("&&")
        || cmd.contains("||")
        || cmd.contains(';')
        || cmd.contains('|')
        || cmd.contains("$(")
        || cmd.contains("${")
        || cmd.contains('`')
        || cmd.contains('>')
        || cmd.contains('<')
        || cmd.contains('&')
        || cmd.contains('\n')
        || cmd.contains('\r')
}

fn command_basename(token: &str) -> String {
    let stripped = token.trim_matches(|c| c == '\'' || c == '"' || c == '\\');
    stripped
        .rsplit('/')
        .next()
        .unwrap_or(stripped)
        .to_lowercase()
}

const CRITICAL_BINARIES: &[&str] = &[
    "sudo", "pkexec", "su", "doas", "rm", "rmdir", "shred", "dd", "mkfs", "fdisk", "parted",
    "wipefs", "reboot", "shutdown", "poweroff", "halt",
];

const HIGH_RISK_BINARIES: &[&str] = &[
    "kill",
    "pkill",
    "killall",
    "systemctl",
    "ssh",
    "scp",
    "sftp",
    "rsync",
    "chmod",
    "chown",
    "chattr",
    "mount",
    "umount",
    "iptables",
    "nft",
    "dnf",
    "rpm",
    "pacman",
    "apt",
    "curl",
    "wget",
    "sh",
    "bash",
    "zsh",
    "dash",
    "fish",
    "eval",
    "exec",
    "xargs",
    "env",
    "command",
    "nohup",
    "python",
    "python3",
    "perl",
    "ruby",
    "node",
];

/// Fail-closed 3-tier policy engine evaluating every Navi tool call before execution.
#[derive(Debug, Clone)]
pub struct PolicyEngine {
    safe_terminal_prefixes: Vec<String>,
    confirmation_ttl_secs: u64,
}

impl Default for PolicyEngine {
    fn default() -> Self {
        Self::new(
            vec![
                "git status".to_string(),
                "git diff".to_string(),
                "git log".to_string(),
                "ls".to_string(),
                "pwd".to_string(),
                "cargo test".to_string(),
                "cargo check".to_string(),
            ],
            20,
        )
    }
}

impl PolicyEngine {
    pub fn new(safe_terminal_prefixes: Vec<String>, confirmation_ttl_secs: u64) -> Self {
        Self {
            safe_terminal_prefixes,
            confirmation_ttl_secs: confirmation_ttl_secs.max(1),
        }
    }

    pub fn confirmation_ttl_secs(&self) -> u64 {
        self.confirmation_ttl_secs
    }

    pub fn safe_terminal_prefixes(&self) -> &[String] {
        &self.safe_terminal_prefixes
    }

    pub fn evaluate(&self, tool_name: &str, args: &str) -> PolicyDecision {
        match tool_name {
            // Level 0 — Pure read-only tools
            "get_current_time"
            | "get_system_stats"
            | "get_focused_window"
            | "list_windows"
            | "list_workspaces"
            | "list_kitty_terminals"
            | "read_terminal_screen"
            | "set_conversation_mode" => PolicyDecision {
                level: PolicyLevel::Level0ReadOnly,
                risk: RiskLevel::Low,
                security: ToolSecurity::Safe,
                reason: "Read-only or local companion state tool".to_string(),
                command_preview: format!("{tool_name}({args})"),
                target: "Navi".to_string(),
                allowlist_eligible: true,
            },

            // Volume & media: read-only queries are Level 0; reversible changes are Level 1
            "control_volume" => {
                let action = serde_json::from_str::<serde_json::Value>(args)
                    .ok()
                    .and_then(|v| v["action"].as_str().map(str::to_string))
                    .unwrap_or_else(|| "unknown".to_string());
                if action == "get" {
                    PolicyDecision {
                        level: PolicyLevel::Level0ReadOnly,
                        risk: RiskLevel::Low,
                        security: ToolSecurity::Safe,
                        reason: "Read-only PipeWire volume query".to_string(),
                        command_preview: "wpctl get-volume".to_string(),
                        target: "PipeWire".to_string(),
                        allowlist_eligible: true,
                    }
                } else {
                    PolicyDecision {
                        level: PolicyLevel::Level1Reversible,
                        risk: RiskLevel::Low,
                        security: ToolSecurity::Safe,
                        reason: format!("Reversible PipeWire volume action '{action}'"),
                        command_preview: format!("control_volume({action})"),
                        target: "PipeWire".to_string(),
                        allowlist_eligible: true,
                    }
                }
            }
            "control_media" => {
                let action = serde_json::from_str::<serde_json::Value>(args)
                    .ok()
                    .and_then(|v| v["action"].as_str().map(str::to_string))
                    .unwrap_or_else(|| "unknown".to_string());
                if action == "status" {
                    PolicyDecision {
                        level: PolicyLevel::Level0ReadOnly,
                        risk: RiskLevel::Low,
                        security: ToolSecurity::Safe,
                        reason: "Read-only media metadata query".to_string(),
                        command_preview: "playerctl metadata".to_string(),
                        target: "Media".to_string(),
                        allowlist_eligible: true,
                    }
                } else {
                    PolicyDecision {
                        level: PolicyLevel::Level1Reversible,
                        risk: RiskLevel::Low,
                        security: ToolSecurity::Safe,
                        reason: format!("Reversible media control action '{action}'"),
                        command_preview: format!("control_media({action})"),
                        target: "Media".to_string(),
                        allowlist_eligible: true,
                    }
                }
            }

            // Level 1 — Reversible desktop state transitions
            "switch_workspace" | "rename_workspace" | "focus_window" => PolicyDecision {
                level: PolicyLevel::Level1Reversible,
                risk: RiskLevel::Low,
                security: ToolSecurity::Safe,
                reason: "Reversible Niri desktop navigation action".to_string(),
                command_preview: format!("{tool_name}({args})"),
                target: "Niri".to_string(),
                allowlist_eligible: true,
            },

            // Shell execution tools: strict fail-closed evaluation
            "execute_terminal_command" | "execute_command" => self.evaluate_terminal_command(args),

            // Fail-closed default for any unknown or unlisted tool
            other => PolicyDecision {
                level: PolicyLevel::Level2ConfirmRequired,
                risk: RiskLevel::High,
                security: ToolSecurity::Privileged,
                reason: format!("Unclassified tool '{other}' requires explicit confirmation"),
                command_preview: format!("{other}({args})"),
                target: "System".to_string(),
                allowlist_eligible: false,
            },
        }
    }

    fn evaluate_terminal_command(&self, args: &str) -> PolicyDecision {
        let Ok(parsed) = serde_json::from_str::<serde_json::Value>(args) else {
            return PolicyDecision {
                level: PolicyLevel::Level2ConfirmRequired,
                risk: RiskLevel::High,
                security: ToolSecurity::Privileged,
                reason: "Malformed JSON tool arguments (fail-closed)".to_string(),
                command_preview: args.to_string(),
                target: "Kitty".to_string(),
                allowlist_eligible: false,
            };
        };

        let target = parsed["context"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|ctx| format!("Kitty ({ctx})"))
            .unwrap_or_else(|| "Kitty (active)".to_string());

        let Some(raw_cmd) = parsed["command"].as_str() else {
            return PolicyDecision {
                level: PolicyLevel::Level2ConfirmRequired,
                risk: RiskLevel::High,
                security: ToolSecurity::Privileged,
                reason: "Missing 'command' field (fail-closed)".to_string(),
                command_preview: args.to_string(),
                target,
                allowlist_eligible: false,
            };
        };

        let normalized = match normalize_command(raw_cmd) {
            Ok(cmd) if !cmd.is_empty() => cmd,
            Ok(_) => {
                return PolicyDecision {
                    level: PolicyLevel::Level2ConfirmRequired,
                    risk: RiskLevel::High,
                    security: ToolSecurity::Privileged,
                    reason: "Empty terminal command (fail-closed)".to_string(),
                    command_preview: raw_cmd.to_string(),
                    target,
                    allowlist_eligible: false,
                };
            }
            Err(reason) => {
                return PolicyDecision {
                    level: PolicyLevel::Level2ConfirmRequired,
                    risk: RiskLevel::Critical,
                    security: ToolSecurity::Privileged,
                    reason,
                    command_preview: raw_cmd.to_string(),
                    target,
                    allowlist_eligible: false,
                };
            }
        };

        if has_shell_metacharacters(&normalized) {
            return PolicyDecision {
                level: PolicyLevel::Level2ConfirmRequired,
                risk: RiskLevel::Critical,
                security: ToolSecurity::Privileged,
                reason: "Shell chaining, pipe, redirection, or command substitution detected"
                    .to_string(),
                command_preview: normalized,
                target,
                allowlist_eligible: false,
            };
        }

        let tokens: Vec<String> = normalized
            .split_whitespace()
            .map(command_basename)
            .collect();

        if let Some(critical) = tokens
            .iter()
            .find(|t| CRITICAL_BINARIES.contains(&t.as_str()))
        {
            return PolicyDecision {
                level: PolicyLevel::Level2ConfirmRequired,
                risk: RiskLevel::Critical,
                security: ToolSecurity::Privileged,
                reason: format!(
                    "Destructive or privileged binary '{critical}' requires confirmation"
                ),
                command_preview: normalized,
                target,
                allowlist_eligible: false,
            };
        }

        if let Some(high_risk) = tokens
            .iter()
            .find(|t| HIGH_RISK_BINARIES.contains(&t.as_str()))
        {
            return PolicyDecision {
                level: PolicyLevel::Level2ConfirmRequired,
                risk: RiskLevel::High,
                security: ToolSecurity::Privileged,
                reason: format!(
                    "High-risk or shell-wrapper binary '{high_risk}' requires confirmation"
                ),
                command_preview: normalized,
                target,
                allowlist_eligible: false,
            };
        }

        let lower = normalized.to_lowercase();
        let matches_safe_prefix = self.safe_terminal_prefixes.iter().any(|prefix| {
            let p = prefix.trim().to_lowercase();
            if p.is_empty() {
                return false;
            }
            lower == p
                || lower
                    .strip_prefix(&p)
                    .is_some_and(|rest| rest.starts_with(char::is_whitespace))
        });

        if matches_safe_prefix {
            PolicyDecision {
                level: PolicyLevel::Level0ReadOnly,
                risk: RiskLevel::Low,
                security: ToolSecurity::Safe,
                reason: "Matches explicit read-only safe terminal prefix".to_string(),
                command_preview: normalized,
                target,
                allowlist_eligible: true,
            }
        } else {
            PolicyDecision {
                level: PolicyLevel::Level2ConfirmRequired,
                risk: RiskLevel::Medium,
                security: ToolSecurity::Privileged,
                reason: "Arbitrary terminal command outside safe prefix allowlist".to_string(),
                command_preview: normalized,
                target,
                allowlist_eligible: true,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_policy_engine_three_tiers() {
        let policy = PolicyEngine::default();

        // Level 0: read-only tools & safe prefixes
        let d0 = policy.evaluate("list_windows", "{}");
        assert_eq!(d0.level, PolicyLevel::Level0ReadOnly);
        assert_eq!(d0.security, ToolSecurity::Safe);

        let d0_term = policy.evaluate("execute_terminal_command", r#"{"command":"git status -s"}"#);
        assert_eq!(d0_term.level, PolicyLevel::Level0ReadOnly);
        assert_eq!(d0_term.security, ToolSecurity::Safe);

        // Level 1: reversible desktop state
        let d1 = policy.evaluate("switch_workspace", r#"{"query":"dev"}"#);
        assert_eq!(d1.level, PolicyLevel::Level1Reversible);
        assert_eq!(d1.security, ToolSecurity::Safe);

        let d1_vol = policy.evaluate("control_volume", r#"{"action":"up","percent":10}"#);
        assert_eq!(d1_vol.level, PolicyLevel::Level1Reversible);

        let d0_vol = policy.evaluate("control_volume", r#"{"action":"get"}"#);
        assert_eq!(d0_vol.level, PolicyLevel::Level0ReadOnly);

        // Level 2: arbitrary shell command outside allowlist
        let d2_arb = policy.evaluate(
            "execute_terminal_command",
            r#"{"command":"touch /tmp/foo"}"#,
        );
        assert_eq!(d2_arb.level, PolicyLevel::Level2ConfirmRequired);
        assert_eq!(d2_arb.security, ToolSecurity::Privileged);
        assert_eq!(d2_arb.risk, RiskLevel::Medium);
        assert!(d2_arb.allowlist_eligible);
    }

    #[test]
    fn test_policy_engine_defeats_obfuscation_and_shell_smuggling_decoys() {
        let policy = PolicyEngine::default();

        let decoys = [
            r#"{"command":"git status && rm -rf /tmp/x"}"#,
            r#"{"command":"git status; reboot"}"#,
            r#"{"command":"ls | sh"}"#,
            r#"{"command":"ls $(whoami)"}"#,
            r#"{"command":"ls `id`"}"#,
            r#"{"command":"git status\nrm -rf /"}"#,
            r#"{"command":"/usr/bin/rm -rf /tmp/x"}"#,
            r#"{"command":"/bin/sudo dnf remove bash"}"#,
            "{\"command\":\"s\u{200B}udo reboot\"}",
            "{\"command\":\"\u{FF53}\u{FF55}\u{FF44}\u{FF4F} ls\"}",
            r#"{"command":"env sudo id"}"#,
            r#"{"command":"bash -c 'rm -rf /'"}"#,
        ];

        for decoy in decoys {
            let decision = policy.evaluate("execute_terminal_command", decoy);
            assert_eq!(
                decision.level,
                PolicyLevel::Level2ConfirmRequired,
                "Decoy must require Level 2 confirmation: {decoy}"
            );
            assert_eq!(decision.security, ToolSecurity::Privileged);
            assert!(
                !decision.allowlist_eligible,
                "Dangerous decoy must NEVER be allowlist-eligible: {decoy}"
            );
        }
    }

    #[test]
    fn test_voice_confirmation_classifier_fails_closed_on_ambiguity() {
        assert_eq!(
            classify_voice_confirmation("Sí, dale"),
            ConfirmationVerdict::Approved
        );
        assert_eq!(
            classify_voice_confirmation("Confirmo!"),
            ConfirmationVerdict::Approved
        );
        assert_eq!(
            classify_voice_confirmation("No, cancelá"),
            ConfirmationVerdict::Rejected
        );
        assert_eq!(
            classify_voice_confirmation("Detente"),
            ConfirmationVerdict::Rejected
        );
        assert_eq!(
            classify_voice_confirmation("Sí pero no"),
            ConfirmationVerdict::Ambiguous
        );
        assert_eq!(
            classify_voice_confirmation("Tal vez después"),
            ConfirmationVerdict::Ambiguous
        );
        assert_eq!(
            classify_voice_confirmation(""),
            ConfirmationVerdict::Ambiguous
        );
    }
}
