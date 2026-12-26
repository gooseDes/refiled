use crate::storage::Point;
use adw::prelude::*;
use gtk::{glib, graphene, gsk};
use std::cell::{Cell, RefCell};

#[derive(Clone, Copy)]
pub enum Feel {
    Layout,
    Surface,
    Object,
}

impl Feel {
    fn params(self) -> adw::SpringParams {
        let (damping, stiffness) = match self {
            Self::Layout => (0.83, 275.0),
            Self::Surface => (0.66, 320.0),
            Self::Object => (0.73, 410.0),
        };
        adw::SpringParams::new(damping, 1.0, stiffness)
    }
}

pub fn enabled(widget: &impl IsA<gtk::Widget>) -> bool {
    widget.is_mapped() && widget.settings().is_gtk_enable_animations()
}

pub fn play(
    widget: &impl IsA<gtk::Widget>,
    feel: Feel,
    from: f64,
    to: f64,
    update: impl Fn(f64) + 'static,
    done: impl FnOnce() + 'static,
) -> Option<adw::SpringAnimation> {
    if !enabled(widget) || (from - to).abs() < 0.001 {
        update(to);
        done();
        return None;
    }
    update(from);
    let animation = adw::SpringAnimation::new(
        widget,
        from,
        to,
        feel.params(),
        adw::CallbackAnimationTarget::new(update),
    );
    animation.set_epsilon(0.001);
    let done = RefCell::new(Some(done));
    animation.connect_done(move |_| {
        if let Some(done) = done.take() {
            done();
        }
    });
    animation.play();
    Some(animation)
}

pub fn cancel(slot: &RefCell<Option<adw::SpringAnimation>>) -> bool {
    if let Some(animation) = slot.take()
        && animation.state() == adw::AnimationState::Playing
    {
        animation.pause();
        return true;
    }
    false
}

pub fn transform(
    layer: &gtk::Fixed,
    widget: &impl IsA<gtk::Widget>,
    top_left: Point,
    scale: Point,
) {
    let matrix = gsk::Transform::new()
        .translate(&graphene::Point::new(top_left.x as f32, top_left.y as f32))
        .scale(scale.x as f32, scale.y as f32);
    layer.set_child_transform(widget, Some(&matrix));
}

pub fn lerp(from: Point, to: Point, t: f64) -> Point {
    from.plus(to.minus(from).scale(t))
}

pub fn layer(overlay: &gtk::Overlay) -> gtk::Fixed {
    let layer = gtk::Fixed::new();
    layer.set_can_target(false);
    overlay.add_overlay(&layer);
    overlay.set_clip_overlay(&layer, true);
    layer
}

// Keep easy-to-reverse overlays allocated while they leave the stage.
pub struct Presence {
    widget: gtk::Widget,
    shown: Cell<bool>,
    interactive: bool,
    spring: RefCell<Option<adw::SpringAnimation>>,
}

impl Presence {
    pub fn new(widget: &impl IsA<gtk::Widget>) -> Self {
        Self {
            widget: widget.clone().upcast(),
            shown: Cell::new(widget.is_visible()),
            interactive: true,
            spring: RefCell::new(None),
        }
    }

    pub fn decoration(widget: &impl IsA<gtk::Widget>) -> Self {
        Self {
            interactive: false,
            ..Self::new(widget)
        }
    }

    pub fn show(&self, clock: &impl IsA<gtk::Widget>, shown: bool) {
        if self.shown.replace(shown) == shown {
            return;
        }
        cancel(&self.spring);
        let widget = self.widget.clone();
        let from = if widget.is_visible() {
            widget.opacity()
        } else {
            0.0
        };
        widget.set_visible(true);
        if self.interactive {
            widget.set_can_target(shown);
            widget.set_sensitive(shown);
        }
        let finished = widget.clone();
        self.spring.replace(play(
            clock,
            Feel::Layout,
            from,
            f64::from(shown),
            move |value| widget.set_opacity(value.clamp(0.0, 1.0)),
            move || finished.set_visible(shown),
        ));
    }
}

pub struct BoundIcon {
    pub image: glib::WeakRef<gtk::Image>,
    pub item: glib::WeakRef<gtk::ListItem>,
    pub preview: Option<gtk::gdk_pixbuf::Pixbuf>,
}

pub type IconMap = RefCell<std::collections::HashMap<String, BoundIcon>>;
