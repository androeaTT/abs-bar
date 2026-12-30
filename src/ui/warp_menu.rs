//! Choice of the WARP mode.

use std::rc::Rc;

use gtk::prelude::*;

use super::parts::{self, Choice};
use crate::services::warp::{Mode, Warp};
use crate::state::Subscription;

pub fn new(warp: &Warp) -> (gtk::Popover, Vec<Subscription>) {
    let rows: Vec<_> = Mode::ALL
        .iter()
        .map(|&mode| (mode, Choice::new(mode.label(), Some(mode.about()))))
        .collect();
    let error = parts::error_label();
    let content = parts::vertical(2);
    for (mode, row) in &rows {
        content.append(&row.button);
        row.button.connect_clicked({
            let (warp, mode) = (warp.clone(), *mode);
            move |_| warp.set_mode(mode)
        });
    }
    content.append(&error);
    let popover = gtk::Popover::builder().child(&content).build();
    popover.connect_show({
        let warp = warp.clone();
        // The mode may have been changed elsewhere since the last time.
        move |_| warp.refresh()
    });

    let update = Rc::new({
        let warp = warp.clone();
        move || {
            let settings = warp.settings.get();
            for (mode, row) in &rows {
                row.set_chosen(settings.is_some_and(|s| s.mode == Some(*mode)));
                row.button.set_sensitive(settings.is_some_and(|s| !s.locked) && !warp.busy.get());
            }
            let message = warp.error.get();
            error.set_visible(message.is_some());
            error.set_label(message.as_deref().unwrap_or_default());
        }
    });
    update();
    let subscriptions = vec![
        warp.settings.subscribe({
            let update = update.clone();
            move |_| update()
        }),
        warp.busy.subscribe({
            let update = update.clone();
            move |_| update()
        }),
        warp.error.subscribe(move |_| update()),
    ];
    (popover, subscriptions)
}
