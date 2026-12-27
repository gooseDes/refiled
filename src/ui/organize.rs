use super::{Window, tools};
use crate::files::Entry;
use adw::prelude::*;
use gettextrs::gettext as tr;
use gtk::{gio, glib};
use std::{
    collections::{BTreeMap, HashMap},
    fs,
    io::Read,
    path::PathBuf,
};

const TAGS: [&str; 5] = ["tag-red", "tag-gold", "tag-green", "tag-blue", "tag-purple"];

pub(super) fn mark(widget: &impl IsA<gtk::Widget>, tag: Option<u8>) {
    for (index, css) in TAGS.iter().enumerate() {
        if tag == Some(index as u8) {
            widget.add_css_class(css);
        } else {
            widget.remove_css_class(css);
        }
    }
}

pub(super) fn colors() -> [String; 5] {
    [tr("Red"), tr("Gold"), tr("Green"), tr("Blue"), tr("Purple")]
}

fn category(entry: &Entry, field: &str, tag: Option<u8>) -> String {
    if field == "tag" {
        return tag
            .and_then(|n| colors().get(n as usize).cloned())
            .unwrap_or_else(|| tr("Untagged"));
    }
    if field == "date" {
        return entry
            .info
            .modification_date_time()
            .and_then(|d| d.to_local().ok())
            .and_then(|d| d.format("%Y-%m-%d").ok())
            .map(|s| s.to_string())
            .unwrap_or_else(|| tr("Unknown date"));
    }
    if entry.is_folder() {
        return tr("Folders");
    }
    if field == "size" {
        return match entry.info.size() {
            ..=999_999 => tr("Under 1 MB"),
            1_000_000..=99_999_999 => tr("1 – 100 MB"),
            100_000_000..=999_999_999 => tr("100 MB – 1 GB"),
            _ => tr("1 GB and larger"),
        };
    }
    entry
        .content_type()
        .map(|m| gio::content_type_get_description(&m).to_string())
        .unwrap_or_else(|| tr("Other"))
}

impl Window {
    pub(super) fn set_tag(&self, files: &[gio::File], tag: Option<u8>) {
        for file in files {
            if let Some(tag) = tag {
                self.data
                    .borrow_mut()
                    .tags
                    .insert(file.uri().to_string(), tag);
            } else {
                self.data.borrow_mut().tags.remove(file.uri().as_str());
            }
        }
        self.schedule_data_save();
        self.refresh_tags();
    }

    pub(super) fn refresh_tags(&self) {
        let data = self.data.borrow();
        for icons in [&self.list_icons, &self.grid_icons] {
            for (uri, bound) in icons.borrow().iter() {
                if let Some(row) = bound.image.upgrade().and_then(|image| image.parent()) {
                    mark(&row, data.tags.get(uri).copied());
                }
            }
        }
        drop(data);
        self.draw_canvas();
    }

    pub(super) fn groups(&self, field: &str) {
        let Some(parent) = self.window.upgrade() else {
            return;
        };
        let (dialog, body, _) = tools::sheet(&tr("File groups"));
        let mut groups = BTreeMap::<String, Vec<gio::File>>::new();
        let data = self.data.borrow();
        for entry in self
            .entries
            .borrow()
            .iter()
            .filter(|e| self.show_hidden.get() || !e.is_hidden())
        {
            let key = category(entry, field, data.tags.get(entry.uri().as_str()).copied());
            groups.entry(key).or_default().push(entry.file.clone());
        }
        if groups.is_empty() {
            body.append(&super::views::status(
                &tr("Folder is empty"),
                "folder-symbolic",
            ));
        }
        let list = tools::list();
        for (label, files) in groups {
            let row = adw::ExpanderRow::builder()
                .use_markup(false)
                .title(label)
                .subtitle(format!("{} {}", files.len(), tr("items")))
                .build();
            let select = gtk::Button::builder()
                .label(tr("Select"))
                .valign(gtk::Align::Center)
                .build();
            let weak = self.weak.clone();
            let popup = dialog.downgrade();
            let files = std::rc::Rc::new(files);
            let members = files.clone();
            let populated = std::cell::Cell::new(false);
            row.connect_expanded_notify(move |row| {
                if !row.is_expanded() || populated.replace(true) {
                    return;
                }
                for file in members.iter().take(100) {
                    let item = tools::file_row(file);
                    item.set_subtitle("");
                    row.add_row(&item);
                }
                if members.len() > 100 {
                    row.add_row(
                        &adw::ActionRow::builder()
                            .title(tr("Showing the first 100 items"))
                            .build(),
                    );
                }
            });
            select.connect_clicked(move |_| {
                if let Some(dialog) = popup.upgrade() {
                    dialog.close();
                }
                if let Some(state) = weak.upgrade() {
                    state.reveal_selection(&files);
                }
            });
            row.add_suffix(&select);
            list.append(&row);
        }
        body.append(&list);
        dialog.present(Some(&parent));
    }

