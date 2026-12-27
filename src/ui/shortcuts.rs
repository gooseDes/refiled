use super::{Window, operations::Job};
use adw::prelude::*;
use gtk::{gdk, glib};

impl Window {
    pub(super) fn setup_shortcuts(&self) {
        let Some(window) = self.window.upgrade() else {
            return;
        };
        // Capture only the two side buttons before list and canvas gestures see them.
        for (button, direction) in [(8, -1), (9, 1)] {
            let click = gtk::GestureClick::builder()
                .button(button)
                .propagation_phase(gtk::PropagationPhase::Capture)
                .build();
            let weak = self.weak.clone();
            click.connect_pressed(move |gesture, _, _, _| {
                if let Some(state) = weak.upgrade()
                    && let Some(window) = state.window.upgrade()
                    && window.visible_dialog().is_none()
                {
                    gesture.set_state(gtk::EventSequenceState::Claimed);
                    state.step(direction);
                }
            });
            window.add_controller(click);
        }

        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = self.weak.clone();
        keys.connect_key_pressed(move |_, key, keycode, modifiers| {
            let Some(state) = weak.upgrade() else {
                return glib::Propagation::Proceed;
            };
            let Some(window) = state.window.upgrade() else {
                return glib::Propagation::Proceed;
            };
            if window.visible_dialog().is_some() {
                return glib::Propagation::Proceed;
            }
            let primary = gdk::ModifierType::CONTROL_MASK;
            let shift = gdk::ModifierType::SHIFT_MASK;
            let alt = gdk::ModifierType::ALT_MASK;
            let modifiers = modifiers
                & (primary
                    | shift
                    | alt
                    | gdk::ModifierType::SUPER_MASK
                    | gdk::ModifierType::META_MASK);
            let focus = gtk::prelude::GtkWindowExt::focus(&window);
            let editing = focus
                .as_ref()
                .is_some_and(|focus| focus.is::<gtk::Editable>() || focus.is::<gtk::TextView>());
            let key = if modifiers.contains(primary) {
                shortcut_key(&gtk::prelude::WidgetExt::display(&window), key, keycode)
            } else {
                key
            };
            let action = match (key, modifiers) {
                (gdk::Key::comma, mods) if mods == primary => Some("preferences"),
                (gdk::Key::l, mods) if mods == primary => Some("edit-path"),
                (gdk::Key::f, mods) if mods == primary => Some("search-folder"),
                (gdk::Key::f, mods) if mods == primary | shift => Some("search-device"),
                (gdk::Key::h, mods) if mods == primary && !editing => Some("hidden"),
                (gdk::Key::d, mods) if mods == primary && !editing => Some("bookmark"),
                (gdk::Key::z, mods) if mods == primary && !editing => Some("undo"),
                (gdk::Key::n, mods) if mods == primary && !editing => Some("new-window"),
                (gdk::Key::t, mods) if mods == primary => Some("new-tab"),
                _ => None,
            };
            if let Some(action) = action.and_then(|name| window.lookup_action(name)) {
                state.clear_typeahead();
                action.activate(None);
                return glib::Propagation::Stop;
            }
            let tab_action: Option<fn(&Window)> = match (key, modifiers) {
                (gdk::Key::t, mods)
                    if mods == primary | shift && state.feature("reopen-shortcut") =>
                {
                    Some(Window::reopen_tab)
                }
                (gdk::Key::w, mods) if mods == primary => Some(Window::close_current_tab),
                (gdk::Key::Tab, mods) if mods == primary => Some(|state| state.cycle_tab(true)),
                (gdk::Key::Tab | gdk::Key::ISO_Left_Tab, mods) if mods == primary | shift => {
                    Some(|state| state.cycle_tab(false))
                }
                _ => None,
            };
            if let Some(action) = tab_action {
                action(&state);
                return glib::Propagation::Stop;
            }
            if editing || state.search.scope.get().is_some() {
                return glib::Propagation::Proceed;
            }
            if focus.as_ref().is_some_and(|widget| {
                state
                    .tools
                    .split
                    .borrow()
                    .as_ref()
                    .is_some_and(|pane| widget.is_ancestor(pane))
            }) && key != gdk::Key::F3
            {
                return glib::Propagation::Proceed;
            }
            let canvas = state.layout.borrow().open && state.canvas.has_focus();
            let in_menu = focus.is_some_and(|focus| {
                focus.is::<gtk::Popover>() || focus.ancestor(gtk::Popover::static_type()).is_some()
            });
            if !in_menu && key == gdk::Key::Escape && modifiers.is_empty() {
                let typeahead = state.typeahead_key(key, modifiers, canvas);
                let bubble_open = state.bubble.borrow().is_some();
                state.close_bubble();
                let cleared = if canvas {
                    let cleared = state.canvas.clear_selection();
                    if cleared {
                        state.draw_canvas();
                    }
                    cleared
                } else {
                    if let Some(view) = state
                        .file_views
                        .visible_child()
                        .and_downcast::<gtk::ScrolledWindow>()
                        .and_then(|scroller| scroller.child())
                    {
                        view.set_property("enable-rubberband", false);
                    }
                    !state.selection.selection().is_empty() && state.selection.unselect_all()
                };
                return if typeahead || bubble_open || cleared {
                    glib::Propagation::Stop
                } else {
                    glib::Propagation::Proceed
                };
            }
            if !in_menu && (modifiers == primary || modifiers == primary | shift) {
                let steps = match key {
                    gdk::Key::plus | gdk::Key::equal | gdk::Key::KP_Add => 1,
                    gdk::Key::minus | gdk::Key::underscore | gdk::Key::KP_Subtract => -1,
                    _ => 0,
                };
                if steps != 0 {
                    state.clear_typeahead();
                    if canvas {
                        let root = &state.canvas.root;
                        state.zoom_canvas(
                            crate::storage::Point::new(
                                f64::from(root.width()) / 2.0,
                                f64::from(root.height()) / 2.0,
                            ),
                            1.2_f64.powi(i32::from(steps)),
                        );
                    } else {
                        state.change_icon_size(steps);
                    }
                    return glib::Propagation::Stop;
                }
            }
            if !in_menu && key == gdk::Key::F3 && modifiers.is_empty() {
                state.toggle_split();
                return glib::Propagation::Stop;
            }
            if !in_menu
                && key == gdk::Key::p
                && state.feature("pocket")
                && (modifiers == primary || modifiers == primary | shift)
            {
                if modifiers == primary {
                    state.show_pocket()
                } else {
                    state.collect_files(&state.selected_files(canvas));
                }
                return glib::Propagation::Stop;
            }
            if !in_menu
                && key == gdk::Key::t
                && modifiers == primary | alt
                && !state.in_archive()
                && !state.in_trash()
                && state.current().is_native()
            {
                state.open_terminal();
                return glib::Propagation::Stop;
            }
            if !in_menu
                && key == gdk::Key::space
                && modifiers.is_empty()
                && state.quick_look(canvas)
            {
                state.clear_typeahead();
                return glib::Propagation::Stop;
            }
            if !in_menu && state.typeahead_key(key, modifiers, canvas) {
                return glib::Propagation::Stop;
            }
            match (key, modifiers) {
                (gdk::Key::a, mods) if mods == primary => {
                    if canvas {
                        state.canvas.select_all();
                        state.draw_canvas();
                    } else {
                        state.selection.select_all();
                    }
                }
                (gdk::Key::c, mods) if mods == primary => {
                    state.put_on_clipboard(state.selected_files(canvas), false)
                }
                (gdk::Key::x, mods) if mods == primary => {
                    state.put_on_clipboard(state.selected_files(canvas), true)
                }
                (gdk::Key::v, mods) if mods == primary => state.paste_files(),
                (gdk::Key::F2, mods) if mods.is_empty() => {
                    match state.selected_files(canvas).as_slice() {
                        [file] => state.rename_item(file.clone()),
                        files if !files.is_empty() => state.batch_rename_dialog(files.to_vec()),
                        _ => {}
                    }
                }
                (gdk::Key::Delete | gdk::Key::KP_Delete, mods) if mods.is_empty() => {
                    let files = state.selected_files(canvas);
                    if !files.is_empty() && !state.in_trash() {
                        state.enqueue(Job::Trash(files));
                    }
                }
                (gdk::Key::F5, mods) if mods.is_empty() => {
                    state.refresh_details();
                    state.load(false);
                }
                (gdk::Key::r, mods) if mods == primary => {
                    state.refresh_details();
                    state.load(false);
                }
                (gdk::Key::n, mods) if mods == primary | shift => state.new_item(true),
                (gdk::Key::n, mods) if mods == primary | alt => state.new_item(false),
                (gdk::Key::t, mods) if mods == primary | shift => state.open_terminal(),
                (gdk::Key::Left, mods) if mods == alt => state.step(-1),
                (gdk::Key::Right, mods) if mods == alt => state.step(1),
                (gdk::Key::Up, mods) if mods == alt => {
                    if let Some(parent) = state.parent_location(&state.current()) {
                        state.navigate(parent);
                    }
                }
                (gdk::Key::Return | gdk::Key::KP_Enter, mods) if mods == alt => {
                    let files = state.selected_files(canvas);
                    if files.len() <= 1 {
                        state.show_properties(
                            files.into_iter().next().unwrap_or_else(|| state.current()),
                        );
                    }
                }
                (gdk::Key::Return | gdk::Key::KP_Enter, mods) if canvas && mods.is_empty() => {
                    if let [file] = state.selected_files(true).as_slice()
                        && let Some(entry) = state.canvas.entry(file.uri().as_str())
                    {
                        state.open_entry(&entry);
                    }
                }
                _ => return glib::Propagation::Proceed,
            }
            glib::Propagation::Stop
        });
        window.add_controller(keys);
    }
}

