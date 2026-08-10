/* 
Status bar for hyprland
Copyright (C) 2026  androeat (dimamazepa9@gmail.com)
*/
import { Astal } from "ags/gtk4"

const config = {
    NAMESPACE:                      "statusbar",                    // used to set layer-rules in hyprland config
    
    VANCHOR:                        Astal.WindowAnchor.BOTTOM,      // vertical anchor, may be TOP or BOTTOM    
    LAYER:                          Astal.Layer.BOTTOM,             // layer, may be TOP, BOTTOM, OVERLAY
    EXCLUSIVITY:                    Astal.Exclusivity.NORMAL,       // exclusivity. Says hyprland to reserve space for self  
    
    MONITORS:                       [1],                            // IDs of the monitors on which this will be displayed (use "hyprctl monitors") 
    IS_ON_EACH_MONITOR:             true,                           // ignores MONITORS value, and spawns one on each 

    ASSETS:                         "~/.local/share/abs-bar/data",  // path to folder with icon and stylesheet (default "~/.local/share/abs-bar/data" in installer)
    
    CAVA_WIDTH:                     3,                              // width of each cava piece 
    CAVA_MAX_HEIGHT:                32,                             // max width of each cava piece, better not above 32 
    
    WORKSPACES_RANGE_PER_MONITOR:   {                               // range of workspaces on each monitor:
        "HDMI-A-3": [1,9],                                          //    multiple              
        "DP-3":     [10, 10]                                        //    single
    },
    IS_WORKSPACES_DYNAMIC:          false,                          // ignores range and show only exiting workspaces
    SHOW_WORKSPACES_WHEN_CHANGING:  true,                           // changes layer of center workspaces widget, when changing. May be buggy on LAYER: TOP 
    
    MENU_COMMAND:                   "vicinae toggle",               // bash command, that runs by pressing menu button
    NOTIFICATIONS_COMMAND:          "swaync-client -t",             // bash command, that runs by pressing notifications button
}
export default config