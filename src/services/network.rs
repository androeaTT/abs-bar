//! State of the main connection, from NetworkManager over D-Bus.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use gtk::gio::{self, BusType, DBusConnection, DBusSignalFlags};
use gtk::glib;

use super::dbus::{properties, watch_name};
use super::internet::signal_icon;
use crate::state::State;

const BUS: &str = "org.freedesktop.NetworkManager";
const PATH: &str = "/org/freedesktop/NetworkManager";
const DEVICE: &str = "org.freedesktop.NetworkManager.Device";
const WIRELESS: &str = "org.freedesktop.NetworkManager.Device.Wireless";
const ACTIVE: &str = "org.freedesktop.NetworkManager.Connection.Active";
const ACCESS_POINT: &str = "org.freedesktop.NetworkManager.AccessPoint";

/// Signals come in bursts; one refresh serves them all.
const SETTLE: Duration = Duration::from_millis(100);

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    Wired,
    Wifi {
        /// Percent; `None` when there is no access point, as in a hotspot.
        strength: Option<u8>,
    },
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Network {
    /// No NetworkManager.
    #[default]
    Unknown,
    /// Not connected and Wi-Fi is switched off.
    Disabled,
    Offline,
    Connecting(Kind),
    Connected {
        kind: Kind,
        /// Whether the internet is reachable.
        online: bool,
    },
}

impl Network {
    pub fn icon(self) -> &'static str {
        match self {
            Self::Unknown | Self::Offline => "network-wireless-offline-symbolic",
            Self::Disabled => "network-wireless-disabled-symbolic",
            Self::Connecting(Kind::Wired) => "network-wired-acquiring-symbolic",
            Self::Connecting(Kind::Wifi { .. }) => "network-wireless-acquiring-symbolic",
            Self::Connected { kind: Kind::Wired, online: true } => "network-wired-symbolic",
            Self::Connected { kind: Kind::Wired, online: false } => {
                "network-wired-no-route-symbolic"
            }
            Self::Connected { online: false, .. } => "network-wireless-no-route-symbolic",
            Self::Connected { kind: Kind::Wifi { strength }, .. } => {
                signal_icon(strength.unwrap_or(100))
            }
        }
    }
}

/// Follows NetworkManager on the system bus.
pub fn start() -> State<Network> {
    let state = State::default();
    glib::spawn_future_local({
        let state = state.clone();
        async move {
            match gio::bus_get_future(BusType::System).await {
                Ok(connection) => {
                    // Losing the network icon is no reason to quit, which is what GIO does.
                    connection.set_exit_on_close(false);
                    follow(&connection, &state)
                }
                Err(error) => eprintln!("abs-bar: no system bus: {error}"),
            }
        }
    });
    state
}

/// Keeps `state` up to date for as long as the connection lives.
pub fn follow(connection: &DBusConnection, state: &State<Network>) {
    let scheduled = Rc::new(Cell::new(false));
    let access_point = Rc::new(RefCell::new(None::<String>));
    let refresh = {
        let (connection, state, access_point) =
            (connection.clone(), state.clone(), access_point.clone());
        Rc::new(move || {
            if scheduled.replace(true) {
                return;
            }
            let (connection, state, scheduled, access_point) =
                (connection.clone(), state.clone(), scheduled.clone(), access_point.clone());
            glib::spawn_future_local(async move {
                glib::timeout_future(SETTLE).await;
                // Cleared before reading, so that a change during the reading is not missed.
                scheduled.set(false);
                let (network, path) = read(&connection).await.unwrap_or_default();
                *access_point.borrow_mut() = path;
                state.set(network);
            });
        })
    };

    let on_change = refresh.clone();
    let subscription = connection.subscribe_to_signal(
        Some(BUS),
        Some("org.freedesktop.DBus.Properties"),
        Some("PropertiesChanged"),
        None,
        None,
        DBusSignalFlags::NONE,
        move |signal| {
            let interface = signal.parameters.child_value(0);
            let matters = match interface.str().unwrap_or_default() {
                BUS | DEVICE | WIRELESS | ACTIVE => true,
                // The whole neighbourhood reports its strength all the time.
                ACCESS_POINT => access_point.borrow().as_deref() == Some(signal.object_path),
                _ => false,
            };
            if matters {
                on_change();
            }
        },
    );
    // Lives as long as the process: the bar never stops following the network.
    std::mem::forget(subscription);

    let state = state.clone();
    watch_name(
        connection,
        BUS,
        move |running| {
            if running { refresh() } else { state.set(Network::Unknown) }
        },
    );
}

/// Returns the state and the access point in use.
async fn read(connection: &DBusConnection) -> Result<(Network, Option<String>), glib::Error> {
    let get = |path: String, interface: &'static str| async move {
        properties(connection, BUS, &path, interface).await
    };
    let manager = get(PATH.into(), BUS).await?;
    // 1 none, 2 portal, 3 limited; 0 means that NetworkManager does not check.
    let online = !matches!(manager.get::<u32>("Connectivity"), Some(1..=3));

    let mut candidates = vec![];
    if let Some(path) = manager.text("PrimaryConnection").filter(|path| path != "/")
        && let Ok(primary) = get(path, ACTIVE).await
    {
        candidates.extend(primary.paths("Devices"));
    }
    // A VPN or a tunnel may be primary: then show what it runs over.
    candidates.extend(manager.paths("Devices"));

    let mut connecting = None;
    for path in candidates {
        let Ok(device) = get(path.clone(), DEVICE).await else { continue };
        let kind = match device.get::<u32>("DeviceType") {
            Some(1) => Kind::Wired,
            Some(2) => Kind::Wifi { strength: None },
            _ => continue,
        };
        match device.get::<u32>("State") {
            Some(100) => {
                if kind == Kind::Wired {
                    return Ok((Network::Connected { kind, online }, None));
                }
                let access_point = get(path, WIRELESS)
                    .await
                    .ok()
                    .and_then(|wireless| wireless.text("ActiveAccessPoint"))
                    .filter(|path| path != "/");
                let strength = match &access_point {
                    Some(path) => {
                        get(path.clone(), ACCESS_POINT).await.ok().and_then(|ap| ap.get("Strength"))
                    }
                    None => None,
                };
                let kind = Kind::Wifi { strength };
                return Ok((Network::Connected { kind, online }, access_point));
            }
            Some(40..100) => connecting = connecting.or(Some(kind)),
            _ => {}
        }
    }
    let network = match connecting {
        Some(kind) => Network::Connecting(kind),
        None if manager.get("WirelessEnabled") == Some(false) => Network::Disabled,
        None => Network::Offline,
    };
    Ok((network, None))
}
