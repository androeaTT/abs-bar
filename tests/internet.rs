//! The internet menu against a fake NetworkManager.

mod common;

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use abs_bar::services::internet::{Details, Ethernet, Internet, Link, Point, Security};
use common::{Bus, Object, eventually, pause, with_bus};
use gtk::gio::{self, BusNameOwnerFlags, DBusConnection};
use gtk::glib::{Variant, prelude::*, variant::ObjectPath};

const NM: &str = "org.freedesktop.NetworkManager";
const DEVICE: &str = "org.freedesktop.NetworkManager.Device";
const WIRELESS: &str = "org.freedesktop.NetworkManager.Device.Wireless";
const ACTIVE: &str = "org.freedesktop.NetworkManager.Connection.Active";
const ACCESS_POINT: &str = "org.freedesktop.NetworkManager.AccessPoint";
const PROFILE: &str = "org.freedesktop.NetworkManager.Settings.Connection";

const PSK: u32 = 0x188;
const SAE: u32 = 0x488;

type Settings = HashMap<String, HashMap<String, Variant>>;

fn path(path: &str) -> ObjectPath {
    ObjectPath::try_from(path).unwrap()
}

fn paths(list: &[&str]) -> Variant {
    list.iter().map(|item| path(item)).collect::<Vec<_>>().to_variant()
}

type Objects = Rc<RefCell<Vec<Object>>>;

struct Fake {
    connection: DBusConnection,
    objects: Objects,
    manager: Object,
    root: Object,
    wifi: Object,
    wireless: Object,
    wired: Object,
    active: Object,
    profile: Object,
    new_profile: Object,
}

