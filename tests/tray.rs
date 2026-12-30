//! Tray items of fake applications.

mod common;

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use abs_bar::services::tray::{Item, Tray};
use common::{Object, eventually, pause, with_bus};
use gtk::gio::{self, BusNameOwnerFlags, DBusConnection, prelude::*};
use gtk::glib::Variant;

const WATCHER: &str = "org.kde.StatusNotifierWatcher";
const ITEM: &str = "org.kde.StatusNotifierItem";

type Pixmaps = Vec<(i32, i32, Vec<u8>)>;

fn item(connection: &DBusConnection, path: &str, icon: &str, more: &[(&str, Variant)]) -> Object {
    let mut properties = vec![("Title", icon.to_variant()), ("IconName", icon.to_variant())];
    properties.extend_from_slice(more);
    let methods = r#"<method name="Activate"><arg type="i" direction="in"/><arg type="i" direction="in"/></method>
        <signal name="NewIcon"/>"#;
    Object::new(connection, path, ITEM, methods, &properties, |_, _| None)
}

async fn register(connection: &DBusConnection, service: &str) {
    let args = (service,).to_variant();
    let flags = gio::DBusCallFlags::NONE;
    connection
        .call_future(
            Some(WATCHER),
            "/StatusNotifierWatcher",
            WATCHER,
            "RegisterStatusNotifierItem",
            Some(&args),
            None,
            flags,
            5000,
        )
        .await
        .unwrap();
}

fn icons(tray: &Tray) -> Vec<String> {
    tray.items.get().iter().map(|item| item.state().get().icon.name.unwrap_or_default()).collect()
}

async fn expect_icons(tray: &Tray, expected: &[&str]) {
    eventually(&format!("icons {expected:?}"), || (icons(tray) == expected).then_some(())).await
}

#[test]
fn items_come_change_and_go() {
    with_bus(async |bus| {
        let tray = Tray::default();
        tray.follow(&bus.connect().await);

        // The two ways to register: by object path and by bus name.
        let ayatana = bus.connect().await;
        let first = item(&ayatana, "/org/ayatana/NotificationItem/app", "one", &[]);
        let kde = bus.connect().await;
        item(&kde, "/StatusNotifierItem", "two", &[]);
        pause(100).await;
        register(&ayatana, "/org/ayatana/NotificationItem/app").await;
        register(&kde, &kde.unique_name().unwrap()).await;
        register(&kde, &kde.unique_name().unwrap()).await;
        expect_icons(&tray, &["one", "two"]).await;

        first.set("IconName", "changed");
        first.emit("NewIcon", None);
        expect_icons(&tray, &["changed", "two"]).await;

        // An application that crashes does not unregister.
        ayatana.close_future().await.unwrap();
        expect_icons(&tray, &["two"]).await;
    });
}

#[test]
fn takes_over_from_another_watcher() {
    with_bus(async |bus| {
        // Another bar runs first and knows one item.
        let other = Tray::default();
        let other_connection = bus.connect().await;
        other.follow(&other_connection);
        pause(100).await;
        let app = bus.connect().await;
        item(&app, "/StatusNotifierItem", "app", &[]);
        register(&app, "/StatusNotifierItem").await;
        expect_icons(&other, &["app"]).await;

        let tray = Tray::default();
        tray.follow(&bus.connect().await);
        expect_icons(&tray, &["app"]).await;

        // The other bar quits: ours becomes the watcher and applications register again.
        other_connection.close_future().await.unwrap();
        expect_icons(&tray, &[]).await;
        pause(100).await;
        register(&app, "/StatusNotifierItem").await;
        expect_icons(&tray, &["app"]).await;
    });
}

