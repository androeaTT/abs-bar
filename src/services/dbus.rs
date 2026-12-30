//! Small helpers over GIO's D-Bus.

use std::collections::HashMap;
use std::rc::Rc;

use gtk::gio::{DBusCallFlags, DBusConnection, DBusSignalFlags};
use gtk::glib::{self, Variant, VariantTy, prelude::*, variant::ObjectPath};

const TIMEOUT_MS: i32 = 5000;

/// Properties of one interface of one object.
#[derive(Clone, Debug, Default)]
pub struct Properties(HashMap<String, Variant>);

impl Properties {
    /// `None` if the property is missing or has another type.
    pub fn get<T: FromVariant>(&self, name: &str) -> Option<T> {
        self.0.get(name)?.get()
    }

    /// A string or object path; `None` if it is empty.
    pub fn text(&self, name: &str) -> Option<String> {
        self.0.get(name)?.str().filter(|s| !s.is_empty()).map(Into::into)
    }

    /// A list of object paths; empty if there is none.
    pub fn paths(&self, name: &str) -> Vec<String> {
        let paths: Vec<ObjectPath> = self.get(name).unwrap_or_default();
        paths.into_iter().map(|path| path.as_str().to_owned()).collect()
    }
}

impl FromIterator<(String, Variant)> for Properties {
    fn from_iter<I: IntoIterator<Item = (String, Variant)>>(iter: I) -> Self {
        Self(iter.into_iter().collect())
    }
}

/// Calls a method; `args` is a tuple.
pub async fn call(
    connection: &DBusConnection,
    (bus, path, interface): (&str, &str, &str),
    method: &str,
    args: Option<Variant>,
    reply: Option<&VariantTy>,
) -> Result<Variant, glib::Error> {
    connection
        .call_future(
            Some(bus),
            path,
            interface,
            method,
            args.as_ref(),
            reply,
            DBusCallFlags::NONE,
            TIMEOUT_MS,
        )
        .await
}

pub async fn properties(
    connection: &DBusConnection,
    bus: &str,
    path: &str,
    interface: &str,
) -> Result<Properties, glib::Error> {
    let target = (bus, path, "org.freedesktop.DBus.Properties");
    let reply = call(
        connection,
        target,
        "GetAll",
        Some((interface,).into()),
        VariantTy::new("(a{sv})").ok(),
    )
    .await?;
    Ok(Properties(reply.child_value(0).get().unwrap_or_default()))
}

const DAEMON: (&str, &str, &str) =
    ("org.freedesktop.DBus", "/org/freedesktop/DBus", "org.freedesktop.DBus");

/// Asks for a well-known name; if it is taken, waits in line for it.
///
/// Not `gio::bus_own_name`: its Rust closures abort the process when the connection closes.
pub fn own_name(connection: &DBusConnection, name: &'static str) {
    let connection = connection.clone();
    glib::spawn_future_local(async move {
        let args = (name, 0u32).to_variant();
        if let Err(error) = call(&connection, DAEMON, "RequestName", Some(args), None).await {
            eprintln!("abs-bar: cannot own {name}: {error}");
        }
    });
}

/// Calls `on_change(true)` when a program takes `name`, now or later, and `on_change(false)` when
/// nobody has it. Lasts as long as the connection. Not `gio::bus_watch_name` for the same reason.
pub fn watch_name(
    connection: &DBusConnection,
    name: &'static str,
    on_change: impl Fn(bool) + 'static,
) {
    let on_change = Rc::new(on_change);
    let subscription = connection.subscribe_to_signal(
        Some(DAEMON.0),
        Some(DAEMON.2),
        Some("NameOwnerChanged"),
        None,
        Some(name),
        DBusSignalFlags::NONE,
        {
            let on_change = on_change.clone();
            move |signal| {
                let owner = signal.parameters.child_value(2);
                let owned = owner.str().is_some_and(|owner| !owner.is_empty());
                // Passed from one program to another: what the old one said is void.
                let old = signal.parameters.child_value(1);
                if owned && old.str().is_some_and(|old| !old.is_empty()) {
                    on_change(false);
                }
                on_change(owned);
            }
        },
    );
    std::mem::forget(subscription);
    // The signal may come from another thread, hence the detour over a channel.
    let (closed, on_close) = async_channel::bounded::<()>(1);
    connection.connect_closed(move |_, _, _| _ = closed.try_send(()));
    glib::spawn_future_local({
        let on_change = on_change.clone();
        async move {
            if on_close.recv().await.is_ok() {
                on_change(false);
            }
        }
    });
    let connection = connection.clone();
    glib::spawn_future_local(async move {
        let reply =
            call(&connection, DAEMON, "NameHasOwner", Some((name,).to_variant()), None).await;
        if reply.is_ok_and(|reply| reply.get() == Some((true,))) {
            on_change(true);
        }
    });
}
