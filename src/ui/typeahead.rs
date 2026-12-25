use super::Window;
use adw::prelude::*;
use gettextrs::gettext as tr;
use gtk::{gdk, glib};
use std::{cell::RefCell, time::Duration};

const IDLE_TIMEOUT: Duration = Duration::from_secs(2);

#[derive(Default)]
struct Find {
    query: String,
    matched: Option<String>,
    canvas_first: bool,
}

pub(super) struct Typeahead {
    badge: gtk::Box,
    query: gtk::Label,
    no_match: gtk::Label,
    find: RefCell<Find>,
    timer: RefCell<Option<glib::SourceId>>,
}

impl Typeahead {
    pub(super) fn attach(body: &gtk::Overlay) -> Self {
        let badge = gtk::Box::builder()
            .spacing(8)
            .halign(gtk::Align::Center)
            .valign(gtk::Align::Start)
            .margin_top(12)
            .can_target(false)
            .visible(false)
            .css_classes(["operation-progress"])
            .build();
        let query = gtk::Label::builder()
            .max_width_chars(32)
            .ellipsize(gtk::pango::EllipsizeMode::Start)
            .build();
        let no_match = gtk::Label::builder()
            .label(tr("No matches"))
            .css_classes(["dim-label"])
            .build();
        badge.append(&gtk::Image::from_icon_name("edit-find-symbolic"));
        badge.append(&query);
        badge.append(&no_match);
        body.add_overlay(&badge);
        Self {
            badge,
            query,
            no_match,
            find: RefCell::default(),
            timer: RefCell::default(),
        }
    }
}

impl Window {
    pub(super) fn setup_typeahead(&self, window: &adw::ApplicationWindow) {
        let click = gtk::GestureClick::builder()
            .button(0)
            .propagation_phase(gtk::PropagationPhase::Capture)
            .build();
        let weak = self.weak.clone();
        click.connect_pressed(move |_, _, _, _| {
            if let Some(state) = weak.upgrade() {
                state.clear_typeahead();
            }
        });
        window.add_controller(click);
    }

    pub(super) fn clear_typeahead(&self) {
        if let Some(timer) = self.typeahead.timer.take() {
            timer.remove();
        }
        self.typeahead.find.replace(Find::default());
        self.typeahead.badge.set_visible(false);
    }

    pub(super) fn typeahead_key(
        &self,
        key: gdk::Key,
        modifiers: gdk::ModifierType,
        canvas: bool,
    ) -> bool {
        if !(modifiers - gdk::ModifierType::SHIFT_MASK).is_empty() {
            return false;
        }
        let active = self.typeahead.badge.is_visible();
        if active && modifiers.is_empty() {
            match key {
                gdk::Key::Escape => {
                    self.clear_typeahead();
                    return true;
                }
                gdk::Key::Return | gdk::Key::KP_Enter => {
                    let entry = self
                        .typeahead
                        .find
                        .borrow()
                        .matched
                        .as_ref()
                        .and_then(|uri| {
                            self.entries
                                .borrow()
                                .iter()
                                .find(|entry| entry.uri() == uri.as_str())
                                .cloned()
                        });
                    self.clear_typeahead();
                    if let Some(entry) = entry {
                        self.open_entry(&entry);
                    }
                    return true;
                }
                gdk::Key::Up | gdk::Key::KP_Up => {
                    self.update_typeahead(-1);
                    return true;
                }
                gdk::Key::Down | gdk::Key::KP_Down => {
                    self.update_typeahead(1);
                    return true;
                }
                gdk::Key::BackSpace => {
                    let empty = {
                        let mut find = self.typeahead.find.borrow_mut();
                        find.query.pop();
                        find.query.is_empty()
                    };
                    if empty {
                        self.clear_typeahead();
                    } else {
                        self.update_typeahead(0);
                    }
                    return true;
                }
                gdk::Key::Left
                | gdk::Key::Right
                | gdk::Key::Home
                | gdk::Key::End
                | gdk::Key::Page_Up
                | gdk::Key::Page_Down
                | gdk::Key::Tab => {
                    self.clear_typeahead();
                    return false;
                }
                _ => {}
            }
        }
        let Some(character) = key
            .to_unicode()
            .filter(|c| !c.is_control() && (active || !c.is_whitespace()))
        else {
            return false;
        };
        if self.entries.borrow().is_empty() {
            return false;
        }
        {
            let mut find = self.typeahead.find.borrow_mut();
            if !active {
                find.canvas_first = canvas;
            }
            find.query.push(character);
        }
        self.update_typeahead(0);
        true
    }

    fn update_typeahead(&self, step: i32) {
        let mut find = self.typeahead.find.borrow_mut();
        let prefix = search_key(&find.query);
        let layout = self.layout.borrow();
        let entries = self.entries.borrow();
        let (mut primary, secondary): (Vec<_>, Vec<_>) = entries
            .iter()
            .filter(|entry| {
                (self.show_hidden.get() || !entry.is_hidden())
                    && search_key(&entry.name()).starts_with(prefix.as_str())
            })
            .map(|entry| {
                let uri = entry.uri().to_string();
                let on_canvas = layout.open && layout.positions.contains_key(&uri);
                (entry, uri, on_canvas)
            })
            .partition(|(_, _, on_canvas)| *on_canvas == find.canvas_first);
        primary.extend(secondary);
        let previous = primary
            .iter()
            .position(|(_, uri, _)| find.matched.as_ref() == Some(uri));
        let index = match (step, previous) {
            (-1, Some(0) | None) => primary.len().saturating_sub(1),
            (-1, Some(index)) => index - 1,
            (1, Some(index)) => (index + 1) % primary.len(),
            (_, index) => index.unwrap_or(0),
        };
        let result = primary
            .get(index)
            .map(|(entry, uri, on_canvas)| (entry.file.clone(), uri.clone(), *on_canvas));
        drop(entries);
        drop(layout);

        self.typeahead.query.set_label(&find.query);
        self.typeahead.no_match.set_visible(result.is_none());
        self.typeahead.badge.set_visible(true);
        let changed = find.matched.as_ref() != result.as_ref().map(|(_, uri, _)| uri);
        find.matched = result.as_ref().map(|(_, uri, _)| uri.clone());
        drop(find);
        if let Some((file, _, on_canvas)) = result
            && changed
        {
            if on_canvas {
                self.canvas.focus();
            } else if let Some(view) = self
                .file_views
                .visible_child()
                .and_downcast::<gtk::ScrolledWindow>()
                .and_then(|scroller| scroller.child())
            {
                view.grab_focus();
            }
            self.reveal_selection(&[file]);
        }
        if let Some(timer) = self.typeahead.timer.take() {
            timer.remove();
        }
        let weak = self.weak.clone();
        self.typeahead
            .timer
            .replace(Some(glib::timeout_add_local_once(
                IDLE_TIMEOUT,
                move || {
                    if let Some(state) = weak.upgrade() {
                        state.typeahead.timer.take();
                        state.clear_typeahead();
                    }
                },
            )));
    }
}

fn search_key(text: &str) -> glib::GString {
    glib::normalize(glib::casefold(text), glib::NormalizeMode::DefaultCompose)
}

#[cfg(test)]
mod tests {
    use super::search_key;

    #[test]
    fn filename_prefixes_fold_case_and_normalize_accents() {
        assert!(search_key("Музыка").starts_with(search_key("МУЗ").as_str()));
        assert!(search_key("Cafe\u{0301}.txt").starts_with(search_key("CAFÉ").as_str()));
        assert!(!search_key("holiday.jpg").starts_with(search_key("day").as_str()));
    }
}
