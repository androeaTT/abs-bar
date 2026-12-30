//! A message bus of our own, so that tests never touch the real one.
#![allow(dead_code)]

use std::cell::RefCell;
use std::collections::HashMap;
use std::io::{BufRead, BufReader};
use std::process::{Child, Command, Stdio};
use std::rc::Rc;
use std::time::{Duration, Instant};

use gtk::gio::{DBusConnection, DBusConnectionFlags, DBusNodeInfo};
use gtk::glib::{self, Variant, prelude::*};

const CONFIG: &str = r#"<!DOCTYPE busconfig PUBLIC "-//freedesktop//DTD D-Bus Bus Configuration 1.0//EN" "http://www.freedesktop.org/standards/dbus/1.0/busconfig.dtd">
<busconfig><type>session</type><listen>unix:tmpdir=/tmp</listen><auth>EXTERNAL</auth>
<policy context="default"><allow send_destination="*" eavesdrop="true"/><allow eavesdrop="true"/><allow own="*"/></policy>
</busconfig>"#;

pub struct Bus {
    daemon: Child,
    address: String,
}

impl Bus {
    fn start() -> Self {
        static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let config =
            std::env::temp_dir().join(format!("abs-bar-bus-{}-{n}.conf", std::process::id()));
        std::fs::write(&config, CONFIG).unwrap();
        let mut daemon = Command::new("dbus-daemon")
            .arg(format!("--config-file={}", config.display()))
            .args(["--nofork", "--print-address=1"])
            .stdout(Stdio::piped())
            .spawn()
            .expect("dbus-daemon is needed for this test");
        let mut address = String::new();
        BufReader::new(daemon.stdout.take().unwrap()).read_line(&mut address).unwrap();
        std::fs::remove_file(config).unwrap();
        Self { daemon, address: address.trim().into() }
    }

    pub async fn connect(&self) -> DBusConnection {
        DBusConnection::for_address_future(
            &self.address,
            DBusConnectionFlags::AUTHENTICATION_CLIENT
                | DBusConnectionFlags::MESSAGE_BUS_CONNECTION,
            None,
        )
        .await
        .unwrap()
    }
}

impl Drop for Bus {
    fn drop(&mut self) {
        let _ = self.daemon.kill();
        let _ = self.daemon.wait();
    }
}

/// Runs a test on a bus and a main loop of its own.
pub fn with_bus(test: impl AsyncFnOnce(&Bus)) {
    let bus = Bus::start();
    let context = glib::MainContext::new();
    context.with_thread_default(|| context.block_on(test(&bus))).unwrap();
}

/// Waits until `check` returns something.
pub async fn eventually<T>(what: &str, mut check: impl FnMut() -> Option<T>) -> T {
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        if let Some(value) = check() {
            return value;
        }
        glib::timeout_future(Duration::from_millis(5)).await;
    }
    panic!("timed out: {what}");
}

pub async fn pause(ms: u64) {
    glib::timeout_future(Duration::from_millis(ms)).await;
}

/// An object whose properties a test can change.
#[derive(Clone)]
pub struct Object {
    pub connection: DBusConnection,
    pub path: String,
    pub interface: String,
    pub properties: Rc<RefCell<HashMap<String, Variant>>>,
    /// Calls received, with their arguments.
    pub calls: Rc<RefCell<Vec<(String, Variant)>>>,
}

impl Object {
    /// `methods` is introspection XML; `reply` answers the calls.
    pub fn new(
        connection: &DBusConnection,
        path: &str,
        interface: &str,
        methods: &str,
        properties: &[(&str, Variant)],
        reply: impl Fn(&str, &Variant) -> Option<Variant> + 'static,
    ) -> Self {
        let declared: String = properties
            .iter()
            .map(|(name, value)| {
                format!(r#"<property name="{name}" type="{}" access="readwrite"/>"#, value.type_())
            })
            .collect();
        let xml = format!(
            r#"<node><interface name="{interface}">{declared}{methods}</interface></node>"#
        );
        let info = DBusNodeInfo::for_xml(&xml).unwrap().lookup_interface(interface).unwrap();
        let this = Self {
            connection: connection.clone(),
            path: path.into(),
            interface: interface.into(),
            properties: Rc::new(RefCell::new(
                properties.iter().map(|(name, value)| (name.to_string(), value.clone())).collect(),
            )),
            calls: Rc::default(),
        };
        let (values, calls) = (this.properties.clone(), this.calls.clone());
        let (new_values, set_calls) = (values.clone(), calls.clone());
        connection
            .register_object(path, &info)
            .method_call(move |_, _, _, _, method, args, invocation| {
                calls.borrow_mut().push((method.into(), args.clone()));
                invocation.return_value(reply(method, &args).as_ref());
            })
            .property(move |_, _, _, _, name| values.borrow()[name].clone())
            .set_property(move |_, _, _, _, name, value| {
                set_calls.borrow_mut().push((format!("Set {name}"), value.clone()));
                new_values.borrow_mut().insert(name.into(), value);
                true
            })
            .build()
            .unwrap();
        this
    }

    pub fn set(&self, name: &str, value: impl ToVariant) {
        self.properties.borrow_mut().insert(name.into(), value.to_variant());
    }

    pub fn emit(&self, signal: &str, args: Option<Variant>) {
        self.connection
            .emit_signal(None, &self.path, &self.interface, signal, args.as_ref())
            .unwrap();
    }

    /// Announces a change the standard way.
    pub fn emit_changed(&self) {
        let args = (&self.interface, HashMap::<String, Variant>::new(), Vec::<String>::new());
        let interface = "org.freedesktop.DBus.Properties";
        self.connection
            .emit_signal(None, &self.path, interface, "PropertiesChanged", Some(&args.to_variant()))
            .unwrap();
    }

    pub fn called(&self, method: &str) -> Vec<Variant> {
        self.calls
            .borrow()
            .iter()
            .filter(|(m, _)| m == method)
            .map(|(_, args)| args.clone())
            .collect()
    }
}
