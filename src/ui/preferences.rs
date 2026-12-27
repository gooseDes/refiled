use super::{
    Window,
    icon_zoom::{MAX_ZOOM, MIN_ZOOM},
};
use crate::file_manager_service::{self, FOLDER_TYPE};
use adw::prelude::*;
use gettextrs::gettext as tr;
use gtk::{gio, glib};

const THEMES: [&str; 3] = ["system", "light", "dark"];

fn features() -> Vec<(&'static str, String, String)> {
    vec![
        (
            "folder-sizes",
            tr("Folder sizes"),
            tr("Measure local folders in the background in list view."),
        ),
        (
            "modified-dates",
            tr("Modification dates"),
            tr("Show the date and time in list view."),
        ),
        (
            "folder-views",
            tr("Remember folder views"),
            tr("Keep a separate grid or list preference for each folder."),
        ),
        (
            "reopen-shortcut",
            tr("Reopen a tab with Ctrl+Shift+T"),
            tr("Switch off to keep Ctrl+Shift+T for the terminal. Ctrl+Alt+T also opens it."),
        ),
        (
            "quick-look",
            tr("Quick Look"),
            tr("Press Space to preview a selected file."),
        ),
        (
            "video-scrub",
            tr("Video scrubbing"),
            tr("Move across a video thumbnail to preview different frames."),
        ),
        (
            "snap",
            tr("Magnetic alignment"),
            tr("Snap items to nearby rows and columns on the canvas."),
        ),
        (
            "minimap",
            tr("Canvas overview"),
            tr("Show a miniature map when items extend beyond the visible area."),
        ),
        (
            "history",
            tr("File operation history"),
            tr(
                "Remember up to 100 operations in this window. Turning this off clears the history.",
            ),
        ),
        (
            "pocket",
            tr("File pocket"),
            tr("Collect files across folders for copying or moving."),
        ),
    ]
}

impl Window {
    pub(super) fn feature(&self, name: &str) -> bool {
        self.data
            .borrow()
            .features
            .get(name)
            .copied()
            .unwrap_or(true)
    }

    fn setup_features(&self, window: &adw::ApplicationWindow) {
        for (name, _, _) in features() {
            let action =
                gio::SimpleAction::new_stateful(name, None, &self.feature(name).to_variant());
            let weak = self.weak.clone();
            action.connect_change_state(move |_, value| {
                if let (Some(state), Some(value)) = (weak.upgrade(), value)
                    && let Some(enabled) = value.get::<bool>()
                {
                    state
                        .data
                        .borrow_mut()
                        .features
                        .insert(name.into(), enabled);
                    state.schedule_data_save();
                    state.sync_preference_action(name, value);
                }
            });
            let weak = self.weak.clone();
            action.connect_state_notify(move |_| {
                if let Some(state) = weak.upgrade() {
                    match name {
                        "folder-sizes" | "modified-dates" => state.refresh_details(),
                        "minimap" | "snap" => state.draw_canvas(),
                        "history" if !state.feature(name) => state.clear_history(),
                        _ => (),
                    }
                }
            });
            window.add_action(&action);
        }
    }

    pub(super) fn setup_preferences(&self, window: &adw::ApplicationWindow) {
        self.setup_features(window);
        self.setup_material(window);
        self.setup_rounded_icons(window);
        let open = gio::SimpleAction::new("preferences", None);
        let weak = self.weak.clone();
        open.connect_activate(move |_, _| {
            if let Some(state) = weak.upgrade() {
                state.show_preferences();
            }
        });
        window.add_action(&open);

        let blur = gio::SimpleAction::new_stateful(
            "blur-dialogs",
            None,
            &self.data.borrow().blur_dialogs.to_variant(),
        );
        let weak = self.weak.clone();
        blur.connect_change_state(move |_, value| {
            if let (Some(state), Some(value)) = (weak.upgrade(), value)
                && let Some(enabled) = value.get::<bool>()
            {
                state.data.borrow_mut().blur_dialogs = enabled;
                state.schedule_data_save();
                state.sync_preference_action("blur-dialogs", value);
            }
        });
        let weak = self.weak.clone();
        blur.connect_state_notify(move |_| {
            if let Some(state) = weak.upgrade() {
                state.refresh_dialog_blur();
            }
        });
        window.add_action(&blur);
    }

