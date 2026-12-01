pragma ComponentBehavior: Bound

import QtQuick
import QtQuick.Controls
import QtQuick.Layouts
import cs_app
import cs_ui

/* Non-intrusive floating toast card asking returning users to star the project
 * on GitHub. Horizontally centered via `CircuitPanel.centeredOverlayX` (matching
 * the overlay toolbar) and vertically anchored inside `fitArea` by
 * `CircuitPanelView.qml` so it stays clear of docked 4-corner overlays, corner
 * strips, and the floating toolbar.
 */
AppSurface {
    id: root

    SystemPalette { id: pal }

    property bool shown: false

    signal starRequested()
    signal laterRequested()
    signal dismissRequested()

    radius: 14
    shadowEnabled: true
    elevation: 1.0

    implicitWidth: Math.max(336, actionsRow.implicitWidth + 28)
    implicitHeight: contentCol.implicitHeight + 28

    opacity: shown ? 1.0 : 0.0
    visible: opacity > 0.01
    enabled: shown

    Behavior on opacity {
        NumberAnimation { duration: 180; easing.type: Easing.OutCubic }
    }

    transform: Translate {
        y: root.shown ? 0 : 10
        Behavior on y {
            NumberAnimation { duration: 180; easing.type: Easing.OutCubic }
        }
    }

    MouseArea {
        anchors.fill: parent
        acceptedButtons: Qt.AllButtons
        hoverEnabled: true
        onWheel: (wheel) => { wheel.accepted = true }
    }

    ColumnLayout {
        id: contentCol
        anchors.fill: parent
        anchors.margins: 14
        spacing: 10

        RowLayout {
            Layout.fillWidth: true
            spacing: 8

            Rectangle {
                Layout.preferredWidth: 26
                Layout.preferredHeight: 26
                Layout.alignment: Qt.AlignVCenter
                radius: 13
                color: Qt.alpha(pal.highlight, App.darkTheme ? 0.22 : 0.14)

                AppIcon {
                    anchors.centerIn: parent
                    icon: "star"
                    size: 16
                    color: pal.highlight
                }
            }

            AppText {
                text: I18n.tr("Enjoying Circuit Simulator?")
                font.bold: true
                color: pal.windowText
                wrapMode: Text.WordWrap
                Layout.fillWidth: true
                Layout.alignment: Qt.AlignVCenter
            }

            AppToolButton {
                Layout.alignment: Qt.AlignTop
                implicitWidth: 24
                implicitHeight: 24
                ToolTip.visible: hovered
                ToolTip.text: I18n.tr("Later")
                onClicked: root.laterRequested()

                contentItem: AppIcon {
                    icon: "close"
                    size: 14
                    color: pal.windowText
                    opacity: 0.72
                }
            }
        }

        AppText {
            text: I18n.tr("If this project has been helpful, consider starring it on GitHub to support development.")
            font.pixelSize: App.fontSmall
            color: pal.windowText
            opacity: 0.82
            wrapMode: Text.WordWrap
            lineHeight: 1.25
            Layout.fillWidth: true
        }

        RowLayout {
            id: actionsRow
            Layout.fillWidth: true
            spacing: 6

            AppButton {
                text: I18n.tr("Don't ask again")
                flat: true
                font.pixelSize: App.fontSmall
                leftPadding: 6
                rightPadding: 6
                opacity: 0.78
                onClicked: root.dismissRequested()
            }

            Item { Layout.fillWidth: true }

            AppButton {
                text: I18n.tr("Later")
                font.pixelSize: App.fontSmall
                leftPadding: 10
                rightPadding: 10
                onClicked: root.laterRequested()
            }

            AppButton {
                text: I18n.tr("Star on GitHub")
                highlighted: true
                font.pixelSize: App.fontSmall
                font.bold: true
                leftPadding: 12
                rightPadding: 12
                onClicked: root.starRequested()
            }
        }
    }
}
