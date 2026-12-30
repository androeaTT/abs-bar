//! Ethernet at the top, Wi-Fi with its networks below.

use std::cell::RefCell;
use std::rc::Rc;

use gtk::{glib, prelude::*};

use super::parts::{self, Rows};
use crate::services::internet::{
    Details, Ethernet, Failure, Internet, Link, Point, PointId, signal_icon,
};
use crate::state::Subscription;

const WIDTH: i32 = 300;

/// An icon, a title and what is going on.
struct Head {
    root: gtk::Box,
    icon: gtk::Image,
    about: gtk::Label,
}

impl Head {
    fn new(title: &str) -> Self {
        let icon = gtk::Image::new();
        let about = parts::label("", &["dim-label", "caption"]);
        let text = parts::vertical(0);
        text.append(&parts::label(title, &["heading"]));
        text.append(&about);
        let root = gtk::Box::builder()
            .spacing(12)
            .margin_start(10)
            .margin_end(10)
            .margin_top(6)
            .margin_bottom(6)
            .build();
        root.append(&icon);
        root.append(&text);
        Self { root, icon, about }
    }
}

fn ethernet(details: &Details) -> (&'static str, String) {
    match &details.ethernet {
        Ethernet::NoAdapter => ("network-wired-disconnected-symbolic", "No adapter".into()),
        Ethernet::Unplugged => ("network-wired-disconnected-symbolic", "Cable unplugged".into()),
        Ethernet::Disconnected => ("network-wired-disconnected-symbolic", "Not connected".into()),
        Ethernet::Connecting => ("network-wired-acquiring-symbolic", "Connecting…".into()),
        Ethernet::Connected { .. } if !details.online => {
            ("network-wired-no-route-symbolic", "Connected, no internet".into())
        }
        Ethernet::Connected { name } if name.is_empty() => {
            ("network-wired-symbolic", "Connected".into())
        }
        Ethernet::Connected { name } => ("network-wired-symbolic", format!("Connected: {name}")),
    }
}

/// A Wi-Fi network, with a place to type the password.
struct Network {
    root: gtk::Box,
    button: gtk::Button,
    signal: gtk::Image,
    name: gtk::Label,
    about: gtk::Label,
    lock: gtk::Image,
    mark: gtk::Image,
    spinner: gtk::Spinner,
    form: gtk::Revealer,
    password: gtk::PasswordEntry,
    submit: gtk::Button,
    point: RefCell<Point>,
}

impl Network {
    fn new(point: &Point) -> Self {
        let signal = gtk::Image::new();
        let (name, about) = (parts::label("", &[]), parts::label("", &["caption"]));
        let text = parts::vertical(0);
        text.set_valign(gtk::Align::Center);
        text.append(&name);
        text.append(&about);
        let lock =
            gtk::Image::builder().icon_name("padlock-symbolic").css_classes(["dim-label"]).build();
        let mark = gtk::Image::from_icon_name("object-select-symbolic");
        let spinner = gtk::Spinner::builder().spinning(true).build();
        let content = gtk::Box::builder().spacing(12).build();
        content.append(&signal);
        content.append(&text);
        for end in [lock.upcast_ref::<gtk::Widget>(), spinner.upcast_ref(), mark.upcast_ref()] {
            content.append(end);
        }
        let button = gtk::Button::builder().css_classes(["flat"]).child(&content).build();

        let password = gtk::PasswordEntry::builder()
            .show_peek_icon(true)
            .placeholder_text("Password")
            .hexpand(true)
            .build();
        let submit = gtk::Button::builder().label("Connect").sensitive(false).build();
        let fields = gtk::Box::builder()
            .spacing(6)
            .margin_start(10)
            .margin_end(10)
            .margin_top(4)
            .margin_bottom(6)
            .build();
        fields.append(&password);
        fields.append(&submit);
        let form = gtk::Revealer::builder().child(&fields).build();
        let root = parts::vertical(0);
        root.append(&button);
        root.append(&form);
        Self {
            root,
            button,
            signal,
            name,
            about,
            lock,
            mark,
            spinner,
            form,
            password,
            submit,
            point: RefCell::new(point.clone()),
        }
    }