    pub(super) fn sync_preference_action(&self, name: &str, value: &glib::Variant) {
        if let Some(app) = self
            .window
            .upgrade()
            .and_then(|window| window.application())
        {
            for window in app.windows() {
                if let Some(action) = window
                    .downcast_ref::<adw::ApplicationWindow>()
                    .and_then(|window| window.lookup_action(name))
                    .and_downcast::<gio::SimpleAction>()
                {
                    action.set_state(value);
                }
            }
        }
    }

    fn show_preferences(&self) {
        let Some(window) = self.window.upgrade() else {
            return;
        };
        if window.visible_dialog().is_some() {
            return;
        }
        let dialog = adw::PreferencesDialog::builder()
            .title(tr("Settings"))
            .content_width(640)
            .content_height(620)
            .search_enabled(true)
            .build();

        let general = adw::PreferencesPage::builder()
            .title(tr("General"))
            .icon_name("preferences-system-symbolic")
            .build();
        let appearance = adw::PreferencesGroup::builder()
            .title(tr("Appearance"))
            .build();
        appearance.add(&toggle(
            &window,
            "material-expressive",
            &tr("Material 3 Expressive"),
            &tr("Use rounded surfaces and a custom color palette."),
        ));
        let material = preference_state(&window, "material-expressive");
        let sync = preference_state(&window, "material-caelestia");
        let sync_row = toggle(
            &window,
            "material-caelestia",
            &tr("Sync with Caelestia"),
            &tr("Follow Caelestia’s palette and light or dark mode as they change."),
        );
        gtk::ClosureExpression::with_callback([&material], |values| preference_active(&values[1]))
            .bind(&sync_row, "sensitive", gtk::Widget::NONE);
        appearance.add(&sync_row);
        let seed_row = super::material::seed_row(&window);
        gtk::ClosureExpression::with_callback([&material, &sync], |values| {
            preference_active(&values[1]) && !preference_active(&values[2])
        })
        .bind(&seed_row, "sensitive", gtk::Widget::NONE);
        appearance.add(&seed_row);
        appearance.add(&toggle(
            &window,
            "rounded-icons",
            &tr("Material Symbols Rounded Filled"),
            &tr("Use filled, rounded icons that follow the interface colors."),
        ));
        if let Some(action) = window.lookup_action("appearance") {
            let names = [tr("System"), tr("Light"), tr("Dark")];
            let names: Vec<_> = names.iter().map(String::as_str).collect();
            let combo = adw::ComboRow::builder()
                .title(tr("Color Scheme"))
                .model(&gtk::StringList::new(&names))
                .build();
            gtk::ClosureExpression::with_callback([&material, &sync], |values| {
                !(preference_active(&values[1]) && preference_active(&values[2]))
            })
            .bind(&combo, "sensitive", gtk::Widget::NONE);
            action
                .bind_property("state", &combo, "selected")
                .transform_to(|_, value: glib::Variant| {
                    THEMES
                        .iter()
                        .position(|mode| Some(*mode) == value.str())
                        .map(|index| index as u32)
                })
                .sync_create()
                .build();
            combo.connect_selected_notify(move |row| {
                if let Some(mode) = THEMES.get(row.selected() as usize)
                    && action
                        .state()
                        .and_then(|state| state.str().map(str::to_owned))
                        .as_deref()
                        != Some(mode)
                {
                    action.activate(Some(&mode.to_variant()));
                }
            });
            appearance.add(&combo);
        }
        appearance.add(&toggle(
            &window,
            "blur-dialogs",
            &tr("Blur Behind Dialogs"),
            &tr("Soften the file view behind settings and other dialogs."),
        ));
        general.add(&appearance);

        let browsing = adw::PreferencesGroup::builder()
            .title(tr("Files and Folders"))
            .build();
        let bus = window.application().and_then(|app| app.dbus_connection());
        browsing.add(&default_file_manager_row(&dialog, bus));
        browsing.add(&toggle(
            &window,
            "hidden",
            &tr("Show Hidden Files"),
            &tr("Show files and folders whose names start with a dot."),
        ));
        browsing.add(&toggle(
            &window,
            "smooth-scroll",
            &tr("Smooth Scrolling"),
            &tr("Animate mouse-wheel scrolling and jumps to matching files."),
        ));
        let icon_names = [
            tr("Smallest"),
            tr("Small"),
            tr("Standard"),
            tr("Large"),
            tr("Larger"),
            tr("Extra Large"),
            tr("Largest"),
        ];
        let labels: Vec<_> = icon_names.iter().map(String::as_str).collect();
        let zoom = self.data.borrow().icon_zoom.clamp(MIN_ZOOM, MAX_ZOOM);
        let icons = adw::ComboRow::builder()
            .title(tr("Icon Size"))
            .subtitle(tr("Applies to the list and grid."))
            .model(&gtk::StringList::new(&labels))
            .selected((zoom - MIN_ZOOM) as u32)
            .build();
        let weak = self.weak.clone();
        icons.connect_selected_notify(move |row| {
            if let Some(state) = weak.upgrade()
                && row.selected() < (MAX_ZOOM - MIN_ZOOM + 1) as u32
            {
                let zoom = state.data.borrow().icon_zoom.clamp(MIN_ZOOM, MAX_ZOOM);
                state.change_icon_size(MIN_ZOOM + row.selected() as i8 - zoom);
            }
        });
        browsing.add(&icons);
        general.add(&browsing);
        let tools = adw::PreferencesGroup::builder()
            .title(tr("Files and previews"))
            .build();
        for (name, title, subtitle) in features() {
            tools.add(&toggle(&window, name, &title, &subtitle));
        }
        general.add(&tools);
        dialog.add(&general);

        let search = adw::PreferencesPage::builder()
            .title(tr("Search"))
            .icon_name("system-search-symbolic")
            .build();
        let indexing = adw::PreferencesGroup::builder()
            .title(tr("Global Search"))
            .build();
        indexing.add(&toggle(
            &window, "index-file-names", &tr("Index Local File Names"),
            &tr("Use a background index to find files faster. Removable drives are searched on demand."),
        ));
        search.add(&indexing);
        dialog.add(&search);

        let devices = adw::PreferencesPage::builder()
            .title(tr("Devices"))
            .icon_name("phone-symbolic")
            .build();
        let integration = adw::PreferencesGroup::builder()
            .title(tr("Connected Devices"))
            .build();
        integration.add(&toggle(
            &window,
            "kde-connect",
            &tr("KDE Connect"),
            &tr("Send files to paired devices and browse their shared folders."),
        ));
        devices.add(&integration);
        dialog.add(&devices);
        dialog.present(Some(&window));
    }
}

