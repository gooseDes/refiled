use super::{
    Window, icon_button,
    operations::{Change, Job},
    views::place,
};
use crate::files::{Entry, Move};
use adw::prelude::*;
use gettextrs::gettext as tr;
use gtk::{gdk, gio, glib};

struct Bookmark {
    url: String,
    label: String,
}

fn bookmarks_file() -> gio::File {
    gio::File::for_path(glib::user_config_dir().join("gtk-3.0/bookmarks"))
}

fn parse_bookmarks(contents: &str) -> impl Iterator<Item = Bookmark> + '_ {
    contents.lines().filter_map(|line| {
        let line = line.trim();
        if line.is_empty() {
            return None;
        }
        let (url, label) = line.split_once(' ').unwrap_or((line, ""));
        glib::Uri::parse_scheme(url)?;
        let label = if label.is_empty() {
            let file = gio::File::for_uri(url);
            file.basename().map_or_else(
                || file.parse_name().to_string(),
                |p| p.to_string_lossy().into_owned(),
            )
        } else {
            label.to_string()
        };
        Some(Bookmark {
            url: url.into(),
            label,
        })
    })
}

fn heading(label: &str) -> gtk::Label {
    gtk::Label::builder()
        .label(label)
        .xalign(0.0)
        .css_classes(["sidebar-heading", "caption", "dim-label"])
        .build()
}

fn clear(container: &gtk::Box) {
    while let Some(child) = container.first_child() {
        container.remove(&child);
    }
}

impl Window {
    pub(super) fn place_button(&self, label: &str, icon: &str, folder: gio::File) -> gtk::Button {
        let button = place(label, icon);
        let weak = self.weak.clone();
        let location = folder.clone();
        button.connect_clicked(move |_| {
            if let Some(state) = weak.upgrade() {
                state.navigate(location.clone());
            }
        });
        self.place_buttons
            .borrow_mut()
            .push((folder, button.downgrade()));
        button
    }

    pub(super) fn highlight_current_place(&self, folder: &gio::File) {
        let mut buttons = self.place_buttons.borrow_mut();
        buttons.retain(|(_, button)| button.upgrade().is_some());
        // Prefer a bookmark if the same folder also has a system shortcut or mount.
        let active = buttons
            .iter()
            .filter(|(location, _)| location.equal(folder))
            .filter_map(|(_, button)| button.upgrade())
            .max_by_key(|button| button.parent().as_ref() == Some(self.bookmarks.upcast_ref()));
        for (_, button) in buttons.iter() {
            if let Some(button) = button.upgrade() {
                let current = active.as_ref() == Some(&button);
                if current {
                    button.add_css_class("current-place");
                } else {
                    button.remove_css_class("current-place");
                }
                button.update_state(&[gtk::accessible::State::Selected(Some(current))]);
            }
        }
    }

