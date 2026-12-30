//! Shows the bar with fixed data, writes the position of every widget and a picture of every
//! window to `$DUMP_DIR`, and quits. For comparing the design with a reference.
//!
//! `DUMP_CAVA=1` shows the visualizer, `DUMP_OPEN=1` opens the tray and the menus,
//! `DUMP_LIVE=1` shows the running system instead of fixed data.

use std::fmt::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;

use abs_bar::config::Config;
use abs_bar::services::audio::{Level, Mixer, Output, Stream};
use abs_bar::services::cava::{BARS, Cava};
use abs_bar::services::hyprland::{Monitor, Snapshot, Workspace};
use abs_bar::services::internet::{
    Details, Ethernet, Failure, Internet, Link, Point, Security, Wifi,
};
use abs_bar::services::network::{Kind, Network};
use abs_bar::services::warp::{Mode, Settings, Status};
use abs_bar::ui::{Bars, Services};
use adw::prelude::*;
use gtk::{gdk, glib, graphene};

fn services() -> Services {
    if std::env::var_os("DUMP_LIVE").is_some() {
        return Services::start(Config::from_env());
    }
    let connector = gdk::Display::default()
        .and_then(|display| display.monitors().item(0).and_downcast::<gdk::Monitor>())
        .and_then(|monitor| monitor.connector())
        .expect("a monitor");
    let mut config = Config::from_env();
    config.workspaces_range_per_monitor.insert(connector.to_string(), (1, 9));
    let mut services = Services::idle(config);
    if std::env::var_os("DUMP_CAVA").is_some() {
        services.cava = Cava::fixed(Some(std::array::from_fn(|i| i as f64 / (BARS - 1) as f64)));
    }
    let windows = [
        (1, "steam"),
        (2, "firefox"),
        (3, "com.microsoft.VSCode"),
        (9, "org.qbittorrent.qBittorrent"),
    ];
    services.snapshot.set(Snapshot {
        monitors: vec![Monitor {
            id: 0,
            name: connector.to_string(),
            focused: true,
            active_workspace: 3,
        }],
        workspaces: windows
            .map(|(id, class)| Workspace {
                id,
                monitor: connector.to_string(),
                windows: vec![class.into()],
            })
            .to_vec(),
    });
    let level = |volume, muted| Level { volume, muted };
    let output = |index, title: &str, volume| Output {
        index,
        name: title.into(),
        title: title.into(),
        level: level(volume, false),
    };
    let stream = |index, app: &str, title: Option<&str>, level| Stream {
        index,
        app: app.into(),
        title: title.map(Into::into),
        ids: vec![app.to_lowercase()],
        level,
    };
    services.sound.mixer.set(Mixer {
        active: Some(1),
        outputs: vec![
            output(1, "USB PnP Audio Device Analog Stereo", 0.8),
            output(2, "Built-in Audio Digital Stereo (IEC958)", 1.0),
        ],
        streams: vec![
            stream(
                1,
                "Firefox",
                Some("A video with quite a long name - YouTube"),
                level(1.0, false),
            ),
            stream(2, "Steam", None, level(0.35, true)),
        ],
    });
    let point = |name: &str, security, strength, saved, link| {
        Point::fixed(name, security, strength, saved, link)
    };
    let password = Security::Password { sae: false };
    services.internet.details.set(Some(Details {
        online: true,
        ethernet: Ethernet::Unplugged,
        wifi: Some(Wifi {
            enabled: true,
            points: vec![
                point("Home", password, 60, true, Link::Connected),
                point("Phone", password, 90, true, Link::None),
                point("Cafe", Security::Open, 58, false, Link::None),
                point("Neighbour with a very long network name", password, 35, false, Link::None),
                point("Office", Security::Unsupported, 10, false, Link::None),
            ],
            ..Wifi::default()
        }),
    }));
    services
        .network
        .set(Network::Connected { kind: Kind::Wifi { strength: Some(60) }, online: true });
    services.warp.status.set(Status::Connected);
    services.warp.settings.set(Some(Settings { mode: Some(Mode::Proxy), locked: false }));
    services
}

