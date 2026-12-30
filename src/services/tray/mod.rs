//! System tray: StatusNotifierItem icons and their menus.

mod menu;
mod watcher;

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

use gtk::gio::{self, BusType, DBusConnection, DBusSignalFlags, SignalSubscription};
use gtk::glib::{self, prelude::*};

pub use self::menu::{ACTION_PREFIX, Menu};
use super::dbus::{Properties, call, properties, watch_name};
use crate::state::State;

const ITEM: &str = "org.kde.StatusNotifierItem";
const SETTLE: Duration = Duration::from_millis(30);
/// Some applications register before they are ready to answer.
const ATTEMPTS: [Duration; 4] = [
    Duration::ZERO,
    Duration::from_millis(200),
    Duration::from_millis(1000),
    Duration::from_millis(3000),
];
/// Larger icons than any screen needs are refused.
const MAX_PIXMAP: i32 = 1024;

#[derive(Clone, Debug, PartialEq)]
pub struct Pixmap {
    pub width: i32,
    pub height: i32,
    /// Four bytes per pixel: alpha, red, green, blue.
    pub argb: Rc<[u8]>,
}

/// An icon as an application describes it: use the first part that works.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Icon {
    /// Name in an icon theme, or an absolute path.
    pub name: Option<String>,
    /// Folder to search for `name` first.
    pub theme_path: Option<PathBuf>,
    pub pixmap: Option<Pixmap>,
}

impl Icon {
    fn read(properties: &Properties, prefix: &str) -> Self {
        let pixmaps: Vec<(i32, i32, Vec<u8>)> =
            properties.get(&format!("{prefix}Pixmap")).unwrap_or_default();
        // The smallest that stays sharp at 16 px on a 2x screen, or else the largest.
        let pixmap = pixmaps
            .into_iter()
            .filter(|(w, h, data)| {
                (1..=MAX_PIXMAP).contains(w)
                    && (1..=MAX_PIXMAP).contains(h)
                    && data.len() == (w * h * 4) as usize
            })
            .min_by_key(|(w, _, _)| if *w >= 32 { (0, *w) } else { (1, -w) })
            .map(|(width, height, data)| Pixmap { width, height, argb: data.into() });
        Self {
            name: properties.text(&format!("{prefix}Name")),
            theme_path: properties.text("IconThemePath").map(Into::into),
            pixmap,
        }
    }