    pub(super) fn setup_places(&self) {
        self.bookmarks.add_css_class("bookmark-target");
        self.sidebar.append(&self.bookmarks);
        self.setup_bookmark_drop();
        self.sidebar.append(&self.devices);
        self.sidebar.append(&self.kde_connect.section);
        self.volume_monitor.connect_mount_added({
            let weak = self.weak.clone();
            move |_, _| {
                if let Some(state) = weak.upgrade() {
                    state.update_devices();
                }
            }
        });
        self.volume_monitor.connect_mount_removed({
            let weak = self.weak.clone();
            move |_, _| {
                if let Some(state) = weak.upgrade() {
                    state.update_devices();
                }
            }
        });
        self.volume_monitor.connect_mount_changed({
            let weak = self.weak.clone();
            move |_, _| {
                if let Some(state) = weak.upgrade() {
                    state.update_devices();
                }
            }
        });
        self.volume_monitor.connect_volume_added({
            let weak = self.weak.clone();
            move |_, _| {
                if let Some(state) = weak.upgrade() {
                    state.update_devices();
                }
            }
        });
        self.volume_monitor.connect_volume_removed({
            let weak = self.weak.clone();
            move |_, _| {
                if let Some(state) = weak.upgrade() {
                    state.update_devices();
                }
            }
        });
        let weak = self.weak.clone();
        if let Some(monitor) = &self.bookmarks_monitor {
            monitor.connect_changed(move |_, _, _, _| {
                if let Some(state) = weak.upgrade() {
                    state.update_bookmarks();
                }
            });
        }
        self.update_bookmarks();
        self.update_devices();

        let menu = gio::Menu::new();
        menu.append(Some(&tr("Undo Move")), Some("win.undo"));
        menu.append(Some(&tr("Show Hidden Files")), Some("win.hidden"));
        let appearance = gio::Menu::new();
        for (mode, label) in [
            ("system", tr("System")),
            ("light", tr("Light")),
            ("dark", tr("Dark")),
        ] {
            let item = gio::MenuItem::new(Some(&label), None);
            item.set_action_and_target_value(Some("win.appearance"), Some(&mode.to_variant()));
            appearance.append_item(&item);
        }
        menu.append_submenu(Some(&tr("Appearance")), &appearance);
        let settings = gio::Menu::new();
        settings.append(Some(&tr("Smooth Scrolling")), Some("win.smooth-scroll"));
        settings.append(Some(&tr("KDE Connect")), Some("win.kde-connect"));
        menu.append_submenu(Some(&tr("Settings")), &settings);
        let bookmarks = gio::Menu::new();
        bookmarks.append(Some(&tr("Bookmark Current Folder")), Some("win.bookmark"));
        bookmarks.append(Some(&tr("Remove Current Bookmark")), Some("win.unbookmark"));
        menu.append_section(None, &bookmarks);
        let trash = gio::Menu::new();
        trash.append(Some(&tr("Empty Trash…")), Some("win.empty-trash"));
        menu.append_section(None, &trash);
        self.menu.set_menu_model(Some(&menu));

        let Some(window) = self.window.upgrade() else {
            return;
        };
        let hidden =
            gio::SimpleAction::new_stateful("hidden", None, &self.show_hidden.get().to_variant());
        let weak = self.weak.clone();
        hidden.connect_activate(move |action, _| {
            if let Some(state) = weak.upgrade() {
                let enabled = !state.show_hidden.get();
                state.show_hidden.set(enabled);
                action.set_state(&enabled.to_variant());
                state.data.borrow_mut().show_hidden = enabled;
                state.close_bubble();
                state.update_files();
                state.queue_search();
                state.schedule_save();
            }
        });
        window.add_action(&hidden);
        self.setup_kde_connect(&window);
        self.setup_smooth_scroll(&window);

        let theme = self.data.borrow().theme.clone();
        let theme = if theme.is_empty() { "system" } else { &theme };
        self.set_theme(theme);
        let appearance = gio::SimpleAction::new_stateful(
            "appearance",
            Some(glib::VariantTy::STRING),
            &theme.to_variant(),
        );
        let weak = self.weak.clone();
        appearance.connect_activate(move |action, value| {
            if let (Some(state), Some(value)) = (weak.upgrade(), value)
                && let Some(mode) = value.str()
            {
                state.set_theme(mode);
                state.data.borrow_mut().theme = mode.into();
                action.set_state(value);
                state.schedule_save();
            }
        });
        window.add_action(&appearance);

        for (name, remove) in [("bookmark", false), ("unbookmark", true)] {
            let action = gio::SimpleAction::new(name, None);
            let weak = self.weak.clone();
            action.connect_activate(move |_, _| {
                if let Some(state) = weak.upgrade() {
                    state.modify_bookmark(state.current(), remove);
                }
            });
            window.add_action(&action);
        }
        let empty = gio::SimpleAction::new("empty-trash", None);
        let weak = self.weak.clone();
        empty.connect_activate(move |_, _| {
            if let Some(state) = weak.upgrade() {
                state.confirm_empty_trash();
            }
        });
        window.add_action(&empty);
    }

