use super::{
    Window,
    name_dialog::valid_name,
    operations::{Change, Job},
};
use crate::files::Move;
use adw::prelude::*;
use gettextrs::gettext as tr;
use gtk::{gio, glib};
use std::{
    collections::{HashMap, HashSet},
    ffi::OsString,
    fs,
    path::Path,
    rc::Rc,
};

struct Item {
    file: gio::File,
    name: String,
    directory: bool,
}

enum Rule<'a> {
    Replace { find: &'a str, replacement: &'a str },
    Number { prefix: &'a str, start: usize },
}

impl Rule<'_> {
    fn name(&self, item: &Item, index: usize, digits: usize) -> String {
        match self {
            Self::Replace { find, replacement } if !find.is_empty() => {
                item.name.replace(find, replacement)
            }
            Self::Replace { .. } => item.name.clone(),
            Self::Number { prefix, start } => {
                let number = start + index;
                let extension = (!item.directory)
                    .then(|| {
                        Path::new(&item.name)
                            .extension()
                            .and_then(|value| value.to_str())
                    })
                    .flatten()
                    .filter(|value| !value.is_empty());
                let mut name = format!("{prefix}{number:0digits$}");
                if let Some(extension) = extension {
                    name.push('.');
                    name.push_str(extension);
                }
                name
            }
        }
    }
}

fn conflicts(
    names: &[String],
    items: &[Item],
    existing: &HashMap<OsString, bool>,
) -> Option<String> {
    let mut seen = HashSet::new();
    for (name, item) in names.iter().zip(items) {
        if !valid_name(name) || name.contains('\0') {
            return Some(tr("Enter valid names for all selected items."));
        }
        if !seen.insert(name)
            || (name != &item.name && existing.contains_key(&OsString::from(name)))
        {
            return Some(format!("{} {name}", tr("Name already in use")));
        }
    }
    None
}

impl Window {
    pub(super) fn batch_rename_parent(&self, files: &[gio::File]) -> Option<gio::File> {
        let parent = files.first()?.parent()?;
        (files.len() > 1
            && parent.is_native()
            && files.iter().all(|file| {
                !self.archive_contains(file)
                    && file.parent().is_some_and(|folder| folder.equal(&parent))
            }))
        .then_some(parent)
    }

    pub(super) fn batch_rename_dialog(&self, files: Vec<gio::File>) {
        let Some(parent) = self.batch_rename_parent(&files) else {
            self.toast(&tr("Select items from the same local folder."));
            return;
        };
        let path = parent.path().expect("native folder");
        let weak = self.weak.clone();
        glib::spawn_future_local(async move {
            let snapshot = gio::spawn_blocking(move || {
                fs::read_dir(path)?
                    .map(|entry| {
                        let entry = entry?;
                        Ok((entry.file_name(), entry.file_type()?.is_dir()))
                    })
                    .collect::<std::io::Result<HashMap<_, _>>>()
            })
            .await;
            let Some(state) = weak.upgrade() else { return };
            let Ok(Ok(snapshot)) = snapshot else {
                state.toast(&tr("Could not read the folder for the rename preview."));
                return;
            };
            let items = files
                .into_iter()
                .map(|file| {
                    let basename = file.basename()?;
                    let directory = *snapshot.get(basename.as_os_str())?;
                    Some(Item {
                        name: basename.into_os_string().into_string().ok()?,
                        directory,
                        file,
                    })
                })
                .collect::<Option<Vec<_>>>();
            let Some(mut items) = items else {
                state.toast(&tr(
                    "Some selected items are missing or have names that cannot be edited.",
                ));
                return;
            };
            items.sort_by_cached_key(|item| glib::FilenameCollationKey::from(&item.name));
            state.show_batch_rename(parent, items, snapshot);
        });
    }

