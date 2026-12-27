use super::{Window, file_previews::load_preview};
use crate::files::Entry;
use gtk::{gio, glib, prelude::*};
use std::{cell::RefCell, collections::VecDeque, rc::Weak};

pub fn entry_at(model: &impl IsA<gio::ListModel>, position: u32) -> Option<Entry> {
    let object = model
        .item(position)?
        .downcast::<glib::BoxedAnyObject>()
        .ok()?;
    Some(object.borrow::<Entry>().clone())
}

pub fn update_icon(image: &gtk::Image, entry: &Entry, size: i32) {
    image.set_from_gicon(&entry.icon());
    image.set_pixel_size(size);
}

pub(super) fn enable_rubberband(view: &impl IsA<gtk::Widget>) {
    let press = gtk::GestureClick::builder()
        .button(1)
        .propagation_phase(gtk::PropagationPhase::Capture)
        .build();
    press.connect_pressed(|press, _, x, y| {
        let Some(view) = press.widget() else {
            return;
        };
        let is_file = |widget: &gtk::Widget| {
            widget.has_css_class("file-row") || widget.has_css_class("file-tile")
        };
        // Leave drags from the file content to its drag source.
        let on_file = view
            .pick(x, y, gtk::PickFlags::DEFAULT)
            .is_some_and(|hit| is_file(&hit) || hit.parent().as_ref().is_some_and(is_file));
        view.set_property("enable-rubberband", !on_file);
        if !on_file
            && !view
                .root()
                .and_then(|root| root.focus())
                .is_some_and(|focus| focus == view || focus.is_ancestor(&view))
        {
            view.grab_focus();
        }
    });
    view.add_controller(press);
}

pub fn factory(grid: bool, state: Weak<Window>) -> gtk::SignalListItemFactory {
    let factory = gtk::SignalListItemFactory::new();
    let setup_state = state.clone();
    factory.connect_setup(move |_, object| {
        let item = object.downcast_ref::<gtk::ListItem>().unwrap();
        let row = gtk::Box::new(
            if grid {
                gtk::Orientation::Vertical
            } else {
                gtk::Orientation::Horizontal
            },
            8,
        );
        row.add_css_class(if grid { "file-tile" } else { "file-row" });
        let icon = gtk::Image::new();
        super::file_previews::attach_scrub(item, &icon, setup_state.clone(), grid);
        if grid {
            icon.set_halign(gtk::Align::Center);
        }
        let label = gtk::Label::builder()
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .max_width_chars(if grid { 16 } else { 60 })
            .xalign(if grid { 0.5 } else { 0.0 })
            .build();
        row.append(&icon);
        row.append(&label);
        if !grid {
            label.set_hexpand(true);
            row.append(&super::details::columns());
        }
        let drag_item = item.downgrade();
        let drag_state = setup_state.clone();
        row.add_controller(super::canvas::drag_source(
            &row,
            setup_state.clone(),
            true,
            move |_, _| {
                let state = drag_state.upgrade()?;
                if state.in_archive() || state.in_trash() {
                    return None;
                }
                let object = drag_item
                    .upgrade()?
                    .item()?
                    .downcast::<glib::BoxedAnyObject>()
                    .ok()?;
                let entry = object.borrow::<Entry>().clone();
                let files = state.context_files(&entry, false);
                Some((
                    super::canvas::Payload {
                        entry,
                        from_folder: None,
                    },
                    files,
                ))
            },
        ));
        if let Some(state) = setup_state.upgrade() {
            let item = item.downgrade();
            let folder = move || {
                let object = item
                    .upgrade()?
                    .item()
                    .and_downcast::<glib::BoxedAnyObject>()?;
                let entry = object.borrow::<Entry>();
                entry.is_folder().then(|| entry.file.clone())
            };
            let destination = folder.clone();
            let target =
                state.file_drop_target(move |_, _| destination().map(|folder| (folder, None)));
            target.connect_accept(move |_, _| folder().is_some());
            row.add_controller(target);
        }
        Window::file_row_menu(&row, item, setup_state.clone());
        item.set_child(Some(&row));
    });
    let bind_state = state.clone();
    factory.connect_bind(move |_, object| {
        let item = object.downcast_ref::<gtk::ListItem>().unwrap();
        if let Some(state) = bind_state.upgrade() {
            state.update_file_row(item, grid);
        }
    });
    factory.connect_unbind(move |_, object| {
        let item = object.downcast_ref::<gtk::ListItem>().unwrap();
        if let (Some(state), Some(entry)) = (
            state.upgrade(),
            item.item().and_downcast::<glib::BoxedAnyObject>(),
        ) {
            let icons = if grid {
                &state.grid_icons
            } else {
                &state.list_icons
            };
            let uri = entry.borrow::<Entry>().uri();
            let mut icons = icons.borrow_mut();
            // GTK can bind a replacement before unbinding the old cell for the same URI.
            if icons
                .get(uri.as_str())
                .and_then(|bound| bound.item.upgrade())
                .as_ref()
                == Some(item)
            {
                icons.remove(uri.as_str());
            }
        }
    });
    factory
}

