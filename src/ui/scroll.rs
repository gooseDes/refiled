use super::{Window, motion};
use crate::storage::Data;
use gtk::{gdk, gio, glib, prelude::*};
use std::{
    cell::{Cell, RefCell},
    rc::{Rc, Weak},
};

pub(super) fn build(child: &impl IsA<gtk::Widget>) -> gtk::ScrolledWindow {
    gtk::ScrolledWindow::builder()
        .child(child)
        .hexpand(true)
        .vexpand(true)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .build()
}

pub(super) fn scroller(
    child: &impl IsA<gtk::Widget>,
    data: &Rc<RefCell<Data>>,
) -> gtk::ScrolledWindow {
    let view = build(child);
    SmoothScroll::attach(&view, data, None);
    view
}

type Completion = Box<dyn FnOnce()>;

pub(super) struct SmoothScroll {
    view: glib::WeakRef<gtk::ScrolledWindow>,
    data: Rc<RefCell<Data>>,
    position: Cell<f64>,
    target: Cell<f64>,
    velocity: Cell<f64>,
    last_frame: Cell<Option<i64>>,
    tick: RefCell<Option<gtk::TickCallbackId>>,
    done: RefCell<Option<Completion>>,
}

impl SmoothScroll {
    pub(super) fn attach(
        view: &gtk::ScrolledWindow,
        data: &Rc<RefCell<Data>>,
        window: Option<Weak<Window>>,
    ) -> Rc<Self> {
        let scroll = Rc::new(Self {
            view: view.downgrade(),
            data: data.clone(),
            position: Cell::new(0.0),
            target: Cell::new(0.0),
            velocity: Cell::new(0.0),
            last_frame: Cell::new(None),
            tick: RefCell::default(),
            done: RefCell::default(),
        });
        let wheel = gtk::EventControllerScroll::builder()
            .flags(gtk::EventControllerScrollFlags::BOTH_AXES)
            .propagation_phase(gtk::PropagationPhase::Capture)
            .build();
        let state = scroll.clone();
        wheel.connect_scroll(move |controller, dx, dy| {
            if let Some(window) = window.as_ref().and_then(Weak::upgrade) {
                window.stop_file_motion();
            }
            let Some(view) = state.view.upgrade() else {
                return glib::Propagation::Proceed;
            };
            let modifiers = controller.current_event_state()
                & (gdk::ModifierType::CONTROL_MASK
                    | gdk::ModifierType::SHIFT_MASK
                    | gdk::ModifierType::ALT_MASK
                    | gdk::ModifierType::SUPER_MASK);
            let touchpad = controller
                .current_event_device()
                .is_some_and(|device| device.source() == gdk::InputSource::Touchpad);
            if dy == 0.0
                || dx != 0.0
                || !modifiers.is_empty()
                || controller.unit() != gdk::ScrollUnit::Wheel
                || touchpad
                || !state.enabled(&view)
            {
                state.cancel();
                return glib::Propagation::Proceed;
            }

            let adjustment = view.vadjustment();
            let current = adjustment.value();
            if state.done.borrow().is_some() {
                state.cancel();
            }
            let base = if state.tick.borrow().is_some() {
                state.target.get()
            } else {
                current
            };
            let step = adjustment.page_size().powf(2.0 / 3.0);
            let target = clamp(&adjustment, base + dy * step);
            if (target - current).abs() < 0.5 {
                state.cancel();
                return glib::Propagation::Proceed;
            }
            state.scroll_to(target, None);
            glib::Propagation::Stop
        });
        view.add_controller(wheel);

        let click = gtk::GestureClick::builder()
            .button(0)
            .propagation_phase(gtk::PropagationPhase::Capture)
            .build();
        let state = scroll.clone();
        click.connect_pressed(move |_, _, _, _| state.cancel());
        view.add_controller(click);

        let keys = gtk::EventControllerKey::builder()
            .propagation_phase(gtk::PropagationPhase::Capture)
            .build();
        let state = scroll.clone();
        keys.connect_key_pressed(move |_, key, _, _| {
            if matches!(
                key,
                gdk::Key::Up
                    | gdk::Key::Down
                    | gdk::Key::Left
                    | gdk::Key::Right
                    | gdk::Key::Home
                    | gdk::Key::End
                    | gdk::Key::Page_Up
                    | gdk::Key::Page_Down
                    | gdk::Key::KP_Up
                    | gdk::Key::KP_Down
                    | gdk::Key::KP_Page_Up
                    | gdk::Key::KP_Page_Down
            ) {
                state.cancel();
            }
            glib::Propagation::Proceed
        });
        view.add_controller(keys);

        let state = scroll.clone();
        view.connect_unmap(move |_| state.cancel());
        scroll
    }

