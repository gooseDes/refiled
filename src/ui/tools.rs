use super::{Window, icon_button, operations::Job};
use adw::prelude::*;
use gettextrs::gettext as tr;
use gtk::gio;
use std::cell::RefCell;

#[derive(Default)]
pub(super) struct Tools {
    pub(super) pocket: RefCell<Vec<gio::File>>,
    pub(super) split: RefCell<Option<gtk::Revealer>>,
}

pub(super) fn sheet(title: &str) -> (adw::Dialog, gtk::Box, adw::HeaderBar) {
    let dialog = adw::Dialog::builder()
        .title(title)
        .content_width(560)
        .content_height(460)
        .build();
    let bar = adw::HeaderBar::new();
    let toolbar = adw::ToolbarView::new();
    toolbar.add_top_bar(&bar);
    let body = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(12)
        .margin_top(8)
        .margin_bottom(18)
        .margin_start(18)
        .margin_end(18)
        .build();
    let scroll = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .child(&body)
        .build();
    toolbar.set_content(Some(&scroll));
    dialog.set_child(Some(&toolbar));
    (dialog, body, bar)
}

pub(super) fn list() -> gtk::ListBox {
    gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .css_classes(["boxed-list"])
        .build()
}

pub(super) fn file_row(file: &gio::File) -> adw::ActionRow {
    adw::ActionRow::builder()
        .use_markup(false)
        .title(file.basename().unwrap_or_default().to_string_lossy())
        .subtitle(
            file.parent()
                .map(|f| f.parse_name().to_string())
                .unwrap_or_default(),
        )
        .title_lines(1)
        .subtitle_lines(1)
        .build()
}

impl Window {
    pub(super) fn setup_tools(&self, window: &adw::ApplicationWindow) {
        for (name, run) in [
            ("pocket-open", Self::show_pocket as fn(&Self)),
            ("history-open", Self::show_history),
            ("duplicates", Self::duplicates),
            ("split", Self::toggle_split),
            ("reopen", Self::reopen_tab),
        ] {
            let action = gio::SimpleAction::new(name, None);
            let weak = self.weak.clone();
            action.connect_activate(move |_, _| {
                if let Some(state) = weak.upgrade() {
                    run(&state)
                }
            });
            window.add_action(&action);
        }
        for name in ["history", "pocket"] {
            if let Some(action) = window
                .lookup_action(&format!("{name}-open"))
                .and_downcast::<gio::SimpleAction>()
            {
                action.set_enabled(self.feature(name));
                if let Some(toggle) = window.lookup_action(name) {
                    toggle.connect_state_notify(move |toggle| {
                        action.set_enabled(toggle.state().and_then(|v| v.get()).unwrap_or(false))
                    });
                }
            }
        }
    }

    pub(super) fn collect_files(&self, files: &[gio::File]) {
        if !self.feature("pocket") {
            return;
        }
        let mut pocket = self.tools.pocket.borrow_mut();
        for file in files {
            if !self.archive_contains(file)
                && !file.has_uri_scheme("trash")
                && !pocket.iter().any(|f| f.equal(file))
            {
                pocket.push(file.clone());
            }
        }
        self.toast(&format!(
            "{} · {}   Ctrl+P",
            tr("File pocket"),
            pocket.len()
        ));
    }

