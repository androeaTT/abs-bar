//! The three windows on one monitor.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use gtk::{gdk, glib, prelude::*};
use gtk4_layer_shell::{Edge, KeyboardMode, LayerShell};

use super::parts::{card, icon_button, run, separator};
use super::{Services, clock, status, tray, visualizer, workspaces};
use crate::config::{Config, Exclusivity, Layer, VAnchor};
use crate::state::Subscription;

/// How long the workspaces stay above windows after a change.
const RAISED: Duration = Duration::from_millis(1000);
/// Matches the transition of `.main-content` in the stylesheet, with some room.
const FADE: Duration = Duration::from_millis(150);

pub struct Bar {
    windows: [gtk::Window; 3],
    _subscriptions: Vec<Subscription>,
}

impl Drop for Bar {
    fn drop(&mut self) {
        for window in &self.windows {
            window.destroy();
        }
    }
}

impl Bar {
    pub fn new(
        app: &adw::Application,
        services: &Services,
        monitor: &gdk::Monitor,
        connector: &str,
    ) -> Self {
        let mut subscriptions = vec![];
        let new_window =
            |exclusivity, edge| window(app, &services.config, monitor, exclusivity, edge);

        let left = new_window(Exclusivity::Ignore, Some(Edge::Left));
        left.set_child(Some(&content(gtk::Align::Start, "left", &menu_button(&services.config))));

        let center = new_window(services.config.exclusivity, None);
        let (widget, subscription) = workspaces::new(services, connector);
        subscriptions.push(subscription);
        let center_content = content(gtk::Align::Center, "center", &widget);
        center.set_child(Some(&center_content));
        subscriptions.extend(raise_when_needed(&center, &center_content, services, connector));

        let right = new_window(Exclusivity::Ignore, Some(Edge::Right));
        right.set_resizable(false);
        if right.is_layer_window() {
            right.set_keyboard_mode(KeyboardMode::OnDemand);
        }
        right.set_child(Some(&right_content(services, &mut subscriptions)));

        let windows = [left, center, right];
        for window in &windows {
            window.present();
        }
        Self { windows, _subscriptions: subscriptions }
    }
}

fn window(
    app: &adw::Application,
    config: &Config,
    monitor: &gdk::Monitor,
    exclusivity: Exclusivity,
    edge: Option<Edge>,
) -> gtk::Window {
    let window = gtk::Window::builder()
        .application(app)
        .overflow(gtk::Overflow::Hidden)
        .width_request(1)
        .height_request(1)
        .build();
    // Without the protocol the windows are ordinary, which is how the tests look at them.
    if gtk4_layer_shell::is_supported() {
        window.init_layer_shell();
        window.set_namespace(Some(&config.namespace));
        window.set_monitor(Some(monitor));
        window.set_layer(layer(config.layer));
        match exclusivity {
            Exclusivity::Normal => window.set_exclusive_zone(0),
            Exclusivity::Exclusive => window.auto_exclusive_zone_enable(),
            Exclusivity::Ignore => window.set_exclusive_zone(-1),
        }
        let vertical = match config.vanchor {
            VAnchor::Top => Edge::Top,
            VAnchor::Bottom => Edge::Bottom,
        };
        for edge in [Some(vertical), edge].into_iter().flatten() {
            window.set_anchor(edge, true);
        }
    }
    window
}

fn layer(layer: Layer) -> gtk4_layer_shell::Layer {
    match layer {
        Layer::Background => gtk4_layer_shell::Layer::Background,
        Layer::Bottom => gtk4_layer_shell::Layer::Bottom,
        Layer::Top => gtk4_layer_shell::Layer::Top,
        Layer::Overlay => gtk4_layer_shell::Layer::Overlay,
    }
}

/// The frame of the left and the center window.
fn content(align: gtk::Align, class: &str, child: &gtk::Box) -> gtk::Box {
    let frame = |classes: &[&str], child: &gtk::Box| {
        let frame = gtk::Box::builder()
            .css_classes(classes.to_vec())
            .overflow(gtk::Overflow::Hidden)
            .halign(align)
            .build();
        frame.append(child);
        frame
    };
    let inner = frame(&[class], child);
    inner.set_hexpand(true);
    frame(&["main-content"], &inner)
}

fn menu_button(config: &Config) -> gtk::Box {
    let command = config.menu_command.clone();
    let button =
        icon_button("circle-filled-symbolic", &["flat", "circular"], move || run(&command));
    button.set_valign(gtk::Align::Center);
    let holder = gtk::Box::builder().valign(gtk::Align::Center).build();
    holder.append(&button);
    card(&[holder.upcast_ref()])
}

