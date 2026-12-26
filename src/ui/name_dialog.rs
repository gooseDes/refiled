use super::Window;
use adw::prelude::*;
use gettextrs::gettext as tr;
use gtk::{gio, glib};

#[derive(Clone)]
enum NameRequest {
    Create { parent: gio::File, folder: bool },
    Rename { file: gio::File, folder: bool },
}

impl Window {
    pub(super) fn new_item(&self, folder: bool) {
        if !self.in_trash() && !self.in_archive() {
            self.name_dialog(NameRequest::Create {
                parent: self.current(),
                folder,
            });
        }
    }

    pub(super) fn rename_item(&self, file: gio::File) {
        if !file.uri().starts_with("trash:") && !self.archive_contains(&file) {
            let folder = self
                .entries
                .borrow()
                .iter()
                .any(|entry| entry.file.equal(&file) && entry.is_folder());
            self.name_dialog(NameRequest::Rename { file, folder });
        }
    }

    fn name_dialog(&self, request: NameRequest) {
        let Some(window) = self.window.upgrade() else {
            return;
        };
        if window.visible_dialog().is_some() {
            return;
        }
        let select_stem = matches!(request, NameRequest::Rename { folder: false, .. });
        let (title, field, action, initial) = match &request {
            NameRequest::Create { folder: true, .. } => (
                tr("New Folder"),
                tr("Folder Name"),
                tr("Create"),
                String::new(),
            ),
            NameRequest::Create { folder: false, .. } => {
                (tr("New File"), tr("File Name"), tr("Create"), String::new())
            }
            NameRequest::Rename { file, .. } => (
                tr("Rename"),
                tr("Name"),
                tr("Rename"),
                file.basename()
                    .map_or_else(String::new, |name| name.to_string_lossy().into_owned()),
            ),
        };
        let dialog = adw::Dialog::builder()
            .title(title)
            .content_width(450)
            .content_height(220)
            .build();
        let header = adw::HeaderBar::new();
        header.add_css_class("flat");
        let column = gtk::Box::new(gtk::Orientation::Vertical, 0);
        column.append(&header);
        let body = gtk::Box::new(gtk::Orientation::Vertical, 14);
        body.add_css_class("name-dialog-content");
        let input = adw::EntryRow::builder().title(field).build();
        input.set_text(&initial);
        let list = gtk::ListBox::builder()
            .selection_mode(gtk::SelectionMode::None)
            .css_classes(["boxed-list"])
            .build();
        list.append(&input);
        body.append(&list);
        let error = gtk::Label::builder()
            .wrap(true)
            .xalign(0.0)
            .visible(false)
            .css_classes(["error"])
            .build();
        body.append(&error);
        let submit = gtk::Button::builder()
            .label(action)
            .halign(gtk::Align::Center)
            .sensitive(false)
            .css_classes(["suggested-action", "pill", "name-dialog-submit"])
            .build();
        body.append(&submit);
        column.append(&body);
        dialog.set_child(Some(&column));
        dialog.set_default_widget(Some(&submit));

        let button = submit.downgrade();
        let error_label = error.downgrade();
        let original = initial.clone();
        input.connect_changed(move |input| {
            let name = input.text();
            if let Some(button) = button.upgrade() {
                button.set_sensitive(valid_name(&name) && name != original);
            }
            if let Some(label) = error_label.upgrade() {
                label.set_visible(false);
            }
        });
        let button = submit.downgrade();
        input.connect_entry_activated(move |_| {
            if let Some(button) = button.upgrade().filter(gtk::Button::is_sensitive) {
                button.emit_clicked();
            }
        });

        let weak = self.weak.clone();
        let dialog_handle = dialog.downgrade();
        let input_handle = input.downgrade();
        submit.connect_clicked(move |submit| {
            let (Some(dialog), Some(input), Some(state)) = (
                dialog_handle.upgrade(),
                input_handle.upgrade(),
                weak.upgrade(),
            ) else {
                return;
            };
            let name = input.text();
            if !valid_name(&name) {
                return;
            }
            submit.set_sensitive(false);
            input.set_editable(false);
            dialog.set_can_close(false);
            let submit = submit.clone();
            let error = error.clone();
            let request = request.clone();
            glib::spawn_future_local(async move {
                let result = match request {
                    NameRequest::Create { parent, folder } => {
                        create(&parent.child(name.as_str()), folder).await
                    }
                    NameRequest::Rename { file, .. } => {
                        let position = state.stored_position(&file);
                        match file
                            .set_display_name_future(&name, glib::Priority::DEFAULT)
                            .await
                        {
                            Ok(renamed) => {
                                state.record_rename(file, renamed, position);
                                Ok(())
                            }
                            Err(error) => Err(error),
                        }
                    }
                };
                match result {
                    Ok(()) => {
                        dialog.force_close();
                        state.load(false);
                    }
                    Err(failure) => {
                        error.set_label(&failure.to_string());
                        error.set_visible(true);
                        dialog.set_can_close(true);
                        input.set_editable(true);
                        submit.set_sensitive(true);
                        input.grab_focus();
                    }
                }
            });
        });
        dialog.present(Some(&window));
        input.grab_focus();
        if !initial.is_empty() {
            // Select the stem for files; keep the extension if only the name is replaced.
            let end = initial
                .rfind('.')
                .filter(|index| select_stem && *index > 0)
                .map_or(initial.chars().count(), |index| {
                    initial[..index].chars().count()
                });
            input.select_region(0, end as i32);
        }
    }
}

pub(super) fn valid_name(name: &str) -> bool {
    !name.is_empty() && !matches!(name, "." | "..") && !name.contains('/')
}

async fn create(file: &gio::File, folder: bool) -> Result<(), glib::Error> {
    if folder {
        file.make_directory_future(glib::Priority::DEFAULT).await
    } else {
        file.create_future(gio::FileCreateFlags::NONE, glib::Priority::DEFAULT)
            .await?
            .close_future(glib::Priority::DEFAULT)
            .await
    }
}
