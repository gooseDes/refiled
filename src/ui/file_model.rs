use crate::files::Entry;
use gtk::{gio, glib, prelude::*};
use std::{cell::OnceCell, ops::Range};

pub(super) fn same_metadata(old: &Entry, new: &Entry) -> bool {
    old.is_hidden() == new.is_hidden()
        && old.name() == new.name()
        && old.info.boolean("standard::is-symlink") == new.info.boolean("standard::is-symlink")
        && old.info.attribute_byte_string("trash::orig-path")
            == new.info.attribute_byte_string("trash::orig-path")
        && !super::preview::source_changed(old, new)
}

struct Row {
    entry: Entry,
    object: OnceCell<glib::BoxedAnyObject>,
}

impl From<Entry> for Row {
    fn from(entry: Entry) -> Self {
        Self {
            entry,
            object: OnceCell::new(),
        }
    }
}

mod imp {
    use super::Row;
    use gtk::{gio, glib, prelude::*, subclass::prelude::*};
    use std::cell::RefCell;

    #[derive(Default)]
    pub struct FileModel {
        pub(super) rows: RefCell<Vec<Row>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for FileModel {
        const NAME: &'static str = "RefiledFileModel";
        type Type = super::FileModel;
        type Interfaces = (gio::ListModel,);
    }

    impl ObjectImpl for FileModel {}

    impl gio::subclass::prelude::ListModelImpl for FileModel {
        fn item_type(&self) -> glib::Type {
            glib::BoxedAnyObject::static_type()
        }

        fn n_items(&self) -> u32 {
            self.rows.borrow().len() as u32
        }

        fn item(&self, position: u32) -> Option<glib::Object> {
            let rows = self.rows.borrow();
            let row = rows.get(position as usize)?;
            // Only rows requested by GTK need a GObject wrapper.
            Some(
                row.object
                    .get_or_init(|| glib::BoxedAnyObject::new(row.entry.clone()))
                    .clone()
                    .upcast(),
            )
        }
    }
}

glib::wrapper! {
    pub struct FileModel(ObjectSubclass<imp::FileModel>) @implements gio::ListModel;
}

impl FileModel {
    pub(super) fn new() -> Self {
        glib::Object::new()
    }

    pub(super) fn entry(&self, position: u32) -> Option<Entry> {
        use glib::subclass::prelude::ObjectSubclassIsExt;
        self.imp()
            .rows
            .borrow()
            .get(position as usize)
            .map(|row| row.entry.clone())
    }

    pub(super) fn append(&self, entries: Vec<Entry>) {
        use glib::subclass::prelude::ObjectSubclassIsExt;
        if entries.is_empty() {
            return;
        }
        let added = entries.len() as u32;
        let mut rows = self.imp().rows.borrow_mut();
        let position = rows.len() as u32;
        rows.extend(entries.into_iter().map(Row::from));
        drop(rows);
        self.items_changed(position, 0, added);
    }

    pub(super) fn replace(&self, entries: Vec<Entry>) {
        use glib::subclass::prelude::ObjectSubclassIsExt;
        let added = entries.len() as u32;
        let removed = self
            .imp()
            .rows
            .replace(entries.into_iter().map(Row::from).collect())
            .len() as u32;
        if removed != 0 || added != 0 {
            self.items_changed(0, removed, added);
        }
    }

