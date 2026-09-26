# Capability Specification: desktop-widget

## 1. Overview
The `desktop-widget` capability integrates the KTV-Daemon with the user's desktop environment through a custom DankMaterialShell (DMS) / DankBar QML status widget and a systemd user service unit. The widget connects to the daemon's Unix domain socket, displays dynamic mascot animations and state indicators matching Kasane Teto's persona, and provides click/tap actions to trigger or cancel interactions. A systemd user service unit ensures reliable lifecycle management under the Niri Wayland session.

## 2. Requirements

### REQ-DW-001: Visual Mascot State Presentation
The QML widget (`assets/dms/TetoWidget.qml`) MUST display distinct visual states corresponding to daemon FSM states received over the IPC socket:
- `Idle`: Subtle static icon or soft breathing mascot animation.
- `Listening`: Glowing audio wave animation.
- `Thinking`: Pulsing spinner or cognitive glow effect.
- `Speaking`: Dynamic soundwave amplitude animation.
- `Confirming`: Amber warning badge displaying pending command and target details.

### REQ-DW-002: Interactive Click & Tap Actions
The widget MUST accept mouse click and touch inputs:
- When in `Idle`: A click SHALL send `{"command": "trigger_wake"}` over the socket.
- When in `Listening` or `Speaking`: A click SHALL send `{"command": "cancel"}` to interrupt processing.
- When in `Confirming`: Left click SHALL send `{"command": "confirm"}`, and right click SHALL send `{"command": "cancel"}`.

### REQ-DW-003: Socket Reconnection & Offline Fallback
If the Unix socket is disconnected, unreachable, or the daemon restarts, the widget MUST display a dimmed offline placeholder state and automatically attempt reconnection at periodic intervals (every 2–3 seconds) without crashing the DankBar panel.

### REQ-DW-004: Systemd User Service Lifecycle
The daemon package MUST include `assets/systemd/ktv-daemon.service` configured as a systemd user unit. It MUST bind to `graphical-session.target`, specify `Restart=on-failure`, and pass `XDG_RUNTIME_DIR` and PipeWire environment variables.

### REQ-DW-005: Clean Asset Packaging
All desktop integration files MUST be neatly packaged in the repository:
- `assets/dms/TetoWidget.qml`: Main status widget implementation.
- `assets/dms/plugin.json`: DMS plugin descriptor.
- `assets/systemd/ktv-daemon.service`: Systemd user service unit file.

## 3. Scenarios

### Scenario: Widget State Animation on Socket Event (Happy Path)
- **Given** a running DMS DankBar panel with `TetoWidget` connected to `teto.sock`
- **When** the daemon broadcasts `{"event":"state_changed","state":"listening"}`
- **Then** the widget MUST transition its visual state to the glowing listening animation

### Scenario: User Click Trigger from Idle State (Happy Path)
- **Given** the widget is in `Idle` state
- **When** the user clicks the widget icon
- **Then** the widget MUST send `{"command":"trigger_wake"}\n` over the socket connection

### Scenario: Reconnection on Socket Drop (Edge Case)
- **Given** the widget was connected and the daemon process terminates
- **When** the socket connection drops
- **Then** the widget MUST update its UI to the dimmed offline state
- **And** the widget MUST periodically attempt reconnection until the daemon is restored

### Scenario: Systemd Service Unit Startup (Happy Path)
- **Given** the user logs into a Niri Wayland session triggering `graphical-session.target`
- **When** systemd starts `ktv-daemon.service`
- **Then** the daemon process MUST start with the appropriate user environment and create the IPC socket
