/* 
Status bar for hyprland
Copyright (C) 2026  androeat (dimamazepa9@gmail.com)
*/
import Gtk from "gi://Gtk?version=4.0"
import { property, register, getter } from "ags/gobject"


@register({ GTypeName: 'BarCard' })
export default class Card extends Gtk.Box {

    constructor({}){
        super()
        this.orientation        = Gtk.Orientation.HORIZONTAL

        this.overflow           = Gtk.Overflow.HIDDEN 
        this.vexpand            = true

        this.add_css_class("mcard")
        this.add_css_class("linked")

    }

}