impl Fake {
    async fn new(bus: &Bus) -> Self {
        let connection = bus.connect().await;
        let objects = Objects::default();
        let object =
            |path: &str, interface: &str, methods: &str, properties: &[(&str, Variant)]| {
                let object =
                    Object::new(&connection, path, interface, methods, properties, |_, _| None);
                objects.borrow_mut().push(object.clone());
                object
            };
        let access_point = |path: &str, ssid: &str, strength: u8, wpa: u32| {
            object(
                path,
                ACCESS_POINT,
                "",
                &[
                    ("Ssid", ssid.as_bytes().to_vec().to_variant()),
                    ("Strength", strength.to_variant()),
                    ("Flags", u32::from(wpa != 0).to_variant()),
                    ("WpaFlags", 0u32.to_variant()),
                    ("RsnFlags", wpa.to_variant()),
                    ("Mode", 2u32.to_variant()),
                ],
            );
        };
        access_point("/ap/1", "home", 40, PSK);
        access_point("/ap/2", "home", 70, SAE);
        access_point("/ap/3", "home", 90, 0);
        access_point("/ap/4", "cafe", 95, 0);
        access_point("/ap/5", "wpa3", 20, SAE);
        access_point("/ap/6", "", 99, PSK);
        access_point("/ap/7", "office", 60, 0x288);

        let wired = object(
            "/wired",
            DEVICE,
            "",
            &[
                ("DeviceType", 1u32.to_variant()),
                ("State", 20u32.to_variant()),
                ("ActiveConnection", path("/").to_variant()),
            ],
        );
        let wifi = object(
            "/wifi",
            DEVICE,
            "",
            &[
                ("DeviceType", 2u32.to_variant()),
                ("State", 30u32.to_variant()),
                ("ActiveConnection", path("/").to_variant()),
                ("AvailableConnections", paths(&["/profile/home"])),
            ],
        );
        let wireless = object(
            "/wifi",
            WIRELESS,
            r#"<method name="RequestScan"><arg type="a{sv}" direction="in"/></method>"#,
            &[
                ("ActiveAccessPoint", path("/").to_variant()),
                (
                    "AccessPoints",
                    paths(&["/ap/1", "/ap/2", "/ap/3", "/ap/4", "/ap/5", "/ap/6", "/ap/7"]),
                ),
            ],
        );
        let active = object(
            "/active",
            ACTIVE,
            "",
            &[("Id", "Cable".to_variant()), ("SpecificObject", path("/ap/1").to_variant())],
        );
        let profile = |path: &str, ssid: &str| {
            let settings: Settings = HashMap::from([
                (
                    "802-11-wireless".into(),
                    HashMap::from([("ssid".into(), ssid.as_bytes().to_vec().to_variant())]),
                ),
                (
                    "802-11-wireless-security".into(),
                    HashMap::from([("key-mgmt".into(), "wpa-psk".to_variant())]),
                ),
            ]);
            Object::new(
                &connection,
                path,
                PROFILE,
                r#"<method name="GetSettings"><arg type="a{sa{sv}}" direction="out"/></method>
                   <method name="Update"><arg type="a{sa{sv}}" direction="in"/></method>
                   <method name="Delete"/>"#,
                &[],
                move |method, _| {
                    (method == "GetSettings").then(|| (settings.clone(),).to_variant())
                },
            )
        };
        let (profile, new_profile) =
            (profile("/profile/home", "home"), profile("/profile/new", "new"));
        let manager = Object::new(
            &connection,
            "/org/freedesktop/NetworkManager",
            NM,
            r#"<method name="ActivateConnection"><arg type="o" direction="in"/>
               <arg type="o" direction="in"/><arg type="o" direction="in"/>
               <arg type="o" direction="out"/></method>
               <method name="AddAndActivateConnection"><arg type="a{sa{sv}}" direction="in"/>
               <arg type="o" direction="in"/><arg type="o" direction="in"/>
               <arg type="o" direction="out"/><arg type="o" direction="out"/></method>"#,
            &[
                ("Connectivity", 4u32.to_variant()),
                ("WirelessEnabled", true.to_variant()),
                ("WirelessHardwareEnabled", true.to_variant()),
                ("Devices", paths(&["/wired", "/wifi"])),
            ],
            |method, _| {
                Some(match method {
                    "ActivateConnection" => (path("/active"),).to_variant(),
                    _ => (path("/profile/new"), path("/active")).to_variant(),
                })
            },
        );
        objects.borrow_mut().push(manager.clone());
        let root = {
            let objects = objects.clone();
            Object::new(
                &connection,
                "/org/freedesktop",
                "org.freedesktop.DBus.ObjectManager",
                r#"<method name="GetManagedObjects">
                   <arg type="a{oa{sa{sv}}}" direction="out"/></method>"#,
                &[],
                move |_, _| {
                    let mut all: HashMap<ObjectPath, Settings> = HashMap::new();
                    for object in objects.borrow().iter() {
                        all.entry(path(&object.path))
                            .or_default()
                            .insert(object.interface.clone(), object.properties.borrow().clone());
                    }
                    Some((all,).to_variant())
                },
            )
        };
        gio::bus_own_name_on_connection(
            &connection,
            NM,
            BusNameOwnerFlags::NONE,
            |_, _| {},
            |_, _| {},
        );
        Self {
            connection,
            objects,
            manager,
            root,
            wifi,
            wireless,
            wired,
            active,
            profile,
            new_profile,
        }
    }

    /// A menu that is open and has read everything.
    async fn open(&self, bus: &Bus) -> Internet {
        pause(50).await;
        let internet = Internet::on(bus.connect().await);
        internet.open();
        eventually("details", || internet.details.get()).await;
        eventually("scan", || self.wireless.called("RequestScan").pop()).await;
        internet
    }

    fn set_link(&self, state: u32, access_point: &str) {
        self.wifi.set("State", state);
        self.wifi.set("ActiveConnection", path("/active"));
        self.wireless.set("ActiveAccessPoint", path(access_point));
        self.wifi.emit_changed();
    }

    fn fail(&self, reason: u32) {
        self.wifi.emit("StateChanged", Some((120u32, 60u32, reason).to_variant()));
        self.active.emit("StateChanged", Some((4u32, 1u32).to_variant()));
    }
}

