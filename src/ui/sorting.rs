use super::Window;
use crate::files::{self, SortField, SortOrder};
use adw::prelude::*;
use gettextrs::gettext as tr;
use gtk::{gio, glib};

const FIELDS: [(SortField, &str); 4] = [
    (SortField::Name, "name"),
    (SortField::Modified, "modified"),
    (SortField::Size, "size"),
    (SortField::Type, "type"),
];

fn field_key(field: SortField) -> &'static str {
    FIELDS.iter().find(|(value, _)| *value == field).unwrap().1
}

fn direction_key(descending: bool) -> &'static str {
    if descending {
        "descending"
    } else {
        "ascending"
    }
}

fn item(menu: &gio::Menu, label: &str, action: &str, target: &str) {
    let item = gio::MenuItem::new(Some(label), None);
    item.set_action_and_target_value(Some(action), Some(&target.to_variant()));
    menu.append_item(&item);
}

impl Window {
    pub(super) fn setup_sorting(&self, window: &adw::ApplicationWindow) {
        let menu = gio::Menu::new();
        let fields = gio::Menu::new();
        for ((_, target), label) in
            FIELDS
                .into_iter()
                .zip([tr("Name"), tr("Date Modified"), tr("Size"), tr("File Type")])
        {
            item(&fields, &label, "win.sort-field", target);
        }
        menu.append_section(Some(&tr("Sort by")), &fields);
        let options = gio::Menu::new();
        item(
            &options,
            &tr("Ascending"),
            "win.sort-direction",
            "ascending",
        );
        item(
            &options,
            &tr("Descending"),
            "win.sort-direction",
            "descending",
        );
        options.append(Some(&tr("Folders First")), Some("win.sort-folders-first"));
        menu.append_section(None, &options);
        let groups = gio::Menu::new();
        for (key, label) in [
            ("type", tr("File Type")),
            ("date", tr("Date Modified")),
            ("size", tr("Size")),
            ("tag", tr("Color Tag")),
        ] {
            item(&groups, &label, "win.groups", key);
        }
        menu.append_submenu(Some(&tr("Group By")), &groups);
        let group = gio::SimpleAction::new("groups", Some(glib::VariantTy::STRING));
        let weak = self.weak.clone();
        group.connect_activate(move |_, value| {
            if let (Some(state), Some(key)) = (weak.upgrade(), value.and_then(glib::Variant::str)) {
                state.groups(key);
            }
        });
        window.add_action(&group);
        self.sort_button.set_menu_model(Some(&menu));

        let field = gio::SimpleAction::new_stateful(
            "sort-field",
            Some(glib::VariantTy::STRING),
            &"name".to_variant(),
        );
        let weak = self.weak.clone();
        field.connect_activate(move |_, value| {
            if let (Some(state), Some(key)) = (weak.upgrade(), value.and_then(glib::Variant::str))
                && let Some((field, _)) = FIELDS.iter().find(|(_, target)| *target == key)
            {
                state.set_folder_sort(SortOrder {
                    field: *field,
                    ..state.folder_sort()
                });
            }
        });
        window.add_action(&field);

        let direction = gio::SimpleAction::new_stateful(
            "sort-direction",
            Some(glib::VariantTy::STRING),
            &"ascending".to_variant(),
        );
        let weak = self.weak.clone();
        direction.connect_activate(move |_, value| {
            if let (Some(state), Some(key @ ("ascending" | "descending"))) =
                (weak.upgrade(), value.and_then(glib::Variant::str))
            {
                state.set_folder_sort(SortOrder {
                    descending: key == "descending",
                    ..state.folder_sort()
                });
            }
        });
        window.add_action(&direction);

        let folders =
            gio::SimpleAction::new_stateful("sort-folders-first", None, &true.to_variant());
        let weak = self.weak.clone();
        folders.connect_activate(move |_, _| {
            if let Some(state) = weak.upgrade() {
                let order = state.folder_sort();
                state.set_folder_sort(SortOrder {
                    folders_first: !order.folders_first,
                    ..order
                });
            }
        });
        window.add_action(&folders);

        let update = gio::SimpleAction::new("folder-sort-changed", Some(glib::VariantTy::STRING));
        let weak = self.weak.clone();
        update.connect_activate(move |_, parameter| {
            if let (Some(state), Some(key)) =
                (weak.upgrade(), parameter.and_then(glib::Variant::str))
                && key == state.sort_key(&state.current())
            {
                state.sync_sort_menu();
                state.resort_folder();
            }
        });
        window.add_action(&update);
    }

