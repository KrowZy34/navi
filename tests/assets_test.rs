use std::fs;
use std::path::Path;

#[test]
fn test_dms_plugin_manifest() {
    let manifest_path = Path::new("assets/dms/plugin.json");
    assert!(
        manifest_path.exists(),
        "assets/dms/plugin.json manifest must exist"
    );

    let content = fs::read_to_string(manifest_path).expect("Failed to read plugin.json");
    let json: serde_json::Value =
        serde_json::from_str(&content).expect("assets/dms/plugin.json must be valid JSON");

    assert_eq!(
        json["id"].as_str(),
        Some("org.teto.assistant.widget"),
        "Plugin ID must match 'org.teto.assistant.widget'"
    );
    assert!(
        json["name"].is_string(),
        "Plugin name must be a non-empty string"
    );
    assert!(
        json["version"].is_string(),
        "Plugin version must be a non-empty string"
    );
    assert_eq!(
        json["entry"].as_str(),
        Some("TetoWidget.qml"),
        "Plugin entry point must be 'TetoWidget.qml'"
    );
    assert_eq!(
        json["type"].as_str(),
        Some("dankbar-widget"),
        "Plugin type must be 'dankbar-widget'"
    );
}

#[test]
fn test_dms_teto_widget_qml() {
    let widget_path = Path::new("assets/dms/TetoWidget.qml");
    assert!(widget_path.exists(), "assets/dms/TetoWidget.qml must exist");

    let content = fs::read_to_string(widget_path).expect("Failed to read TetoWidget.qml");
    assert!(
        !content.trim().is_empty(),
        "TetoWidget.qml must not be empty"
    );

    // Verify all mandatory visual states from REQ-DW-001 are present
    assert!(
        content.contains("\"idle\"")
            || content.contains("state: \"idle\"")
            || content.contains("idle"),
        "TetoWidget.qml must define 'idle' state"
    );
    assert!(
        content.contains("listening"),
        "TetoWidget.qml must define 'listening' state"
    );
    assert!(
        content.contains("thinking"),
        "TetoWidget.qml must define 'thinking' state"
    );
    assert!(
        content.contains("speaking"),
        "TetoWidget.qml must define 'speaking' state"
    );
    assert!(
        content.contains("confirming"),
        "TetoWidget.qml must define 'confirming' state"
    );
    assert!(
        content.contains("offline"),
        "TetoWidget.qml must define 'offline' state"
    );

    // Verify socket commands from REQ-DW-002 are referenced
    assert!(
        content.contains("trigger_wake"),
        "TetoWidget.qml must support sending 'trigger_wake'"
    );
    assert!(
        content.contains("cancel"),
        "TetoWidget.qml must support sending 'cancel'"
    );
    assert!(
        content.contains("confirm"),
        "TetoWidget.qml must support sending 'confirm'"
    );

    // Verify socket connection reference (REQ-DW-003)
    assert!(
        content.contains("teto.sock"),
        "TetoWidget.qml must reference 'teto.sock'"
    );
}

#[test]
fn test_systemd_service_unit() {
    let unit_path = Path::new("assets/systemd/ktv-daemon.service");
    assert!(
        unit_path.exists(),
        "assets/systemd/ktv-daemon.service must exist"
    );

    let content = fs::read_to_string(unit_path).expect("Failed to read ktv-daemon.service");

    assert!(content.contains("[Unit]"), "Must contain [Unit] section");
    assert!(
        content.contains("[Service]"),
        "Must contain [Service] section"
    );
    assert!(
        content.contains("[Install]"),
        "Must contain [Install] section"
    );

    assert!(
        content.contains("graphical-session.target"),
        "Must coordinate with graphical-session.target"
    );
    assert!(
        content.contains("Restart=on-failure"),
        "Must specify Restart=on-failure"
    );
    assert!(
        content.contains("XDG_RUNTIME_DIR"),
        "Must specify XDG_RUNTIME_DIR environment"
    );
    assert!(
        content.contains("pipewire") || content.contains("PIPEWIRE"),
        "Must specify PipeWire coordination"
    );
}
