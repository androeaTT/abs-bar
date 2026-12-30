//! Application menus: `com.canonical.dbusmenu` turned into a GIO menu.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::time::Duration;

use gtk::gio::{self, DBusConnection, DBusSignalFlags, SignalSubscription, prelude::*};
use gtk::glib::{self, Variant, VariantTy};

use crate::services::dbus::{Properties, call};

const INTERFACE: &str = "com.canonical.dbusmenu";
/// Name to insert [`Menu::actions`] under.
pub const ACTION_PREFIX: &str = "dbusmenu";
const SETTLE: Duration = Duration::from_millis(30);
/// Deeper submenus are cut, in case an application sends nonsense.
const MAX_DEPTH: usize = 12;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Toggle {
    Check,
    Radio,
}

#[derive(Clone, Debug, PartialEq)]
struct Node {
    id: i32,
    label: String,
    separator: bool,
    enabled: bool,
    visible: bool,
    toggle: Option<Toggle>,
    toggled: bool,
    submenu: bool,
    children: Vec<Node>,
}

impl Node {
    /// Parses `(ia{sv}av)`.
    fn parse(layout: &Variant, depth: usize) -> Option<Self> {
        let id = layout.try_child_value(0)?.get()?;
        let properties: HashMap<String, Variant> = layout.try_child_value(1)?.get()?;
        let properties: Properties = properties.into_iter().collect();
        let children: Vec<_> = layout
            .try_child_value(2)?
            .iter()
            .take_while(|_| depth < MAX_DEPTH)
            .filter_map(|child| Self::parse(&child.as_variant()?, depth + 1))
            .collect();
        Some(Self {
            id,
            label: properties.text("label").unwrap_or_default(),
            separator: properties.text("type").as_deref() == Some("separator"),
            enabled: properties.get("enabled").unwrap_or(true),
            visible: properties.get("visible").unwrap_or(true),
            toggle: match properties.text("toggle-type").as_deref() {
                Some("checkmark") => Some(Toggle::Check),
                Some("radio") => Some(Toggle::Radio),
                _ => None,
            },
            toggled: properties.get("toggle-state") == Some(1),
            submenu: !children.is_empty()
                || properties.text("children-display").as_deref() == Some("submenu"),
            children,
        })
    }

    /// Submenus that the application fills only when they are about to be shown.
    fn unfilled(&self, found: &mut Vec<i32>) {
        for child in &self.children {
            if child.submenu && child.children.is_empty() {
                found.push(child.id);
            }
            child.unfilled(found);
        }
    }

    fn fill(&self, menu: &gio::Menu, actions: &gio::SimpleActionGroup, click: &Rc<dyn Fn(i32)>) {
        menu.remove_all();
        let mut section = gio::Menu::new();
        for child in self.children.iter().filter(|child| child.visible) {
            if child.separator {
                if section.n_items() > 0 {
                    menu.append_section(None, &std::mem::take(&mut section));
                }
                continue;
            }
            let item = gio::MenuItem::new(Some(&child.label), None);
            if child.submenu {
                let submenu = gio::Menu::new();
                child.fill(&submenu, actions, click);
                item.set_submenu(Some(&submenu));
            } else {
                child.add_action(&item, actions, click);
            }
            section.append_item(&item);
        }
        if section.n_items() > 0 {
            menu.append_section(None, &section);
        }
    }

    fn add_action(
        &self,
        item: &gio::MenuItem,
        actions: &gio::SimpleActionGroup,
        click: &Rc<dyn Fn(i32)>,
    ) {
        let name = format!("i{}", self.id);
        // GTK draws a check mark for a boolean state, a radio button for a state with a target.
        let on = "on".to_variant();
        let (action, target) = match self.toggle {
            None => (gio::SimpleAction::new(&name, None), None),
            Some(Toggle::Check) => {
                (gio::SimpleAction::new_stateful(&name, None, &self.toggled.to_variant()), None)
            }
            Some(Toggle::Radio) => {
                let state = if self.toggled { on.clone() } else { "off".to_variant() };
                (gio::SimpleAction::new_stateful(&name, Some(VariantTy::STRING), &state), Some(on))
            }
        };
        action.set_enabled(self.enabled);
        let (id, click) = (self.id, click.clone());
        action.connect_activate(move |_, _| click(id));
        actions.add_action(&action);
        item.set_action_and_target_value(Some(&format!("{ACTION_PREFIX}.{name}")), target.as_ref());
    }
}

