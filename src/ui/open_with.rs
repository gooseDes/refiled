use super::{Window, tools};
use adw::prelude::*;
use gettextrs::gettext as tr;
use gtk::{gio, glib};

impl Window {
    pub(super) fn choose_file_app(&self, file: gio::File) {
        let weak = self.weak.clone();
        glib::spawn_future_local(async move {
            let info = file
                .query_info_future(
                    "standard::content-type",
                    gio::FileQueryInfoFlags::NONE,
                    glib::Priority::DEFAULT,
                )
                .await;
            let Some(state) = weak.upgrade() else {
                return;
            };
            let Some(window) = state.window.upgrade() else {
                return;
            };
            let info = match info {
                Ok(info) => info,
                Err(error) => {
                    state.open_file_error(&error);
                    return;
                }
            };
            let content_type = info
                .content_type()
                .unwrap_or_else(|| gio::content_type_guess(file.basename(), None).0);
            let has_path = file.path().is_some();
            let apps = gio::AppInfo::all_for_type(&content_type)
                .into_iter()
                .filter(|app| app.supports_uris() || (has_path && app.supports_files()))
                .collect::<Vec<_>>();
            if apps.is_empty() {
                state.toast(&tr("No application is available to open this file."));
                return;
            }

            let (dialog, body, _) = tools::sheet(&tr("Open With…"));
            let name = file.basename().unwrap_or_default();
            let label = gtk::Label::builder()
                .label(name.to_string_lossy())
                .xalign(0.0)
                .ellipsize(gtk::pango::EllipsizeMode::Middle)
                .build();
            body.append(&label);

            let list = tools::list();
            for app in apps {
                let row = adw::ActionRow::builder()
                    .title(app.display_name())
                    .use_markup(false)
                    .activatable(true)
                    .build();
                let icon = app
                    .icon()
                    .map(|icon| gtk::Image::from_gicon(&icon))
                    .unwrap_or_else(|| gtk::Image::from_icon_name("application-x-executable"));
                icon.set_pixel_size(32);
                row.add_prefix(&icon);
                let dialog = dialog.downgrade();
                let weak = weak.clone();
                let file = file.clone();
                row.connect_activated(move |_| {
                    if let (Some(state), Some(dialog)) = (weak.upgrade(), dialog.upgrade())
                        && dialog.close()
                    {
                        state.launch_external_file(file.clone(), Some(app.clone()));
                    }
                });
                list.append(&row);
            }
            body.append(&list);
            dialog.present(Some(&window));
        });
    }

    pub(super) fn launch_external_file(&self, file: gio::File, app: Option<gio::AppInfo>) {
        let Some(window) = self.window.upgrade() else {
            return;
        };
        let context = gtk::prelude::WidgetExt::display(&window).app_launch_context();
        let weak = self.weak.clone();
        glib::spawn_future_local(async move {
            let result = async {
                let app = match app {
                    Some(app) => app,
                    None => {
                        file.query_default_handler_future(glib::Priority::DEFAULT)
                            .await?
                    }
                };
                app.launch_uris_future(&[&file.uri()], Some(&context)).await
            }
            .await;
            if let (Err(error), Some(state)) = (result, weak.upgrade()) {
                state.open_file_error(&error);
            }
        });
    }

    fn open_file_error(&self, error: &glib::Error) {
        self.toast(&format!(
            "{} {}",
            tr("Could not open file:"),
            glib::markup_escape_text(&error.to_string())
        ));
    }
}
