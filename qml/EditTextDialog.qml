import QtQuick
import QtQuick.Controls
import QtQuick.Layouts
import cs_app
import cs_ui

Dialog {
    id: root
    modal: true
    dim: true
    parent: Overlay.overlay
    anchors.centerIn: parent
    padding: 0
    header: null
    footer: null
    closePolicy: Popup.CloseOnEscape
    width: Math.min(Math.max(parent ? parent.width - 32 : 420, 320), 440)

    SystemPalette { id: appTheme }

    property string targetUid: ""
    property string initialText: ""

    readonly property bool isModified: textInput.text !== initialText

    function openFor(uid: string): void {
        targetUid = uid
        const existing = CircuitCanvas.shapeText(uid)
        initialText = existing !== undefined && existing !== null ? String(existing) : ""
        textInput.text = initialText
        open()
    }

    function submit(): void {
        accept()
    }

    background: Rectangle {
        color: appTheme.window
        border.color: appTheme.mid
        border.width: 1
        radius: 14
    }

    Overlay.modal: Rectangle {
        color: Qt.rgba(0, 0, 0, 0.45)
    }

    onOpened: {
        textInput.forceActiveFocus()
        textInput.selectAll()
    }

    onAccepted: {
        if (targetUid.length > 0 && isModified)
            CircuitCanvas.setShapeText(targetUid, textInput.text)
    }

    Shortcut {
        enabled: root.visible
        sequences: ["Ctrl+Return", "Ctrl+Enter"]
        onActivated: root.submit()
    }

    contentItem: Item {
        implicitWidth: root.width
        implicitHeight: dialogCol.implicitHeight + 32

        ColumnLayout {
            id: dialogCol
            anchors.fill: parent
            anchors.margins: 16
            spacing: 12

            // Header
            RowLayout {
                Layout.fillWidth: true
                spacing: 10

                Rectangle {
                    implicitWidth: 28
                    implicitHeight: 28
                    radius: height / 2
                    color: Qt.rgba(appTheme.highlight.r, appTheme.highlight.g, appTheme.highlight.b, 0.18)

                    AppIcon {
                        anchors.centerIn: parent
                        icon: "edit"
                        color: appTheme.highlight
                        size: 16
                    }
                }

                AppText {
                    text: I18n.tr("Edit Text")
                    font.pixelSize: App.fontTitle
                    font.bold: true
                    color: appTheme.windowText
                    Layout.fillWidth: true
                    elide: Text.ElideRight
                }

                AppToolButton {
                    implicitWidth: 24
                    implicitHeight: 24
                    padding: 0
                    contentItem: AppIcon {
                        icon: "close"
                        size: 16
                        color: appTheme.windowText
                        opacity: 0.65
                    }
                    onClicked: root.close()
                }
            }

            // Multiline editor
            Rectangle {
                Layout.fillWidth: true
                Layout.preferredHeight: 132
                radius: 8
                color: appTheme.base
                border.width: textInput.activeFocus ? 2 : 1
                border.color: textInput.activeFocus ? appTheme.highlight : appTheme.mid

                Flickable {
                    id: editorFlick
                    anchors.fill: parent
                    anchors.margins: 2
                    clip: true
                    boundsBehavior: Flickable.StopAtBounds
                    contentWidth: width
                    contentHeight: Math.max(height, textInput.implicitHeight)
                    ScrollBar.vertical: AppScrollBar { policy: ScrollBar.AsNeeded }

                    AppTextArea {
                        id: textInput
                        width: editorFlick.width
                        height: Math.max(editorFlick.height, implicitHeight)
                        placeholderText: I18n.tr("Enter text...")
                        wrapMode: TextEdit.Wrap
                        selectByMouse: true
                        background: null
                        padding: 8
                        onCursorRectangleChanged: {
                            if (cursorRectangle.y < editorFlick.contentY) {
                                editorFlick.contentY = cursorRectangle.y
                            } else if (cursorRectangle.y + cursorRectangle.height > editorFlick.contentY + editorFlick.height) {
                                editorFlick.contentY = cursorRectangle.y + cursorRectangle.height - editorFlick.height
                            }
                        }
                        Keys.onPressed: (ev) => {
                            if ((ev.key === Qt.Key_Return || ev.key === Qt.Key_Enter)
                                && (ev.modifiers & (Qt.ControlModifier | Qt.MetaModifier))) {
                                ev.accepted = true
                                root.submit()
                            }
                        }
                    }
                }
            }

            // Action buttons
            RowLayout {
                Layout.fillWidth: true
                Layout.topMargin: 2
                spacing: 8

                AppText {
                    text: Qt.platform.os === "osx"
                        ? I18n.tr("⌘+Enter to save")
                        : I18n.tr("Ctrl+Enter to save")
                    font.pixelSize: App.fontSmall
                    color: appTheme.windowText
                    opacity: 0.55
                    Layout.fillWidth: true
                    elide: Text.ElideRight
                }

                AppButton {
                    text: I18n.tr("Cancel")
                    Layout.minimumHeight: 28
                    leftPadding: 14
                    rightPadding: 14
                    onClicked: root.close()
                }

                AppButton {
                    id: confirmBtn
                    text: I18n.tr("Save")
                    highlighted: true
                    font.bold: true
                    Layout.minimumHeight: 28
                    leftPadding: 16
                    rightPadding: 16
                    onClicked: root.submit()
                }
            }
        }
    }
}
