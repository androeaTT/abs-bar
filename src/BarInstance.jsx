/* 
Status bar for hyprland
Copyright (C) 2026  androeat (dimamazepa9@gmail.com)
*/
import { exec } from "./utils.jsx"
import { state } from "./managers/GlobalStateManager.jsx"
import { createBinding, jsx } from "ags"
import Gtk from "gi://Gtk?version=4.0"
import InstanceStateManager from "./managers/InstanceStateManager.jsx"



//widgets
import LeftWindow from "./windows/LeftWindow.jsx"
import CenterWindow from "./windows/CenterWindow.jsx"
import RightWindow from "./windows/RightWindow.jsx"
import Card from "./widgets/Card.jsx"
import Tray from "./widgets/Tray.jsx"
import Clock from "./widgets/Clock.jsx"
import QSClock from "./widgets/qs/Clock.jsx"

import BaseButton from "./widgets/qs/buttons/BaseButton.jsx"

import NotificationsButton from "./widgets/NotificationButton.jsx"
import Separator from "./widgets/Separator.jsx"
import cavaManager from "./managers/CavaManager.jsx"
import StatusBar from "./widgets/StatusBar.jsx"
import HyprWorkspaces from "./widgets/HyprWorkspaces.jsx"
import QuickSettings from "./widgets/qs/QuickSettings.jsx"
import PowerButton from "./widgets/qs/PowerButton.jsx"
import Tiles from "./widgets/qs/Tiles.jsx"
import config from "./config.jsx"

function BarInstance({gdkmonitor}) {
    const inState = new InstanceStateManager()
    return (
        <LeftWindow gdkmonitor={gdkmonitor}>
            <Card>
                <box valign={Gtk.Align.CENTER}>
                    <button 
                        onClicked={() => exec(config.MENU_COMMAND)}
                        iconName="circle-filled-symbolic" 
                        valign={Gtk.Align.CENTER} 
                        class="flat circular" 
                    />
                </box>
            </Card>
        </LeftWindow>,
        <CenterWindow inState={inState} gdkmonitor={gdkmonitor}>
            <HyprWorkspaces inState={inState} gdkmonitor={gdkmonitor} />
        </CenterWindow>,
        <RightWindow inState={inState} gdkmonitor={gdkmonitor}>
            <QuickSettings $type="menu" inState={inState}>
                <centerbox hexpand={true} orientation={Gtk.Orientation.HORIZONTAL}>
                    <QSClock $type="start" />
                    <box $type="end" valign={Gtk.Align.START} orientation={Gtk.Orientation.VERTICAL}>
                        <PowerButton />
                    </box>
                </centerbox>
                <Tiles>
                    <BaseButton $type="default" />
                    <BaseButton $type="default" />
                    <BaseButton $type="default" />
                    <BaseButton $type="default" />
                    <BaseButton $type="wide" />
                </Tiles>
            </QuickSettings>
                <cavaManager.Widget />
                <Card>
                    <Tray />
                    <Separator />
                    <NotificationsButton />
                </Card>
                <Card>
                    <StatusBar onClicked={() => inState.isQuickSettingsShowed = !inState.isQuickSettingsShowed} />
                </Card>
                <Card>
                    <Clock />
                </Card>
                 
        </RightWindow>
    )
}
export default BarInstance