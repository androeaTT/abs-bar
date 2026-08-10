import { createPoll } from "ags/time"

import Gtk from "gi://Gtk?version=4.0"


function Clock() {
  const time = createPoll("", 1000, "date +\"%l:%M\"")
  const ampm = createPoll("", 1000, "date +\"%p\"")
  const date = createPoll("", 1000, "date +\"%A, %B %d\"")

  return (
    <box class="clock-full" orientation={Gtk.Orientation.VERTICAL}>
      <box orientation={Gtk.Orientation.HORIZONTAL}>
        <label class="time-label" label={time} />
        <box orientation={Gtk.Orientation.VERTICAL} valign={Gtk.Align.END}>
          <label class="ampm-label" label={ampm} />
        </box>
      </box>
      <box orientation={Gtk.Orientation.HORIZONTAL}>
        <label class="date-label" label={date} />
      </box>
    </box>
  )
}
export default Clock