use super::{Window, motion};
use crate::storage::{Layout, Note, Point};
use adw::prelude::*;
use gettextrs::gettext as tr;
use gtk::glib;
use std::{cell::RefCell, collections::HashMap};

pub(super) const NOTE_WIDTH: f64 = 192.0;
pub(super) const NOTE_HEIGHT: f64 = 112.0;

pub(super) enum NoteRequest {
    Create(Point),
    Edit(String),
}

pub(super) struct Notes {
    layer: gtk::Fixed,
    cards: RefCell<HashMap<String, gtk::Label>>,
}

impl Notes {
    pub(super) fn attach(canvas: &gtk::Overlay) -> Self {
        Self {
            layer: motion::layer(canvas),
            cards: RefCell::default(),
        }
    }

    pub(super) fn hit(&self, layout: &Layout, screen: Point) -> Option<String> {
        let point = layout.world(screen);
        layout.notes.iter().rev().find_map(|note| {
            let offset = point.minus(note.position);
            (offset.x >= 0.0 && offset.x < NOTE_WIDTH && offset.y >= 0.0 && offset.y < NOTE_HEIGHT)
                .then(|| note.id.clone())
        })
    }

    pub(super) fn draw(&self, layout: &Layout, width: f64, height: f64) {
        let mut cards = self.cards.borrow_mut();
        cards.retain(|id, label| {
            if layout.notes.iter().any(|note| &note.id == id) {
                true
            } else {
                self.layer.remove(&label.parent().unwrap());
                false
            }
        });
        for note in &layout.notes {
            let label = cards.entry(note.id.clone()).or_insert_with(|| {
                let card = gtk::Box::new(gtk::Orientation::Vertical, 0);
                card.set_size_request(NOTE_WIDTH as i32, NOTE_HEIGHT as i32);
                card.set_overflow(gtk::Overflow::Hidden);
                card.add_css_class("canvas-note");
                let label = gtk::Label::builder()
                    .xalign(0.0)
                    .yalign(0.0)
                    .wrap(true)
                    .wrap_mode(gtk::pango::WrapMode::WordChar)
                    .ellipsize(gtk::pango::EllipsizeMode::End)
                    .max_width_chars(20)
                    .lines(5)
                    .build();
                card.append(&label);
                self.layer.put(&card, 0.0, 0.0);
                label
            });
            if label.text().as_str() != note.text {
                label.set_label(&note.text);
            }
            let card = label.parent().unwrap();
            let screen = layout.screen(note.position);
            let visible = screen.x + NOTE_WIDTH * layout.zoom >= 0.0
                && screen.y + NOTE_HEIGHT * layout.zoom >= 0.0
                && screen.x < width
                && screen.y < height;
            card.set_visible(visible);
            if visible {
                motion::transform(
                    &self.layer,
                    &card,
                    screen,
                    Point::new(layout.zoom, layout.zoom),
                );
            }
        }
    }
}

impl Window {
    pub(super) fn note_dialog(&self, request: NoteRequest) {
        let Some(window) = self.window.upgrade() else {
            return;
        };
        if window.visible_dialog().is_some() {
            return;
        }
        let (title, initial) = match &request {
            NoteRequest::Create(_) => (tr("New Note"), String::new()),
            NoteRequest::Edit(id) => {
                let layout = self.layout.borrow();
                let Some(note) = layout.notes.iter().find(|note| &note.id == id) else {
                    return;
                };
                (tr("Edit Note"), note.text.clone())
            }
        };
        let dialog = adw::Dialog::builder()
            .title(title)
            .content_width(440)
            .content_height(265)
            .build();
        let header = adw::HeaderBar::new();
        header.add_css_class("flat");
        let column = gtk::Box::new(gtk::Orientation::Vertical, 0);
        column.append(&header);
        let body = gtk::Box::new(gtk::Orientation::Vertical, 14);
        body.add_css_class("note-dialog-content");
        body.set_vexpand(true);
        let input = gtk::TextView::builder()
            .wrap_mode(gtk::WrapMode::WordChar)
            .top_margin(10)
            .bottom_margin(10)
            .left_margin(12)
            .right_margin(12)
            .build();
        input.update_property(&[gtk::accessible::Property::Label(&tr("Note text"))]);
        let buffer = input.buffer();
        buffer.set_text(&initial);
        let scroller = super::views::scroller(&input);
        scroller.set_min_content_height(130);
        scroller.set_overflow(gtk::Overflow::Hidden);
        scroller.add_css_class("note-input");
        body.append(&scroller);
        let save = gtk::Button::builder()
            .label(tr("Save"))
            .halign(gtk::Align::Center)
            .sensitive(!initial.trim().is_empty())
            .css_classes(["suggested-action", "pill", "name-dialog-submit"])
            .build();
        body.append(&save);
        column.append(&body);
        dialog.set_child(Some(&column));

        let save_button = save.downgrade();
        buffer.connect_changed(move |buffer| {
            if let Some(save) = save_button.upgrade() {
                save.set_sensitive(
                    !buffer
                        .text(&buffer.start_iter(), &buffer.end_iter(), false)
                        .trim()
                        .is_empty(),
                );
            }
        });

        let folder = self.current();
        let weak = self.weak.clone();
        let dialog_handle = dialog.downgrade();
        save.connect_clicked(move |_| {
            let (Some(state), Some(dialog)) = (weak.upgrade(), dialog_handle.upgrade()) else {
                return;
            };
            if state.current().equal(&folder) {
                let text = buffer
                    .text(&buffer.start_iter(), &buffer.end_iter(), false)
                    .to_string();
                let mut layout = state.layout.borrow_mut();
                match &request {
                    NoteRequest::Create(position) => layout.notes.push(Note {
                        id: glib::uuid_string_random().into(),
                        position: *position,
                        text,
                    }),
                    NoteRequest::Edit(id) => {
                        if let Some(note) = layout.notes.iter_mut().find(|note| &note.id == id) {
                            note.text = text;
                        }
                    }
                }
                drop(layout);
                state.schedule_save();
                state.draw_canvas();
            }
            dialog.close();
        });
        dialog.present(Some(&window));
        input.grab_focus();
    }

    pub(super) fn delete_note(&self, id: &str) {
        self.layout.borrow_mut().notes.retain(|note| note.id != id);
        self.schedule_save();
        self.draw_canvas();
    }
}
