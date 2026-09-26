import QtQuick 2.15
import QtQuick.Layouts 1.15
import QtQuick.Controls 2.15

Item {
    id: root
    width: 44
    height: 32

    // Current assistant state: "offline", "idle", "listening", "thinking", "speaking", "confirming"
    property string assistantState: "offline"
    property string socketPath: (typeof DankShell !== "undefined" && DankShell.env)
        ? DankShell.env("XDG_RUNTIME_DIR") + "/teto.sock"
        : "/run/user/1000/teto.sock"
    property bool isConnected: false

    // Color palette matching Kasane Teto persona
    readonly property color colorTetoPink: "#e84393"
    readonly property color colorTetoRed: "#d63031"
    readonly property color colorListeningBlue: "#0984e3"
    readonly property color colorThinkingPurple: "#6c5ce7"
    readonly property color colorSpeakingTeal: "#00cec9"
    readonly property color colorConfirmingAmber: "#e17055"
    readonly property color colorOfflineGray: "#636e72"

    function sendSocketCommand(cmd) {
        if (!isConnected && typeof DankSocket === "undefined") {
            console.log("[TetoWidget] Mock sending command:", cmd);
            return;
        }
        try {
            var payload = JSON.stringify({ command: cmd }) + "\n";
            if (typeof DankSocket !== "undefined") {
                DankSocket.write(payload);
            }
        } catch (e) {
            console.error("[TetoWidget] Error sending command:", e);
        }
    }

    function onSocketMessage(line) {
        try {
            var msg = JSON.parse(line.trim());
            if (msg.event === "state_changed" && msg.state) {
                assistantState = msg.state.toLowerCase();
                isConnected = true;
            }
        } catch (e) {
            console.error("[TetoWidget] Malformed JSON received:", e);
        }
    }

    // Auto-reconnect timer (2.5s interval)
    Timer {
        id: reconnectTimer
        interval: 2500
        running: !isConnected
        repeat: true
        onTriggered: {
            // Attempt socket reconnect
            if (typeof DankSocket !== "undefined") {
                DankSocket.connectTo(socketPath);
            }
        }
    }

    Rectangle {
        id: widgetBackground
        anchors.fill: parent
        radius: 8
        color: {
            switch (assistantState) {
                case "listening": return Qt.rgba(9/255, 132/255, 227/255, 0.2);
                case "thinking": return Qt.rgba(108/255, 92/255, 231/255, 0.2);
                case "speaking": return Qt.rgba(0/255, 206/255, 201/255, 0.2);
                case "confirming": return Qt.rgba(225/255, 112/255, 85/255, 0.25);
                case "idle": return Qt.rgba(232/255, 67/255, 147/255, 0.15);
                default: return "transparent";
            }
        }
        border.color: {
            switch (assistantState) {
                case "confirming": return colorConfirmingAmber;
                case "listening": return colorListeningBlue;
                default: return "transparent";
            }
        }
        border.width: assistantState === "confirming" ? 1 : 0
        Behavior on color { ColorAnimation { duration: 200 } }

        // Mascot Icon / State Representation
        Item {
            id: mascotContainer
            anchors.centerIn: parent
            width: 24
            height: 24

            // Base Teto Silhouette / Icon
            Text {
                id: mascotText
                anchors.centerIn: parent
                text: "🥖" // Mascot Baguette / Teto Persona Icon
                font.pixelSize: 16
                opacity: assistantState === "offline" ? 0.35 : 1.0
            }

            // Listening: Glowing Wave Ring
            Rectangle {
                id: listeningWave
                anchors.centerIn: parent
                width: 24
                height: 24
                radius: 12
                color: "transparent"
                border.color: colorListeningBlue
                border.width: 2
                visible: assistantState === "listening"

                SequentialAnimation on scale {
                    running: assistantState === "listening"
                    loops: Animation.Infinite
                    NumberAnimation { from: 0.8; to: 1.4; duration: 600; easing.type: Easing.OutQuad }
                    NumberAnimation { from: 1.4; to: 0.8; duration: 600; easing.type: Easing.InQuad }
                }
            }

            // Thinking: Cognitive Rotation Spinner
            Item {
                id: thinkingSpinner
                anchors.fill: parent
                visible: assistantState === "thinking"

                Rectangle {
                    width: 4
                    height: 4
                    radius: 2
                    color: colorThinkingPurple
                    anchors.top: parent.top
                    anchors.horizontalCenter: parent.horizontalCenter
                }

                RotationAnimation on rotation {
                    running: assistantState === "thinking"
                    loops: Animation.Infinite
                    from: 0
                    to: 360
                    duration: 900
                }
            }

            // Speaking: Animated Soundwave Bars
            Row {
                id: speakingWave
                anchors.bottom: parent.bottom
                anchors.horizontalCenter: parent.horizontalCenter
                spacing: 2
                visible: assistantState === "speaking"

                Repeater {
                    model: 3
                    Rectangle {
                        width: 2
                        height: 6 + (index * 4)
                        radius: 1
                        color: colorSpeakingTeal
                        SequentialAnimation on height {
                            running: assistantState === "speaking"
                            loops: Animation.Infinite
                            NumberAnimation { from: 4; to: 12; duration: 250 + (index * 80) }
                            NumberAnimation { from: 12; to: 4; duration: 250 + (index * 80) }
                        }
                    }
                }
            }
        }
    }

    // Interactive Click & Tap Handler (REQ-DW-002)
    MouseArea {
        id: clickArea
        anchors.fill: parent
        acceptedButtons: Qt.LeftButton | Qt.RightButton
        cursorShape: Qt.PointingHandCursor

        onClicked: {
            if (mouse.button === Qt.LeftButton) {
                switch (assistantState) {
                    case "idle":
                    case "offline":
                        sendSocketCommand("trigger_wake");
                        break;
                    case "listening":
                    case "speaking":
                        sendSocketCommand("cancel");
                        break;
                    case "confirming":
                        sendSocketCommand("confirm");
                        break;
                }
            } else if (mouse.button === Qt.RightButton) {
                if (assistantState === "confirming") {
                    sendSocketCommand("cancel");
                }
            }
        }
    }

    ToolTip.visible: clickArea.containsMouse
    ToolTip.delay: 400
    ToolTip.text: {
        switch (assistantState) {
            case "idle": return "Kasane Teto (Idle) — Click to wake";
            case "listening": return "Listening... Click to cancel";
            case "thinking": return "Thinking...";
            case "speaking": return "Speaking... Click to cancel";
            case "confirming": return "Confirmation Required — Left: Confirm | Right: Cancel";
            case "offline": return "KTV-Daemon Offline (teto.sock)";
            default: return "Kasane Teto Assistant";
        }
    }
}
