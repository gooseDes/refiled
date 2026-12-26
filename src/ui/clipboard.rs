use super::{Window, operations::Job, views};
use crate::files::Entry;
use gettextrs::gettext as tr;
use gtk::{gdk, gio, glib, prelude::*};
use std::{cell::RefCell, collections::HashSet};

const GNOME_FILES: &str = "x-special/gnome-copied-files";
const URI_LIST: &str = "text/uri-list";

#[derive(Default)]
pub(super) struct FileClipboard {
    pub owned: RefCell<Option<gdk::ContentProvider>>,
    cut: RefCell<HashSet<String>>,
}

impl FileClipboard {
    pub fn is_cut(&self, uri: &str) -> bool {
        self.cut.borrow().contains(uri)
    }
}

impl Window {
    pub(super) fn setup_file_clipboard(&self) {
        let Some(window) = self.window.upgrade() else {
            return;
        };
        let weak = self.weak.clone();
        window.clipboard().connect_changed(move |clipboard| {
            if let Some(state) = weak.upgrade()
                && clipboard.content().as_ref() != state.file_clipboard.owned.borrow().as_ref()
            {
                state.file_clipboard.owned.take();
                state.file_clipboard.cut.borrow_mut().clear();
                state.refresh_cut_marks();
            }
        });
    }

    pub(super) fn update_cut_location(&self, from: &gio::File, to: &gio::File) {
        let mut cut = self.file_clipboard.cut.borrow_mut();
        if !cut.remove(from.uri().as_str()) {
            return;
        }
        cut.insert(to.uri().to_string());
        let files = cut.iter().map(|uri| gio::File::for_uri(uri)).collect();
        drop(cut);
        self.put_on_clipboard(files, true);
    }

    pub(super) fn selected_files(&self, canvas: bool) -> Vec<gio::File> {
        if canvas {
            self.canvas
                .selected
                .borrow()
                .iter()
                .filter_map(|uri| self.canvas.entry(uri))
                .map(|entry| entry.file)
                .collect()
        } else {
            let selected = self.selection.selection();
            (0..selected.size())
                .filter_map(|index| self.store.entry(selected.nth(index as u32)))
                .map(|entry| entry.file)
                .collect()
        }
    }

    pub(super) fn context_files(&self, entry: &Entry, canvas: bool) -> Vec<gio::File> {
        if self.search.scope.get().is_some() {
            return vec![entry.file.clone()];
        }
        let selected = self.selected_files(canvas);
        if selected.iter().any(|file| file.equal(&entry.file)) {
            selected
        } else {
            vec![entry.file.clone()]
        }
    }

    pub(super) fn put_on_clipboard(&self, files: Vec<gio::File>, cut: bool) {
        if files.is_empty() || (cut && files.iter().any(|file| file.uri().starts_with("trash:"))) {
            return;
        }
        if cut && files.iter().any(|file| self.archive_contains(file)) {
            self.toast(&tr("Copy files out of the archive before making changes."));
            return;
        }
        if let Some(file) = files.iter().find(|file| self.archive_contains(file)) {
            self.enqueue(Job::Archive {
                file: file.clone(),
                password: None,
                action: super::archive::Action::Copy { files },
            });
            return;
        }
        let Some(window) = self.window.upgrade() else {
            return;
        };
        let locations: Vec<_> = files.iter().map(gio::File::uri).collect();
        let uris = locations.join("\r\n") + "\r\n";
        let native = format!(
            "{}\n{}\n",
            if cut { "cut" } else { "copy" },
            locations.join("\n")
        );
        let provider = gdk::ContentProvider::new_union(&[
            gdk::ContentProvider::for_bytes(
                GNOME_FILES,
                &glib::Bytes::from_owned(native.into_bytes()),
            ),
            gdk::ContentProvider::for_bytes(URI_LIST, &glib::Bytes::from_owned(uris.into_bytes())),
            gdk::ContentProvider::for_value(&gdk::FileList::from_array(&files).to_value()),
        ]);
        self.file_clipboard.owned.replace(Some(provider.clone()));
        if let Err(error) = window.clipboard().set_content(Some(&provider)) {
            self.file_clipboard.owned.take();
            self.file_clipboard.cut.borrow_mut().clear();
            self.toast(&error.to_string());
        } else {
            self.file_clipboard.cut.replace(if cut {
                locations.into_iter().map(|uri| uri.to_string()).collect()
            } else {
                HashSet::new()
            });
        }
        self.refresh_cut_marks();
    }

