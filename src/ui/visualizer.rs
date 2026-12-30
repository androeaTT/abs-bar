//! Audio visualizer. Draws its bars itself: resizing a widget per bar would lay the whole window
//! out again on every frame.

use adw::subclass::prelude::*;
use gtk::{gdk, glib, graphene, gsk, prelude::*};

use super::parts::card;
use crate::config::Config;
use crate::services::cava::{BARS, Bars, Cava};
use crate::state::Subscription;

const SPACING: i32 = 3;
const MIN_HEIGHT: i32 = 2;
const RADIUS: f32 = 2.0;
/// Width of the card inside its border.
const CARD_WIDTH: i32 = 102;

mod imp {
    use super::*;
    use std::cell::{Cell, RefCell};

    #[derive(Default)]
    pub struct Visualizer {
        pub bar_width: Cell<i32>,
        pub max_height: Cell<i32>,
        pub bars: Cell<Bars>,
        pub tick: RefCell<Option<gtk::TickCallbackId>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Visualizer {
        const NAME: &'static str = "AbsBarVisualizer";
        type Type = super::Visualizer;
        type ParentType = gtk::Widget;
    }

    impl ObjectImpl for Visualizer {}

    impl WidgetImpl for Visualizer {
        fn measure(&self, orientation: gtk::Orientation, _for_size: i32) -> (i32, i32, i32, i32) {
            let size = match orientation {
                gtk::Orientation::Horizontal => {
                    BARS as i32 * self.bar_width.get() + (BARS as i32 - 1) * SPACING
                }
                _ => MIN_HEIGHT,
            };
            (size, size, -1, -1)
        }

        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            let (color, area) = (self.obj().color(), self.obj().height());
            let width = self.bar_width.get();
            for (i, value) in self.bars.get().into_iter().enumerate() {
                let height = (value * f64::from(self.max_height.get())) as i32;
                let height = height.max(MIN_HEIGHT);
                let bounds = graphene::Rect::new(
                    (i as i32 * (width + SPACING)) as f32,
                    ((area - height) / 2) as f32,
                    width as f32,
                    height as f32,
                );
                // As in CSS, a radius cannot exceed half of the side.
                let radius = RADIUS.min(width as f32 / 2.0).min(height as f32 / 2.0);
                snapshot.push_rounded_clip(&gsk::RoundedRect::from_rect(bounds, radius));
                snapshot.append_color(&color, &bounds);
                snapshot.pop();
            }
        }
    }
}

glib::wrapper! {
    pub struct Visualizer(ObjectSubclass<imp::Visualizer>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl Visualizer {
    fn new(config: &Config) -> Self {
        let this: Self = glib::Object::new();
        this.set_css_classes(&["cava-piece"]);
        this.set_halign(gtk::Align::Center);
        this.set_vexpand(true);
        this.imp().bar_width.set(config.cava_width);
        this.imp().max_height.set(config.cava_max_height);
        this
    }

    fn show_bars(&self, bars: Bars) {
        if self.imp().bars.replace(bars) != bars {
            self.queue_draw();
        }
    }

    /// Follows `cava` frame by frame, or stops and costs nothing.
    fn animate(&self, cava: Option<Cava>) {
        if let Some(tick) = self.imp().tick.take() {
            tick.remove();
        }
        if let Some(cava) = cava {
            self.show_bars(cava.bars());
            let tick = self.add_tick_callback(move |this, _: &gdk::FrameClock| {
                this.show_bars(cava.bars());
                glib::ControlFlow::Continue
            });
            *self.imp().tick.borrow_mut() = Some(tick);
        }
    }
}

/// The card with the visualizer, which folds away in silence.
pub fn new(config: &Config, cava: &Cava) -> (gtk::Revealer, Subscription) {
    let visualizer = Visualizer::new(config);
    let content = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .width_request(CARD_WIDTH)
        .halign(gtk::Align::Fill)
        .build();
    content.append(&visualizer);
    let revealer = gtk::Revealer::builder()
        .transition_type(gtk::RevealerTransitionType::SwingLeft)
        .hexpand(true)
        .child(&card(&[content.upcast_ref()]))
        .build();
    let subscription = cava.silent.watch({
        let (revealer, cava) = (revealer.downgrade(), cava.clone());
        move |&silent| {
            if let Some(revealer) = revealer.upgrade() {
                revealer.set_reveal_child(!silent);
                visualizer.animate((!silent).then(|| cava.clone()));
            }
        }
    });
    (revealer, subscription)
}
