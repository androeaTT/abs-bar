import Gtk from "gi://Gtk?version=4.0"
import Card from "../Card"

function QuickSettings({children, inState}) {
  return(   
    <box 
        overflow    = {Gtk.Overflow.HIDDEN} 
        orientation = {Gtk.Orientation.HORISONTAL}
        class       = {inState.isQuickSettingsShowedBind((e => e ? "qs-hider" : "qs-hidden qs-hider"))} 
    >
        {/* qsStack here */}
        <box orientation={Gtk.Orientation.VERTICAL}>
            <Card class="mcard qs-card">
                <box spacing={3} orientation={Gtk.Orientation.VERTICAL}>
                    {children}
                </box>
            </Card>
        </box>
    </box>
    
  )
}
export default QuickSettings