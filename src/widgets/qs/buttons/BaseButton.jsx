import { property, register } from "ags/gobject"
import { createBinding } from "ags"

import Gtk from "gi://Gtk?version=4.0"

@register()
export default class BaseButton extends Gtk.Box{
    @property(Boolean)  isActive    = false
    @property(Boolean)  isEnabled   = true
    @property(String)   label       = ""
    @property(String)   iconName    = ""


    constructor({onClicked, onArrow}){
        super()
        this.orientation = Gtk.Orientation.HORIZONTAL
        this.hexpand = true

        this.buttonbox = (
            <box class="linked" orientation={Gtk.Orientation.HORIZONTAL}>
                <button 
                    
                    onClicked={onClicked}
                    hexpand={true}
                    class={
                        createBinding(this, "is-active")((e) =>
                            e ? "suggested-action " : ""
                            + "grid-btn"
                        )
                    } 
                >
                    <box halign={Gtk.Align.START} hexpand={true}>
                        <image iconName={createBinding(this, "icon-name")} />
                    </box>
                </button>
                <button 
                    onClicked={onArrow}
                    iconName="right-smaller-symbolic"
                    class={
                        createBinding(this, "is-active")((e) =>
                            e ? "suggested-action" : ""
                        )
                    } 
                />
            </box>
        )

        this.append(
            <overlay>
                {this.buttonbox}
                <box 
                    $type="overlay"
                    orientation={Gtk.Orientation.HORIZONTAL}
                    can-target={false}
                    can-focus={false}
                >
                    <label css="font-weight: bold;" hexpand={true} vexpand={true} label={createBinding(this, "label")} />
                </box>
            </overlay>
        )
    }
}

