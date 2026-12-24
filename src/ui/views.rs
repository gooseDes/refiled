use super::Window;
use crate::files::Entry;
use gtk::{gio, glib, prelude::*};
use std::rc::Weak;

pub fn scroller(child: &impl IsA<gtk::Widget>) -> gtk::ScrolledWindow {
    gtk::ScrolledWindow::builder()
        .child(child)
        .hexpand(true)
        .vexpand(true)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .build()
}

pub fn entry_at(model: &impl IsA<gio::ListModel>, position: u32) -> Option<Entry> {
    let object = model
        .item(position)?
        .downcast::<glib::BoxedAnyObject>()
        .ok()?;
    Some(object.borrow::<Entry>().clone())
}

pub fn update_icon(image: &gtk::Image, entry: &Entry, size: i32) {
    if let Some(icon) = entry.info.icon() {
        image.set_from_gicon(&icon);
    } else {
        image.set_icon_name(Some("text-x-generic"));
    }
    image.set_pixel_size(size);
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
            let detail = gtk::Label::new(None);
            detail.set_hexpand(true);
            detail.set_xalign(1.0);
            detail.add_css_class("dim-label");
            row.append(&detail);
        }
        let drag_item = item.downgrade();
        let drag_state = setup_state.clone();
        row.add_controller(super::canvas::drag_source(&row, move || {
            if drag_state.upgrade()?.in_archive() {
                return None;
            }
            let object = drag_item
                .upgrade()?
                .item()?
                .downcast::<glib::BoxedAnyObject>()
                .ok()?;
            let entry = object.borrow::<Entry>().clone();
            Some(super::canvas::Payload {
                entry,
                from_folder: None,
            })
        }));
        let weak_item = item.downgrade();
        let weak = setup_state.clone();
        let click = gtk::GestureClick::new();
        click.set_button(3);
        click.connect_pressed(move |click, _, x, y| {
            if let (Some(window), Some(item)) = (weak.upgrade(), weak_item.upgrade())
                && let Some(entry) = item.item().and_downcast::<glib::BoxedAnyObject>()
            {
                click.set_state(gtk::EventSequenceState::Claimed);
                window.file_menu(
                    &item.child().unwrap(),
                    &entry.borrow::<Entry>(),
                    x,
                    y,
                    false,
                );
            }
        });
        row.add_controller(click);
        item.set_child(Some(&row));
    });
    let bind_state = state.clone();
    factory.connect_bind(move |_, object| {
        let item = object.downcast_ref::<gtk::ListItem>().unwrap();
        let row = item.child().and_downcast::<gtk::Box>().unwrap();
        let icon = row.first_child().and_downcast::<gtk::Image>().unwrap();
        let label = icon.next_sibling().and_downcast::<gtk::Label>().unwrap();
        let object = item.item().and_downcast::<glib::BoxedAnyObject>().unwrap();
        let entry = object.borrow::<Entry>();
        mark_hidden(&row, entry.is_hidden());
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
                },
            );
        }
        let cut = state
            .as_ref()
            .is_some_and(|state| state.file_clipboard.is_cut(entry.uri().as_str()));
        update_cut_icon(&row, &icon, &entry, if grid { 48 } else { 24 }, cut);
        label.set_label(&entry.name());
        row.set_tooltip_text(Some(&entry.name()));
        if grid && !cut {
            load_preview(item, &object, &icon, &entry, bind_state.clone());
        }
        if let Some(detail) = label.next_sibling().and_downcast::<gtk::Label>() {
            detail.set_opacity(1.0);
            detail.set_label(&if entry.is_folder() {
                String::new()
            } else {
                glib::format_size(entry.info.size().max(0) as u64).to_string()
            });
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
    update_cut_icon(&row, icon, &entry, if grid { 48 } else { 24 }, cut);
    if grid && !cut {
        load_preview(item, &object, icon, &entry, state);
    }
}

pub fn place(label: &str, icon: &str) -> gtk::Button {
    let button = gtk::Button::new();
    button.add_css_class("flat");
    button.add_css_class("place");
    let content = gtk::Box::new(gtk::Orientation::Horizontal, 10);
    content.append(&gtk::Image::from_icon_name(icon));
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

fn load_preview(
    item: &gtk::ListItem,
    object: &glib::BoxedAnyObject,
    icon: &gtk::Image,
    entry: &Entry,
    state: Weak<Window>,
) {
    let entry = entry.clone();
    let item = item.downgrade();
    let object = object.downgrade();
    let icon = icon.downgrade();
    glib::spawn_future_local(async move {
        let still_visible = || {
            item.upgrade().and_then(|item| item.item())
                == object.upgrade().map(|object| object.upcast())
        };
        if !still_visible() {
            return;
        }
        let Some(preview) = super::preview::load(&entry, false).await else {
            return;
        };
        while still_visible() {
            let Some(icon) = icon.upgrade() else {
                return;
            };
            if icon
                .parent()
                .is_some_and(|row| row.has_css_class("cut-item"))
            {
                return;
            }
            let landing = icon.opacity() == 0.0
                && state
                    .upgrade()
                    .is_some_and(|state| state.view_motion.borrow().is_some());
            if !landing {
                icon.set_paintable(Some(&gtk::gdk::Texture::for_pixbuf(&preview)));
                return;
            }
            drop(icon);
            // Keep the live image identical to the captured one through the handoff.
            glib::timeout_future(std::time::Duration::from_millis(30)).await;
        }
    });
}

pub(super) fn mark_hidden(widget: &impl IsA<gtk::Widget>, hidden: bool) {
    if hidden {
        widget.add_css_class("hidden-file");
    } else {
        widget.remove_css_class("hidden-file");
    }
}
