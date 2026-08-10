/* 
Status bar for hyprland
Copyright (C) 2026  androeat (dimamazepa9@gmail.com)
*/
import config from "../config.jsx"
import { exec } from "../utils.jsx"

function NotificationsButton() {
    return (
        <button class="flat" onClicked={() => exec(config.NOTIFICATIONS_COMMAND)} iconName="bell-outline-symbolic" />
    )
}
export default NotificationsButton