fn default_file_manager_row(
    dialog: &adw::PreferencesDialog,
    bus: Option<gio::DBusConnection>,
) -> adw::ActionRow {
    let row = adw::ActionRow::builder()
        .title(tr("Default File Manager"))
        .build();
    let button = gtk::Button::builder()
        .label(tr("Set as Default"))
        .valign(gtk::Align::Center)
        .build();
    row.add_suffix(&button);
    row.set_activatable_widget(Some(&button));

    let desktop_id = format!("{}.desktop", crate::APP_ID);
    let refresh = {
        let row = row.downgrade();
        let button = button.downgrade();
        let desktop_id = desktop_id.clone();
        let bus = bus.clone();
        move || {
            if let (Some(row), Some(button)) = (row.upgrade(), button.upgrade()) {
                refresh_default_file_manager(&row, &button, &desktop_id, bus.as_ref());
            }
        }
    };
    let monitor = gio::AppInfoMonitor::get();
    let handler = monitor.connect_changed({
        let refresh = refresh.clone();
        move |_| refresh()
    });
    let subscription = bus
        .as_ref()
        .map(|bus| file_manager_service::watch_owner(bus, refresh.clone()));
    let watchers = std::cell::Cell::new(Some((handler, subscription)));
    row.connect_destroy(move |_| {
        if let Some((handler, subscription)) = watchers.take() {
            monitor.disconnect(handler);
            drop(subscription);
        }
    });
    refresh();

    let dialog_ref = dialog.downgrade();
    button.connect_clicked(move |_| {
        let (Some(dialog), Some(app)) = (dialog_ref.upgrade(), installed_file_manager(&desktop_id))
        else {
            return;
        };
        let message = if !file_manager_service::is_folder_default()
            && let Err(error) = app.set_as_default_for_type(FOLDER_TYPE)
        {
            Some(format!(
                "{} {}",
                tr("Could not set the default file manager."),
                glib::markup_escape_text(&error.to_string())
            ))
        } else if !file_manager_service::is_folder_default() {
            Some(tr("The desktop still reports a different default for folders."))
        } else if let Some(bus) = &bus {
            match file_manager_service::set_bus_default(bus) {
                Ok(true) => None,
                Ok(false) => Some(tr(
                    "Another file manager still owns the D-Bus service. Refiled is waiting for the name to become available.",
                )),
                Err(error) => Some(format!(
                    "{} {}",
                    tr("Could not set the default file manager on D-Bus."),
                    glib::markup_escape_text(&error.to_string())
                )),
            }
        } else {
            Some(tr("The D-Bus session bus is unavailable."))
        };
        if let Some(message) = message {
            dialog.add_toast(adw::Toast::new(&message));
        }
        refresh();
    });
    row
}