fn right_content(services: &Services, subscriptions: &mut Vec<Subscription>) -> gtk::Grid {
    let config = &services.config;
    let grid = gtk::Grid::builder()
        .css_classes(["win-grid", "main-content"])
        .overflow(gtk::Overflow::Hidden)
        .halign(gtk::Align::End)
        .valign(gtk::Align::End)
        .hexpand(true)
        .column_spacing(2)
        .build();

    let (visualizer, subscription) = visualizer::new(config, &services.cava);
    subscriptions.push(subscription);
    let (tray, subscription) = tray::new(config, &services.tray);
    subscriptions.push(subscription);
    let command = config.notifications_command.clone();
    let notifications = icon_button("bell-outline-symbolic", &["flat"], move || run(&command));
    let (status, more) = status::new(services);
    subscriptions.extend(more);

    let visualizer_card = visualizer.child().and_downcast::<gtk::Box>().expect("it holds a card");
    let tray_card =
        card(&[tray.upcast_ref(), separator().upcast_ref(), notifications.upcast_ref()]);
    let status_card = card(&[status.upcast_ref()]);
    let clock_card = card(&[clock::new().upcast_ref()]);
    let cells: [&gtk::Widget; 4] = [
        visualizer.upcast_ref(),
        tray_card.upcast_ref(),
        status_card.upcast_ref(),
        clock_card.upcast_ref(),
    ];
    for (column, cell) in cells.into_iter().enumerate() {
        grid.attach(cell, column as i32, 0, 1, 1);
    }

    // Cards are nearly square where they meet and round at the ends of the row.
    const LEFT: [&str; 2] = ["top-left", "bottom-left"];
    const RIGHT: [&str; 2] = ["top-right", "bottom-right"];
    let connect = |card: &gtk::Box, sides: &[[&str; 2]]| {
        card.add_css_class("card-connected");
        sides.iter().flatten().for_each(|class| card.add_css_class(class));
    };
    connect(&visualizer_card, &[RIGHT]);
    connect(&tray_card, &[RIGHT]);
    connect(&status_card, &[LEFT, RIGHT]);
    connect(&clock_card, &[LEFT]);
    subscriptions.push(services.cava.silent.watch(move |&silent| {
        for class in LEFT {
            // With the visualizer folded, the tray is the first in the row.
            if silent {
                tray_card.remove_css_class(class);
            } else {
                tray_card.add_css_class(class);
            }
        }
    }));
    grid
}

/// Lifts the workspaces above windows and puts them back.
struct Raiser {
    window: gtk::Window,
    content: gtk::Box,
    home: gtk4_layer_shell::Layer,
    hovered: Cell<bool>,
    changing: Cell<bool>,
    raised: Cell<bool>,
    /// The current workspace is empty: nothing covers the bar, so there is nothing to fade.
    uncovered: Cell<bool>,
    fade: RefCell<Option<glib::SourceId>>,
    settle: RefCell<Option<glib::SourceId>>,
}

impl Raiser {
    fn update(self: &Rc<Self>) {
        let raised = self.hovered.get() || self.changing.get();
        if self.raised.replace(raised) == raised {
            return;
        }
        if let Some(fade) = self.fade.take() {
            fade.remove();
        }
        if self.uncovered.get() {
            return self.apply();
        }
        self.content.add_css_class("hidden");
        let this = self.clone();
        let fade = glib::timeout_add_local_once(FADE, move || {
            this.fade.take();
            this.apply();
        });
        *self.fade.borrow_mut() = Some(fade);
    }

    fn apply(&self) {
        self.window.set_layer(if self.raised.get() {
            gtk4_layer_shell::Layer::Top
        } else {
            self.home
        });
        self.content.remove_css_class("hidden");
    }

    fn workspace_changed(self: &Rc<Self>) {
        self.changing.set(true);
        self.update();
        if let Some(settle) = self.settle.take() {
            settle.remove();
        }
        let this = self.clone();
        let settle = glib::timeout_add_local_once(RAISED, move || {
            this.settle.take();
            this.changing.set(false);
            this.update();
        });
        *self.settle.borrow_mut() = Some(settle);
    }
}

fn raise_when_needed(
    window: &gtk::Window,
    content: &gtk::Box,
    services: &Services,
    connector: &str,
) -> Option<Subscription> {
    let config = &services.config;
    // Already above windows, or not a layer at all.
    if matches!(config.layer, Layer::Top | Layer::Overlay) || !window.is_layer_window() {
        return None;
    }
    let raiser = Rc::new(Raiser {
        window: window.clone(),
        content: content.clone(),
        home: layer(config.layer),
        hovered: Cell::default(),
        changing: Cell::default(),
        raised: Cell::default(),
        uncovered: Cell::default(),
        fade: RefCell::default(),
        settle: RefCell::default(),
    });

    let motion = gtk::EventControllerMotion::new();
    motion.connect_contains_pointer_notify({
        let raiser = Rc::downgrade(&raiser);
        move |motion| {
            if let Some(raiser) = raiser.upgrade() {
                raiser.hovered.set(motion.contains_pointer());
                raiser.update();
            }
        }
    });
    window.add_controller(motion);

    let focused = Cell::new(services.snapshot.get().focused_workspace());
    let (config, connector) = (config.clone(), connector.to_owned());
    Some(services.snapshot.watch(move |snapshot| {
        let current = snapshot.focused_workspace();
        let slots = snapshot.slots(&connector, &config);
        let occupied = slots.iter().any(|slot| Some(slot.id) == current && slot.class.is_some());
        raiser.uncovered.set(!occupied);
        if focused.replace(current) != current
            && current.is_some()
            && config.show_workspaces_when_changing
        {
            raiser.workspace_changed();
        }
    }))
}
