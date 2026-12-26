use super::{
    Window,
    motion::{self, Feel},
};
use crate::storage::Point;
use gtk::{gdk, glib, prelude::*};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

const INTENT: f64 = 12.0;
const COMMIT: f64 = 132.0;
const HALO: f64 = 88.0;
const CORE: f64 = 44.0;

#[derive(Clone, Copy, Default)]
enum Swipe {
    #[default]
    Idle,
    Pending {
        x: f64,
        y: f64,
    },
    OtherAxis,
    Back(f64),
}

impl Swipe {
    fn update(self, dx: f64, dy: f64) -> Self {
        match self {
            Self::Idle => Self::Pending { x: 0.0, y: 0.0 }.update(dx, dy),
            Self::Pending { x, y } => {
                // Scroll deltas move the viewport; negative X brings content in from the left.
                let x = x - dx;
                let y = y + dy.abs();
                if x.abs().max(y) < INTENT {
                    Self::Pending { x, y }
                } else if x > y * 1.35 {
                    Self::Back(x.min(COMMIT * 1.15))
                } else {
                    Self::OtherAxis
                }
            }
            Self::Back(distance) => Self::Back((distance - dx).clamp(0.0, COMMIT * 1.15)),
            Self::OtherAxis => Self::OtherAxis,
        }
    }

    fn progress(self) -> Option<f64> {
        match self {
            Self::Back(distance) => Some(distance / COMMIT),
            _ => None,
        }
    }

    fn commits(self) -> bool {
        self.progress().is_some_and(|progress| progress >= 1.0)
    }
}

struct Visual {
    body: glib::WeakRef<gtk::Overlay>,
    layer: gtk::Fixed,
    halo: gtk::Box,
    core: gtk::Box,
}

impl Visual {
    fn draw(&self, progress: f64) {
        let Some(body) = self.body.upgrade() else {
            return;
        };
        let progress = progress.max(0.0);
        self.layer.set_visible(progress > 0.0);
        if progress == 0.0 {
            return;
        }
        let entrance = (progress / 0.34).min(1.0);
        let growth = ((progress - 0.34) / 0.66).clamp(0.0, 1.15);
        let center = Point::new(
            -CORE / 2.0 + 56.0 * entrance,
            f64::from(body.height()) / 2.0,
        );
        let halo_size = CORE + (HALO - CORE) * growth;
        motion::transform(
            &self.layer,
            &self.halo,
            center.minus(Point::new(halo_size / 2.0, halo_size / 2.0)),
            Point::new(halo_size / HALO, halo_size / HALO),
        );
        motion::transform(
            &self.layer,
            &self.core,
            center.minus(Point::new(CORE / 2.0, CORE / 2.0)),
            Point::new(1.0, 1.0),
        );
        self.halo.set_opacity(growth.clamp(0.0, 1.0));
        if progress >= 1.0 {
            self.layer.add_css_class("armed");
        } else {
            self.layer.remove_css_class("armed");
        }
    }
}

pub(super) struct BackSwipe {
    gesture: Cell<Swipe>,
    visual: Rc<Visual>,
    retreat: RefCell<Option<adw::SpringAnimation>>,
}

impl BackSwipe {
    pub(super) fn attach(body: &gtk::Overlay) -> Self {
        let layer = motion::layer(body);
        layer.add_css_class("back-swipe");
        let circle = |size: f64, class| {
            gtk::Box::builder()
                .width_request(size as i32)
                .height_request(size as i32)
                .can_target(false)
                .css_classes([class])
                .build()
        };
        let halo = circle(HALO, "back-swipe-halo");
        let core = circle(CORE, "back-swipe-core");
        let arrow = gtk::Label::new(Some("←"));
        arrow.set_hexpand(true);
        arrow.set_vexpand(true);
        arrow.set_halign(gtk::Align::Center);
        arrow.set_valign(gtk::Align::Center);
        core.append(&arrow);
        layer.put(&halo, 0.0, 0.0);
        layer.put(&core, 0.0, 0.0);
        layer.set_visible(false);
        Self {
            gesture: Cell::default(),
            visual: Rc::new(Visual {
                body: body.downgrade(),
                layer,
                halo,
                core,
            }),
            retreat: RefCell::default(),
        }
    }