    fn set_theme(&self, theme: &str) {
        let scheme = match theme {
            "light" => adw::ColorScheme::ForceLight,
            "dark" => adw::ColorScheme::ForceDark,
            _ => adw::ColorScheme::Default,
        };
        adw::StyleManager::default().set_color_scheme(scheme);
    }

    pub(super) fn set_bookmark_highlight(&self, shown: bool) {
        if shown {
            self.bookmarks.add_css_class("bookmark-hover");
        } else {
            self.bookmarks.remove_css_class("bookmark-hover");
        }
    }

    fn setup_bookmark_drop(&self) {
        let target =
            gtk::DropTarget::new(glib::BoxedAnyObject::static_type(), gdk::DragAction::COPY);
        target.set_types(&[
            glib::BoxedAnyObject::static_type(),
            gdk::FileList::static_type(),
        ]);
        target.set_preload(true);
        let weak = self.weak.clone();
        let highlight = move |target: &gtk::DropTarget, _: f64, _: f64| {
            let folder = if let Some(payload) = super::canvas::local_drag_payload(target) {
                payload.entry.is_folder()
            } else {
                target.current_drop().is_some_and(|drop| {
                    let formats = drop.formats();
                    formats.contains_type(gdk::FileList::static_type())
                        || formats.contain_mime_type("text/uri-list")
                })
            };
            if let Some(state) = weak.upgrade() {
                state.set_bookmark_highlight(folder);
            }
            if folder {
                gdk::DragAction::COPY
            } else {
                gdk::DragAction::empty()
            }
        };
        target.connect_enter(highlight.clone());
        target.connect_motion(highlight);
        let weak = self.weak.clone();
        target.connect_leave(move |_| {
            if let Some(state) = weak.upgrade() {
                state.set_bookmark_highlight(false);
            }
        });
        let weak = self.weak.clone();
        target.connect_drop(move |target, value, _, _| {
            let Some(state) = weak.upgrade() else {
                return false;
            };
            state.set_bookmark_highlight(false);
            if let Some(payload) = super::canvas::local_drag_payload(target).or_else(|| {
                value
                    .get::<glib::BoxedAnyObject>()
                    .ok()
                    .map(|object| object.borrow::<super::canvas::Payload>().clone())
            }) {
                if payload.entry.is_folder() {
                    state.modify_bookmark(payload.entry.file.clone(), false);
                    return true;
                }
            } else if let Ok(files) = value.get::<gdk::FileList>()
                && let Some(file) = files.files().into_iter().next()
            {
                let weak = state.weak.clone();
                glib::spawn_future_local(async move {
                    if let Ok(info) = file
                        .query_info_future(
                            "standard::type",
                            gio::FileQueryInfoFlags::NONE,
                            glib::Priority::DEFAULT,
                        )
                        .await
                        && info.file_type() == gio::FileType::Directory
                        && let Some(state) = weak.upgrade()
                    {
                        state.modify_bookmark(file, false);
                    }
                });
                return true;
            }
            false
        });
        self.bookmarks.add_controller(target);
    }

    fn update_bookmarks(&self) {
        if let Some(loader) = self.bookmarks_loader.take() {
            loader.abort();
        }
        let weak = self.weak.clone();
        self.bookmarks_loader
            .replace(Some(glib::spawn_future_local(async move {
                let result = bookmarks_file().load_contents_future().await;
                let Some(state) = weak.upgrade() else {
                    return;
                };
                state.bookmarks_loader.take();
                clear(&state.bookmarks);
                state.bookmarks.append(&heading(&tr("Bookmarks")));
                if let Ok((bytes, _)) = result
                    && let Ok(contents) = std::str::from_utf8(&bytes)
                {
                    for bookmark in parse_bookmarks(contents) {
                        state.bookmarks.append(&state.place_button(
                            &bookmark.label,
                            "folder-symbolic",
                            gio::File::for_uri(&bookmark.url),
                        ));
                    }
                }
                state.highlight_current_place(&state.current());
            })));
    }

