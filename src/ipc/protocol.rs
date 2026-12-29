use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum IpcEvent {
    StateChanged {
        state: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        detail: Option<String>,
    },
    ConfirmationRequested {
        action_id: String,
        tool: String,
        command: String,
        target: String,
        risk: String,
        reason: String,
        ttl_secs: u64,
        allowlist_eligible: bool,
    },
    ConfirmationResolved {
        action_id: String,
        approved: bool,
        reason: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "command", rename_all = "snake_case")]
pub enum IpcCommand {
    GetState,
    TriggerWake,
    Cancel,
    Confirm,
    ConfirmAction {
        #[serde(default)]
        action_id: Option<String>,
        approved: bool,
    },
    SetLiveMode {
        enabled: bool,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum IpcResponse {
    Ok {
        status: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        state: Option<String>,
    },
    Err {
        error: String,
    },
}

impl IpcResponse {
    pub fn ok() -> Self {
        Self::Ok {
            status: "ok".to_string(),
            state: None,
        }
    }

    pub fn ok_state(state: impl Into<String>) -> Self {
        Self::Ok {
            status: "ok".to_string(),
            state: Some(state.into()),
        }
    }

    pub fn err(error: impl Into<String>) -> Self {
        Self::Err {
            error: error.into(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_ipc_event_state_changed_serialization() {
        let event = IpcEvent::StateChanged {
            state: "listening".to_string(),
            detail: None,
        };
        let json = serde_json::to_string(&event).unwrap();
        assert_eq!(json, r#"{"event":"state_changed","state":"listening"}"#);

        let event_with_detail = IpcEvent::StateChanged {
            state: "confirming".to_string(),
            detail: Some("systemctl reboot".to_string()),
        };
        let json2 = serde_json::to_string(&event_with_detail).unwrap();
        assert_eq!(
            json2,
            r#"{"event":"state_changed","state":"confirming","detail":"systemctl reboot"}"#
        );
    }

    #[test]
    fn test_ipc_confirmation_events_serialization() {
        let req = IpcEvent::ConfirmationRequested {
            action_id: "act-1".to_string(),
            tool: "execute_terminal_command".to_string(),
            command: "sudo dnf update".to_string(),
            target: "Kitty (navi)".to_string(),
            risk: "critical".to_string(),
            reason: "Privileged binary".to_string(),
            ttl_secs: 20,
            allowlist_eligible: false,
        };
        let json = serde_json::to_string(&req).unwrap();
        assert!(json.contains(r#""event":"confirmation_requested""#));
        assert!(json.contains(r#""action_id":"act-1""#));
        assert!(json.contains(r#""allowlist_eligible":false"#));

        let res = IpcEvent::ConfirmationResolved {
            action_id: "act-1".to_string(),
            approved: false,
            reason: "timeout".to_string(),
        };
        let res_json = serde_json::to_string(&res).unwrap();
        assert!(res_json.contains(r#""event":"confirmation_resolved""#));
        assert!(res_json.contains(r#""approved":false"#));
    }

    #[test]
    fn test_ipc_command_deserialization() {
        let cmd: IpcCommand = serde_json::from_str(r#"{"command":"trigger_wake"}"#).unwrap();
        assert_eq!(cmd, IpcCommand::TriggerWake);

        let cmd: IpcCommand = serde_json::from_str(r#"{"command":"get_state"}"#).unwrap();
        assert_eq!(cmd, IpcCommand::GetState);

        let cmd: IpcCommand = serde_json::from_str(r#"{"command":"cancel"}"#).unwrap();
        assert_eq!(cmd, IpcCommand::Cancel);

        let cmd: IpcCommand = serde_json::from_str(r#"{"command":"confirm"}"#).unwrap();
        assert_eq!(cmd, IpcCommand::Confirm);

        let cmd_action: IpcCommand = serde_json::from_str(
            r#"{"command":"confirm_action","action_id":"act-9","approved":true}"#,
        )
        .unwrap();
        assert_eq!(
            cmd_action,
            IpcCommand::ConfirmAction {
                action_id: Some("act-9".to_string()),
                approved: true,
            }
        );

        let cmd_live: IpcCommand =
            serde_json::from_str(r#"{"command":"set_live_mode","enabled":true}"#).unwrap();
        assert_eq!(cmd_live, IpcCommand::SetLiveMode { enabled: true });

        let malformed = serde_json::from_str::<IpcCommand>(r#"{"command":"unknown_action"}"#);
        assert!(malformed.is_err());
    }

    #[test]
    fn test_ipc_response_serialization() {
        let resp_ok = IpcResponse::ok();
        let json_ok = serde_json::to_string(&resp_ok).unwrap();
        assert_eq!(json_ok, r#"{"status":"ok"}"#);

        let resp_state = IpcResponse::ok_state("idle");
        let json_state = serde_json::to_string(&resp_state).unwrap();
        assert_eq!(json_state, r#"{"status":"ok","state":"idle"}"#);

        let resp_err = IpcResponse::err("invalid_json");
        let json_err = serde_json::to_string(&resp_err).unwrap();
        assert_eq!(json_err, r#"{"error":"invalid_json"}"#);
    }
}
