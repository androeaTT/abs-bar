/* 
Status bar for hyprland
Copyright (C) 2026  androeat (dimamazepa9@gmail.com)
*/

import app from "ags/gtk4/app"
import css from "./data/style.css"
import config from "./src/config.jsx"
import { programArgs } from "system"
import { For, createBinding } from "ags"
import BarInstance from "./src/BarInstance.jsx"
import GLib from 'gi://GLib'
import { getMonitorsByIds } from "./src/utils.jsx";



function fixAssets() { // convert config.ASSETS to absolute path
    config.ASSETS = GLib.canonicalize_filename(
        config.ASSETS.replace('~', GLib.get_home_dir())
    , GLib.get_current_dir()) 
}

app.start({
    css: css,
    instanceName: "bar",
    main() {
        fixAssets()
        app.add_icons( GLib.build_filenamev([config.ASSETS, "icons"]) )

        return (
            <For each={ createBinding(app, "monitors")((e) => 
                        config.IS_ON_EACH_MONITOR ? e : getMonitorsByIds(e, config.MONITORS)
                )}
            >
                {(monitor) => (
                    <BarInstance gdkmonitor={monitor} />
                )}
            </For>
        )
    }
})