    fn show(&self, point: &Point, online: bool, joining: bool, failure: Option<&Failure>) {
        self.point.replace(point.clone());
        let name = point.name();
        self.name.set_label(&name);
        self.button.set_tooltip_text(Some(&name));
        self.signal.set_icon_name(Some(signal_icon(point.strength)));
        self.lock.set_visible(point.is_locked());

        let connecting = joining || point.link == Link::Connecting;
        let connected = point.link == Link::Connected && !connecting;
        self.spinner.set_visible(connecting);
        self.mark.set_visible(connected);
        let about = match failure {
            _ if connecting => "Connecting…",
            _ if connected && online => "Connected",
            _ if connected => "Connected, no internet",
            Some(failure) => &failure.message,
            None if point.saved() => "Saved",
            None if !point.can_join() => "Not supported here",
            None => "",
        };
        self.about.set_label(about);
        self.about.set_visible(!about.is_empty());
        let failed = failure.is_some() && !connecting && !connected;
        self.about.set_css_classes(&[if failed { "error" } else { "dim-label" }, "caption"]);
        self.button.set_sensitive(point.can_join());
    }

    fn ask(&self, ask: bool) {
        if self.form.reveals_child() != ask {
            self.password.set_text("");
            self.form.set_reveal_child(ask);
            if ask {
                self.password.grab_focus();
            }
        }
        // Hidden fields would still be reachable with Tab.
        self.form.set_sensitive(ask);
    }
}

struct Menu {
    internet: Internet,
    ethernet: Head,
    wifi: Head,
    switch: gtk::Switch,
    networks: Rows<PointId, Rc<Network>>,
    scroll: gtk::ScrolledWindow,
    error: gtk::Label,
    /// The network whose password is being typed.
    asking: RefCell<Option<PointId>>,
}

impl Menu {
    fn update(self: &Rc<Self>) {
        let details = self.internet.details.get();
        let failure = self.internet.failure.get();
        let general = match (&details, &failure) {
            (None, _) => Some("NetworkManager is not running"),
            (_, Some(Failure { point: None, message, .. })) => Some(message.as_str()),
            _ => None,
        };
        self.error.set_visible(general.is_some());
        self.error.set_label(general.unwrap_or_default());

        self.ethernet.root.set_visible(details.is_some());
        self.wifi.root.set_visible(details.is_some());
        let details = details.unwrap_or_default();
        let (icon, about) = ethernet(&details);
        self.ethernet.icon.set_icon_name(Some(icon));
        self.ethernet.about.set_label(&about);

        let wifi = details.wifi.as_ref();
        let enabled = wifi.is_some_and(|wifi| wifi.enabled && !wifi.blocked);
        let points = wifi.filter(|_| enabled).map_or(&[][..], |wifi| &wifi.points);
        let current = points.iter().find(|point| point.link != Link::None);
        let about = match wifi {
            None => "No adapter".into(),
            Some(wifi) if wifi.blocked => "Blocked by a hardware switch".into(),
            Some(wifi) if !wifi.enabled => "Off".into(),
            Some(_) => match current {
                Some(point) if point.link == Link::Connected => point.name(),
                Some(_) => "Connecting…".into(),
                None if points.is_empty() => "Looking for networks…".into(),
                None => "Not connected".into(),
            },
        };
        self.wifi.about.set_label(&about);
        self.wifi.icon.set_icon_name(Some(match current {
            _ if !enabled => "network-wireless-disabled-symbolic",
            Some(point) if point.link == Link::Connected => signal_icon(point.strength),
            Some(_) => "network-wireless-acquiring-symbolic",
            None => "network-wireless-offline-symbolic",
        }));
        self.switch.set_visible(wifi.is_some());
        self.switch.set_sensitive(wifi.is_some_and(|wifi| !wifi.blocked));
        self.switch.set_active(enabled);
        self.switch.set_state(enabled);

        let joining = self.internet.joining.get();
        self.networks.update(
            points,
            Point::id,
            |point| self.network(point),
            |network| network.root.clone().upcast(),
            |network, point| {
                let id = Some(point.id());
                let failure = failure.as_ref().filter(|failure| failure.point == id);
                network.show(point, details.online, joining == id, failure);
                let idle = point.link == Link::None && joining != id;
                network.ask(idle && *self.asking.borrow() == id);
            },
        );
        self.scroll.set_visible(!points.is_empty());
    }