#[test]
fn attention_icon_and_broken_pixmaps() {
    with_bus(async |bus| {
        let tray = Tray::default();
        tray.follow(&bus.connect().await);
        pause(100).await;
        let app = bus.connect().await;
        let good = |size: i32| (size, size, vec![7u8; (size * size * 4) as usize]);
        let pixmaps: Pixmaps =
            vec![good(16), (64, 64, vec![0; 10]), (-1, 5, vec![]), good(48), good(128)];
        let object = item(
            &app,
            "/StatusNotifierItem",
            "",
            &[
                ("Status", "Active".to_variant()),
                ("IconPixmap", pixmaps.to_variant()),
                ("AttentionIconName", "alert".to_variant()),
            ],
        );
        register(&app, "/StatusNotifierItem").await;
        let item = eventually("the item", || tray.items.get().first().cloned()).await;
        assert_eq!(item.state().get().icon.pixmap.unwrap().width, 48);

        object.set("Status", "NeedsAttention");
        object.emit("NewIcon", None);
        eventually("attention", || (item.state().get().icon.name? == "alert").then_some(())).await;
    });
}

/// `(ia{sv}av)`
fn node(id: i32, properties: &[(&str, Variant)], children: Vec<Variant>) -> Variant {
    let properties: HashMap<&str, Variant> = properties.iter().cloned().collect();
    (id, properties, children).to_variant()
}

fn describe(menu: &gio::MenuModel) -> Vec<String> {
    let mut lines = vec![];
    for i in 0..menu.n_items() {
        if let Some(section) = menu.item_link(i, gio::MENU_LINK_SECTION) {
            lines.push("--".into());
            lines.extend(describe(&section));
            continue;
        }
        let text = |name| {
            let value = menu.item_attribute_value(i, name, None);
            value.and_then(|v| v.str().map(String::from)).unwrap_or_default()
        };
        lines.push(format!("{} {}", text("label"), text("action")).trim_end().into());
        if let Some(submenu) = menu.item_link(i, gio::MENU_LINK_SUBMENU) {
            lines.extend(describe(&submenu).into_iter().map(|line| format!("> {line}")));
        }
    }
    lines
}