#[derive(Default)]
pub(super) struct RowUpdates {
    pending: RefCell<VecDeque<PendingRow>>,
    source: RefCell<Option<glib::SourceId>>,
}

struct PendingRow {
    item: glib::WeakRef<gtk::ListItem>,
    file: gio::File,
    grid: bool,
}

impl RowUpdates {
    pub(super) fn cancel(&self) {
        if let Some(source) = self.source.take() {
            source.remove();
        }
        self.pending.borrow_mut().clear();
    }
}

impl Window {
    pub(super) fn update_file_row(&self, item: &gtk::ListItem, grid: bool) {
        if self.store.n_items() < 256 {
            bind_file_row(item, grid, &self.weak);
            return;
        }
        let Some(object) = item.item().and_downcast::<glib::BoxedAnyObject>() else {
            return;
        };
        let entry = object.borrow::<Entry>();
        if let Some(row) = item.child()
            && let Some(icon) = row.first_child().and_downcast::<gtk::Image>()
            && let Some(label) = icon.next_sibling().and_downcast::<gtk::Label>()
            && label.text() != entry.name()
        {
            // Recycled widgets display the new name before full styling and previews.
            label.set_label(&entry.name());
            row.set_tooltip_text(None);
            icon.set_icon_name(Some(if entry.is_folder() {
                "folder"
            } else {
                "text-x-generic"
            }));
            icon.set_pixel_size(self.file_icon_size(grid));
            if let Some(detail) = label.next_sibling() {
                detail.set_opacity(0.);
            }
        }
        // GTK prepares buffers of rows around the viewport. Limit the amount of
        // widget styling and preview scheduling done in a single main-loop turn.
        let updates = &self.row_updates;
        updates.pending.borrow_mut().push_back(PendingRow {
            item: item.downgrade(),
            file: entry.file.clone(),
            grid,
        });
        if updates.source.borrow().is_some() {
            return;
        }
        let weak = self.weak.clone();
        updates.source.replace(Some(glib::idle_add_local(move || {
            let Some(state) = weak.upgrade() else {
                return glib::ControlFlow::Break;
            };
            let updates = &state.row_updates;
            let start = std::time::Instant::now();
            while start.elapsed() < std::time::Duration::from_millis(5) {
                let next = updates.pending.borrow_mut().pop_front();
                let Some(row) = next else {
                    updates.source.take();
                    return glib::ControlFlow::Break;
                };
                if let Some(item) = row.item.upgrade()
                    && item
                        .item()
                        .and_downcast::<glib::BoxedAnyObject>()
                        .is_some_and(|object| object.borrow::<Entry>().file.equal(&row.file))
                {
                    bind_file_row(&item, row.grid, &state.weak);
                }
            }
            glib::ControlFlow::Continue
        })));
    }
}