fn points(internet: &Internet) -> Vec<Point> {
    internet.details.get().and_then(|details| details.wifi).map(|wifi| wifi.points).unwrap()
}

fn point(internet: &Internet, name: &str, security: Security) -> Point {
    let found = points(internet).into_iter().find(|p| p.name() == name && p.security == security);
    found.unwrap_or_else(|| panic!("no {name}"))
}

const PASSWORD: Security = Security::Password { sae: false };

#[test]
fn shows_ethernet_and_networks_while_open() {
    with_bus(async |bus| {
        let fake = Fake::new(bus).await;
        let internet = fake.open(bus).await;
        let Details { ethernet, online, .. } = internet.details.get().unwrap();
        assert_eq!((ethernet, online), (Ethernet::Unplugged, true));

        // The saved one first, then by signal; one line per network; no hidden ones.
        let seen: Vec<_> = points(&internet)
            .iter()
            .map(|p| (p.name(), p.security, p.strength, p.saved(), p.link))
            .collect();
        let expected = [
            ("home", PASSWORD, 70, true, Link::None),
            ("cafe", Security::Open, 95, false, Link::None),
            // Not the saved one: it only has the same name.
            ("home", Security::Open, 90, false, Link::None),
            ("office", Security::Unsupported, 60, false, Link::None),
            ("wpa3", Security::Password { sae: true }, 20, false, Link::None),
        ];
        assert_eq!(seen, expected.map(|(name, b, c, d, e)| (name.to_string(), b, c, d, e)));

        fake.set_link(70, "/");
        eventually("connecting", || (points(&internet)[0].link == Link::Connecting).then_some(()))
            .await;
        fake.set_link(100, "/ap/2");
        eventually("connected", || (points(&internet)[0].link == Link::Connected).then_some(()))
            .await;

        let expect = async |state: u32, ethernet: Ethernet| {
            fake.wired.set("State", state);
            fake.wired.emit_changed();
            eventually(&format!("{ethernet:?}"), || {
                (internet.details.get()?.ethernet == ethernet).then_some(())
            })
            .await;
        };
        fake.wired.set("ActiveConnection", path("/active"));
        expect(30, Ethernet::Disconnected).await;
        expect(70, Ethernet::Connecting).await;
        expect(100, Ethernet::Connected { name: "Cable".into() }).await;
        expect(10, Ethernet::NoAdapter).await;

        // A closed menu costs nothing.
        internet.close();
        pause(600).await;
        let reads = fake.root.called("GetManagedObjects").len();
        fake.wired.set("State", 100u32);
        fake.wired.emit_changed();
        pause(700).await;
        assert_eq!(fake.root.called("GetManagedObjects").len(), reads);
        internet.open();
        eventually("fresh again", || {
            (internet.details.get()?.ethernet != Ethernet::NoAdapter).then_some(())
        })
        .await;
    });
}

#[test]
fn switches_wifi() {
    with_bus(async |bus| {
        let fake = Fake::new(bus).await;
        let internet = fake.open(bus).await;
        let enabled = || internet.details.get()?.wifi.map(|wifi| wifi.enabled);
        assert_eq!(enabled(), Some(true));
        internet.set_wifi_enabled(false);
        eventually("off", || (enabled() == Some(false)).then_some(())).await;
        internet.set_wifi_enabled(true);
        eventually("on", || (enabled() == Some(true)).then_some(())).await;
        let calls = fake.manager.called("Set WirelessEnabled");
        assert_eq!(calls, [false.to_variant(), true.to_variant()]);
        assert_eq!(internet.failure.get(), None);
    });
}

