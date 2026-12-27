use super::motion;
use adw::prelude::*;
use gtk::{gdk, graphene};

const CONTENT: &str = "content";
const PREVIOUS: &str = "previous";

pub(super) struct TabPages {
    pub stack: gtk::Stack,
    previous: gtk::Picture,
    paintable: gtk::WidgetPaintable,
}

impl TabPages {
    pub fn new(body: &gtk::Overlay) -> Self {
        let stack = gtk::Stack::builder()
            .transition_duration(250)
            .hexpand(true)
            .vexpand(true)
            .build();
        let previous = gtk::Picture::builder()
            .content_fit(gtk::ContentFit::Fill)
            .can_target(false)
            .can_shrink(true)
            .build();
        stack.add_named(body, Some(CONTENT));
        stack.add_named(&previous, Some(PREVIOUS));

        let picture = previous.downgrade();
        stack.connect_transition_running_notify(move |stack| {
            if !stack.is_transition_running()
                && stack.visible_child_name().as_deref() == Some(CONTENT)
                && let Some(picture) = picture.upgrade()
            {
                picture.set_paintable(gdk::Paintable::NONE);
            }
        });
        let paintable = gtk::WidgetPaintable::new(Some(&stack));
        Self {
            stack,
            previous,
            paintable,
        }
    }

    pub fn capture(&self) -> Option<gdk::Paintable> {
        let (width, height) = (self.stack.width(), self.stack.height());
        if !motion::enabled(&self.stack) || width <= 0 || height <= 0 {
            return None;
        }

        // Freeze the current composite, including any slide that is still in progress.
        let snapshot = gtk::Snapshot::new();
        self.paintable
            .snapshot(&snapshot, f64::from(width), f64::from(height));
        snapshot.to_paintable(Some(&graphene::Size::new(width as f32, height as f32)))
    }

    pub fn slide(&self, frame: Option<gdk::Paintable>, toward_end: bool) {
        let Some(frame) = frame else {
            self.stack
                .set_visible_child_full(CONTENT, gtk::StackTransitionType::None);
            return;
        };
        self.previous.set_paintable(Some(&frame));
        self.stack
            .set_visible_child_full(PREVIOUS, gtk::StackTransitionType::None);
        // GtkStack mirrors horizontal slides in right-to-left layouts.
        let direction = if toward_end {
            gtk::StackTransitionType::SlideLeft
        } else {
            gtk::StackTransitionType::SlideRight
        };
        self.stack.set_visible_child_full(CONTENT, direction);
        if !self.stack.is_transition_running() {
            self.previous.set_paintable(gdk::Paintable::NONE);
        }
    }
}