pub(super) fn bind_file_row(item: &gtk::ListItem, grid: bool, bind_state: &Weak<Window>) {
    let row = item.child().and_downcast::<gtk::Box>().unwrap();
    let icon = row.first_child().and_downcast::<gtk::Image>().unwrap();
    let label = icon.next_sibling().and_downcast::<gtk::Label>().unwrap();
    let Some(object) = item.item().and_downcast::<glib::BoxedAnyObject>() else {
        return;
    };
    let entry = object.borrow::<Entry>();
    mark_hidden(&row, entry.is_hidden());
    super::organize::mark(
        &row,
        bind_state
            .upgrade()
            .and_then(|s| s.data.borrow().tags.get(entry.uri().as_str()).copied()),
    );
    icon.set_opacity(1.0);
    label.set_opacity(1.0);
    let state = bind_state.upgrade();
    if let Some(state) = &state {
        let icons = if grid {
            &state.grid_icons
        } else {
            &state.list_icons
        };
        icons.borrow_mut().insert(
            entry.uri().to_string(),
            super::motion::BoundIcon {
                image: icon.downgrade(),
                item: item.downgrade(),
                preview: None,
            },
        );
    }
    let cut = state
        .as_ref()
        .is_some_and(|state| state.file_clipboard.is_cut(entry.uri().as_str()));
    let size = state.as_ref().map_or(if grid { 48 } else { 24 }, |state| {
        state.file_icon_size(grid)
    });
    update_cut_icon(&row, &icon, &entry, size, cut);
    label.set_label(&entry.name());
    row.set_tooltip_text(Some(&entry.name()));
    if !cut {
        load_preview(grid, item, &object, &icon, &entry, bind_state);
    }
    if let Some(detail) = label.next_sibling().and_downcast::<gtk::Box>()
        && let Some(state) = state
    {
        detail.set_opacity(1.);
        super::details::fill(&detail, &entry, &state);
    }
}

pub(super) fn update_cut_icon(
    row: &impl IsA<gtk::Widget>,
    icon: &gtk::Image,
    entry: &Entry,
    size: i32,
    cut: bool,
) {
    if cut {
        row.add_css_class("cut-item");
        icon.set_icon_name(Some("edit-cut-symbolic"));
        icon.set_pixel_size(size);
    } else {
        row.remove_css_class("cut-item");
        update_icon(icon, entry, size);
    }
}

pub(super) fn refresh_cut_icon(
    grid: bool,
    item: &gtk::ListItem,
    icon: &gtk::Image,
    cut: bool,
    state: Weak<Window>,
) {
    let Some(row) = icon.parent() else {
        return;
    };
    if row.has_css_class("cut-item") == cut {
        return;
    }
    let Some(object) = item.item().and_downcast::<glib::BoxedAnyObject>() else {
        return;
    };
    let entry = object.borrow::<Entry>();
    update_cut_icon(&row, icon, &entry, icon.pixel_size(), cut);
    if !cut {
        load_preview(grid, item, &object, icon, &entry, &state);
    }
}

pub fn place(label: &str, icon: &str) -> gtk::Button {
    place_with_icon(label, &gio::ThemedIcon::new(icon))
}

pub fn place_with_icon(label: &str, icon: &impl IsA<gio::Icon>) -> gtk::Button {
    let button = gtk::Button::new();
    button.add_css_class("flat");
    button.add_css_class("place");
    let content = gtk::Box::new(gtk::Orientation::Horizontal, 10);
    content.append(&gtk::Image::from_gicon(icon));
    content.append(
        &gtk::Label::builder()
            .label(label)
            .xalign(0.0)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .build(),
    );
    button.set_child(Some(&content));
    button
}

pub fn status(label: &str, icon: &str) -> adw::StatusPage {
    adw::StatusPage::builder()
        .title(label)
        .icon_name(icon)
        .vexpand(true)
        .build()
}

pub(super) fn mark_hidden(widget: &impl IsA<gtk::Widget>, hidden: bool) {
    if hidden {
        widget.add_css_class("hidden-file");
    } else {
        widget.remove_css_class("hidden-file");
    }
}
