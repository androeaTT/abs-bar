//! Widgets. They only show what the services report.

mod bar;
mod clock;
mod internet_menu;
mod parts;
mod pointer;
mod sound_menu;
mod status;
mod tray;
mod visualizer;
mod warp_menu;
mod workspaces;

use std::cell::RefCell;
use std::rc::Rc;

use gtk::{gdk, gio, glib, prelude::*};

use self::bar::Bar;
use crate::config::Config;
use crate::services::apps::Apps;
use crate::services::audio::Sound;
use crate::services::cava::Cava;
use crate::services::hyprland::{Hyprland, Snapshot};
use crate::services::internet::Internet;
use crate::services::network::{self, Network};
use crate::services::tray::Tray;
use crate::services::warp::{Cli, Warp};
use crate::state::{State, Subscription};

const RESOURCES: &str = "/io/github/androeat/absbar";

/// Everything the widgets show.
#[derive(Clone)]
pub struct Services {
    pub config: Rc<Config>,
    pub hyprland: Option<Hyprland>,
    pub snapshot: State<Snapshot>,
    pub sound: Sound,
    pub network: State<Network>,
    pub internet: Internet,
    pub warp: Warp,
    pub tray: Tray,
    pub cava: Cava,
    pub apps: Apps,
}

impl Services {
    /// Connects to nothing: for showing chosen data.
    pub fn idle(config: Config) -> Self {
        Self {
            config: Rc::new(config),
            hyprland: None,
            snapshot: State::default(),
            sound: Sound::default(),
            network: State::default(),
            internet: Internet::default(),
            warp: Warp::idle(Cli::new("warp-cli")),
            tray: Tray::default(),
            cava: Cava::fixed(None),
            apps: Apps::default(),
        }
    }

    /// Connects to the running system.
    pub fn start(config: Config) -> Self {
        let hyprland = Hyprland::from_env();
        let snapshot = State::default();
        if let Some(hyprland) = &hyprland {
            // The first look is synchronous, so that the bar appears at its final size.
            snapshot.set(hyprland.snapshot().unwrap_or_default());
            let (updates, snapshot) = (hyprland.watch(), snapshot.clone());
            glib::spawn_future_local(async move {
                while let Ok(update) = updates.recv().await {
                    snapshot.set(update);
                }
            });
        } else {
            eprintln!("abs-bar: Hyprland is not running, there will be no workspaces");
        }
        Self {
            config: Rc::new(config),
            hyprland,
            snapshot,
            sound: Sound::start(),
            network: network::start(),
            internet: Internet::start(),
            warp: Warp::start(Cli::new("warp-cli")),
            tray: Tray::start(),
            cava: Cava::start(),
            apps: Apps::default(),
        }
    }
}

/// The bars on all monitors.
pub struct Bars {
    app: adw::Application,
    services: Services,
    monitors: gio::ListModel,
    shown: RefCell<Vec<(gdk::Monitor, Bar)>>,
    subscription: RefCell<Option<Subscription>>,
}

impl Bars {
    /// Shows the bars and keeps them in step with the monitors.
    pub fn show(app: &adw::Application, services: Services) -> Rc<Self> {
        gio::resources_register_include!("abs-bar.gresource").expect("the resources are built in");
        let display = gdk::Display::default().expect("GTK is initialized");
        load_assets(&display, &services.config);

        let this = Rc::new(Self {
            app: app.clone(),
            monitors: display.monitors(),
            shown: RefCell::default(),
            subscription: RefCell::default(),
            services,
        });
        let weak = Rc::downgrade(&this);
        this.monitors.connect_items_changed(move |_, _, _, _| {
            if let Some(this) = weak.upgrade() {
                this.sync();
            }
        });
        if !this.services.config.is_on_each_monitor {
            // The ids come from Hyprland, perhaps after the monitor itself.
            let weak = Rc::downgrade(&this);
            let subscription = this.services.snapshot.subscribe(move |_| {
                if let Some(this) = weak.upgrade() {
                    this.sync();
                }
            });
            *this.subscription.borrow_mut() = Some(subscription);
        }
        this.sync();
        this
    }

    fn wants(&self, index: usize, connector: &str) -> bool {
        let config = &self.services.config;
        if config.is_on_each_monitor {
            return true;
        }
        let known = self.services.snapshot.get().monitors;
        let id = match known.iter().find(|monitor| monitor.name == connector) {
            Some(monitor) => monitor.id,
            None if known.is_empty() => index as i32,
            None => return false,
        };
        config.monitors.contains(&id)
    }

    fn sync(self: &Rc<Self>) {
        let mut wanted = vec![];
        for (index, monitor) in self.monitors.iter::<gdk::Monitor>().flatten().enumerate() {
            match monitor.connector() {
                Some(connector) if self.wants(index, &connector) => {
                    wanted.push((monitor, connector.to_string()));
                }
                Some(_) => {}
                None => {
                    // A monitor just plugged in learns its name a little later.
                    let weak = Rc::downgrade(self);
                    monitor.connect_connector_notify(move |_| {
                        if let Some(this) = weak.upgrade() {
                            this.sync();
                        }
                    });
                }
            }
        }
        let mut shown = self.shown.borrow_mut();
        shown.retain(|(monitor, _)| wanted.iter().any(|(other, _)| other == monitor));
        for (monitor, connector) in wanted {
            if !shown.iter().any(|(other, _)| *other == monitor) {
                let bar = Bar::new(&self.app, &self.services, &monitor, &connector);
                shown.push((monitor, bar));
            }
        }
    }
}

fn load_assets(display: &gdk::Display, config: &Config) {
    let icons = gtk::IconTheme::for_display(display);
    icons.add_resource_path(&format!("{RESOURCES}/icons/hicolor"));
    let add_css = |load: &dyn Fn(&gtk::CssProvider)| {
        let provider = gtk::CssProvider::new();
        load(&provider);
        // Above ~/.config/gtk-4.0/gtk.css, whose rules for popovers would win otherwise.
        gtk::style_context_add_provider_for_display(
            display,
            &provider,
            gtk::STYLE_PROVIDER_PRIORITY_USER,
        );
    };
    add_css(&|provider| provider.load_from_resource(&format!("{RESOURCES}/bar.css")));
    if let Some(assets) = &config.assets {
        let mut path = icons.search_path();
        path.insert(0, assets.join("icons"));
        icons.set_search_path(&path.iter().map(|p| p.as_path()).collect::<Vec<_>>());
        let css = assets.join("style.css");
        if css.exists() {
            add_css(&|provider| provider.load_from_path(&css));
        }
    }
}