    fn sort_key(&self, folder: &gio::File) -> String {
        let uri = folder.uri();
        for archive in self.archives.borrow().iter().rev() {
            if folder.equal(&archive.root) || folder.has_prefix(&archive.root) {
                let source = self.sort_key(&archive.source);
                let relative = uri.strip_prefix(archive.root.uri().as_str()).unwrap_or("");
                return format!("archive:{}:{source}{relative}", source.len());
            }
        }
        uri.into()
    }

    pub(super) fn folder_sort(&self) -> SortOrder {
        self.sort_for_folder(&self.current())
    }

    pub(super) fn sort_for_folder(&self, folder: &gio::File) -> SortOrder {
        self.data
            .borrow()
            .folder_sorts
            .get(&self.sort_key(folder))
            .copied()
            .unwrap_or_default()
    }

    fn set_folder_sort(&self, order: SortOrder) {
        if self.folder_sort() == order {
            return;
        }
        let key = self.sort_key(&self.current());
        if order == SortOrder::default() {
            self.data.borrow_mut().folder_sorts.remove(&key);
        } else {
            self.data
                .borrow_mut()
                .folder_sorts
                .insert(key.clone(), order);
        }
        self.schedule_data_save();
        if let Some(app) = self
            .window
            .upgrade()
            .and_then(|window| window.application())
        {
            let key = key.to_variant();
            for window in app
                .windows()
                .into_iter()
                .filter_map(|window| window.downcast::<adw::ApplicationWindow>().ok())
            {
                if let Some(action) = window.lookup_action("folder-sort-changed") {
                    action.activate(Some(&key));
                }
            }
        }
    }

    pub(super) fn sync_sort_menu(&self) {
        let Some(window) = self.window.upgrade() else {
            return;
        };
        let order = self.folder_sort();
        for (name, value) in [
            ("sort-field", field_key(order.field).to_variant()),
            (
                "sort-direction",
                direction_key(order.descending).to_variant(),
            ),
            ("sort-folders-first", order.folders_first.to_variant()),
        ] {
            if let Some(action) = window
                .lookup_action(name)
                .and_downcast::<gio::SimpleAction>()
            {
                action.set_state(&value);
            }
        }
        self.sort_button.set_icon_name(if order.descending {
            "view-sort-descending-symbolic"
        } else {
            "view-sort-ascending-symbolic"
        });
    }

    pub(super) fn cancel_sort(&self) {
        if let Some(task) = self.sort_task.take() {
            task.abort();
        }
    }

    pub(super) fn resort_folder(&self) {
        self.cancel_sort();
        if self.loader.borrow().is_some() || self.entries.borrow().len() < 2 {
            return;
        }
        let order = self.folder_sort();
        let entries = self.entries.borrow().clone();
        let weak = self.weak.clone();
        self.sort_task
            .replace(Some(glib::spawn_future_local(async move {
                let result = files::sort_entries(entries, order).await;
                if let Some(state) = weak.upgrade() {
                    state.sort_task.take();
                    match result {
                        Ok(entries) => {
                            let previous = state.entries.replace(entries);
                            state.show_refreshed_files(&previous);
                        }
                        Err(_) => state.toast(&tr("Could not sort files.")),
                    }
                }
            })));
    }
}