    pub(super) fn modify_bookmark(&self, folder: gio::File, remove: bool) {
        if folder.uri().starts_with("trash:") || self.archive_contains(&folder) {
            return;
        }
        let weak = self.weak.clone();
        glib::spawn_future_local(async move {
            let file = bookmarks_file();
            let mut retries = 0;
            loop {
                let (mut contents, etag) = match file.load_contents_future().await {
                    Ok((bytes, etag)) => match String::from_utf8(bytes.to_vec()) {
                        Ok(text) => (text, etag),
                        Err(error) => {
                            if let Some(state) = weak.upgrade() {
                                state.toast(&error.to_string());
                            }
                            return;
                        }
                    },
                    Err(error) if error.matches(gio::IOErrorEnum::NotFound) => {
                        if remove {
                            return;
                        }
                        let parent = file.parent().unwrap();
                        if let Err(error) =
                            parent.make_directory_future(glib::Priority::DEFAULT).await
                            && !error.matches(gio::IOErrorEnum::Exists)
                        {
                            if let Some(state) = weak.upgrade() {
                                state.toast(&error.to_string());
                            }
                            return;
                        }
                        (String::new(), None)
                    }
                    Err(error) => {
                        if let Some(state) = weak.upgrade() {
                            state.toast(&error.to_string());
                        }
                        return;
                    }
                };
                let uri = folder.uri();
                let same =
                    |line: &str| line.split_once(' ').map_or(line, |(uri, _)| uri) == uri.as_str();
                if remove {
                    contents = contents
                        .split_inclusive('\n')
                        .filter(|line| !same(line.trim_end_matches(['\r', '\n'])))
                        .collect();
                } else {
                    if contents.lines().any(same) {
                        return;
                    }
                    if !contents.is_empty() && !contents.ends_with('\n') {
                        contents.push('\n');
                    }
                    contents.push_str(&uri);
                    contents.push('\n');
                }
                match file
                    .replace_contents_future(
                        contents.into_bytes(),
                        etag.as_deref(),
                        false,
                        gio::FileCreateFlags::NONE,
                    )
                    .await
                {
                    Ok(_) => {
                        if let Some(state) = weak.upgrade() {
                            state.update_bookmarks();
                        }
                        return;
                    }
                    Err((_, error))
                        if error.matches(gio::IOErrorEnum::WrongEtag) && retries < 3 =>
                    {
                        retries += 1
                    }
                    Err((_, error)) => {
                        if let Some(state) = weak.upgrade() {
                            state.toast(&error.to_string());
                        }
                        return;
                    }
                }
            }
        });
    }