#[test]
fn joins_a_saved_network() {
    with_bus(async |bus| {
        let fake = Fake::new(bus).await;
        let internet = fake.open(bus).await;
        let home = point(&internet, "home", PASSWORD);
        assert!(!home.needs_password());
        internet.join(&home, None);
        assert_eq!(internet.joining.get(), Some(home.id()));
        let call = eventually("a call", || fake.manager.called("ActivateConnection").pop()).await;
        // The strongest access point of the network.
        assert_eq!(call, (path("/profile/home"), path("/wifi"), path("/ap/2")).to_variant());

        // The end of another connection means nothing.
        let args = (4u32, 2u32).to_variant();
        fake.connection.emit_signal(None, "/other", ACTIVE, "StateChanged", Some(&args)).unwrap();
        pause(300).await;
        assert_eq!(internet.joining.get(), Some(home.id()));

        fake.set_link(100, "/ap/2");
        fake.active.emit("StateChanged", Some((2u32, 1u32).to_variant()));
        eventually("joined", || internet.joining.get().is_none().then_some(())).await;
        // Not idle for a single moment.
        assert_eq!(points(&internet)[0].link, Link::Connected);
        assert_eq!(internet.failure.get(), None);

        // The saved password has become wrong; a new one replaces it.
        fake.set_link(30, "/");
        internet.join(&home, None);
        eventually("a call", || fake.manager.called("ActivateConnection").get(1).cloned()).await;
        pause(50).await;
        fake.fail(7);
        let failure = eventually("a failure", || internet.failure.get()).await;
        assert!(failure.wrong_password && failure.point == Some(home.id()));
        internet.join(&home, Some("new password"));
        let (settings,) = eventually("an update", || fake.profile.called("Update").pop())
            .await
            .get::<(Settings,)>()
            .unwrap();
        assert!(settings["802-11-wireless"].contains_key("ssid"));
        let security = &settings["802-11-wireless-security"];
        assert_eq!(security["key-mgmt"].str(), Some("wpa-psk"));
        assert_eq!(security["psk"].str(), Some("new password"));
        eventually("a call", || fake.manager.called("ActivateConnection").get(2).cloned()).await;
        // What was saved by the user is never deleted.
        assert!(fake.profile.called("Delete").is_empty());
    });
}

#[test]
fn joins_a_new_network() {
    with_bus(async |bus| {
        let fake = Fake::new(bus).await;
        let internet = fake.open(bus).await;
        let calls = |n: usize| {
            let calls = fake.manager.called("AddAndActivateConnection");
            (calls.len() == n).then(|| {
                calls[n - 1].get::<(Settings, ObjectPath, ObjectPath)>().expect("the arguments")
            })
        };
        let cafe = point(&internet, "cafe", Security::Open);
        internet.join(&cafe, None);
        let (settings, device, access_point) = eventually("open", || calls(1)).await;
        assert!(settings.is_empty());
        assert_eq!((device, access_point), (path("/wifi"), path("/ap/4")));
        pause(50).await;
        // The user has chosen something else elsewhere: the network is not to blame.
        fake.active.emit("StateChanged", Some((4u32, 2u32).to_variant()));
        let failure = eventually("interrupted", || internet.failure.get()).await;
        assert!(!failure.wrong_password);
        assert!(fake.new_profile.called("Delete").is_empty());

        let wpa3 = point(&internet, "wpa3", Security::Password { sae: true });
        assert!(wpa3.needs_password());
        internet.join(&wpa3, Some("secret"));
        assert_eq!(internet.failure.get(), None);
        let (settings, ..) = eventually("protected", || calls(2)).await;
        let security = &settings["802-11-wireless-security"];
        assert_eq!(security["key-mgmt"].str(), Some("sae"));
        assert_eq!(security["psk"].str(), Some("secret"));
        pause(50).await;
        fake.fail(7);
        let failure = eventually("wrong password", || internet.failure.get()).await;
        assert!(failure.wrong_password && failure.point == Some(wpa3.id()));
        assert_eq!(internet.joining.get(), None);
        // The mistyped password does not stay.
        assert_eq!(fake.new_profile.called("Delete").len(), 1);

        // Only the last request counts.
        internet.join(&cafe, None);
        eventually("first", || calls(3)).await;
        internet.join(&wpa3, Some("secret"));
        eventually("second", || calls(4)).await;
        assert_eq!(internet.joining.get(), Some(wpa3.id()));
        assert!(!fake.objects.borrow().is_empty());
    });
}
