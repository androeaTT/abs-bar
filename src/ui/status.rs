//! Network, volume and WARP icons; each opens a menu.

use gtk::prelude::*;

use super::{Services, internet_menu, parts, sound_menu, warp_menu};
use crate::state::{State, Subscription};

fn icon<T: Clone + PartialEq + 'static>(
    state: &State<T>,
    name: impl Fn(&T) -> Option<&'static str> + 'static,
) -> (gtk::Image, Subscription) {
    let image = gtk::Image::new();
    let subscription = state.watch({
        let image = image.clone();
        move |value| image.set_icon_name(name(value))
    });
    (image, subscription)
}

pub fn new(services: &Services) -> (gtk::Box, Vec<Subscription>) {
    let (network, a) = icon(&services.network, |network| Some(network.icon()));
    let (sound, b) = icon(&services.sound.mixer, |mixer| {
        Some(mixer.output().map_or("audio-volume-muted-symbolic", |output| output.level.icon()))
    });
    let (warp, c) = icon(&services.warp.status, |status| status.icon());
    let mut subscriptions = vec![a, b, c];

    let content = gtk::Box::builder().build();
    let menus = [
        (network, internet_menu::new(&services.internet)),
        (sound, sound_menu::new(&services.sound, &services.apps)),
        (warp, warp_menu::new(&services.warp)),
    ];
    for (image, (popover, menu)) in menus {
        subscriptions.extend(menu);
        let button = parts::image_button(&image, &["flat", "status-icon"]);
        popover.set_position(parts::popover_position(&services.config));
        popover.set_parent(&button);
        button.connect_destroy({
            let popover = popover.clone();
            move |_| popover.unparent()
        });
        button.connect_clicked(move |_| popover.popup());
        content.append(&button);
    }
    (content, subscriptions)
}
