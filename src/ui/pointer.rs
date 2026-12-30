//! The mark under the current workspace, which slides from one to another.

use adw::prelude::*;
use adw::subclass::prelude::*;
use gtk::{glib, graphene, gsk};

const WIDTH: i32 = 10;
const HEIGHT: i32 = 3;
const DURATION_MS: u32 = 250;

mod imp {
    use super::*;
    use std::cell::{Cell, OnceCell};

    pub struct Pointer {
        pub mark: adw::Bin,
        /// Index of the workspace under the mark; between two of them while sliding.
        pub position: Cell<f64>,
        pub target: Cell<f64>,
        pub count: Cell<usize>,
        pub animation: OnceCell<adw::TimedAnimation>,
    }

    impl Default for Pointer {
        fn default() -> Self {
            Self {
                mark: adw::Bin::builder()
                    .css_classes(["workspace-pointer"])
                    .width_request(WIDTH)
                    .height_request(HEIGHT)
                    .build(),
                position: Cell::new(-1.0),
                target: Cell::new(-1.0),
                count: Cell::new(1),
                animation: OnceCell::new(),
            }
        }
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Pointer {
        const NAME: &'static str = "AbsBarPointer";
        type Type = super::Pointer;
        type ParentType = gtk::Widget;
    }

    impl ObjectImpl for Pointer {
        fn constructed(&self) {
            self.parent_constructed();
            let this = self.obj();
            this.set_css_classes(&["workspace-cords-area"]);
            this.set_can_target(false);
            this.set_can_focus(false);
            this.set_hexpand(true);
            this.set_vexpand(true);
            self.mark.set_parent(&*this);
        }

        fn dispose(&self) {
            self.mark.unparent();
        }
    }

    impl WidgetImpl for Pointer {
        fn measure(&self, orientation: gtk::Orientation, for_size: i32) -> (i32, i32, i32, i32) {
            // Asked for, because GTK insists on it before allocating; takes no space itself.
            self.mark.measure(orientation, for_size);
            (0, 0, -1, -1)
        }

        fn size_allocate(&self, width: i32, height: i32, _baseline: i32) {
            let slot = width as f32 / self.count.get().max(1) as f32;
            let x = slot * self.position.get() as f32 + (slot - WIDTH as f32) / 2.0;
            let place = graphene::Point::new(x, (height - HEIGHT) as f32);
            self.mark.allocate(WIDTH, HEIGHT, -1, Some(gsk::Transform::new().translate(&place)));
        }
    }
}

glib::wrapper! {
    pub struct Pointer(ObjectSubclass<imp::Pointer>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl Default for Pointer {
    fn default() -> Self {
        glib::Object::new()
    }
}

impl Pointer {
    /// Points at the workspace number `index` of `count`; at none of them, hides past the edge.
    pub fn point_at(&self, index: Option<usize>, count: usize) {
        let imp = self.imp();
        if imp.count.replace(count) != count {
            self.queue_allocate();
        }
        let target = index.map_or(-1.0, |index| index as f64);
        if imp.target.replace(target) == target {
            return;
        }
        let animation = imp.animation.get_or_init(|| {
            let weak = self.downgrade();
            let moved = adw::CallbackAnimationTarget::new(move |position| {
                if let Some(this) = weak.upgrade() {
                    this.imp().position.set(position);
                    this.queue_allocate();
                }
            });
            adw::TimedAnimation::new(self, 0.0, 0.0, DURATION_MS, moved)
        });
        animation.set_value_from(imp.position.get());
        animation.set_value_to(target);
        // Jumps to the end by itself while the widget is not on screen.
        animation.play();
    }
}
