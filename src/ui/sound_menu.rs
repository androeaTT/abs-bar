//! Volume, the choice of the output, and the volume of each program.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use gtk::{gio, glib, prelude::*};

use super::parts::{self, Choice, Rows};
use crate::services::apps::Apps;
use crate::services::audio::{Level, Mixer, Sound, Stream, Target};
use crate::state::Subscription;

/// As far as other volume controls go: +11 dB.
const OUTPUT_MAX: f64 = 1.53;
const WIDTH: i32 = 300;
/// While the user moves a slider, the server reports where it has been a moment ago.
const HOLD: Duration = Duration::from_millis(300);

/// A mute button, a slider and percent.
struct Slider {
    root: gtk::Box,
    mute: gtk::Button,
    scale: gtk::Scale,
    percent: gtk::Label,
    target: Cell<Option<Target>>,
    level: Cell<Level>,
    /// Runs while reports are not shown.
    hold: RefCell<Option<glib::SourceId>>,
}

impl Slider {
    fn new(sound: &Sound, max: f64) -> Rc<Self> {
        let scale = gtk::Scale::with_range(gtk::Orientation::Horizontal, 0.0, max, 0.01);
        scale.set_hexpand(true);
        if max > 1.0 {
            scale.add_mark(1.0, gtk::PositionType::Bottom, None);
        }
        let mute = gtk::Button::builder()
            .css_classes(["flat", "circular"])
            .valign(gtk::Align::Center)
            .build();
        let percent = gtk::Label::builder()
            .css_classes(["caption", "numeric"])
            .width_chars(5)
            .xalign(1.0)
            .build();
        let root = gtk::Box::builder().spacing(2).build();
        root.append(&mute);
        root.append(&scale);
        root.append(&percent);
        let this = Rc::new(Self {
            root,
            mute,
            scale,
            percent,
            target: Cell::default(),
            level: Cell::default(),
            hold: RefCell::default(),
        });

        this.mute.connect_clicked({
            let (sound, this) = (sound.clone(), Rc::downgrade(&this));
            move |_| {
                if let Some(this) = this.upgrade()
                    && let Some(target) = this.target.get()
                {
                    sound.set_muted(target, !this.level.get().muted);
                }
            }
        });
        this.scale.connect_change_value({
            let (sound, this) = (sound.clone(), Rc::downgrade(&this));
            move |_, _, value| {
                if let Some(this) = this.upgrade() {
                    this.moved(&sound, value.clamp(0.0, max));
                }
                glib::Propagation::Proceed
            }
        });
        this
    }

    fn moved(self: &Rc<Self>, sound: &Sound, volume: f64) {
        let Some(target) = self.target.get() else { return };
        if self.level.get().muted {
            sound.set_muted(target, false);
        }
        sound.set_volume(target, volume);
        self.level.set(Level { volume, muted: false });
        self.show_level();

        if let Some(hold) = self.hold.take() {
            hold.remove();
        }
        let this = Rc::downgrade(self);
        let hold = glib::timeout_add_local_once(HOLD, move || {
            if let Some(this) = this.upgrade() {
                this.hold.take();
                this.show();
            }
        });
        *self.hold.borrow_mut() = Some(hold);
    }

    fn set(&self, target: Option<Target>, level: Level) {
        if self.target.replace(target) != target
            && let Some(hold) = self.hold.take()
        {
            hold.remove();
        }
        self.level.set(level);
        self.root.set_sensitive(target.is_some());
        if self.hold.borrow().is_none() {
            self.show();
        }
    }

    fn show(&self) {
        self.scale.set_value(self.level.get().volume);
        self.show_level();
    }

    fn show_level(&self) {
        let level = self.level.get();
        self.mute.set_icon_name(level.icon());
        self.mute.set_tooltip_text(Some(if level.muted { "Unmute" } else { "Mute" }));
        self.percent.set_label(&format!("{}%", level.percent()));
    }
}

/// A program that plays.
#[derive(Clone)]
struct Player {
    root: gtk::Box,
    app: gtk::Label,
    title: gtk::Label,
    slider: Rc<Slider>,
}

