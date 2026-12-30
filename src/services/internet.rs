//! Ethernet and Wi-Fi in detail and joining networks, through NetworkManager over D-Bus.
//!
//! Nothing is read or listened to until somebody looks: see [`Internet::open`].

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::mem::{Discriminant, discriminant};
use std::rc::Rc;
use std::time::Duration;

use gtk::gio::{
    self, BusType, DBusConnection, DBusError, DBusSignalFlags, SignalSubscription, prelude::*,
};
use gtk::glib::{self, Variant, VariantTy, variant::ObjectPath};

use super::dbus::{Properties, call};
use crate::state::State;

const BUS: &str = "org.freedesktop.NetworkManager";
const PATH: &str = "/org/freedesktop/NetworkManager";
const DEVICE: &str = "org.freedesktop.NetworkManager.Device";
const WIRELESS: &str = "org.freedesktop.NetworkManager.Device.Wireless";
const ACTIVE: &str = "org.freedesktop.NetworkManager.Connection.Active";
const ACCESS_POINT: &str = "org.freedesktop.NetworkManager.AccessPoint";
const PROFILE: &str = "org.freedesktop.NetworkManager.Settings.Connection";
const PROPERTIES: &str = "org.freedesktop.DBus.Properties";

/// The neighbourhood reports its signal all the time; twice a second is enough to see.
const SETTLE: Duration = Duration::from_millis(500);
/// NetworkManager itself gives up sooner.
const JOIN_TIMEOUT: Duration = Duration::from_secs(90);