    pub(super) fn duplicates(&self) {
        let Some(parent) = self.window.upgrade() else {
            return;
        };
        let root = self.current();
        let Some(path) = root
            .path()
            .filter(|_| !self.in_archive() && !self.uses_remote_storage(&root))
        else {
            self.toast(&tr("Open a local folder first."));
            return;
        };
        let (dialog, body, _) = tools::sheet(&tr("Duplicate files"));
        let message = gtk::Label::new(Some(&tr("Comparing file contents…")));
        body.append(&message);
        let spinner = gtk::Spinner::builder().spinning(true).build();
        body.append(&spinner);
        let cancel = gio::Cancellable::new();
        let stop = cancel.clone();
        let hidden = self.show_hidden.get();
        let weak = self.weak.clone();
        let popup = dialog.downgrade();
        let task = glib::spawn_future_local(async move {
            let result = gio::spawn_blocking(move || find_duplicates(path, hidden, stop)).await;
            spinner.set_visible(false);
            let Ok((groups, skipped)) = result else {
                message.set_label(&tr("Comparison failed"));
                return;
            };
            message.set_label(&format!(
                "{} {} · {} {}",
                groups.len(),
                tr("groups"),
                skipped,
                tr("skipped")
            ));
            if groups.len() > 200 {
                body.append(&gtk::Label::new(Some(&tr("Showing the first 200 groups."))));
            }
            for group in groups.into_iter().take(200) {
                let list = tools::list();
                let count = group.len();
                for path in group.into_iter().take(100) {
                    let file = gio::File::for_path(path);
                    let row = tools::file_row(&file);
                    row.set_activatable(true);
                    let weak = weak.clone();
                    let popup = popup.clone();
                    row.connect_activated(move |_| {
                        if let Some(dialog) = popup.upgrade() {
                            dialog.close();
                        }
                        if let Some(state) = weak.upgrade() {
                            state.select_items(vec![file.clone()]);
                        }
                    });
                    list.append(&row);
                }
                if count > 100 {
                    list.append(
                        &adw::ActionRow::builder()
                            .title(tr("Showing the first 100 items"))
                            .build(),
                    );
                }
                body.append(&list);
                glib::timeout_future(std::time::Duration::from_millis(1)).await;
            }
        });
        dialog.connect_closed(move |_| {
            cancel.cancel();
            task.abort();
        });
        dialog.present(Some(&parent));
    }
}

fn find_duplicates(
    root: PathBuf,
    hidden: bool,
    cancel: gio::Cancellable,
) -> (Vec<Vec<PathBuf>>, usize) {
    use std::os::unix::fs::MetadataExt;
    let device = fs::metadata(&root).map(|m| m.dev()).ok();
    let mut pending = vec![root];
    let mut sizes = HashMap::<u64, Vec<PathBuf>>::new();
    let mut skipped = 0;
    while let Some(path) = pending.pop() {
        let Ok(entries) = fs::read_dir(path) else {
            skipped += 1;
            continue;
        };
        for item in entries.flatten() {
            if cancel.is_cancelled() {
                return (vec![], skipped);
            }
            if !hidden && item.file_name().as_encoded_bytes().starts_with(b".") {
                continue;
            }
            let Ok(meta) = item.metadata() else {
                skipped += 1;
                continue;
            };
            if Some(meta.dev()) != device || meta.is_symlink() {
                continue;
            }
            if meta.is_dir() {
                pending.push(item.path());
            } else if meta.is_file() {
                sizes.entry(meta.len()).or_default().push(item.path());
            }
        }
    }
    let mut groups = Vec::new();
    let mut buffer = vec![0; 128 * 1024];
    for paths in sizes.into_values().filter(|v| v.len() > 1) {
        let mut hashes = HashMap::<String, Vec<PathBuf>>::new();
        for path in paths {
            let Ok(mut file) = fs::File::open(&path) else {
                skipped += 1;
                continue;
            };
            let mut hash = glib::Checksum::new(glib::ChecksumType::Sha256).unwrap();
            loop {
                if cancel.is_cancelled() {
                    return (vec![], skipped);
                }
                match file.read(&mut buffer) {
                    Ok(0) => {
                        hashes
                            .entry(hash.string().unwrap().to_string())
                            .or_default()
                            .push(path);
                        break;
                    }
                    Ok(n) => hash.update(&buffer[..n]),
                    Err(_) => {
                        skipped += 1;
                        break;
                    }
                }
            }
        }
        groups.extend(hashes.into_values().filter(|g| g.len() > 1));
    }
    groups.sort_by_key(|g| std::cmp::Reverse(g.len()));
    (groups, skipped)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn compare_contents_and_ignore_links() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::create_dir(root.join("sub")).unwrap();
        for (path, bytes) in [("a", "ab"), ("b", "ac"), ("sub/c", "ab"), (".hidden", "ab")] {
            fs::write(root.join(path), bytes).unwrap();
        }
        std::os::unix::fs::symlink(root, root.join("loop")).unwrap();
        let (groups, errors) = find_duplicates(root.to_owned(), false, gio::Cancellable::new());
        assert_eq!(errors, 0);
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].len(), 2);
    }
}