fn describe(widget: &gtk::Widget, root: &gtk::Widget, depth: usize, out: &mut String) {
    let bounds = widget.compute_bounds(root).unwrap_or(graphene::Rect::zero());
    let round = |x: f32| (x * 100.0).round() / 100.0;
    let _ = write!(
        out,
        "{}{}.{} {},{} {}x{}",
        "  ".repeat(depth),
        widget.css_name(),
        widget.css_classes().join("."),
        round(bounds.x()),
        round(bounds.y()),
        round(bounds.width()),
        round(bounds.height()),
    );
    out.push_str(if widget.is_mapped() { "\n" } else { " unmapped\n" });
    let mut child = widget.first_child();
    while let Some(widget) = child {
        describe(&widget, root, depth + 1, out);
        child = widget.next_sibling();
    }
}

fn picture(widget: &gtk::Widget, file: &Path) {
    let (width, height) = (widget.width(), widget.height());
    let snapshot = gtk::Snapshot::new();
    gtk::WidgetPaintable::new(Some(widget)).snapshot(&snapshot, width.into(), height.into());
    let renderer = widget.native().and_then(|native| native.renderer());
    if let (Some(node), Some(renderer)) = (snapshot.to_node(), renderer) {
        let area = graphene::Rect::new(0.0, 0.0, width as f32, height as f32);
        renderer.render_texture(node, Some(&area)).save_to_png(file).unwrap();
    }
}

fn dump(widget: &gtk::Widget, name: &str, dir: &Path) {
    let mut text = String::new();
    describe(widget, widget, 0, &mut text);
    std::fs::write(dir.join(format!("{name}.txt")), text).unwrap();
    picture(widget, &dir.join(format!("{name}.png")));
}

fn find(widget: &gtk::Widget, found: &mut Vec<gtk::Popover>) {
    found.extend(widget.downcast_ref::<gtk::Popover>().cloned());
    let mut child = widget.first_child();
    while let Some(widget) = child {
        find(&widget, found);
        child = widget.next_sibling();
    }
}

/// One network is being joined, and the password of another was wrong.
fn joining(internet: &Internet) {
    let points = internet.details.get().and_then(|d| d.wifi).map(|w| w.points).unwrap_or_default();
    internet.joining.set(Some(points[1].id()));
    internet.failure.set(Some(Failure {
        point: Some(points[3].id()),
        message: "Wrong password".into(),
        wrong_password: true,
    }));
}

fn main() {
    let dir = PathBuf::from(std::env::var_os("DUMP_DIR").expect("DUMP_DIR is not set"));
    std::fs::create_dir_all(&dir).unwrap();
    let app = adw::Application::builder().application_id("io.github.androeat.absbar.dump").build();
    app.connect_activate(move |app| {
        let services = services();
        let service = services.internet.clone();
        let bars = Bars::show(app, services);
        let (app, dir) = (app.clone(), dir.clone());
        glib::spawn_future_local(async move {
            glib::timeout_future(Duration::from_millis(1500)).await;
            let mut popovers = vec![];
            for window in app.windows() {
                let Some(child) = window.child() else { continue };
                let name = match child.first_child() {
                    Some(inner) if inner.has_css_class("left") => "left",
                    Some(inner) if inner.has_css_class("center") => "center",
                    _ => "right",
                };
                dump(&child, name, &dir);
                if name == "right" {
                    find(&child, &mut popovers);
                }
            }
            if std::env::var_os("DUMP_OPEN").is_some() {
                // In the order of the widgets: the tray, menus of its items, the internet,
                // sound, WARP, the calendar.
                let tray = popovers.first().expect("the tray").clone();
                let menu = popovers.iter().find(|p| p.is::<gtk::PopoverMenu>()).cloned();
                let mut last = popovers.iter().rev().skip(1).cloned();
                let (warp, sound, internet) = (last.next(), last.next(), last.next());
                for (popover, name) in [
                    (Some(tray), "tray"),
                    (menu, "menu"),
                    (internet, "internet"),
                    (sound, "sound"),
                    (warp, "warp"),
                ] {
                    let Some(popover) = popover else { continue };
                    popover.popup();
                    glib::timeout_future(Duration::from_millis(700)).await;
                    dump(popover.upcast_ref(), name, &dir);
                    if name == "internet" && std::env::var_os("DUMP_LIVE").is_none() {
                        joining(&service);
                        glib::timeout_future(Duration::from_millis(700)).await;
                        dump(popover.upcast_ref(), "internet-joining", &dir);
                    }
                }
            }
            drop(bars);
            app.quit();
        });
    });
    app.run_with_args(&[] as &[&str]);
}