impl Player {
    fn new(sound: &Sound, apps: &Apps, stream: &Stream) -> Self {
        let image = gtk::Image::from_gicon(&icon(apps, stream));
        image.set_pixel_size(24);
        // In line with the mute button below.
        image.set_margin_start(5);
        image.set_margin_end(5);
        let (app, title) = (parts::label("", &[]), parts::label("", &["dim-label", "caption"]));
        let text = parts::vertical(0);
        text.append(&app);
        text.append(&title);
        let head = gtk::Box::builder().spacing(6).build();
        head.append(&image);
        head.append(&text);
        let slider = Slider::new(sound, 1.0);
        let root = parts::vertical(0);
        root.append(&head);
        root.append(&slider.root);
        Self { root, app, title, slider }
    }

    fn show(&self, stream: &Stream) {
        self.app.set_label(&stream.app);
        self.title.set_label(stream.title.as_deref().unwrap_or_default());
        self.title.set_visible(stream.title.is_some());
        self.slider.set(Some(Target::Stream(stream.index)), stream.level);
    }
}

fn icon(apps: &Apps, stream: &Stream) -> gio::Icon {
    stream
        .ids
        .iter()
        .find_map(|id| apps.icon(id))
        .unwrap_or_else(|| gio::ThemedIcon::new("application-x-executable-symbolic").upcast())
}

pub fn new(sound: &Sound, apps: &Apps) -> (gtk::Popover, Vec<Subscription>) {
    let volume = Slider::new(sound, OUTPUT_MAX);
    let outputs = Rows::<u32, Rc<Choice>>::new(2);
    let players = Rows::<u32, Player>::new(8);
    let heading = |text| {
        let heading = parts::label(text, &["dim-label", "caption-heading"]);
        heading.set_margin_top(8);
        heading.set_margin_start(10);
        heading
    };
    let outputs_heading = heading("Output");
    let players_heading = heading("Applications");
    let players_scroll = parts::scrolled(&players.list);

    let content = parts::vertical(4);
    content.set_width_request(WIDTH);
    content.append(&volume.root);
    content.append(&outputs_heading);
    content.append(&outputs.list);
    content.append(&players_heading);
    content.append(&players_scroll);
    let popover = gtk::Popover::builder().child(&content).build();

    let update = Rc::new({
        let (sound, apps) = (sound.clone(), apps.clone());
        move |mixer: &Mixer| {
            let output = mixer.output();
            volume.set(
                output.map(|output| Target::Output(output.index)),
                output.map(|output| output.level).unwrap_or_default(),
            );
            outputs_heading.set_label(if mixer.outputs.is_empty() {
                "No sound devices"
            } else {
                "Output"
            });
            outputs.update(
                &mixer.outputs,
                |output| output.index,
                |output| {
                    let row = Choice::new("", None);
                    let (sound, name) = (sound.clone(), output.name.clone());
                    row.button.connect_clicked(move |_| sound.activate(&name));
                    Rc::new(row)
                },
                |row| row.button.clone().upcast(),
                |row, output| {
                    row.title.set_label(&output.title);
                    row.button.set_tooltip_text(Some(&output.title));
                    row.set_chosen(Some(output.index) == mixer.active);
                },
            );
            players_heading.set_visible(!mixer.streams.is_empty());
            players_scroll.set_visible(!mixer.streams.is_empty());
            players.update(
                &mixer.streams,
                |stream| stream.index,
                |stream| Player::new(&sound, &apps, stream),
                |player| player.root.clone().upcast(),
                Player::show,
            );
        }
    });
    popover.connect_show({
        let (sound, update) = (sound.clone(), update.clone());
        move |_| update(&sound.mixer.get())
    });
    // Nobody sees it otherwise.
    let subscription = sound.mixer.subscribe({
        let popover = popover.downgrade();
        move |mixer| {
            if popover.upgrade().is_some_and(|popover| popover.is_visible()) {
                update(mixer);
            }
        }
    });
    (popover, vec![subscription])
}