    pub(super) fn show_pocket(&self) {
        let Some(parent) = self.window.upgrade() else {
            return;
        };
        if !self.feature("pocket") {
            return;
        }
        let (dialog, body, bar) = sheet(&tr("File pocket"));
        let items = list();
        body.append(&items);
        for file in self.tools.pocket.borrow().iter() {
            let row = file_row(file);
            let remove = icon_button("list-remove-symbolic", &tr("Remove from pocket"));
            remove.add_css_class("flat");
            remove.set_valign(gtk::Align::Center);
            row.add_suffix(&remove);
            let weak = self.weak.clone();
            let file = file.clone();
            let item = row.downgrade();
            let list = items.downgrade();
            let popup = dialog.downgrade();
            remove.connect_clicked(move |_| {
                if let (Some(state), Some(item), Some(list)) =
                    (weak.upgrade(), item.upgrade(), list.upgrade())
                {
                    state.tools.pocket.borrow_mut().retain(|f| !f.equal(&file));
                    list.remove(&item);
                    if list.first_child().is_none()
                        && let Some(dialog) = popup.upgrade()
                    {
                        dialog.close();
                    }
                }
            });
            items.append(&row);
        }
        if self.tools.pocket.borrow().is_empty() {
            body.append(&super::views::status(
                &tr("Select files and press Ctrl+Shift+P"),
                "folder-documents-symbolic",
            ));
        } else {
            let destination = self.current();
            body.prepend(
                &gtk::Label::builder()
                    .label(destination.parse_name())
                    .ellipsize(gtk::pango::EllipsizeMode::Start)
                    .css_classes(["dim-label"])
                    .build(),
            );
            for cut in [false, true] {
                let button = gtk::Button::with_label(&if cut {
                    tr("Move Here")
                } else {
                    tr("Copy Here")
                });
                if !cut {
                    button.add_css_class("suggested-action");
                }
                button.set_sensitive(!self.in_trash() && !self.in_archive());
                let weak = self.weak.clone();
                let popup = dialog.downgrade();
                let destination = destination.clone();
                button.connect_clicked(move |_| {
                    if let Some(dialog) = popup.upgrade() {
                        dialog.close();
                    }
                    if let Some(state) = weak.upgrade() {
                        let files = state.tools.pocket.borrow().clone();
                        if !files.is_empty() {
                            state.enqueue(Job::Paste {
                                files,
                                cut,
                                destination: destination.clone(),
                                owner: None,
                            });
                        }
                    }
                });
                if cut {
                    bar.pack_start(&button);
                } else {
                    bar.pack_end(&button);
                }
            }
        }
        dialog.present(Some(&parent));
    }