    /// Keep GTK's scroll anchor and focus trackers attached to surviving rows.
    pub(super) fn remove_missing(&self, entries: &[Entry]) -> bool {
        use glib::subclass::prelude::ObjectSubclassIsExt;
        let rows = &self.imp().rows;
        let before = rows.borrow();
        if entries.is_empty() || entries.len() >= before.len() {
            return false;
        }

        let mut ranges: Vec<Range<usize>> = Vec::new();
        let mut retained = entries.iter().peekable();
        for (index, row) in before.iter().enumerate() {
            if let Some(entry) = retained.peek()
                && row.entry.file.equal(&entry.file)
            {
                if !same_metadata(&row.entry, entry) {
                    return false;
                }
                retained.next();
            } else if let Some(last) = ranges.last_mut().filter(|last| last.end == index) {
                last.end += 1;
            } else {
                ranges.push(index..index + 1);
            }
        }
        if retained.peek().is_some() {
            return false;
        }
        drop(before);

        if ranges.len() <= 32 {
            for range in ranges.into_iter().rev() {
                let start = range.start as u32;
                let count = range.len() as u32;
                rows.borrow_mut().drain(range);
                self.items_changed(start, count, 0);
            }
        } else {
            // Keep surviving objects while sending a single notification for heavily fragmented deletions.
            let start = ranges.first().unwrap().start;
            let end = ranges.last().unwrap().end;
            let removed: usize = ranges.iter().map(Range::len).sum();
            let mut ranges = ranges.into_iter().peekable();
            let mut index = 0;
            rows.borrow_mut().retain(|_| {
                if ranges.peek().is_some_and(|range| range.end == index) {
                    ranges.next();
                }
                let keep = !ranges.peek().is_some_and(|range| range.contains(&index));
                index += 1;
                keep
            });
            self.items_changed(
                start as u32,
                (end - start) as u32,
                (end - start - removed) as u32,
            );
        }
        true
    }

    pub(super) fn update_slots(&self, entries: Vec<Entry>) {
        use glib::subclass::prelude::ObjectSubclassIsExt;
        let mut rows = self.imp().rows.borrow_mut();
        let before = rows.len();
        let after = entries.len();
        let shared = before.min(after);
        let mut entries = entries.into_iter();
        for (row, entry) in rows[..shared].iter_mut().zip(&mut entries) {
            if let Some(object) = row.object.get() {
                object.replace(entry.clone());
            }
            row.entry = entry;
        }
        rows.truncate(shared);
        rows.extend(entries.map(Row::from));
        drop(rows);
        if before != after {
            self.items_changed(
                shared as u32,
                (before - shared) as u32,
                (after - shared) as u32,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deleting_rows_preserves_surviving_objects() {
        let entries: Vec<_> = (0..80)
            .map(|i| {
                let name = format!("file-{i}");
                let info = gio::FileInfo::new();
                info.set_display_name(&name);
                info.set_is_hidden(false);
                info.set_size(0);
                info.set_file_type(gio::FileType::Regular);
                Entry {
                    file: gio::File::for_path(format!("/{name}")),
                    info,
                }
            })
            .collect();
        for stride in [2, 25] {
            let model = FileModel::new();
            model.replace(entries.clone());
            let kept: Vec<_> = (0..entries.len()).filter(|i| i % stride != 0).collect();
            let objects: Vec<_> = kept
                .iter()
                .map(|&i| model.item(i as u32).unwrap())
                .collect();
            let remaining: Vec<_> = kept.iter().map(|&i| entries[i].clone()).collect();
            assert!(model.remove_missing(&remaining));
            assert_eq!(model.n_items(), remaining.len() as u32);
            for (index, object) in objects.into_iter().enumerate() {
                assert_eq!(model.item(index as u32), Some(object));
            }
        }
    }

    #[test]
    fn materialized_rows_keep_their_identity_when_more_results_arrive() {
        let model = FileModel::new();
        let item = || Entry {
            file: gio::File::for_path("/example"),
            info: gio::FileInfo::new(),
        };
        model.append(vec![item()]);
        let original = model.item(0).unwrap();
        model.append(vec![item()]);
        assert_eq!(model.n_items(), 2);
        assert_eq!(model.item(0), Some(original.clone()));
        model.update_slots(vec![Entry {
            file: gio::File::for_path("/updated"),
            info: gio::FileInfo::new(),
        }]);
        assert_eq!(model.item(0), Some(original.clone()));
        assert_eq!(
            model.entry(0).unwrap().file.path().unwrap().to_str(),
            Some("/updated")
        );
        model.replace(vec![item()]);
        assert_eq!(model.n_items(), 1);
        assert_ne!(model.item(0), Some(original));
    }
}