    pub(super) fn cancel(&self) {
        self.gesture.set(Swipe::Idle);
        motion::cancel(&self.retreat);
        self.visual.draw(0.0);
    }

    fn finish(&self, body: &gtk::Overlay, progress: f64) {
        motion::cancel(&self.retreat);
        let visual = self.visual.clone();
        self.retreat.replace(motion::play(
            body,
            Feel::Layout,
            progress,
            0.0,
            move |t| visual.draw(t),
            || {},
        ));
    }
}

impl Window {
    pub(super) fn setup_back_swipe(&self, window: &adw::ApplicationWindow) {
        let scroll = gtk::EventControllerScroll::builder()
            .name("refiled-back-swipe")
            .propagation_phase(gtk::PropagationPhase::Capture)
            .flags(gtk::EventControllerScrollFlags::BOTH_AXES)
            .build();
        let weak = self.weak.clone();
        scroll.connect_scroll_begin(move |_| {
            if let Some(state) = weak.upgrade() {
                state.back_swipe.cancel();
            }
        });
        let weak = self.weak.clone();
        scroll.connect_scroll(move |controller, dx, dy| {
            let surface = controller.unit() == gdk::ScrollUnit::Surface;
            let touchpad = controller
                .current_event_device()
                .is_some_and(|device| device.source() == gdk::InputSource::Touchpad);
            let modifiers = controller.current_event_state();
            let Some(state) = weak.upgrade() else {
                return glib::Propagation::Proceed;
            };
            if (!surface && !touchpad)
                || !state.back.is_sensitive()
                || state.window.upgrade().is_some_and(|window| {
                    use adw::prelude::AdwApplicationWindowExt;
                    window.visible_dialog().is_some()
                })
                || modifiers.intersects(
                    gdk::ModifierType::CONTROL_MASK
                        | gdk::ModifierType::ALT_MASK
                        | gdk::ModifierType::SHIFT_MASK
                        | gdk::ModifierType::SUPER_MASK,
                )
            {
                if state.back_swipe.gesture.get().progress().is_some() {
                    state.back_swipe.cancel();
                }
                return glib::Propagation::Proceed;
            }
            let unit = if surface { 1.0 } else { 28.0 };
            let gesture = state.back_swipe.gesture.get().update(dx * unit, dy * unit);
            state.back_swipe.gesture.set(gesture);
            if let Some(progress) = gesture.progress() {
                state.back_swipe.visual.draw(progress);
                glib::Propagation::Stop
            } else {
                glib::Propagation::Proceed
            }
        });
        let weak = self.weak.clone();
        scroll.connect_scroll_end(move |_| {
            if let Some(state) = weak.upgrade() {
                let gesture = state.back_swipe.gesture.replace(Swipe::Idle);
                if let Some(progress) = gesture.progress() {
                    if gesture.commits() {
                        state.step(-1);
                    }
                    state.back_swipe.finish(&state.body, progress);
                }
            }
        });
        window.add_controller(scroll);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn swipe_can_arm_then_reverse_before_release() {
        let tracking = Swipe::Idle.update(-30.0, 2.0);
        assert!(tracking.progress().is_some());
        assert!(!tracking.commits());
        let armed = tracking.update(-120.0, 0.0);
        assert!(armed.commits());
        let reversed = armed.update(52.0, 0.0);
        assert!(!reversed.commits());
        assert_eq!(reversed.update(300.0, 0.0).progress(), Some(0.0));
    }

    #[test]
    fn regular_vertical_scrolling_and_opposite_swipes_do_not_navigate() {
        assert!(
            Swipe::Idle
                .update(-2.0, 20.0)
                .update(-200.0, 0.0)
                .progress()
                .is_none()
        );
        assert!(
            Swipe::Idle
                .update(35.0, 0.0)
                .update(-200.0, 0.0)
                .progress()
                .is_none()
        );
    }
}