#[test]
fn menu_is_shown_updated_and_clicked() {
    with_bus(async |bus| {
        let tray = Tray::default();
        tray.follow(&bus.connect().await);
        pause(100).await;
        let app = bus.connect().await;
        let label = |text: &str| ("label", text.to_variant());
        // The submenu is filled only when asked for, as Qt and Electron do.
        let filled = Rc::new(RefCell::new(false));
        let quit = Rc::new(RefCell::new("Quit"));
        let layout = {
            let (filled, quit) = (filled.clone(), quit.clone());
            move || {
                let lazy =
                    if *filled.borrow() { vec![node(6, &[label("Deep")], vec![])] } else { vec![] };
                node(
                    0,
                    &[],
                    vec![
                        node(1, &[label("_Open")], vec![]),
                        node(2, &[label("Hidden"), ("visible", false.to_variant())], vec![]),
                        node(3, &[("type", "separator".to_variant())], vec![]),
                        node(
                            4,
                            &[
                                label("Mute"),
                                ("toggle-type", "checkmark".to_variant()),
                                ("toggle-state", 1i32.to_variant()),
                            ],
                            vec![],
                        ),
                        node(
                            5,
                            &[label("More"), ("children-display", "submenu".to_variant())],
                            lazy,
                        ),
                        node(7, &[label("Off"), ("enabled", false.to_variant())], vec![]),
                        node(8, &[("type", "separator".to_variant())], vec![]),
                        node(
                            9,
                            &[
                                label("Fast"),
                                ("toggle-type", "radio".to_variant()),
                                ("toggle-state", 1i32.to_variant()),
                            ],
                            vec![],
                        ),
                        node(
                            10,
                            &[
                                label("Slow"),
                                ("toggle-type", "radio".to_variant()),
                                ("toggle-state", 0i32.to_variant()),
                            ],
                            vec![],
                        ),
                        node(11, &[label(*quit.borrow())], vec![]),
                    ],
                )
            }
        };
        let methods = r#"
            <method name="GetLayout"><arg type="i" direction="in"/><arg type="i" direction="in"/><arg type="as" direction="in"/>
              <arg type="u" direction="out"/><arg type="(ia{sv}av)" direction="out"/></method>
            <method name="AboutToShow"><arg type="i" direction="in"/><arg type="b" direction="out"/></method>
            <method name="Event"><arg type="i" direction="in"/><arg type="s" direction="in"/><arg type="v" direction="in"/><arg type="u" direction="in"/></method>
            <signal name="LayoutUpdated"><arg type="u"/><arg type="i"/></signal>"#;
        let menu_object = Object::new(
            &app,
            "/menu",
            "com.canonical.dbusmenu",
            methods,
            &[],
            move |method, args| match method {
                "GetLayout" => Some(Variant::tuple_from_iter([1u32.to_variant(), layout()])),
                "AboutToShow" => {
                    if args.get::<(i32,)>() == Some((5,)) {
                        *filled.borrow_mut() = true;
                    }
                    Some((false,).to_variant())
                }
                _ => None,
            },
        );
        let menu_path = gtk::glib::variant::ObjectPath::try_from("/menu").unwrap();
        item(&app, "/StatusNotifierItem", "app", &[("Menu", menu_path.to_variant())]);
        register(&app, "/StatusNotifierItem").await;

        let item: Item = eventually("the item", || tray.items.get().first().cloned()).await;
        let menu = item.menu(&item.state().get().menu.unwrap());
        let shown = |quit: &str| {
            [
                "--",
                "_Open dbusmenu.i1",
                "--",
                "Mute dbusmenu.i4",
                "More",
                "> --",
                "> Deep dbusmenu.i6",
                "Off dbusmenu.i7",
                "--",
                "Fast dbusmenu.i9",
                "Slow dbusmenu.i10",
                quit,
            ]
            .map(String::from)
        };
        eventually("the menu", || {
            (describe(menu.model().upcast_ref()) == shown("Quit dbusmenu.i11")).then_some(())
        })
        .await;

        let actions = menu.actions();
        assert_eq!(actions.action_state("i4"), Some(true.to_variant()));
        assert_eq!(actions.action_state("i9"), Some("on".to_variant()));
        assert_eq!(actions.action_state("i10"), Some("off".to_variant()));
        assert!(!actions.is_action_enabled("i7") && actions.is_action_enabled("i11"));

        menu.opened();
        actions.activate_action("i11", None);
        let events =
            eventually("the events", || Some(menu_object.called("Event")).filter(|e| e.len() == 2))
                .await;
        let mut events: Vec<(i32, String)> = events
            .iter()
            .map(|e| (e.child_value(0).get().unwrap(), e.child_value(1).get().unwrap()))
            .collect();
        events.sort();
        assert_eq!(events, [(0, "opened".into()), (11, "clicked".into())]);

        *quit.borrow_mut() = "Exit";
        menu_object.emit("LayoutUpdated", Some((2u32, 0i32).to_variant()));
        eventually("the update", || {
            (describe(menu.model().upcast_ref()) == shown("Exit dbusmenu.i11")).then_some(())
        })
        .await;
    });
}

#[test]
fn item_without_a_menu_is_activated() {
    with_bus(async |bus| {
        let tray = Tray::default();
        tray.follow(&bus.connect().await);
        pause(100).await;
        let app = bus.connect().await;
        let object = item(&app, "/StatusNotifierItem", "app", &[]);
        // KDE applications also own a well-known name and register with it.
        gio::bus_own_name_on_connection(
            &app,
            "org.kde.StatusNotifierItem-1-1",
            BusNameOwnerFlags::NONE,
            |_, _| {},
            |_, _| {},
        );
        pause(50).await;
        register(&app, "org.kde.StatusNotifierItem-1-1").await;
        let item = eventually("the item", || tray.items.get().first().cloned()).await;
        assert_eq!(item.state().get().menu, None);
        item.activate();
        eventually("the call", || (object.called("Activate").len() == 1).then_some(())).await;
    });
}
