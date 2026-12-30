//! Small pieces shared by the widgets.

use std::cell::RefCell;

use gtk::{glib, pango, prelude::*};

use crate::config::{Config, VAnchor};

/// The rounded translucent box that holds everything on the bar.
pub fn card(children: &[&gtk::Widget]) -> gtk::Box {
    let card = gtk::Box::builder()
        .css_classes(["mcard", "linked"])
        .overflow(gtk::Overflow::Hidden)
        .vexpand(true)
        .build();
    for child in children {
        card.append(*child);
    }
    card
}

pub fn separator() -> adw::Bin {
    adw::Bin::builder().css_classes(["line-separator"]).build()
}

/// A button with an image. GTK marks such buttons with a class that changes their width, so the
/// classes are set last.
pub fn image_button(image: &gtk::Image, classes: &[&str]) -> gtk::Button {
    let button = gtk::Button::builder().child(image).build();
    button.set_css_classes(classes);
    button
}

/// A button with a symbolic icon.
pub fn icon_button(icon: &str, classes: &[&str], on_click: impl Fn() + 'static) -> gtk::Button {
    let image = gtk::Image::builder().icon_name(icon).valign(gtk::Align::Center).build();
    let button = image_button(&image, classes);
    button.connect_clicked(move |_| on_click());
    button
}

/// A line of text that is cut when it does not fit.
pub fn label(text: &str, classes: &[&str]) -> gtk::Label {
    gtk::Label::builder()
        .label(text)
        .css_classes(classes.to_vec())
        .xalign(0.0)
        .hexpand(true)
        .ellipsize(pango::EllipsizeMode::End)
        .build()
}

/// A message about something that went wrong; hidden while there is none.
pub fn error_label() -> gtk::Label {
    gtk::Label::builder()
        .css_classes(["error", "caption"])
        .wrap(true)
        .wrap_mode(pango::WrapMode::WordChar)
        .max_width_chars(28)
        .xalign(0.0)
        .visible(false)
        .build()
}

pub fn vertical(spacing: i32) -> gtk::Box {
    gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(spacing).build()
}

/// A line of a menu that chooses one of several.
pub struct Choice {
    pub button: gtk::Button,
    pub title: gtk::Label,
    mark: gtk::Image,
}

impl Choice {
    pub fn new(title: &str, about: Option<&str>) -> Self {
        let title = label(title, &[]);
        let text = vertical(0);
        text.set_valign(gtk::Align::Center);
        text.append(&title);
        if let Some(about) = about {
            text.append(&label(about, &["dim-label", "caption"]));
        }
        let mark = gtk::Image::from_icon_name("object-select-symbolic");
        let content = gtk::Box::builder().spacing(12).build();
        content.append(&text);
        content.append(&mark);
        let button = gtk::Button::builder().css_classes(["flat"]).child(&content).build();
        Self { button, title, mark }
    }

    pub fn set_chosen(&self, chosen: bool) {
        // Not hidden, so that the width stays.
        self.mark.set_opacity(if chosen { 1.0 } else { 0.0 });
    }
}

/// Rows of a list that follows some data. A row stays while its item does, and with it stay the
/// focus, a slider being dragged and a password half typed.
pub struct Rows<K, R> {
    pub list: gtk::Box,
    rows: RefCell<Vec<(K, R)>>,
}

impl<K: PartialEq, R: Clone> Rows<K, R> {
    pub fn new(spacing: i32) -> Self {
        Self { list: vertical(spacing), rows: RefCell::default() }
    }

    /// Adds, removes and moves the rows, then fills each with `show`.
    pub fn update<T>(
        &self,
        items: &[T],
        key: impl Fn(&T) -> K,
        new: impl Fn(&T) -> R,
        widget: impl Fn(&R) -> gtk::Widget,
        show: impl Fn(&R, &T),
    ) {
        let mut old = self.rows.take();
        let mut rows = Vec::with_capacity(items.len());
        for item in items {
            let key = key(item);
            let row = match old.iter().position(|(other, _)| *other == key) {
                Some(position) => old.swap_remove(position).1,
                None => {
                    let row = new(item);
                    self.list.append(&widget(&row));
                    row
                }
            };
            show(&row, item);
            rows.push((key, row));
        }
        for (_, row) in old {
            self.list.remove(&widget(&row));
        }
        let mut previous: Option<gtk::Widget> = None;
        for (_, row) in &rows {
            let widget = widget(row);
            if widget.prev_sibling() != previous {
                self.list.reorder_child_after(&widget, previous.as_ref());
            }
            previous = Some(widget);
        }
        *self.rows.borrow_mut() = rows;
    }
}

/// Lets a long list scroll inside a menu.
pub fn scrolled(child: &impl IsA<gtk::Widget>) -> gtk::ScrolledWindow {
    gtk::ScrolledWindow::builder()
        .child(child)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .propagate_natural_height(true)
        .max_content_height(320)
        .build()
}

/// Runs a shell command without waiting for it.
pub fn run(command: &str) {
    let argv = ["/bin/bash", "-c", command].map(std::path::Path::new);
    if let Err(error) = glib::spawn_async(None::<&str>, &argv, &[], glib::SpawnFlags::DEFAULT, None)
    {
        eprintln!("abs-bar: cannot run {command:?}: {error}");
    }
}

/// Popovers open away from the edge of the screen the bar is at.
pub fn popover_position(config: &Config) -> gtk::PositionType {
    match config.vanchor {
        VAnchor::Top => gtk::PositionType::Bottom,
        VAnchor::Bottom => gtk::PositionType::Top,
    }
}
