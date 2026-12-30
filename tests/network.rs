//! Follows a fake NetworkManager.

mod common;

use abs_bar::services::network::{Kind, Network, follow};
use abs_bar::state::State;
use common::{Bus, Object, eventually, pause, with_bus};
use gtk::gio::{self, BusNameOwnerFlags, DBusConnection};
use gtk::glib::{Variant, prelude::*, variant::ObjectPath};

const NM: &str = "org.freedesktop.NetworkManager";

fn path(path: &str) -> ObjectPath {
    ObjectPath::try_from(path).unwrap()
}

struct Fake {
    connection: DBusConnection,
    manager: Object,
    wifi: Object,
    wired: Object,
    access_point: Object,
}

impl Fake {
    /// Connected over Wi-Fi at 60%, with a tunnel as the primary connection, as WARP makes it.
    async fn new(bus: &Bus) -> Self {
        let connection = bus.connect().await;
        let object = |path: &str, interface: &str, properties: &[(&str, Variant)]| {
            Object::new(&connection, path, interface, "", properties, |_, _| None)
        };
        let device = |path: &str, kind: u32, state: u32| {
            object(
                path,
                "org.freedesktop.NetworkManager.Device",
                &[("DeviceType", kind.to_variant()), ("State", state.to_variant())],
            )
        };
        device("/tun", 16, 100);
        let wifi = device("/wifi", 2, 100);
        let wired = device("/wired", 1, 20);
        object(
            "/wifi",
            "org.freedesktop.NetworkManager.Device.Wireless",
            &[("ActiveAccessPoint", path("/ap").to_variant())],
        );
        object(
            "/primary",
            "org.freedesktop.NetworkManager.Connection.Active",
            &[("Devices", vec![path("/tun")].to_variant())],
        );
        let access_point = object(
            "/ap",
            "org.freedesktop.NetworkManager.AccessPoint",
            &[("Strength", 60u8.to_variant())],
        );
        let manager = object(
            "/org/freedesktop/NetworkManager",
            NM,
            &[
                ("Connectivity", 4u32.to_variant()),
                ("WirelessEnabled", true.to_variant()),
                ("PrimaryConnection", path("/primary").to_variant()),
                ("Devices", vec![path("/tun"), path("/wifi"), path("/wired")].to_variant()),
            ],
        );
        Self { connection, manager, wifi, wired, access_point }
    }

    fn own_name(&self) -> gio::OwnerId {
        gio::bus_own_name_on_connection(
            &self.connection,
            NM,
            BusNameOwnerFlags::NONE,
            |_, _| {},
            |_, _| {},
        )
    }
}

fn wifi(strength: u8) -> Network {
    Network::Connected { kind: Kind::Wifi { strength: Some(strength) }, online: true }
}

async fn expect(state: &State<Network>, network: Network) {
    eventually(&format!("{network:?}"), || (state.get() == network).then_some(())).await
}

#[test]
fn follows_every_kind_of_change() {
    with_bus(async |bus| {
        let fake = Fake::new(bus).await;
        let state = State::default();
        follow(&bus.connect().await, &state);
        pause(150).await;
        assert_eq!(state.get(), Network::Unknown);

        // NetworkManager starts after the bar.
        let name = fake.own_name();
        expect(&state, wifi(60)).await;

        fake.access_point.set("Strength", 85u8);
        fake.access_point.emit_changed();
        expect(&state, wifi(85)).await;

        fake.manager.set("Connectivity", 3u32);
        fake.manager.emit_changed();
        expect(
            &state,
            Network::Connected { kind: Kind::Wifi { strength: Some(85) }, online: false },
        )
        .await;

        fake.manager.set("Connectivity", 4u32);
        fake.wifi.set("State", 30u32);
        fake.wired.set("State", 70u32);
        fake.wired.emit_changed();
        expect(&state, Network::Connecting(Kind::Wired)).await;

        fake.wired.set("State", 100u32);
        fake.wired.emit_changed();
        expect(&state, Network::Connected { kind: Kind::Wired, online: true }).await;

        fake.wired.set("State", 20u32);
        fake.wired.emit_changed();
        expect(&state, Network::Offline).await;

        fake.manager.set("WirelessEnabled", false);
        fake.manager.emit_changed();
        expect(&state, Network::Disabled).await;

        gio::bus_unown_name(name);
        expect(&state, Network::Unknown).await;
    });
}

#[test]
fn icons() {
    assert_eq!(wifi(100).icon(), "network-wireless-signal-excellent-symbolic");
    assert_eq!(wifi(60).icon(), "network-wireless-signal-good-symbolic");
    assert_eq!(wifi(0).icon(), "network-wireless-signal-none-symbolic");
    let wired = |online| Network::Connected { kind: Kind::Wired, online }.icon();
    assert_eq!(wired(true), "network-wired-symbolic");
    assert_eq!(wired(false), "network-wired-no-route-symbolic");
}