#[derive(Clone, Debug, Default, PartialEq)]
pub enum Ethernet {
    #[default]
    NoAdapter,
    Unplugged,
    Disconnected,
    Connecting,
    Connected {
        name: String,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Security {
    Open,
    /// Encrypted without a password (OWE).
    Enhanced,
    Password {
        /// Only WPA3 will do.
        sae: bool,
    },
    /// Needs more than a password to set up: 802.1X or the ancient WEP.
    Unsupported,
}

impl Security {
    fn parse(access_point: &Properties) -> Self {
        let flags = |name| access_point.get::<u32>(name).unwrap_or(0);
        let methods = flags("WpaFlags") | flags("RsnFlags");
        let has = |bits: u32| methods & bits != 0;
        // NM80211ApSecurityFlags
        if has(0x100) {
            Self::Password { sae: false }
        } else if has(0x400) {
            Self::Password { sae: true }
        } else if has(0x200 | 0x2000) {
            Self::Unsupported
        } else if has(0x800) {
            Self::Enhanced
        } else if flags("Flags") & 1 != 0 {
            Self::Unsupported
        } else {
            Self::Open
        }
    }

    /// Whether `password` can be right at all.
    pub fn accepts(self, password: &str) -> bool {
        match self {
            Self::Password { sae: false } => {
                (8..=63).contains(&password.len())
                    || password.len() == 64 && password.bytes().all(|b| b.is_ascii_hexdigit())
            }
            _ => !password.is_empty(),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Link {
    #[default]
    None,
    Connecting,
    Connected,
}

/// Access points with the same name and security, which are one network for a person.
#[derive(Clone, Debug, PartialEq)]
pub struct Point {
    pub ssid: Vec<u8>,
    pub security: Security,
    /// Percent, of the strongest access point.
    pub strength: u8,
    pub link: Link,
    /// The strongest one.
    access_point: String,
    /// Settings NetworkManager remembers.
    profile: Option<String>,
}

impl Point {
    /// For showing chosen data; it cannot be joined.
    pub fn fixed(name: &str, security: Security, strength: u8, saved: bool, link: Link) -> Self {
        Self {
            ssid: name.into(),
            security,
            strength,
            link,
            access_point: "/".into(),
            profile: saved.then(|| "/".into()),
        }
    }

    pub fn name(&self) -> String {
        String::from_utf8_lossy(&self.ssid).into_owned()
    }

    pub fn saved(&self) -> bool {
        self.profile.is_some()
    }

    pub fn id(&self) -> PointId {
        PointId { ssid: self.ssid.clone(), security: discriminant(&self.security) }
    }

    /// Whether joining takes a password that is not known yet.
    pub fn needs_password(&self) -> bool {
        !self.saved() && matches!(self.security, Security::Password { .. })
    }

    pub fn is_locked(&self) -> bool {
        matches!(self.security, Security::Password { .. } | Security::Unsupported)
    }

    pub fn can_join(&self) -> bool {
        self.saved() || self.security != Security::Unsupported
    }
}

/// Tells networks apart while everything else about them changes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PointId {
    ssid: Vec<u8>,
    /// An open network is not the protected one of the same name.
    security: Discriminant<Security>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Wifi {
    pub enabled: bool,
    /// Switched off by a key or a switch on the case.
    pub blocked: bool,
    /// In the order to show them.
    pub points: Vec<Point>,
    /// Path of the adapter.
    pub device: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Details {
    /// Whether the internet is reachable.
    pub online: bool,
    pub ethernet: Ethernet,
    /// `None` without an adapter.
    pub wifi: Option<Wifi>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Failure {
    /// The network that was being joined, if the failure is about one.
    pub point: Option<PointId>,
    pub message: String,
    pub wrong_password: bool,
}

#[derive(Clone, Default)]
pub struct Internet {
    /// `None` until read, and when there is no NetworkManager.
    pub details: State<Option<Details>>,
    /// The network being joined on request.
    pub joining: State<Option<PointId>>,
    pub failure: State<Option<Failure>>,
    connection: Rc<RefCell<Option<DBusConnection>>>,
    viewers: Rc<Cell<u32>>,
    subscription: Rc<RefCell<Option<SignalSubscription>>>,
    scheduled: Rc<Cell<bool>>,
    /// Counts requests to join: only the last one has a say.
    attempt: Rc<Cell<u64>>,
}

impl Internet {
    /// Uses the system bus.
    pub fn start() -> Self {
        let this = Self::default();
        glib::spawn_future_local({
            let this = this.clone();
            async move {
                // A failure is reported by the network icon, which uses the same bus.
                if let Ok(connection) = gio::bus_get_future(BusType::System).await {
                    connection.set_exit_on_close(false);
                    this.connect(connection);
                }
            }
        });
        this
    }

    pub fn on(connection: DBusConnection) -> Self {
        let this = Self::default();
        this.connect(connection);
        this
    }

    fn connect(&self, connection: DBusConnection) {
        *self.connection.borrow_mut() = Some(connection);
        // Read once in advance, for the menu to have something to show right away.
        self.watch();
        if self.viewers.get() == 0 {
            self.subscription.take();
        }
    }

    /// Keeps `details` up to date until [`Internet::close`], and looks for new networks.
    pub fn open(&self) {
        self.viewers.set(self.viewers.get() + 1);
        if self.viewers.get() == 1 {
            self.watch();
        }
    }

    pub fn close(&self) {
        self.viewers.set(self.viewers.get().saturating_sub(1));
        if self.viewers.get() == 0 {
            self.subscription.take();
            // Seen. One that comes later waits for the next time.
            self.failure.set(None);
        }
    }

    fn watch(&self) {
        let Some(connection) = self.connection.borrow().clone() else { return };
        // It refers to what it belongs to; `close` breaks the circle.
        let this = self.clone();
        let subscription = connection.subscribe_to_signal(
            Some(BUS),
            Some(PROPERTIES),
            Some("PropertiesChanged"),
            None,
            None,
            DBusSignalFlags::NONE,
            move |signal| {
                let interface = signal.parameters.child_value(0);
                if matches!(
                    interface.str().unwrap_or_default(),
                    BUS | DEVICE | WIRELESS | ACTIVE | ACCESS_POINT
                ) {
                    this.schedule();
                }
            },
        );
        *self.subscription.borrow_mut() = Some(subscription);

        let this = self.clone();
        glib::spawn_future_local(async move {
            this.refresh(&connection).await;
            if this.viewers.get() == 0 {
                return;
            }
            let device =
                this.details.get().and_then(|details| details.wifi).map(|wifi| wifi.device);
            if let Some(device) = device {
                let args = (HashMap::<String, Variant>::new(),).to_variant();
                // Refused when the last scan was a moment ago, which is just as good.
                let _ =
                    call(&connection, (BUS, &device, WIRELESS), "RequestScan", Some(args), None)
                        .await;
            }
        });
    }

    fn schedule(&self) {
        if self.scheduled.replace(true) {
            return;
        }
        let this = self.clone();
        glib::spawn_future_local(async move {
            glib::timeout_future(SETTLE).await;
            // Cleared before reading, so that a change during the reading is not missed.
            this.scheduled.set(false);
            let connection = this.connection.borrow().clone();
            if let Some(connection) = connection.filter(|_| this.viewers.get() > 0) {
                this.refresh(&connection).await;
            }
        });
    }

    async fn refresh(&self, connection: &DBusConnection) {
        let details = read(connection).await.ok();
        self.details.set(details);
    }

    pub fn set_wifi_enabled(&self, enabled: bool) {
        let Some(connection) = self.connection.borrow().clone() else { return };
        let this = self.clone();
        glib::spawn_future_local(async move {
            let args = (BUS, "WirelessEnabled", enabled.to_variant()).to_variant();
            let result = call(&connection, (BUS, PATH, PROPERTIES), "Set", Some(args), None).await;
            this.failure.set(result.err().map(|error| Failure {
                point: None,
                message: message(error),
                wrong_password: false,
            }));
            this.refresh(&connection).await;
        });
    }

    /// Joins a network. The password is for a new one, or to replace the saved one.
    pub fn join(&self, point: &Point, password: Option<&str>) {
        let Some(connection) = self.connection.borrow().clone() else { return };
        let Some(wifi) = self.details.get().and_then(|details| details.wifi) else { return };
        let attempt = self.attempt.get() + 1;
        self.attempt.set(attempt);
        self.failure.set(None);
        self.joining.set(Some(point.id()));
        let (this, point, password) = (self.clone(), point.clone(), password.map(str::to_owned));
        glib::spawn_future_local(async move {
            let result = join(&connection, &wifi.device, &point, password.as_deref()).await;
            // First the new state, so that the network does not look idle for a moment.
            this.refresh(&connection).await;
            if this.attempt.get() == attempt {
                this.joining.set(None);
                this.failure.set(result.err().map(|problem| Failure {
                    point: Some(point.id()),
                    wrong_password: problem == Problem::Password,
                    message: problem.message(),
                }));
            }
        });
    }
}

#[derive(Clone, Debug, PartialEq)]
enum Problem {
    Password,
    NotFound,
    NoAddress,
    Timeout,
    Refused,
    /// Something else took over: not a failure of the network.
    Replaced,
    Bus(String),
}

impl Problem {
    /// By NMDeviceStateReason.
    fn from_reason(reason: u32) -> Self {
        match reason {
            7 => Self::Password,
            53 => Self::NotFound,
            5 | 15..=17 => Self::NoAddress,
            _ => Self::Refused,
        }
    }

    fn message(self) -> String {
        match self {
            Self::Password => "Wrong password".into(),
            Self::NotFound => "The network is gone".into(),
            Self::NoAddress => "The network gave no address".into(),
            Self::Timeout => "The network does not answer".into(),
            Self::Refused => "Could not connect".into(),
            Self::Replaced => "Connection interrupted".into(),
            Self::Bus(message) => message,
        }
    }
}

impl From<glib::Error> for Problem {
    fn from(error: glib::Error) -> Self {
        Self::Bus(message(error))
    }
}

/// Without the name of the D-Bus error.
fn message(mut error: glib::Error) -> String {
    DBusError::strip_remote_error(&mut error);
    error.message().to_owned()
}

type Settings = HashMap<String, HashMap<String, Variant>>;

/// Returns once the connection works or has failed.
async fn join(
    connection: &DBusConnection,
    device: &str,
    point: &Point,
    password: Option<&str>,
) -> Result<(), Problem> {
    enum Event {
        /// An active connection: its path and state.
        Active(String, u32),
        /// The adapter failed, for a reason.
        Failed(u32),
    }
    // Listening starts before asking: the failure may come right after the answer.
    let (sender, events) = async_channel::unbounded();
    let listen = |interface: &str, path: Option<&str>| {
        let sender = sender.clone();
        connection.subscribe_to_signal(
            Some(BUS),
            Some(interface),
            Some("StateChanged"),
            path,
            None,
            DBusSignalFlags::NONE,
            move |signal| {
                // By interface: a triple would pass for a pair too.
                let event = if signal.interface_name == ACTIVE {
                    let Some((state, _)) = signal.parameters.get::<(u32, u32)>() else { return };
                    Event::Active(signal.object_path.into(), state)
                } else {
                    let change = signal.parameters.get::<(u32, u32, u32)>();
                    let Some((120, _, reason)) = change else { return };
                    Event::Failed(reason)
                };
                let _ = sender.try_send(event);
            },
        )
    };
    let _subscriptions = [listen(ACTIVE, None), listen(DEVICE, Some(device))];

    let (created, active) = match &point.profile {
        Some(profile) => {
            if let Some(password) = password {
                replace_password(connection, profile, point.security, password).await?;
            }
            (None, activate(connection, device, point, profile).await?)
        }
        None => {
            let (profile, active) = add(connection, device, point, password).await?;
            (Some(profile), active)
        }
    };

    let wait = async {
        while let Ok(event) = events.recv().await {
            match event {
                Event::Active(path, 2) if path == active => return Ok(()),
                Event::Active(path, 4) if path == active => break,
                Event::Failed(reason) => return Err(Problem::from_reason(reason)),
                _ => {}
            }
        }
        // The reason is with the adapter, and may come a little later.
        glib::timeout_future(Duration::from_millis(200)).await;
        while let Ok(event) = events.try_recv() {
            if let Event::Failed(reason) = event {
                return Err(Problem::from_reason(reason));
            }
        }
        Err(Problem::Replaced)
    };
    let result = glib::future_with_timeout(JOIN_TIMEOUT, wait).await;
    let result = result.unwrap_or(Err(Problem::Timeout));

    // Otherwise a mistyped password would stay among the saved networks.
    if let Some(profile) = created
        && !matches!(result, Ok(()) | Err(Problem::Replaced | Problem::Timeout))
    {
        let _ = call(connection, (BUS, &profile, PROFILE), "Delete", None, None).await;
    }
    result
}

fn object(path: &str) -> ObjectPath {
    ObjectPath::try_from(path).expect("it came from D-Bus")
}

async fn activate(
    connection: &DBusConnection,
    device: &str,
    point: &Point,
    profile: &str,
) -> Result<String, glib::Error> {
    let args = (object(profile), object(device), object(&point.access_point)).to_variant();
    let reply = VariantTy::new("(o)").ok();
    let reply = call(connection, (BUS, PATH, BUS), "ActivateConnection", Some(args), reply).await?;
    Ok(reply.child_value(0).str().unwrap_or_default().into())
}

/// Returns the new profile and the active connection. NetworkManager fills in the rest.
async fn add(
    connection: &DBusConnection,
    device: &str,
    point: &Point,
    password: Option<&str>,
) -> Result<(String, String), glib::Error> {
    let mut settings = Settings::new();
    let security = security_settings(point.security, password);
    if !security.is_empty() {
        settings.insert("802-11-wireless-security".into(), security);
    }
    let args = (settings, object(device), object(&point.access_point)).to_variant();
    let reply = VariantTy::new("(oo)").ok();
    let reply =
        call(connection, (BUS, PATH, BUS), "AddAndActivateConnection", Some(args), reply).await?;
    let path = |i| reply.child_value(i).str().unwrap_or_default().to_owned();
    Ok((path(0), path(1)))
}

fn security_settings(security: Security, password: Option<&str>) -> HashMap<String, Variant> {
    let method = match security {
        Security::Open | Security::Unsupported => return HashMap::new(),
        Security::Enhanced => "owe",
        Security::Password { sae: false } => "wpa-psk",
        Security::Password { sae: true } => "sae",
    };
    let mut settings = HashMap::from([("key-mgmt".to_string(), method.to_variant())]);
    if let Some(password) = password {
        settings.insert("psk".into(), password.to_variant());
        // Kept by NetworkManager itself, not by an agent of the desktop.
        settings.insert("psk-flags".into(), 0u32.to_variant());
    }
    settings
}

async fn settings(connection: &DBusConnection, profile: &str) -> Result<Settings, glib::Error> {
    let reply = VariantTy::new("(a{sa{sv}})").ok();
    let reply = call(connection, (BUS, profile, PROFILE), "GetSettings", None, reply).await?;
    Ok(reply.child_value(0).get().unwrap_or_default())
}

async fn replace_password(
    connection: &DBusConnection,
    profile: &str,
    security: Security,
    password: &str,
) -> Result<(), glib::Error> {
    let mut settings = settings(connection, profile).await?;
    let section = settings.entry("802-11-wireless-security".into()).or_default();
    for (key, value) in security_settings(security, Some(password)) {
        // The method was chosen when the network was saved.
        if key != "key-mgmt" || !section.contains_key(&key) {
            section.insert(key, value);
        }
    }
    let args = (settings,).to_variant();
    call(connection, (BUS, profile, PROFILE), "Update", Some(args), None).await.map(drop)
}

/// Everything NetworkManager has, read with a single call.
struct Objects(HashMap<String, HashMap<String, Properties>>);

impl Objects {
    async fn read(connection: &DBusConnection) -> Result<Self, glib::Error> {
        type Reply = HashMap<ObjectPath, HashMap<String, HashMap<String, Variant>>>;
        let target = (BUS, "/org/freedesktop", "org.freedesktop.DBus.ObjectManager");
        let reply = VariantTy::new("(a{oa{sa{sv}}})").ok();
        let reply = call(connection, target, "GetManagedObjects", None, reply).await?;
        let objects: Reply = reply.child_value(0).get().unwrap_or_default();
        let interfaces = |interfaces: HashMap<String, HashMap<String, Variant>>| {
            interfaces
                .into_iter()
                .map(|(name, properties)| (name, properties.into_iter().collect()))
                .collect()
        };
        Ok(Self(
            objects
                .into_iter()
                .map(|(path, object)| (path.as_str().to_owned(), interfaces(object)))
                .collect(),
        ))
    }

    fn get(&self, path: &str, interface: &str) -> Option<&Properties> {
        self.0.get(path)?.get(interface)
    }
}

async fn read(connection: &DBusConnection) -> Result<Details, glib::Error> {
    let objects = Objects::read(connection).await?;
    let Some(manager) = objects.get(PATH, BUS) else { return Ok(Details::default()) };
    let mut details = Details {
        // 1 none, 2 portal, 3 limited; 0 means that NetworkManager does not check.
        online: !matches!(manager.get::<u32>("Connectivity"), Some(1..=3)),
        ..Details::default()
    };
    let mut best = None;
    for path in manager.paths("Devices") {
        let Some(device) = objects.get(&path, DEVICE) else { continue };
        let state = device.get::<u32>("State").unwrap_or(0);
        match device.get::<u32>("DeviceType") {
            // Of several adapters, the one that has got the furthest; 10 is not managed at all.
            Some(1) if state > 10 => {
                let state = if state > 100 { 30 } else { state };
                if best.is_none_or(|best| state > best) {
                    best = Some(state);
                    details.ethernet = ethernet(&objects, device, state);
                }
            }
            Some(2) if state > 10 && details.wifi.is_none() => {
                let profiles = profiles(connection, device).await;
                details.wifi = Some(Wifi {
                    enabled: manager.get("WirelessEnabled").unwrap_or(false),
                    blocked: manager.get("WirelessHardwareEnabled") == Some(false),
                    points: points(&objects, &path, device, state, &profiles),
                    device: path,
                });
            }
            _ => {}
        }
    }
    Ok(details)
}

fn ethernet(objects: &Objects, device: &Properties, state: u32) -> Ethernet {
    match state {
        100 => {
            let active = device.text("ActiveConnection");
            let active = active.and_then(|path| objects.get(&path, ACTIVE));
            let name = active.and_then(|active| active.text("Id")).unwrap_or_default();
            Ethernet::Connected { name }
        }
        40..100 => Ethernet::Connecting,
        30..40 => Ethernet::Disconnected,
        _ => Ethernet::Unplugged,
    }
}

/// A saved network that is in range.
struct Profile {
    path: String,
    ssid: Vec<u8>,
    locked: bool,
}

async fn profiles(connection: &DBusConnection, device: &Properties) -> Vec<Profile> {
    let mut profiles = vec![];
    for path in device.paths("AvailableConnections") {
        // It may have been deleted meanwhile, or belong to somebody else.
        let Ok(settings) = settings(connection, &path).await else { continue };
        let ssid = settings.get("802-11-wireless").and_then(|section| section.get("ssid"));
        if let Some(ssid) = ssid.and_then(|ssid| ssid.get::<Vec<u8>>()) {
            let locked = settings.contains_key("802-11-wireless-security");
            profiles.push(Profile { path, ssid, locked });
        }
    }
    profiles
}

fn points(
    objects: &Objects,
    path: &str,
    device: &Properties,
    state: u32,
    profiles: &[Profile],
) -> Vec<Point> {
    let Some(wireless) = objects.get(path, WIRELESS) else { return vec![] };
    let real = |path: &String| path != "/";
    let associated = wireless.text("ActiveAccessPoint").filter(real);
    let (current, link) = match state {
        100 => (associated, Link::Connected),
        40..100 => {
            // The adapter may still be with the previous one.
            let active = device.text("ActiveConnection");
            let active = active.and_then(|path| objects.get(&path, ACTIVE));
            let wanted = active.and_then(|active| active.text("SpecificObject")).filter(real);
            (wanted.or(associated), Link::Connecting)
        }
        _ => (None, Link::None),
    };

    let mut points: Vec<Point> = vec![];
    for path in wireless.paths("AccessPoints") {
        let Some(access_point) = objects.get(&path, ACCESS_POINT) else { continue };
        let ssid: Vec<u8> = access_point.get("Ssid").unwrap_or_default();
        // Hidden, or not an access point but this computer sharing its connection.
        if ssid.iter().all(|&byte| byte == 0) || matches!(access_point.get("Mode"), Some(1u32 | 3))
        {
            continue;
        }
        let security = Security::parse(access_point);
        let strength = access_point.get("Strength").unwrap_or(0u8);
        let link = if current.as_ref() == Some(&path) { link } else { Link::None };
        let same = |point: &&mut Point| {
            point.ssid == ssid && discriminant(&point.security) == discriminant(&security)
        };
        if let Some(point) = points.iter_mut().find(same) {
            if let (Security::Password { sae }, Security::Password { sae: other }) =
                (&mut point.security, security)
            {
                *sae &= other;
            }
            if link != Link::None {
                point.link = link;
            }
            if strength > point.strength {
                point.strength = strength;
                point.access_point = path;
            }
            continue;
        }
        let locked = security != Security::Open;
        let profile = profiles.iter().find(|p| p.ssid == ssid && p.locked == locked);
        let profile = profile.map(|profile| profile.path.clone());
        points.push(Point { ssid, security, strength, link, access_point: path, profile });
    }
    sort(&mut points);
    points
}

/// By rough strength, so that the list does not dance.
fn sort(points: &mut [Point]) {
    points.sort_by_cached_key(|point| {
        let level = level(point.strength);
        (
            point.link == Link::None,
            !point.saved(),
            std::cmp::Reverse(level),
            point.name().to_lowercase(),
            point.ssid.clone(),
            point.security == Security::Open,
        )
    });
}

/// Bars of signal, from 0 to 4.
fn level(strength: u8) -> usize {
    [5, 30, 55, 80].into_iter().filter(|&bound| strength >= bound).count()
}

/// Icon for the strength in percent.
pub fn signal_icon(strength: u8) -> &'static str {
    [
        "network-wireless-signal-none-symbolic",
        "network-wireless-signal-weak-symbolic",
        "network-wireless-signal-ok-symbolic",
        "network-wireless-signal-good-symbolic",
        "network-wireless-signal-excellent-symbolic",
    ][level(strength)]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn security_from_flags() {
        let parse = |flags: u32, wpa: u32, rsn: u32| {
            Security::parse(&Properties::from_iter([
                ("Flags".to_string(), flags.to_variant()),
                ("WpaFlags".to_string(), wpa.to_variant()),
                ("RsnFlags".to_string(), rsn.to_variant()),
            ]))
        };
        assert_eq!(parse(0, 0, 0), Security::Open);
        assert_eq!(parse(1, 0, 0x188), Security::Password { sae: false });
        assert_eq!(parse(1, 0x144, 0), Security::Password { sae: false });
        assert_eq!(parse(1, 0, 0x588), Security::Password { sae: false });
        assert_eq!(parse(1, 0, 0x488), Security::Password { sae: true });
        assert_eq!(parse(1, 0, 0x288), Security::Unsupported);
        assert_eq!(parse(1, 0, 0), Security::Unsupported);
        assert_eq!(parse(0, 0, 0x888), Security::Enhanced);
        // An open network that has an encrypted twin.
        assert_eq!(parse(0, 0, 0x1000), Security::Open);
    }

    #[test]
    fn password_length() {
        let wpa2 = Security::Password { sae: false };
        assert!(!wpa2.accepts("1234567"));
        assert!(wpa2.accepts("12345678"));
        assert!(!wpa2.accepts(&"x".repeat(64)));
        assert!(wpa2.accepts(&"a".repeat(64)));
        assert!(Security::Password { sae: true }.accepts("1"));
    }

    #[test]
    fn signal_levels() {
        assert_eq!(signal_icon(0), "network-wireless-signal-none-symbolic");
        assert_eq!(signal_icon(60), "network-wireless-signal-good-symbolic");
        assert_eq!(signal_icon(100), "network-wireless-signal-excellent-symbolic");
    }
}