fn refresh_default_file_manager(
    row: &adw::ActionRow,
    button: &gtk::Button,
    desktop_id: &str,
    bus: Option<&gio::DBusConnection>,
) {
    let registered = installed_file_manager(desktop_id).is_some();
    let folders_default = registered && file_manager_service::is_folder_default();
    let bus_default = folders_default && bus.is_some_and(file_manager_service::is_bus_default);
    button.set_sensitive(registered && !bus_default);
    row.set_subtitle(&if bus_default {
        tr("Refiled is the default for opening folders and for the D-Bus file manager service.")
    } else if folders_default {
        tr("Refiled opens folders by default. The D-Bus file manager service still needs attention.")
    } else if registered {
        tr("Open folders from other applications in Refiled.")
    } else {
        tr("Install Refiled to make it available as a default.")
    });
}

fn installed_file_manager(desktop_id: &str) -> Option<gio::AppInfo> {
    gio::AppInfo::all()
        .into_iter()
        .find(|app| app.id().as_deref() == Some(desktop_id))
}

fn preference_state(window: &adw::ApplicationWindow, name: &str) -> gtk::PropertyExpression {
    let action = window.lookup_action(name).expect("registered preference");
    gtk::PropertyExpression::new(
        action.type_(),
        Some(gtk::ConstantExpression::new(action.to_value())),
        "state",
    )
}

fn preference_active(value: &glib::Value) -> bool {
    value
        .get::<glib::Variant>()
        .ok()
        .and_then(|state| state.get::<bool>())
        == Some(true)
}

fn toggle(
    window: &adw::ApplicationWindow,
    name: &str,
    title: &str,
    subtitle: &str,
) -> adw::SwitchRow {
    let row = adw::SwitchRow::builder()
        .title(title)
        .subtitle(subtitle)
        .build();
    let Some(action) = window.lookup_action(name) else {
        row.set_sensitive(false);
        return row;
    };
    action
        .bind_property("state", &row, "active")
        .transform_to(|_, value: glib::Variant| value.get::<bool>())
        .sync_create()
        .build();
    row.connect_active_notify(move |row| {
        if action.state().and_then(|value| value.get::<bool>()) != Some(row.is_active()) {
            action.activate(None);
        }
    });
    row
}
