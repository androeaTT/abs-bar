//! Time, with a calendar behind it.

use std::time::Duration;

use gtk::{glib, prelude::*};

fn time() -> Option<glib::GString> {
    glib::DateTime::now_local().ok()?.format("%I:%M").ok()
}

pub fn new() -> gtk::MenuButton {
    let label = gtk::Label::builder().css_classes(["clock"]).build();
    let calendar = gtk::Calendar::new();
    let popover = gtk::Popover::builder().child(&calendar).build();
    popover.connect_show(move |_| {
        // It would otherwise keep the day the bar was started on.
        if let Ok(now) = glib::DateTime::now_local() {
            calendar.select_day(&now);
        }
    });

    label.set_label(&time().unwrap_or_default());
    // Checked every second, because the clock also jumps: after sleep, or set by hand.
    glib::timeout_add_local(Duration::from_secs(1), {
        let label = label.downgrade();
        move || {
            let Some(label) = label.upgrade() else { return glib::ControlFlow::Break };
            if let Some(time) = time().filter(|time| *time != label.label()) {
                label.set_label(&time);
            }
            glib::ControlFlow::Continue
        }
    });
    gtk::MenuButton::builder()
        .css_classes(["flat", "menubutton-compact"])
        .child(&label)
        .popover(&popover)
        .build()
}
