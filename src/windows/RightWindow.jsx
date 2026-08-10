/* 
Status bar for hyprland
Copyright (C) 2026  androeat (dimamazepa9@gmail.com)
*/
import config from "../config.jsx"
import Gtk from "gi://Gtk?version=4.0"
import GLib from 'gi://GLib';
import { Astal } from "ags/gtk4"
import { createEffect, createBinding } from "ags"
import { property, register, getter } from "ags/gobject"
import cavaManager from "../managers/CavaManager.jsx";

/* 

*/


@register({ 
    Implements: [Gtk.Buildable] ,
    GTypeName: 'Bar_RightWindow'
})
export default class RightWindow extends Astal.Window{
    @property(Number) 
        columns             = 1
    #columnsBind

    #menusChild             = []
    #visibleMenusChild      = []
    #cells                  = []
    #inState
    #isActiveBind

    #updateRadius(){

        this.#cells.forEach((em, i) => {
            const e = em instanceof Gtk.Revealer ? em.child : em

            e.remove_css_class("top-left")
            e.remove_css_class("top-right")
            e.remove_css_class("bottom-left")
            e.remove_css_class("bottom-right")


            if (e && e) {
                if ( i == 0 && i == this.#cells.length - 1){    // single 

                } else if (i === 0) {                            // first 
                    e.add_css_class("card-connected")
                    e.add_css_class("top-right")
                    e.add_css_class("bottom-right")
                } else if (i == this.#cells.length - 1){        // last
                    e.add_css_class("card-connected")
                    e.add_css_class("top-left")
                    e.add_css_class("bottom-left")
                } else{                                         // between elements
                    e.add_css_class("card-connected")
                    e.add_css_class("top-left")
                    e.add_css_class("top-right")
                    e.add_css_class("bottom-left")
                    e.add_css_class("bottom-right")
                }
                if (                                            // revealer before, first and not revealed 
                    this.#cells[i-1] && i - 1 == 0 && 
                    this.#cells[i-1] instanceof Gtk.Revealer && 
                    cavaManager.isSilence
                ) {                                       
                    e.remove_css_class("top-left")
                    e.remove_css_class("bottom-left")
                } 
                if (                                            // revealer after, last and not revealed 
                    this.#cells[i+1] && i + 1 == this.#cells.length - 1 && 
                    this.#cells[i+1] instanceof Gtk.Revealer && 
                    cavaManager.isSilence 
                ) {                                        
                    e.remove_css_class("top-right")
                    e.remove_css_class("bottom-right")
                } 
            }
        })

        let fst   = this.#cells.at(0)
        let last  = this.#cells.at(-1)

        fst = fst instanceof Gtk.Revealer ? fst.child : fst
        last = last instanceof Gtk.Revealer ? last.child : last

        if (fst && last){
            if (!this.#menusChild[0].has_css_class("qs-hidden")){
                fst.add_css_class       ("card-connected")
                fst.add_css_class       ("top-left")

                last.add_css_class      ("card-connected")
                last.add_css_class      ("top-right")
            }
        }
    }

    vfunc_add_child(builder, child, type){
        if (child instanceof Gtk.Widget) {
            switch (type) {
                case "menu":
                    if (!this.#menusChild.includes(child)){
                        this.#menusChild.push(child)

                        this.#menusChild.length > 0 && 
                            this.child.insert_row(0)

                        const overlay             = <overlay overflow={Gtk.Overflow.HIDDEN}   />
                        overlay.add_overlay         (child)
                        overlay.set_measure_overlay (child, false)
                        overlay.set_clip_overlay    (child, false)

                        this.child.attach(
                            overlay, 
                            0, 0, 1, 1
                        )
                        createEffect(() => { // full width
                            const [c, r, w, h] = this.child.query_child(overlay)
                            const layoutChild = this.child.get_layout_manager().get_layout_child(overlay)

                            layoutChild.set_column_span(this.#columnsBind())
                        })
                        let timeoutId = null
                        createEffect(() => { // window size fix
                            if (this.#inState.isQuickSettingsShowedBind()) {
                                overlay.set_measure_overlay (child, true)
                            } else {
                                if (timeoutId){
                                    GLib.source_remove(timeoutId)
                                }
                                timeoutId = GLib.timeout_add(GLib.PRIORITY_DEFAULT, 200, () => {
                                    overlay.set_measure_overlay (child, false)
                                    timeoutId = null
                                    return GLib.SOURCE_REMOVE
                                })
                            }
                        })
                        this.#updateRadius()
                    }
                    break
                default:
                    if (!this.#cells.includes(child)) {
                        if (this.#cells.length == 0) {
                            if (this.#menusChild.length == 0) {
                                this.parent.attach(child,
                                    0, 0, 1, 1
                                )
                            } else {
                                this.child.attach_next_to(
                                    child, 
                                    this.#menusChild.at(-1).parent,
                                    Gtk.PositionType.BOTTOM,
                                    1, 1
                                )
                            }
                        } else {
                            this.child.attach_next_to(
                                child, 
                                this.#cells.at(-1),
                                Gtk.PositionType.RIGHT,
                                1, 1
                            )
                        }
                        this.columns++
                        this.#cells.push(child)
                        this.#updateRadius()
                    }
                    break
            }
        } else {
            super.vfunc_add_child(builder, child, type)
        }
    }

    constructor({gdkmonitor, inState}){
        super()

        this.gdkmonitor         = gdkmonitor 
        this.#inState           = inState
        this.namespace          = config.NAMESPACE 
        this.layer              = config.LAYER 
        this.overflow           = Gtk.Overflow.HIDDEN 
        this.valign             = Gtk.Align.END
        this.gravity            = Gtk.WindowGravity.BOTTOM_END
        this.exclusivity        = Astal.Exclusivity.IGNORE 
        this.visible            = true
        this.focusable          = true
        this.keymode            = Astal.Keymode.ON_DEMAND
        this.resizable          = false
        this.anchor             = config.VANCHOR | Astal.WindowAnchor.RIGHT

        this.#columnsBind       = createBinding(this, "columns")
        this.#columnsBind()

        this.#isActiveBind = createBinding(this, "is-active")

        createEffect(() => {
            if (this.#isActiveBind() == false && inState.isQuickSettingsShowed == true) {
                inState.isQuickSettingsShowed = false
            }
        })

        const isSilenceBind = createBinding(cavaManager, "is-silence")
        createEffect(() => {
            isSilenceBind()
            this.#updateRadius()
        })
        isSilenceBind

        createEffect(() => {
            inState.isQuickSettingsShowedBind()
            this.#updateRadius()

        })
        inState.isQuickSettingsShowedBind

        this.child = (
            <Gtk.Grid 
                overflow            = {Gtk.Overflow.HIDDEN} 
                halign              = {Gtk.Align.END}
                valign              = {Gtk.Align.END}
                class               = "win-grid main-content"
                hexpand             = {true}

                rowSpacing          = {2}
                columnSpacing       = {2}
            />
        )
    }
}