    fn update_devices(&self) {
        clear(&self.devices);
        let mounts: Vec<_> = self
            .volume_monitor
            .mounts()
            .into_iter()
            .filter(|mount| !mount.is_shadowed())
            .collect();
        let volumes: Vec<_> = self
            .volume_monitor
            .volumes()
            .into_iter()
            .filter(|volume| volume.get_mount().is_none() && volume.can_mount())
            .collect();
        if mounts.is_empty() && volumes.is_empty() {
            self.highlight_current_place(&self.current());
            return;
        }
        self.devices.append(&heading(&tr("Devices")));
        for mount in mounts {
            let row = gtk::Box::new(gtk::Orientation::Horizontal, 4);
            let button = self.place_button(
                &mount.name(),
                "drive-removable-media-symbolic",
                mount.root(),
            );
            button.set_hexpand(true);
            row.append(&button);
            if mount.can_unmount() || mount.can_eject() {
                let eject = icon_button(
                    "media-eject-symbolic",
                    &if mount.can_eject() {
                        tr("Eject")
                    } else {
                        tr("Unmount")
                    },
                );
                eject.add_css_class("flat");
                let weak = self.weak.clone();
                eject.connect_clicked(move |_| {
                    let weak = weak.clone();
                    let mount = mount.clone();
                    glib::spawn_future_local(async move {
                        let Some(state) = weak.upgrade() else {
                            return;
                        };
                        let operation = gtk::MountOperation::new(state.window.upgrade().as_ref());
                        let result = if mount.can_eject() {
                            mount
                                .eject_with_operation_future(
                                    gio::MountUnmountFlags::NONE,
                                    Some(&operation),
                                )
                                .await
                        } else {
                            mount
                                .unmount_with_operation_future(
                                    gio::MountUnmountFlags::NONE,
                                    Some(&operation),
                                )
                                .await
                        };
                        if let Err(error) = result {
                            state.toast(&error.to_string());
                        } else if state.current().equal(&mount.root())
                            || state.current().has_prefix(&mount.root())
                        {
                            state.navigate(gio::File::for_path(glib::home_dir()));
                        }
                    });
                });
                row.append(&eject);
            }
            self.devices.append(&row);
        }
        for volume in volumes {
            let button = place(&volume.name(), "drive-removable-media-symbolic");
            let weak = self.weak.clone();
            button.connect_clicked(move |_| {
                let weak = weak.clone();
                let volume = volume.clone();
                glib::spawn_future_local(async move {
                    let Some(state) = weak.upgrade() else {
                        return;
                    };
                    let operation = gtk::MountOperation::new(state.window.upgrade().as_ref());
                    if let Err(error) = volume
                        .mount_future(gio::MountMountFlags::NONE, Some(&operation))
                        .await
                    {
                        state.toast(&error.to_string());
                    } else if let Some(mount) = volume.get_mount() {
                        state.navigate(mount.root());
                    }
                });
            });
            self.devices.append(&button);
        }
        self.highlight_current_place(&self.current());
    }

    pub(super) fn in_trash(&self) -> bool {
        self.current().uri().starts_with("trash:")
    }

    pub(super) fn restore(&self, entry: &Entry) {
        let Some(path) = entry.info.attribute_byte_string("trash::orig-path") else {
            self.toast(&tr("The original location is unavailable."));
            return;
        };
        let movement = Move {
            from: entry.file.clone(),
            to: gio::File::for_path(path),
        };
        self.enqueue(Job::Restore(Change {
            movement,
            from_position: None,
            to_position: None,
            visual: None,
        }));
    }

    pub(super) fn confirm_empty_trash(&self) {
        let window = self.window.upgrade();
        let dialog = adw::MessageDialog::new(
            window.as_ref(),
            Some(&tr("Empty Trash?")),
            Some(&tr("All items in the Trash will be permanently deleted.")),
        );
        dialog.add_response("cancel", &tr("Cancel"));
        dialog.add_response("empty", &tr("Empty Trash"));
        dialog.set_close_response("cancel");
        dialog.set_default_response(Some("cancel"));
        dialog.set_response_appearance("empty", adw::ResponseAppearance::Destructive);
        let weak = self.weak.clone();
        dialog.connect_response(Some("empty"), move |_, _| {
            if let Some(state) = weak.upgrade() {
                state.enqueue(Job::EmptyTrash);
            }
        });
        dialog.present();
    }
}

pub fn bookmark_monitor() -> Option<gio::FileMonitor> {
    bookmarks_file()
        .monitor_file(gio::FileMonitorFlags::WATCH_MOVES, gio::Cancellable::NONE)
        .ok()
}

pub(super) async fn has_bookmark(folder: &gio::File) -> bool {
    let Ok((bytes, _)) = bookmarks_file().load_contents_future().await else {
        return false;
    };
    let Ok(text) = std::str::from_utf8(&bytes) else {
        return false;
    };
    parse_bookmarks(text).any(|bookmark| gio::File::for_uri(&bookmark.url).equal(folder))
}
