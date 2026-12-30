//! `org.kde.StatusNotifierWatcher`: the registry applications announce their tray icons to.

use std::cell::RefCell;
use std::rc::Rc;

use gtk::gio::{DBusConnection, DBusNodeInfo, DBusSignalFlags};
use gtk::glib::{self, prelude::*};

use crate::services::dbus::own_name;

pub const NAME: &str = "org.kde.StatusNotifierWatcher";
pub const PATH: &str = "/StatusNotifierWatcher";

const XML: &str = r#"<node><interface name="org.kde.StatusNotifierWatcher">
  <method name="RegisterStatusNotifierItem"><arg name="service" type="s" direction="in"/></method>
  <method name="RegisterStatusNotifierHost"><arg name="service" type="s" direction="in"/></method>
  <property name="RegisteredStatusNotifierItems" type="as" access="read"/>
  <property name="IsStatusNotifierHostRegistered" type="b" access="read"/>
  <property name="ProtocolVersion" type="i" access="read"/>
  <signal name="StatusNotifierItemRegistered"><arg name="service" type="s"/></signal>
  <signal name="StatusNotifierItemUnregistered"><arg name="service" type="s"/></signal>
  <signal name="StatusNotifierHostRegistered"/>
</interface></node>"#;

struct Entry {
    /// Bus name followed by object path.
    id: String,
    /// Unique name of the application, whose end removes the entry.
    owner: String,
}

type Entries = Rc<RefCell<Vec<Entry>>>;

/// Offers the service on `connection`. If another program provides it, waits in line.
pub fn serve(connection: &DBusConnection) -> Result<(), glib::Error> {
    let entries = Entries::default();
    let interface = DBusNodeInfo::for_xml(XML)?
        .lookup_interface(NAME)
        .expect("the XML above describes the interface");

    connection
        .register_object(PATH, &interface)
        .method_call({
            let entries = entries.clone();
            move |connection, sender, _, _, method, args, invocation| {
                let (service,) = args.get::<(String,)>().unwrap_or_default();
                match method {
                    "RegisterStatusNotifierItem" => {
                        register(&connection, &entries, sender.unwrap_or_default(), &service)
                    }
                    _ => emit(&connection, "StatusNotifierHostRegistered", None),
                }
                invocation.return_value(None);
            }
        })
        .property({
            let entries = entries.clone();
            move |_, _, _, _, property| match property {
                "RegisteredStatusNotifierItems" => {
                    entries.borrow().iter().map(|e| e.id.clone()).collect::<Vec<_>>().to_variant()
                }
                "IsStatusNotifierHostRegistered" => true.to_variant(),
                _ => 0i32.to_variant(),
            }
        })
        .build()?;

    let subscription = connection.subscribe_to_signal(
        Some("org.freedesktop.DBus"),
        Some("org.freedesktop.DBus"),
        Some("NameOwnerChanged"),
        None,
        None,
        DBusSignalFlags::NONE,
        move |signal| {
            let Some((name, old, new)) = signal.parameters.get::<(String, String, String)>() else {
                return;
            };
            if old.is_empty() || !new.is_empty() {
                return;
            }
            let gone: Vec<_> =
                entries.borrow_mut().extract_if(.., |e| e.owner == name).map(|e| e.id).collect();
            for id in gone {
                emit(signal.connection, "StatusNotifierItemUnregistered", Some(&id));
            }
        },
    );
    // Served until the process ends.
    std::mem::forget(subscription);
    own_name(connection, NAME);
    Ok(())
}

fn register(connection: &DBusConnection, entries: &Entries, sender: &str, service: &str) {
    // Ayatana and Electron pass the object path, KDE passes a bus name.
    let id = if service.starts_with('/') {
        format!("{sender}{service}")
    } else if service.contains('/') {
        service.to_owned()
    } else {
        format!("{service}/StatusNotifierItem")
    };
    if entries.borrow().iter().any(|e| e.id == id) {
        return;
    }
    entries.borrow_mut().push(Entry { id: id.clone(), owner: sender.to_owned() });
    emit(connection, "StatusNotifierItemRegistered", Some(&id));
}

fn emit(connection: &DBusConnection, signal: &str, id: Option<&str>) {
    let args = id.map(|id| (id,).to_variant());
    // Fails only when the connection is closed, and then nobody listens.
    let _ = connection.emit_signal(None, PATH, NAME, signal, args.as_ref());
}