    fn show_batch_rename(
        &self,
        parent: gio::File,
        items: Vec<Item>,
        snapshot: HashMap<OsString, bool>,
    ) {
        let Some(window) = self.window.upgrade() else {
            return;
        };
        if window.visible_dialog().is_some() {
            return;
        }
        let dialog = adw::Dialog::builder()
            .title(tr("Rename Selected Items"))
            .content_width(620)
            .content_height(510)
            .build();
        let body = gtk::Box::new(gtk::Orientation::Vertical, 0);
        let header = adw::HeaderBar::new();
        let submit = gtk::Button::builder()
            .label(tr("Rename"))
            .css_classes(["suggested-action"])
            .sensitive(false)
            .build();
        header.pack_end(&submit);
        body.append(&header);

        let content = gtk::Box::new(gtk::Orientation::Vertical, 12);
        content.add_css_class("name-dialog-content");
        let fields = gtk::ListBox::builder()
            .selection_mode(gtk::SelectionMode::None)
            .css_classes(["boxed-list"])
            .build();
        let modes = [tr("Find and Replace"), tr("Number Items")];
        let mode = adw::ComboRow::builder()
            .title(tr("Rename Method"))
            .model(&gtk::StringList::new(&[&modes[0], &modes[1]]))
            .build();
        let find = adw::EntryRow::builder().title(tr("Find")).build();
        let replace = adw::EntryRow::builder().title(tr("Replace With")).build();
        let prefix = adw::EntryRow::builder()
            .title(tr("Name Prefix"))
            .visible(false)
            .build();
        let start = adw::SpinRow::with_range(1.0, 999_999.0, 1.0);
        start.set_title(&tr("Start Number"));
        start.set_numeric(true);
        start.set_visible(false);
        fields.append(&mode);
        fields.append(&find);
        fields.append(&replace);
        fields.append(&prefix);
        fields.append(&start);
        content.append(&fields);

        let list = gtk::ListBox::builder()
            .selection_mode(gtk::SelectionMode::None)
            .css_classes(["boxed-list"])
            .build();
        let labels: Vec<_> = items
            .iter()
            .map(|item| {
                let row = adw::ActionRow::builder()
                    .title(&item.name)
                    .title_lines(1)
                    .subtitle_lines(1)
                    .use_markup(false)
                    .build();
                list.append(&row);
                row
            })
            .collect();
        let scroll = self.scroller(&list);
        scroll.set_vexpand(true);
        scroll.set_min_content_height(120);
        content.append(&scroll);
        let status = gtk::Label::builder().wrap(true).xalign(0.0).build();
        content.append(&status);
        content.set_vexpand(true);
        body.append(&content);
        dialog.set_child(Some(&body));

        let items = Rc::new(items);
        let plan = Rc::new(std::cell::RefCell::new(Vec::new()));
        let update = {
            let (mode, find, replace, prefix, start, submit, status) = (
                mode.downgrade(),
                find.downgrade(),
                replace.downgrade(),
                prefix.downgrade(),
                start.downgrade(),
                submit.downgrade(),
                status.downgrade(),
            );
            let items = items.clone();
            let plan = plan.clone();
            move || {
                let (
                    Some(mode),
                    Some(find),
                    Some(replace),
                    Some(prefix),
                    Some(start),
                    Some(submit),
                    Some(status),
                ) = (
                    mode.upgrade(),
                    find.upgrade(),
                    replace.upgrade(),
                    prefix.upgrade(),
                    start.upgrade(),
                    submit.upgrade(),
                    status.upgrade(),
                )
                else {
                    return;
                };
                let numbered = mode.selected() == 1;
                find.set_visible(!numbered);
                replace.set_visible(!numbered);
                prefix.set_visible(numbered);
                start.set_visible(numbered);
                let (needle, replacement, name_prefix) =
                    (find.text(), replace.text(), prefix.text());
                let first = start.value() as usize;
                let rule = if numbered {
                    Rule::Number {
                        prefix: &name_prefix,
                        start: first,
                    }
                } else {
                    Rule::Replace {
                        find: &needle,
                        replacement: &replacement,
                    }
                };
                let digits = (first + items.len() - 1).to_string().len();
                let names: Vec<_> = items
                    .iter()
                    .enumerate()
                    .map(|(index, item)| rule.name(item, index, digits))
                    .collect();
                for (row, name) in labels.iter().zip(&names) {
                    row.set_subtitle(name);
                }
                let conflict = conflicts(&names, &items, &snapshot);
                let changed = names
                    .iter()
                    .zip(items.iter())
                    .any(|(name, item)| name != &item.name);
                submit.set_sensitive(changed && conflict.is_none());
                status.set_label(&conflict.unwrap_or_else(|| {
                    if changed {
                        String::new()
                    } else {
                        tr("Edit the rename rule to preview changes.")
                    }
                }));
                status.set_visible(!status.label().is_empty());
                plan.replace(names);
            }
        };
        update();
        let refresh = update.clone();
        mode.connect_selected_notify(move |_| refresh());
        for entry in [&find, &replace, &prefix] {
            let refresh = update.clone();
            entry.connect_changed(move |_| refresh());
        }
        start.connect_value_notify(move |_| update());
        let spin = start.downgrade();
        let weak = self.weak.clone();
        let dialog_ref = dialog.downgrade();
        submit.connect_clicked(move |submit| {
            if let Some(spin) = spin.upgrade() {
                spin.update();
            }
            let (Some(state), Some(dialog)) = (weak.upgrade(), dialog_ref.upgrade()) else {
                return;
            };
            if !submit.is_sensitive() {
                return;
            }
            let changes = items
                .iter()
                .zip(plan.borrow().iter())
                .filter(|(item, name)| item.name != **name)
                .map(|(item, name)| {
                    let position = state.stored_position(&item.file);
                    Change {
                        movement: Move {
                            from: item.file.clone(),
                            to: parent.child(name),
                        },
                        from_position: position,
                        to_position: position,
                        visual: None,
                    }
                })
                .collect();
            dialog.close();
            state.enqueue(Job::RenameBatch(changes));
        });
        dialog.present(Some(&window));
    }
}

pub(super) async fn validate_destinations(
    changes: &[Change],
    cancel: &gio::Cancellable,
) -> Result<(), glib::Error> {
    for change in changes {
        cancel.set_error_if_cancelled()?;
        change
            .movement
            .from
            .query_info_future(
                "standard::type",
                gio::FileQueryInfoFlags::NOFOLLOW_SYMLINKS,
                glib::Priority::DEFAULT,
            )
            .await?;
        let result = change
            .movement
            .to
            .query_info_future(
                "standard::type",
                gio::FileQueryInfoFlags::NOFOLLOW_SYMLINKS,
                glib::Priority::DEFAULT,
            )
            .await;
        match result {
            Err(error) if error.matches(gio::IOErrorEnum::NotFound) => {}
            Err(error) => return Err(error),
            Ok(_) => {
                return Err(glib::Error::new(
                    gio::IOErrorEnum::Exists,
                    &tr("Name already in use"),
                ));
            }
        }
    }
    Ok(())
}