fn ascii_letter(key: gdk::Key) -> bool {
    key.to_unicode()
        .is_some_and(|value| value.is_ascii_alphabetic())
}

fn shortcut_key(display: &gdk::Display, key: gdk::Key, code: u32) -> gdk::Key {
    let key = key.to_lower();
    // Leave function/navigation keys and ordinary Latin layouts as delivered by GTK.
    if key.to_unicode().is_none_or(|value| value.is_ascii()) {
        return key;
    }
    if let Some(latin) = display.map_keycode(code).and_then(|entries| {
        entries
            .into_iter()
            .map(|(_, value)| value.to_lower())
            .find(|key| ascii_letter(*key))
    }) {
        return latin;
    }

    // Linux GDK/XKB hardware codes, for a keymap that has no Latin group.
    match code {
        33 => gdk::Key::p,
        25 => gdk::Key::w,
        27 => gdk::Key::r,
        28 => gdk::Key::t,
        38 => gdk::Key::a,
        40 => gdk::Key::d,
        41 => gdk::Key::f,
        43 => gdk::Key::h,
        46 => gdk::Key::l,
        52 => gdk::Key::z,
        53 => gdk::Key::x,
        54 => gdk::Key::c,
        55 => gdk::Key::v,
        57 => gdk::Key::n,
        _ => key,
    }
}