struct Inner {
    connection: DBusConnection,
    bus: String,
    path: String,
    model: gio::Menu,
    actions: gio::SimpleActionGroup,
    shown: RefCell<Option<Node>>,
    /// Submenus already asked to fill themselves.
    asked: RefCell<HashSet<i32>>,
    scheduled: Cell<bool>,
    subscription: RefCell<Option<SignalSubscription>>,
}

/// The menu of one tray item, kept up to date.
#[derive(Clone)]
pub struct Menu(Rc<Inner>);

impl Menu {
    pub fn new(connection: &DBusConnection, bus: &str, path: &str) -> Self {
        let this = Self(Rc::new(Inner {
            connection: connection.clone(),
            bus: bus.into(),
            path: path.into(),
            model: gio::Menu::new(),
            actions: gio::SimpleActionGroup::new(),
            shown: RefCell::default(),
            asked: RefCell::default(),
            scheduled: Cell::default(),
            subscription: RefCell::default(),
        }));
        let weak = Rc::downgrade(&this.0);
        let subscription = connection.subscribe_to_signal(
            Some(bus),
            Some(INTERFACE),
            None,
            Some(path),
            None,
            DBusSignalFlags::NONE,
            move |signal| {
                if matches!(signal.signal_name, "LayoutUpdated" | "ItemsPropertiesUpdated")
                    && let Some(inner) = weak.upgrade()
                {
                    Self(inner).refresh();
                }
            },
        );
        *this.0.subscription.borrow_mut() = Some(subscription);
        this.refresh();
        this
    }

    pub fn model(&self) -> &gio::Menu {
        &self.0.model
    }

    pub fn actions(&self) -> &gio::SimpleActionGroup {
        &self.0.actions
    }

    /// Tells the application that the user opened the menu; it may update it in response.
    pub fn opened(&self) {
        let this = self.clone();
        glib::spawn_future_local(async move {
            let asked = this.call("AboutToShow", (0i32,).to_variant()).await;
            this.event(0, "opened");
            if asked.is_ok_and(|reply| reply.get() == Some((true,))) {
                this.refresh();
            }
        });
    }

    pub fn closed(&self) {
        self.event(0, "closed");
    }

    async fn call(&self, method: &str, args: Variant) -> Result<Variant, glib::Error> {
        let target = (&*self.0.bus, &*self.0.path, INTERFACE);
        call(&self.0.connection, target, method, Some(args), None).await
    }

    fn event(&self, id: i32, name: &'static str) {
        let this = self.clone();
        glib::spawn_future_local(async move {
            let args = (id, name, 0i32.to_variant(), 0u32).to_variant();
            // An application that quits on click never replies, so an error means nothing.
            let _ = this.call("Event", args).await;
        });
    }

    fn refresh(&self) {
        if self.0.scheduled.replace(true) {
            return;
        }
        let weak = Rc::downgrade(&self.0);
        glib::spawn_future_local(async move {
            glib::timeout_future(SETTLE).await;
            let Some(this) = weak.upgrade().map(Self) else { return };
            this.0.scheduled.set(false);
            let args = (0i32, -1i32, Vec::<String>::new()).to_variant();
            let Ok(reply) = this.call("GetLayout", args).await else { return };
            let Some(root) = reply.try_child_value(1).and_then(|layout| Node::parse(&layout, 0))
            else {
                return;
            };

            let mut unfilled = vec![];
            root.unfilled(&mut unfilled);
            unfilled.retain(|&id| this.0.asked.borrow_mut().insert(id));
            for id in &unfilled {
                let _ = this.call("AboutToShow", (*id,).to_variant()).await;
            }
            if !unfilled.is_empty() {
                return this.refresh();
            }
            this.show(root);
        });
    }

    fn show(&self, root: Node) {
        // Rebuilding would close an open submenu, so skip it when nothing changed.
        if self.0.shown.borrow().as_ref() == Some(&root) {
            return;
        }
        for name in self.0.actions.list_actions() {
            self.0.actions.remove_action(&name);
        }
        let weak = Rc::downgrade(&self.0);
        let click: Rc<dyn Fn(i32)> = Rc::new(move |id| {
            if let Some(inner) = weak.upgrade() {
                Self(inner).event(id, "clicked");
            }
        });
        root.fill(&self.0.model, &self.0.actions, &click);
        *self.0.shown.borrow_mut() = Some(root);
    }
}
