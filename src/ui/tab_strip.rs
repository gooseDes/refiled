use adw::prelude::*;
use gtk::{glib, graphene, gsk, subclass::prelude::*};

const GAP: f64 = 4.0;
const MIN_WIDTH: f64 = 116.0;

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct TabStrip;

    #[glib::object_subclass]
    impl ObjectSubclass for TabStrip {
        const NAME: &'static str = "RefiledTabStrip";
        type Type = super::TabStrip;
        type ParentType = gtk::Widget;

        fn class_init(klass: &mut Self::Class) {
            klass.set_accessible_role(gtk::AccessibleRole::TabList);
        }
    }

    impl ObjectImpl for TabStrip {
        fn dispose(&self) {
            while let Some(child) = self.obj().first_child() {
                child.unparent();
            }
        }
    }

    impl WidgetImpl for TabStrip {
        fn measure(&self, orientation: gtk::Orientation, _: i32) -> (i32, i32, i32, i32) {
            let children = self.obj().children();
            let size = if orientation == gtk::Orientation::Horizontal {
                let weight: f64 = children.iter().map(WidgetExt::opacity).sum();
                (MIN_WIDTH * weight + gap_width(&children)).ceil() as i32
            } else {
                children
                    .iter()
                    .map(|child| child.measure(orientation, -1).0)
                    .max()
                    .unwrap_or(0)
            };
            (size, size, -1, -1)
        }

        fn size_allocate(&self, width: i32, height: i32, _: i32) {
            let strip = self.obj();
            strip.with_positions(f64::from(width), |child, start, end| {
                let position =
                    gsk::Transform::new().translate(&graphene::Point::new(start as f32, 0.0));
                child.allocate(end - start, height, -1, Some(position));
            });
        }

        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            let strip = self.obj();
            for child in strip.children() {
                if child.opacity() > 0.0 {
                    strip.snapshot_child(&child, snapshot);
                }
            }
        }
    }
}

glib::wrapper! {
    pub struct TabStrip(ObjectSubclass<imp::TabStrip>)
        @extends gtk::Widget, @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl TabStrip {
    pub(super) fn new() -> Self {
        glib::Object::new()
    }

    fn children(&self) -> Vec<gtk::Widget> {
        std::iter::successors(self.first_child(), WidgetExt::next_sibling).collect()
    }

    pub(super) fn with_positions(&self, width: f64, mut place: impl FnMut(&gtk::Widget, i32, i32)) {
        let children = self.children();
        // The reveal progress controls both the tab's opacity and its share of the row.
        let total: f64 = children.iter().map(WidgetExt::opacity).sum();
        if total == 0.0 {
            return;
        }
        let unit = (width - gap_width(&children)).max(0.0) / total;
        let mut offset: f64 = 0.0;
        let rtl = self.direction() == gtk::TextDirection::Rtl;
        for (index, child) in children.iter().enumerate() {
            let progress = child.opacity();
            let span = unit * progress;
            // Weight the gap as well so inserting a zero-width tab leaves the row unchanged.
            let gap = children
                .get(index + 1)
                .map_or(0.0, |next| GAP * next.opacity());
            let end = offset + span;
            let (start, end) = if rtl {
                (width - end, width - offset)
            } else {
                (offset, end)
            };
            place(child, start.round() as i32, end.round() as i32);
            offset += span + gap;
        }
    }
}

fn gap_width(children: &[gtk::Widget]) -> f64 {
    GAP * children.iter().skip(1).map(WidgetExt::opacity).sum::<f64>()
}
