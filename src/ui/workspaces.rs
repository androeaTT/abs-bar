//! Buttons for the workspaces of one monitor.

use std::cell::RefCell;

use gtk::{gio, prelude::*};

use super::Services;
use super::parts::{card, image_button};
use super::pointer::Pointer;
use crate::services::hyprland::Hyprland;
use crate::state::Subscription;

struct Item {
    id: i32,
    button: gtk::Button,
    image: gtk::Image,
}

impl Item {
    fn new(id: i32, hyprland: Option<Hyprland>) -> Self {
        let image = gtk::Image::builder().valign(gtk::Align::Center).build();
        let button = image_button(&image, &["circular", "flat"]);
        button.set_halign(gtk::Align::Center);
        button.connect_clicked(move |_| {
            if let Some(hyprland) = hyprland.clone() {
                gio::spawn_blocking(move || {
                    if let Err(error) = hyprland.focus_workspace(id) {
                        eprintln!("abs-bar: {error}");
                    }
                });
            }
        });
        Self { id, button, image }
    }
}

pub fn new(services: &Services, monitor: &str) -> (gtk::Box, Subscription) {
    let buttons = gtk::Box::builder().css_classes(["linked"]).build();
    let pointer = Pointer::default();
    let overlay = gtk::Overlay::builder().child(&buttons).build();
    overlay.add_overlay(&pointer);

    let items = RefCell::new(Vec::<Item>::new());
    let subscription = services.snapshot.watch({
        let (services, monitor) = (services.clone(), monitor.to_owned());
        move |snapshot| {
            let slots = snapshot.slots(&monitor, &services.config);
            let mut items = items.borrow_mut();
            if !items.iter().map(|item| item.id).eq(slots.iter().map(|slot| slot.id)) {
                for old in items.drain(..) {
                    buttons.remove(&old.button);
                }
                items
                    .extend(slots.iter().map(|slot| Item::new(slot.id, services.hyprland.clone())));
                for new in items.iter() {
                    buttons.append(&new.button);
                }
            }
            for (item, slot) in items.iter().zip(&slots) {
                match &slot.class {
                    None => item.image.set_icon_name(Some("dot-symbolic")),
                    Some(class) => match services.apps.icon(class) {
                        Some(icon) => item.image.set_from_gicon(&icon),
                        None => item.image.set_icon_name(Some("application-x-executable-symbolic")),
                    },
                }
            }
            let focused = snapshot.focused_workspace();
            let index = slots.iter().position(|slot| Some(slot.id) == focused);
            pointer.point_at(index, slots.len());
        }
    });
    (card(&[overlay.upcast_ref()]), subscription)
}
