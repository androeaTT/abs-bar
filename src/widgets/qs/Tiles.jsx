import { register } from "ags/gobject"

import Gtk  from "gi://Gtk?version=4.0"

@register({ Implements: [Gtk.Buildable] })
export default class Tiles extends Gtk.Grid{
    curcol = 0
    currow = 0
    vfunc_add_child(builder, child, type){
        if (child instanceof Gtk.Widget) {
            if (type == "default") {
                this.attach(child, this.curcol, this.currow, 1, 1)
                this.curcol ++
            } else if (type == "wide") {
                if (this.curcol != 0) {
                    this.currow++
                    this.curcol = 0
                }
                this.attach(child, this.curcol, this.currow, 2, 1)
                this.curcol = this.curcol + 2
            }
            if (this.curcol == 2){
                this.curcol = 0
                this.currow++
            }
        } else {
          super.vfunc_add_child(builder, child, type)
        }
    }
    
    constructor(){
        super()
        this.rowSpacing     = 4
        this.columnSpacing  = 4
        this.add_css_class("linked")


        

    }
}