    pub(super) fn can_paste_files(&self) -> bool {
        if self.in_trash() || self.in_archive() {
            return false;
        }
        self.window.upgrade().is_some_and(|window| {
            let formats = window.clipboard().formats();
            formats.contain_mime_type(GNOME_FILES)
                || formats.contain_mime_type(URI_LIST)
                || formats.contains_type(gdk::FileList::static_type())
        })
    }

    pub(super) fn paste_files(&self) {
        if !self.can_paste_files() {
            return;
        }
        let Some(window) = self.window.upgrade() else {
            return;
        };
        let clipboard = window.clipboard();
        let destination = self.current();
        let owner = clipboard.content();
        let weak = self.weak.clone();
        glib::spawn_future_local(async move {
            let result = read_files(&clipboard).await;
            let Some(state) = weak.upgrade() else {
                return;
            };
            match result {
                Ok((files, cut)) if !files.is_empty() => state.enqueue(Job::Paste {
                    files,
                    cut,
                    destination,
                    owner,
                }),
                Ok(_) => {}
                Err(error) => {
                    state.toast(&format!("{}: {error}", tr("Could not read the clipboard")))
                }
            }
        });
    }

    pub(super) fn finish_cut(&self, owner: Option<gdk::ContentProvider>, moved: &[gio::File]) {
        let Some(window) = self.window.upgrade() else {
            return;
        };
        let clipboard = window.clipboard();
        if owner.is_none() || clipboard.content() != owner {
            return;
        }
        let mut cut = self.file_clipboard.cut.borrow_mut();
        for file in moved {
            cut.remove(file.uri().as_str());
        }
        let remaining: Vec<_> = cut.iter().map(|uri| gio::File::for_uri(uri)).collect();
        drop(cut);
        if remaining.is_empty() {
            self.file_clipboard.owned.take();
            let _ = clipboard.set_content(gdk::ContentProvider::NONE);
            self.refresh_cut_marks();
        } else {
            self.put_on_clipboard(remaining, true);
        }
    }

    pub(super) fn refresh_cut_marks(&self) {
        self.canvas.mark_cut(&self.file_clipboard);
        self.canvas.draw(&self.layout.borrow(), &self.weak);
        for (grid, map) in [(false, &self.list_icons), (true, &self.grid_icons)] {
            for (uri, cell) in map.borrow().iter() {
                if let (Some(item), Some(icon)) = (cell.item.upgrade(), cell.image.upgrade()) {
                    views::refresh_cut_icon(
                        grid,
                        &item,
                        &icon,
                        self.file_clipboard.is_cut(uri),
                        self.weak.clone(),
                    );
                }
            }
        }
    }
}

async fn read_files(clipboard: &gdk::Clipboard) -> Result<(Vec<gio::File>, bool), glib::Error> {
    let formats = clipboard.formats();
    if !formats.contain_mime_type(GNOME_FILES) && !formats.contain_mime_type(URI_LIST) {
        let value = clipboard
            .read_value_future(gdk::FileList::static_type(), glib::Priority::DEFAULT)
            .await?;
        return value
            .get::<gdk::FileList>()
            .map(|list| (list.files(), false))
            .map_err(|error| glib::Error::new(gio::IOErrorEnum::InvalidData, &error.to_string()));
    }
    let (stream, mime) = clipboard
        .read_future(&[GNOME_FILES, URI_LIST], glib::Priority::DEFAULT)
        .await?;
    let mut bytes = Vec::new();
    loop {
        let chunk = stream
            .read_bytes_future(65536, glib::Priority::DEFAULT)
            .await?;
        if chunk.is_empty() {
            break;
        }
        bytes.extend_from_slice(chunk.as_ref());
        if bytes.len() > 16 * 1024 * 1024 {
            return Err(glib::Error::new(
                gio::IOErrorEnum::InvalidData,
                &tr("The file list is too large."),
            ));
        }
    }
    let contents = std::str::from_utf8(&bytes)
        .map_err(|error| glib::Error::new(gio::IOErrorEnum::InvalidData, &error.to_string()))?;
    let mut lines = contents.lines();
    let cut = mime == GNOME_FILES && lines.next() == Some("cut");
    let mut seen = HashSet::new();
    Ok((
        lines
            .filter(|line| glib::Uri::parse_scheme(line).is_some() && seen.insert(*line))
            .map(gio::File::for_uri)
            .collect(),
        cut,
    ))
}