    fn network(self: &Rc<Self>, point: &Point) -> Rc<Network> {
        let network = Rc::new(Network::new(point));
        let with = |action: fn(&Rc<Self>, &Network)| {
            let (this, network) = (Rc::downgrade(self), Rc::downgrade(&network));
            move || {
                if let (Some(this), Some(network)) = (this.upgrade(), network.upgrade()) {
                    action(&this, &network);
                }
            }
        };
        let clicked = with(Self::clicked);
        network.button.connect_clicked(move |_| clicked());
        let submit = with(Self::submit);
        network.submit.connect_clicked(move |_| submit());
        let submit = with(Self::submit);
        network.password.connect_activate(move |_| submit());
        let typed = with(|_, network| {
            let security = network.point.borrow().security;
            network.submit.set_sensitive(security.accepts(&network.password.text()));
        });
        network.password.connect_changed(move |_| typed());
        network
    }

    fn clicked(self: &Rc<Self>, network: &Network) {
        let point = network.point.borrow().clone();
        let id = Some(point.id());
        if point.link != Link::None || self.internet.joining.get() == id {
            return;
        }
        // The saved password was wrong: time to type another.
        let wrong = self
            .internet
            .failure
            .get()
            .is_some_and(|failure| failure.wrong_password && failure.point == id);
        if point.needs_password() || (wrong && point.is_locked()) {
            let open = *self.asking.borrow() == id;
            self.asking.replace(if open { None } else { id });
            self.update();
        } else {
            self.asking.take();
            self.internet.join(&point, None);
            self.update();
        }
    }

    fn submit(self: &Rc<Self>, network: &Network) {
        let point = network.point.borrow().clone();
        let password = network.password.text();
        if point.security.accepts(&password) {
            self.asking.take();
            self.internet.join(&point, Some(&password));
            self.update();
        }
    }
}

pub fn new(internet: &Internet) -> (gtk::Popover, Vec<Subscription>) {
    let networks = Rows::new(2);
    let menu = Rc::new(Menu {
        internet: internet.clone(),
        ethernet: Head::new("Ethernet"),
        wifi: Head::new("Wi-Fi"),
        switch: gtk::Switch::builder().valign(gtk::Align::Center).build(),
        scroll: parts::scrolled(&networks.list),
        networks,
        error: parts::error_label(),
        asking: RefCell::default(),
    });
    menu.wifi.root.append(&menu.switch);
    let content = parts::vertical(4);
    content.set_width_request(WIDTH);
    content.append(&menu.ethernet.root);
    content.append(&menu.wifi.root);
    content.append(&menu.scroll);
    content.append(&menu.error);
    let popover = gtk::Popover::builder().child(&content).build();

    menu.switch.connect_state_set({
        let internet = internet.clone();
        move |_, on| {
            let enabled = internet
                .details
                .get()
                .and_then(|details| details.wifi)
                .is_some_and(|wifi| wifi.enabled && !wifi.blocked);
            // Also called when the switch only shows what has happened.
            if on == enabled {
                return glib::Propagation::Proceed;
            }
            internet.set_wifi_enabled(on);
            glib::Propagation::Stop
        }
    });
    popover.connect_show({
        let menu = menu.clone();
        move |_| menu.update()
    });
    popover.connect_map({
        let internet = internet.clone();
        move |_| internet.open()
    });
    popover.connect_unmap({
        let (internet, menu) = (internet.clone(), Rc::downgrade(&menu));
        move |_| {
            internet.close();
            if let Some(menu) = menu.upgrade() {
                // A password should not wait there half typed.
                menu.asking.take();
                menu.update();
            }
        }
    });

    let update = Rc::new({
        let (menu, popover) = (menu.clone(), popover.downgrade());
        move || {
            // Nobody sees it otherwise.
            if popover.upgrade().is_some_and(|popover| popover.is_visible()) {
                menu.update();
            }
        }
    });
    let subscriptions = vec![
        internet.details.subscribe({
            let update = update.clone();
            move |_| update()
        }),
        internet.joining.subscribe({
            let update = update.clone();
            move |_| update()
        }),
        internet.failure.subscribe({
            let menu = menu.clone();
            move |failure| {
                if let Some(Failure { point: Some(point), wrong_password: true, .. }) = failure {
                    menu.asking.replace(Some(point.clone()));
                }
                update();
            }
        }),
    ];
    (popover, subscriptions)
}
