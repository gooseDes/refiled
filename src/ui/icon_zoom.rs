use super::Window;
use gtk::{gdk, gio, glib, prelude::*};
use std::cell::Cell;

pub(super) const MIN_ZOOM: i8 = -2;
pub(super) const MAX_ZOOM: i8 = 4;

impl Window {
    pub(super) fn setup_icon_zoom(&self, window: &adw::ApplicationWindow) {
        let changed = gio::SimpleAction::new("refresh-icon-size", None);
        let weak = self.weak.clone();
        changed.connect_activate(move |_, _| {
            if let Some(state) = weak.upgrade() {
                state.refresh_icon_sizes();
            }
        });
        window.add_action(&changed);

        let wheel = gtk::EventControllerScroll::builder()
            .flags(gtk::EventControllerScrollFlags::VERTICAL)
            .propagation_phase(gtk::PropagationPhase::Capture)
            .build();
        let pixels = Cell::new(0.0_f64);
        let weak = self.weak.clone();
        wheel.connect_scroll(move |scroll, _, dy| {
            let modifiers = scroll.current_event_state();
            if !modifiers.contains(gdk::ModifierType::CONTROL_MASK)
                || modifiers.intersects(gdk::ModifierType::ALT_MASK | gdk::ModifierType::SUPER_MASK)
            {
                pixels.set(0.0);
                return glib::Propagation::Proceed;
            }
            if let Some(state) = weak.upgrade()
                && state.search.scope.get().is_none()
            {
                if scroll.unit() == gdk::ScrollUnit::Surface {
                    let distance = pixels.get() - dy;
                    let steps = (distance / 48.0).trunc();
                    pixels.set(distance - steps * 48.0);
                    state.change_icon_size(steps as i8);
                } else if dy != 0.0 {
                    pixels.set(0.0);
                    state.change_icon_size(if dy < 0.0 { 1 } else { -1 });
                }
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        self.panel.add_controller(wheel);
    }

    pub(super) fn file_icon_size(&self, grid: bool) -> i32 {
        let zoom = i32::from(self.data.borrow().icon_zoom.clamp(MIN_ZOOM, MAX_ZOOM));
        let base = if grid { 48.0 } else { 24.0 };
        (base * 1.2_f64.powi(zoom)).round() as i32
    }

    pub(super) fn change_icon_size(&self, steps: i8) {
        let app = {
            let mut data = self.data.borrow_mut();
            let next = data
                .icon_zoom
                .saturating_add(steps)
                .clamp(MIN_ZOOM, MAX_ZOOM);
            if steps == 0 || data.icon_zoom == next {
                return;
            }
            data.icon_zoom = next;
            self.window
                .upgrade()
                .and_then(|window| window.application())
        };
        self.schedule_data_save();
        if let Some(app) = app {
            for window in app
                .windows()
                .into_iter()
                .filter_map(|window| window.downcast::<adw::ApplicationWindow>().ok())
            {
                if let Some(action) = window.lookup_action("refresh-icon-size") {
                    action.activate(None);
                }
            }
        }
    }

    fn refresh_icon_sizes(&self) {
        self.stop_file_motion();
        for (grid, icons) in [(false, &self.list_icons), (true, &self.grid_icons)] {
            let size = self.file_icon_size(grid);
            for bound in icons.borrow().values() {
                if let Some(icon) = bound.image.upgrade() {
                    icon.set_pixel_size(size);
                    if let Some(preview) = &bound.preview
                        && icon
                            .parent()
                            .is_some_and(|row| !row.has_css_class("cut-item"))
                    {
                        super::preview::show(&icon, preview, size);
                    }
                }
            }
        }
    }
}
