use crate::files::Entry;
use gtk::{gio, glib, prelude::*};
use std::cell::OnceCell;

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
