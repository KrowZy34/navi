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

    // Color palette for Navi desktop companion
    readonly property color colorNaviAccent: "#00b894"
    readonly property color colorNaviAlert: "#d63031"
    readonly property color colorListeningBlue: "#0984e3"
    readonly property color colorThinkingPurple: "#6c5ce7"
    readonly property color colorSpeakingTeal: "#00cec9"
    readonly property color colorConfirmingAmber: "#e17055"
    readonly property color colorOfflineGray: "#636e72"

    // Real-time socket stream reader
    Process {
        id: socketListener
        command: ["sh", "-c", "exec /usr/bin/socat - UNIX-CONNECT:\"${XDG_RUNTIME_DIR:-/run/user/$(id -u)}/navi.sock\""]
        running: true

        stdout: SplitParser {
            onRead: data => {
                try {
                    const msg = JSON.parse(data.trim());
                    if (msg.event === "state_changed" && msg.state) {
                        root.assistantState = msg.state.toLowerCase();
                        root.isConnected = true;
                    }
                } catch(e) {}
            }
        }

        onRunningChanged: {
            if (!running) {
                root.isConnected = false;
                reconnectTimer.restart();
            } else {
                root.isConnected = true;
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

    pillClickAction: function() {
        if (root.assistantState === "idle") {
            root.sendCommand("trigger_wake");
        } else if (root.assistantState === "confirming") {
            root.sendCommand("confirm");
        } else {
            root.sendCommand("cancel");
        }
    }

    pillRightClickAction: function() {
        root.sendCommand("cancel");
    }

    function sendCommand(cmd) {
        cmdProcess.command = ["sh", "-c", "printf '{\"command\":\"%s\"}\\n' \"$1\" | /usr/bin/socat - UNIX-CONNECT:\"${XDG_RUNTIME_DIR:-/run/user/$(id -u)}/navi.sock\"", "--", cmd];
        cmdProcess.running = true;
    }

    Process {
        id: cmdProcess
        command: ["sh", "-c", ""]
        running: false
        onExited: function(exitCode, exitStatus) {
            cmdProcess.running = false;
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
                                case "confirming": return "¿Confirmar?";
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
