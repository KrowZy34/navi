import QtQuick
import QtQuick.Controls
import QtQuick.Layouts
import Quickshell
import Quickshell.Io
import qs.Common
import qs.Widgets
import qs.Services
import qs.Modules.Plugins

PluginComponent {
    id: root
    pluginId: "naviAssistant"
    pluginService: PluginService

    property string assistantState: "idle"
    property bool isConnected: false
    property bool liveModeEnabled: false
    property var pendingAction: null
    property int remainingSecs: 0

    // Color palette for Navi desktop companion
    readonly property color colorNaviAccent: "#00b894"
    readonly property color colorNaviAlert: "#d63031"
    readonly property color colorListeningBlue: "#0984e3"
    readonly property color colorThinkingPurple: "#6c5ce7"
    readonly property color colorSpeakingTeal: "#00cec9"
    readonly property color colorConfirmingAmber: "#e17055"
    readonly property color colorOfflineGray: "#636e72"

    popoutWidth: 380
    popoutHeight: pendingAction ? 280 : 175

    // Real-time Unix socket event stream reader (receives initial state on connect)
    Process {
        id: socketListener
        command: ["sh", "-c", "exec /usr/bin/socat - UNIX-CONNECT:\"${XDG_RUNTIME_DIR:-/run/user/$(id -u)}/navi.sock\""]
        running: true

        stdout: SplitParser {
            onRead: data => {
                try {
                    const msg = JSON.parse(data.trim());
                    root.isConnected = true;
                    if (msg.event === "state_changed" && msg.state) {
                        root.assistantState = msg.state.toLowerCase();
                        if (root.assistantState !== "confirming") {
                            root.pendingAction = null;
                            countdownTimer.stop();
                        }
                    } else if (msg.event === "confirmation_requested") {
                        root.assistantState = "confirming";
                        root.pendingAction = {
                            action_id: msg.action_id || "",
                            tool: msg.tool || "",
                            command: msg.command || "",
                            target: msg.target || "System",
                            risk: (msg.risk || "high").toLowerCase(),
                            reason: msg.reason || "",
                            ttl_secs: msg.ttl_secs || 20,
                            allowlist_eligible: Boolean(msg.allowlist_eligible)
                        };
                        root.remainingSecs = root.pendingAction.ttl_secs;
                        countdownTimer.restart();
                    } else if (msg.event === "confirmation_resolved") {
                        root.pendingAction = null;
                        countdownTimer.stop();
                    }
                } catch (e) {}
            }
        }

        onRunningChanged: {
            if (!running) {
                root.isConnected = false;
                root.pendingAction = null;
                countdownTimer.stop();
                reconnectTimer.restart();
            }
        }
    }

    Timer {
        id: reconnectTimer
        interval: 2000
        running: !socketListener.running
        repeat: false
        onTriggered: {
            socketListener.running = true;
        }
    }

    Timer {
        id: countdownTimer
        interval: 1000
        repeat: true
        running: false
        onTriggered: {
            if (root.remainingSecs > 1) {
                root.remainingSecs -= 1;
            } else {
                root.remainingSecs = 0;
                stop();
            }
        }
    }

    // Fail-safe right-click always cancels/rejects active turns or confirmations
    pillRightClickAction: function() {
        root.sendPayload({ command: "cancel" });
    }

    function sendPayload(payloadObj) {
        const encoded = JSON.stringify(payloadObj);
        cmdProcess.command = [
            "sh",
            "-c",
            "printf '%s\\n' \"$1\" | /usr/bin/socat - UNIX-CONNECT:\"${XDG_RUNTIME_DIR:-/run/user/$(id -u)}/navi.sock\"",
            "--",
            encoded
        ];
        cmdProcess.running = true;
    }

    function sendConfirmationDecision(approved) {
        const actionId = root.pendingAction ? root.pendingAction.action_id : null;
        root.sendPayload({
            command: "confirm_action",
            action_id: actionId,
            approved: approved
        });
    }

    Process {
        id: cmdProcess
        command: ["sh", "-c", ""]
        running: false
        onExited: function(exitCode, exitStatus) {
            cmdProcess.running = false;
        }
    }

    // Interactive Popover: displays Level-2 approval details or quick companion controls
    popoutContent: Component {
        Rectangle {
            implicitWidth: root.popoutWidth
            implicitHeight: contentColumn.implicitHeight + Theme.spacingL * 2
            color: "transparent"

            ColumnLayout {
                id: contentColumn
                anchors.fill: parent
                anchors.margins: Theme.spacingL
                spacing: Theme.spacingM

                // Header Row
                RowLayout {
                    Layout.fillWidth: true
                    spacing: Theme.spacingS

                    DankIcon {
                        name: root.pendingAction ? "gpp_maybe" : "graphic_eq"
                        size: 20
                        color: root.pendingAction
                            ? (root.pendingAction.risk === "critical" ? root.colorNaviAlert : root.colorConfirmingAmber)
                            : root.colorNaviAccent
                    }

                    StyledText {
                        Layout.fillWidth: true
                        text: root.pendingAction ? "Confirmación requerida" : "Navi Companion"
                        font.pixelSize: Theme.fontSizeMedium
                        font.weight: Font.Bold
                        color: Theme.surfaceText
                    }

                    Rectangle {
                        visible: root.pendingAction !== null
                        radius: Theme.cornerRadius / 2
                        color: root.pendingAction && root.pendingAction.risk === "critical"
                            ? Qt.rgba(214/255, 48/255, 49/255, 0.25)
                            : Qt.rgba(225/255, 112/255, 85/255, 0.25)
                        implicitWidth: riskLabel.implicitWidth + 12
                        implicitHeight: riskLabel.implicitHeight + 6

                        StyledText {
                            id: riskLabel
                            anchors.centerIn: parent
                            text: root.pendingAction
                                ? (root.pendingAction.risk.toUpperCase() + " · " + root.remainingSecs + "s")
                                : ""
                            font.pixelSize: Theme.fontSizeSmall - 1
                            font.weight: Font.Bold
                            color: root.pendingAction && root.pendingAction.risk === "critical"
                                ? root.colorNaviAlert
                                : root.colorConfirmingAmber
                        }
                    }
                }

                // Level-2 Pending Confirmation Card
                ColumnLayout {
                    visible: root.pendingAction !== null
                    Layout.fillWidth: true
                    spacing: Theme.spacingS

                    StyledText {
                        Layout.fillWidth: true
                        text: root.pendingAction
                            ? ("Objetivo: " + root.pendingAction.target + "  (" + root.pendingAction.tool + ")")
                            : ""
                        font.pixelSize: Theme.fontSizeSmall
                        color: Theme.surfaceVariantText
                        elide: Text.ElideRight
                    }

                    Rectangle {
                        Layout.fillWidth: true
                        implicitHeight: commandText.implicitHeight + 16
                        radius: Theme.cornerRadius
                        color: Qt.rgba(0, 0, 0, 0.35)
                        border.width: 1
                        border.color: root.pendingAction && root.pendingAction.risk === "critical"
                            ? root.colorNaviAlert
                            : root.colorConfirmingAmber

                        StyledText {
                            id: commandText
                            anchors.fill: parent
                            anchors.margins: 8
                            text: root.pendingAction ? root.pendingAction.command : ""
                            font.family: "monospace"
                            font.pixelSize: Theme.fontSizeSmall
                            color: Theme.surfaceText
                            wrapMode: Text.WrapAnywhere
                        }
                    }

                    StyledText {
                        Layout.fillWidth: true
                        text: root.pendingAction ? root.pendingAction.reason : ""
                        font.pixelSize: Theme.fontSizeSmall - 1
                        color: Theme.surfaceVariantText
                        wrapMode: Text.WordWrap
                    }

                    RowLayout {
                        Layout.fillWidth: true
                        spacing: Theme.spacingS

                        Rectangle {
                            Layout.fillWidth: true
                            implicitHeight: 34
                            radius: Theme.cornerRadius
                            color: approveMouse.containsMouse
                                ? Qt.rgba(0/255, 184/255, 148/255, 0.35)
                                : Qt.rgba(0/255, 184/255, 148/255, 0.22)
                            border.width: 1
                            border.color: root.colorNaviAccent

                            StyledText {
                                anchors.centerIn: parent
                                text: "Aprobar"
                                font.weight: Font.Bold
                                font.pixelSize: Theme.fontSizeSmall
                                color: root.colorNaviAccent
                            }

                            MouseArea {
                                id: approveMouse
                                anchors.fill: parent
                                hoverEnabled: true
                                cursorShape: Qt.PointingHandCursor
                                onClicked: root.sendConfirmationDecision(true)
                            }
                        }

                        Rectangle {
                            Layout.fillWidth: true
                            implicitHeight: 34
                            radius: Theme.cornerRadius
                            color: rejectMouse.containsMouse
                                ? Qt.rgba(214/255, 48/255, 49/255, 0.35)
                                : Qt.rgba(214/255, 48/255, 49/255, 0.22)
                            border.width: 1
                            border.color: root.colorNaviAlert

                            StyledText {
                                anchors.centerIn: parent
                                text: "Rechazar"
                                font.weight: Font.Bold
                                font.pixelSize: Theme.fontSizeSmall
                                color: root.colorNaviAlert
                            }

                            MouseArea {
                                id: rejectMouse
                                anchors.fill: parent
                                hoverEnabled: true
                                cursorShape: Qt.PointingHandCursor
                                onClicked: root.sendConfirmationDecision(false)
                            }
                        }
                    }

                    StyledText {
                        Layout.fillWidth: true
                        text: "También puedes responder por voz: \"Sí\" para aprobar o \"No\" para cancelar."
                        font.pixelSize: Theme.fontSizeSmall - 2
                        color: Theme.surfaceVariantText
                        wrapMode: Text.WordWrap
                    }
                }

                // Idle / Active Controls Card
                ColumnLayout {
                    visible: root.pendingAction === null
                    Layout.fillWidth: true
                    spacing: Theme.spacingS

                    StyledText {
                        Layout.fillWidth: true
                        text: root.isConnected
                            ? ("Estado actual: " + root.assistantState)
                            : "Daemon desconectado (reintentando...)"
                        font.pixelSize: Theme.fontSizeSmall
                        color: Theme.surfaceVariantText
                    }

                    RowLayout {
                        Layout.fillWidth: true
                        spacing: Theme.spacingS

                        Rectangle {
                            Layout.fillWidth: true
                            implicitHeight: 32
                            radius: Theme.cornerRadius
                            color: Qt.rgba(9/255, 132/255, 227/255, 0.22)
                            border.width: 1
                            border.color: root.colorListeningBlue

                            StyledText {
                                anchors.centerIn: parent
                                text: "Escuchar"
                                font.pixelSize: Theme.fontSizeSmall
                                font.weight: Font.Bold
                                color: root.colorListeningBlue
                            }

                            MouseArea {
                                anchors.fill: parent
                                cursorShape: Qt.PointingHandCursor
                                onClicked: root.sendPayload({ command: "trigger_wake" })
                            }
                        }

                        Rectangle {
                            Layout.fillWidth: true
                            implicitHeight: 32
                            radius: Theme.cornerRadius
                            color: Qt.rgba(0/255, 206/255, 201/255, 0.22)
                            border.width: 1
                            border.color: root.colorSpeakingTeal

                            StyledText {
                                anchors.centerIn: parent
                                text: root.liveModeEnabled ? "Salir Live" : "Modo Live"
                                font.pixelSize: Theme.fontSizeSmall
                                font.weight: Font.Bold
                                color: root.colorSpeakingTeal
                            }

                            MouseArea {
                                anchors.fill: parent
                                cursorShape: Qt.PointingHandCursor
                                onClicked: {
                                    root.liveModeEnabled = !root.liveModeEnabled;
                                    root.sendPayload({
                                        command: "set_live_mode",
                                        enabled: root.liveModeEnabled
                                    });
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    // Pill for DankBar
    horizontalBarPill: Component {
        Item {
            implicitWidth: pillContent.implicitWidth + Theme.spacingM * 2
            implicitHeight: parent ? parent.height : 32

            Rectangle {
                anchors.fill: parent
                anchors.margins: 3
                radius: Theme.cornerRadius
                color: {
                    switch (root.assistantState) {
                        case "listening": return Qt.rgba(9/255, 132/255, 227/255, 0.25);
                        case "thinking": return Qt.rgba(108/255, 92/255, 231/255, 0.25);
                        case "speaking": return Qt.rgba(0/255, 206/255, 201/255, 0.25);
                        case "confirming": return Qt.rgba(225/255, 112/255, 85/255, 0.35);
                        default: return root.isConnected ? Qt.rgba(0/255, 184/255, 148/255, 0.15) : Qt.rgba(99/255, 110/255, 114/255, 0.15);
                    }
                }
                border.color: {
                    switch (root.assistantState) {
                        case "listening": return root.colorListeningBlue;
                        case "thinking": return root.colorThinkingPurple;
                        case "speaking": return root.colorSpeakingTeal;
                        case "confirming": return root.colorConfirmingAmber;
                        default: return root.isConnected ? root.colorNaviAccent : "transparent";
                    }
                }
                border.width: root.assistantState !== "idle" && root.assistantState !== "offline" ? 1.5 : 0

                Behavior on color { ColorAnimation { duration: 150 } }
                Behavior on border.color { ColorAnimation { duration: 150 } }

                Row {
                    id: pillContent
                    anchors.centerIn: parent
                    spacing: Theme.spacingS

                    DankIcon {
                        name: {
                            switch (root.assistantState) {
                                case "listening": return "hearing";
                                case "thinking": return "psychology";
                                case "speaking": return "record_voice_over";
                                case "confirming": return "warning";
                                default: return root.isConnected ? "mic" : "mic_off";
                            }
                        }
                        size: 16
                        color: {
                            switch (root.assistantState) {
                                case "listening": return root.colorListeningBlue;
                                case "thinking": return root.colorThinkingPurple;
                                case "speaking": return root.colorSpeakingTeal;
                                case "confirming": return root.colorConfirmingAmber;
                                default: return root.isConnected ? root.colorNaviAccent : root.colorOfflineGray;
                            }
                        }
                        anchors.verticalCenter: parent.verticalCenter
                    }

                    StyledText {
                        text: {
                            switch (root.assistantState) {
                                case "listening": return "Escuchando...";
                                case "thinking": return "Pensando...";
                                case "speaking": return "Hablando";
                                case "confirming": return root.remainingSecs > 0
                                    ? ("¿Confirmar? (" + root.remainingSecs + "s)")
                                    : "¿Confirmar?";
                                default: return root.isConnected ? "Navi" : "Navi (Off)";
                            }
                        }
                        font.pixelSize: Theme.fontSizeSmall
                        font.weight: root.assistantState !== "idle" ? Font.Bold : Font.Normal
                        color: {
                            switch (root.assistantState) {
                                case "listening": return root.colorListeningBlue;
                                case "thinking": return root.colorThinkingPurple;
                                case "speaking": return root.colorSpeakingTeal;
                                case "confirming": return root.colorConfirmingAmber;
                                default: return root.isConnected ? Theme.surfaceText : Theme.surfaceVariantText;
                            }
                        }
                        anchors.verticalCenter: parent.verticalCenter
                    }
                }
            }
        }
    }

    verticalBarPill: horizontalBarPill
}
