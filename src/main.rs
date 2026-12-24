mod files;
mod physics;
mod storage;
mod ui;

use adw::prelude::*;
use gettextrs::{bind_textdomain_codeset, bindtextdomain, textdomain};

const APP_ID: &str = "local.refiled.Refiled";

fn main() -> gtk::glib::ExitCode {
    let _ = bindtextdomain(
        "refiled",
        option_env!("REFILED_LOCALEDIR").unwrap_or("/usr/share/locale"),
    );
    let _ = bind_textdomain_codeset("refiled", "UTF-8");
    let _ = textdomain("refiled");

    let app = adw::Application::builder()
        .application_id(APP_ID)
        .flags(gtk::gio::ApplicationFlags::HANDLES_OPEN)
        .build();
    app.connect_open(|app, files, _| {
        if let Some(file) = files.first() {
            if let Some(window) = app.active_window().and_downcast::<adw::ApplicationWindow>() {
                if let Some(action) = window.lookup_action("open-location") {
                    action.activate(Some(&file.uri().as_str().to_variant()));
                }
                window.present();
            } else {
                ui::Window::open_at(app, file.clone());
            }
        }
    });
    app.connect_activate(|app| {
        if let Some(window) = app.active_window() {
            window.present();
        } else {
            ui::Window::open(app);
        }
    });
    app.run()
}