    pub(super) fn cancel(&self) {
        if let Some(tick) = self.tick.take() {
            tick.remove();
        }
        self.done.take();
        self.last_frame.set(None);
        self.velocity.set(0.0);
    }

    pub(super) fn enabled(&self, view: &gtk::ScrolledWindow) -> bool {
        self.data.borrow().smooth_scroll && motion::enabled(view)
    }

    pub(super) fn scroll_to(self: &Rc<Self>, target: f64, done: Option<Completion>) {
        let Some(view) = self.view.upgrade() else {
            return;
        };
        let adjustment = view.vadjustment();
        let target = clamp(&adjustment, target);
        if !self.enabled(&view) || (adjustment.value() - target).abs() < 0.5 {
            self.cancel();
            adjustment.set_value(target);
            if let Some(done) = done {
                done();
            }
            return;
        }
        self.done.replace(done);
        self.target.set(target);
        if self.tick.borrow().is_some() {
            return;
        }
        self.position.set(adjustment.value());
        let state = self.clone();
        self.tick
            .replace(Some(view.add_tick_callback(move |view, clock| {
                let adjustment = view.vadjustment();
                let target = clamp(&adjustment, state.target.get());
                let now = clock.frame_time();
                let previous = state.last_frame.replace(Some(now)).unwrap_or(now - 8_000);
                let dt = ((now - previous) as f64 / 1_000_000.0).clamp(0.0, 0.05);
                // GTK can round the adjustment while reallocating virtualized rows.
                let position = clamp(&adjustment, state.position.get());
                let (next, velocity) = step(position, state.velocity.get(), target, dt);
                let enabled = state.enabled(view);
                if !enabled || next == target {
                    state.tick.take();
                    state.last_frame.set(None);
                    state.velocity.set(0.0);
                    if enabled {
                        adjustment.set_value(target);
                    }
                    if let Some(done) = state.done.take() {
                        done();
                    }
                    return glib::ControlFlow::Break;
                }
                state.position.set(next);
                state.velocity.set(velocity);
                adjustment.set_value(clamp(&adjustment, next));
                glib::ControlFlow::Continue
            })));
    }
}

impl Window {
    pub(super) fn scroller(&self, child: &impl IsA<gtk::Widget>) -> gtk::ScrolledWindow {
        scroller(child, &self.data)
    }

    pub(super) fn setup_smooth_scroll(&self, window: &adw::ApplicationWindow) {
        let action = gio::SimpleAction::new_stateful(
            "smooth-scroll",
            None,
            &self.data.borrow().smooth_scroll.to_variant(),
        );
        let weak = self.weak.clone();
        action.connect_change_state(move |action, value| {
            let (Some(state), Some(value)) = (weak.upgrade(), value) else {
                return;
            };
            let Some(enabled) = value.get::<bool>() else {
                return;
            };
            action.set_state(value);
            state.data.borrow_mut().smooth_scroll = enabled;
            state.schedule_data_save();
            if let Some(app) = state
                .window
                .upgrade()
                .and_then(|window| window.application())
            {
                for window in app.windows() {
                    if let Some(action) = window
                        .downcast_ref::<adw::ApplicationWindow>()
                        .and_then(|window| window.lookup_action("smooth-scroll"))
                        .and_downcast::<gio::SimpleAction>()
                    {
                        action.set_state(value);
                    }
                }
            }
        });
        window.add_action(&action);
    }
}

fn clamp(adjustment: &gtk::Adjustment, value: f64) -> f64 {
    let min = adjustment.lower();
    value.clamp(min, (adjustment.upper() - adjustment.page_size()).max(min))
}

fn step(position: f64, velocity: f64, target: f64, dt: f64) -> (f64, f64) {
    // A critically damped spring keeps the velocity continuous across wheel events.
    let response = 36.0;
    let distance = position - target;
    let rate = velocity + response * distance;
    let decay = (-response * dt).exp();
    let remaining = (distance + rate * dt) * decay;
    let velocity = (velocity - response * rate * dt) * decay;
    if distance * remaining <= 0.0 || (remaining.abs() < 0.5 && velocity.abs() < 16.0) {
        (target, 0.0)
    } else {
        (target + remaining, velocity)
    }
}

#[cfg(test)]
mod tests {
    use super::step;

    #[test]
    fn wheel_bursts_settle_and_can_reverse_without_overshooting() {
        let mut position = 0.0;
        let mut velocity = 0.0;
        for target in [120.0, 240.0, 240.0, 240.0, 240.0] {
            (position, velocity) = step(position, velocity, target, 1.0 / 120.0);
            assert!(position < target);
        }
        assert!(position > 30.0);
        for _ in 0..96 {
            (position, velocity) = step(position, velocity, 30.0, 1.0 / 120.0);
            assert!(position >= 30.0);
        }
        assert_eq!((position, velocity), (30.0, 0.0));
    }
}