    pub(super) fn toggle_split(&self) {
        let Some(pane) = self.tools.split.borrow().clone() else {
            return;
        };
        if pane.reveals_child() {
            pane.set_reveal_child(false);
            return;
        }
        if self.in_archive() || self.in_trash() {
            self.toast(&tr("Open a folder to use two panes."));
            return;
        }
        let folder = self.current();
        let model = gtk::DirectoryList::new(Some(crate::files::ATTRIBUTES), Some(&folder));
        model.set_monitored(true);
        let sorter = gtk::CustomSorter::new(|a, b| {
            let a = a.downcast_ref::<gio::FileInfo>().unwrap();
            let b = b.downcast_ref::<gio::FileInfo>().unwrap();
            (a.file_type() != gio::FileType::Directory, a.display_name())
                .cmp(&(b.file_type() != gio::FileType::Directory, b.display_name()))
                .into()
        });
        let weak = self.weak.clone();
        let filter = gtk::CustomFilter::new(move |obj| {
            !obj.downcast_ref::<gio::FileInfo>().unwrap().is_hidden()
                || weak.upgrade().is_some_and(|w| w.show_hidden.get())
        });
        let filtered = gtk::FilterListModel::new(Some(model.clone()), Some(filter));
        let sorted = gtk::SortListModel::new(Some(filtered), Some(sorter));
        let selection = gtk::MultiSelection::new(Some(sorted));
        let factory = gtk::SignalListItemFactory::new();
        factory.connect_bind(|_, obj| {
            let item = obj.downcast_ref::<gtk::ListItem>().unwrap();
            let info = item.item().and_downcast::<gio::FileInfo>().unwrap();
            let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
            row.add_css_class("file-row");
            let icon =
                gtk::Image::from_icon_name(if info.file_type() == gio::FileType::Directory {
                    "folder"
                } else {
                    "text-x-generic"
                });
            if let Some(mime) = info.attribute_string("standard::fast-content-type")
                && info.file_type() != gio::FileType::Directory
            {
                icon.set_from_gicon(&gio::content_type_get_icon(&mime));
            }
            icon.set_pixel_size(24);
            row.append(&icon);
            row.append(
                &gtk::Label::builder()
                    .label(info.display_name())
                    .xalign(0.)
                    .ellipsize(gtk::pango::EllipsizeMode::End)
                    .build(),
            );
            item.set_child(Some(&row));
        });
        let view = gtk::ListView::new(Some(selection.clone()), Some(factory));
        let root = gtk::Box::new(gtk::Orientation::Vertical, 6);
        root.add_css_class("second-pane");
        let header = gtk::Box::new(gtk::Orientation::Horizontal, 4);
        let up = icon_button("go-up-symbolic", &tr("Parent folder"));
        let title = gtk::Label::builder()
            .hexpand(true)
            .ellipsize(gtk::pango::EllipsizeMode::Start)
            .label(folder.parse_name())
            .build();
        let close = icon_button("window-close-symbolic", &tr("Close second pane"));
        for button in [&up, &close] {
            button.add_css_class("flat");
        }
        header.append(&up);
        header.append(&title);
        header.append(&close);
        root.append(&header);
        root.append(&self.scroller(&view));
        let status = gtk::Label::builder()
            .wrap(true)
            .visible(false)
            .css_classes(["dim-label"])
            .build();
        root.append(&status);
        model.connect_error_notify(move |model| {
            status.set_visible(model.error().is_some());
            if let Some(error) = model.error() {
                status.set_label(&error.to_string());
            }
        });
        model.connect_file_notify(move |model| {
            if let Some(folder) = model.file() {
                title.set_label(&folder.parse_name());
            }
        });
        let dir = model.clone();
        up.connect_clicked(move |_| {
            if let Some(parent) = dir.file().and_then(|f| f.parent()) {
                dir.set_file(Some(&parent));
            }
        });
        let weak = self.weak.clone();
        let dir = model.clone();
        view.connect_activate(move |view, index| {
            if let (Some(info), Some(folder), Some(state)) = (
                view.model()
                    .and_then(|m| m.item(index))
                    .and_downcast::<gio::FileInfo>(),
                dir.file(),
                weak.upgrade(),
            ) {
                let file = folder.child(info.name());
                if info.file_type() == gio::FileType::Directory {
                    dir.set_file(Some(&file));
                } else {
                    state.launch_file(&file, false);
                }
            }
        });
        let weak = self.weak.clone();
        close.connect_clicked(move |_| {
            if let Some(w) = weak.upgrade() {
                w.toggle_split()
            }
        });
        let actions = gtk::Box::builder()
            .halign(gtk::Align::Center)
            .spacing(6)
            .build();
        for (cut, label) in [(false, tr("Copy")), (true, tr("Move"))] {
            let buttons = gtk::Box::new(gtk::Orientation::Horizontal, 0);
            buttons.add_css_class("linked");
            for right in [false, true] {
                let button = gtk::Button::with_label(&if right {
                    format!("{label} →")
                } else {
                    format!("← {label}")
                });
                let dir = model.clone();
                let selection = selection.clone();
                let weak = self.weak.clone();
                button.connect_clicked(move |_| {
                    let (Some(state), Some(folder)) = (weak.upgrade(), dir.file()) else {
                        return;
                    };
                    if state.in_archive() || state.in_trash() {
                        state.toast(&tr("Open a writable folder first."));
                        return;
                    }
                    let (files, destination) = if right {
                        (state.selected_files(false), folder)
                    } else {
                        let set = selection.selection();
                        let files = (0..set.size())
                            .filter_map(|i| {
                                selection
                                    .item(set.nth(i as u32))
                                    .and_downcast::<gio::FileInfo>()
                                    .map(|info| folder.child(info.name()))
                            })
                            .collect();
                        (files, state.current())
                    };
                    if files.is_empty() {
                        state.toast(&tr("Select files in the source pane."));
                        return;
                    }
                    state.enqueue(Job::Paste {
                        files,
                        cut,
                        destination,
                        owner: None,
                    });
                });
                buttons.append(&button);
            }
            actions.append(&buttons);
        }
        root.append(&actions);
        pane.set_child(Some(&root));
        pane.set_reveal_child(true);
    }
}