    fn is_empty(&self) -> bool {
        self.name.is_none() && self.pixmap.is_none()
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ItemState {
    pub title: Option<String>,
    pub icon: Icon,
    /// Object path of the menu.
    pub menu: Option<String>,
}

impl ItemState {
    fn read(properties: &Properties) -> Self {
        let attention = Icon::read(properties, "AttentionIcon");
        let wants_attention = properties.text("Status").as_deref() == Some("NeedsAttention");
        Self {
            title: properties.text("Title").or_else(|| properties.text("Id")),
            icon: if wants_attention && !attention.is_empty() {
                attention
            } else {
                Icon::read(properties, "Icon")
            },
            menu: properties.text("Menu").filter(|path| path != "/" && path != "/NO_DBUSMENU"),
        }
    }
}

struct Inner {
    id: String,
    connection: DBusConnection,
    bus: String,
    path: String,
    state: State<ItemState>,
    scheduled: Cell<bool>,
    subscription: RefCell<Option<SignalSubscription>>,
}

/// One application in the tray.
#[derive(Clone)]
pub struct Item(Rc<Inner>);

impl PartialEq for Item {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}

impl Item {
    /// `None` if the application never answers.
    async fn load(connection: &DBusConnection, id: &str) -> Option<Self> {
        let (bus, path) = id.split_at(id.find('/')?);
        for delay in ATTEMPTS {
            glib::timeout_future(delay).await;
            let Ok(properties) = properties(connection, bus, path, ITEM).await else { continue };
            let item = Self(Rc::new(Inner {
                id: id.into(),
                connection: connection.clone(),
                bus: bus.into(),
                path: path.into(),
                state: State::new(ItemState::read(&properties)),
                scheduled: Cell::default(),
                subscription: RefCell::default(),
            }));
            item.follow();
            return Some(item);
        }
        None
    }

    fn follow(&self) {
        let weak = Rc::downgrade(&self.0);
        let subscription = self.0.connection.subscribe_to_signal(
            Some(&self.0.bus),
            None,
            None,
            Some(&self.0.path),
            None,
            DBusSignalFlags::NONE,
            move |signal| {
                if (signal.interface_name == ITEM || signal.signal_name == "PropertiesChanged")
                    && let Some(inner) = weak.upgrade()
                {
                    Self(inner).refresh();
                }
            },
        );
        *self.0.subscription.borrow_mut() = Some(subscription);
        // Something may have changed between the first reading and the subscription.
        self.refresh();
    }

    fn refresh(&self) {
        if self.0.scheduled.replace(true) {
            return;
        }
        let weak = Rc::downgrade(&self.0);
        glib::spawn_future_local(async move {
            glib::timeout_future(SETTLE).await;
            let Some(inner) = weak.upgrade() else { return };
            inner.scheduled.set(false);
            let properties = properties(&inner.connection, &inner.bus, &inner.path, ITEM).await;
            if let Ok(properties) = properties {
                inner.state.set(ItemState::read(&properties));
            }
        });
    }

    pub fn state(&self) -> &State<ItemState> {
        &self.0.state
    }

    /// Connects to the menu at `path`, taken from [`ItemState::menu`].
    pub fn menu(&self, path: &str) -> Menu {
        Menu::new(&self.0.connection, &self.0.bus, path)
    }

    /// The main action, for applications without a menu.
    pub fn activate(&self) {
        let inner = self.0.clone();
        glib::spawn_future_local(async move {
            let target = (&*inner.bus, &*inner.path, ITEM);
            let args = (0i32, 0i32).to_variant();
            if let Err(error) = call(&inner.connection, target, "Activate", Some(args), None).await
            {
                eprintln!("abs-bar: tray item {}: {error}", inner.id);
            }
        });
    }
}

/// All tray items.
#[derive(Clone, Default)]
pub struct Tray {
    pub items: State<Vec<Item>>,
    /// Registered ids in order, including those still loading.
    known: Rc<RefCell<Vec<String>>>,
}

impl Tray {
    /// Runs the tray on the session bus.
    pub fn start() -> Self {
        let this = Self::default();
        let tray = this.clone();
        glib::spawn_future_local(async move {
            match gio::bus_get_future(BusType::Session).await {
                Ok(connection) => tray.follow(&connection),
                Err(error) => eprintln!("abs-bar: no session bus: {error}"),
            }
        });
        this
    }

    /// Provides the watcher if nobody else does, and shows what is registered with it.
    pub fn follow(&self, connection: &DBusConnection) {
        if let Err(error) = watcher::serve(connection) {
            eprintln!("abs-bar: cannot provide the tray: {error}");
        }
        let this = self.clone();
        let subscription = connection.subscribe_to_signal(
            Some(watcher::NAME),
            Some(watcher::NAME),
            None,
            Some(watcher::PATH),
            None,
            DBusSignalFlags::NONE,
            move |signal| {
                let Some((id,)) = signal.parameters.get::<(String,)>() else { return };
                match signal.signal_name {
                    "StatusNotifierItemRegistered" => this.add(signal.connection, id),
                    "StatusNotifierItemUnregistered" => this.remove(&id),
                    _ => {}
                }
            },
        );
        // Followed until the process ends.
        std::mem::forget(subscription);
        let (this, bus) = (self.clone(), connection.clone());
        watch_name(connection, watcher::NAME, move |running| {
            if running {
                return this.join(bus.clone());
            }
            this.known.borrow_mut().clear();
            this.items.set(vec![]);
        });
    }

    /// Registers with the watcher that has just appeared and takes over its list.
    fn join(&self, connection: DBusConnection) {
        let this = self.clone();
        glib::spawn_future_local(async move {
            let target = (watcher::NAME, watcher::PATH, watcher::NAME);
            let host = connection.unique_name().unwrap_or_default();
            let args = (host.as_str(),).to_variant();
            let _ = call(&connection, target, "RegisterStatusNotifierHost", Some(args), None).await;
            let watcher =
                properties(&connection, watcher::NAME, watcher::PATH, watcher::NAME).await;
            let ids =
                watcher.ok().and_then(|w| w.get::<Vec<String>>("RegisteredStatusNotifierItems"));
            for id in ids.unwrap_or_default() {
                this.add(&connection, id);
            }
        });
    }

    fn add(&self, connection: &DBusConnection, id: String) {
        if self.known.borrow().contains(&id) {
            return;
        }
        self.known.borrow_mut().push(id.clone());
        let (this, connection) = (self.clone(), connection.clone());
        glib::spawn_future_local(async move {
            let Some(item) = Item::load(&connection, &id).await else {
                this.known.borrow_mut().retain(|known| *known != id);
                return;
            };
            // It may have left, or left and come back, while loading.
            let mut items = this.items.get();
            if !this.known.borrow().contains(&id) || items.iter().any(|other| other.0.id == id) {
                return;
            }
            items.push(item);
            let known = this.known.borrow().clone();
            items.sort_by_key(|item| known.iter().position(|id| *id == item.0.id));
            this.items.set(items);
        });
    }

    fn remove(&self, id: &str) {
        self.known.borrow_mut().retain(|known| known != id);
        let mut items = self.items.get();
        items.retain(|item| item.0.id != id);
        self.items.set(items);
    }
}
