mod file_manager_service;
mod files;
mod physics;
mod search_index;
mod storage;
mod ui;

use adw::prelude::*;
use gettextrs::{bind_textdomain_codeset, bindtextdomain, gettext as tr, textdomain};
use glib::translate::ToGlibPtr;
use gtk::{gio, glib};
use std::{ffi::CString, ops::ControlFlow, rc::Rc};

const APP_ID: &str = "local.refiled.Refiled";

fn main() -> glib::ExitCode {
    let _ = bindtextdomain(
        "refiled",
        option_env!("REFILED_LOCALEDIR").unwrap_or("/usr/share/locale"),
    );
    let _ = bind_textdomain_codeset("refiled", "UTF-8");
    let _ = textdomain("refiled");

    let app = adw::Application::builder()
        .application_id(APP_ID)
        .flags(gio::ApplicationFlags::HANDLES_OPEN | gio::ApplicationFlags::HANDLES_COMMAND_LINE)
        .build();
    let session = Rc::new(ui::Session::default());
    file_manager_service::setup(&app, &session);
    let open_session = session.clone();
    app.connect_open(move |app, files, _| {
        browse(app, &open_session, files, false);
    });
    let activate_session = session.clone();
    app.connect_activate(move |app| {
        if let Some(window) = app.active_window() {
            window.present();
        } else {
            ui::Window::restore_tabs(app, &activate_session);
        }
    });
    for (long, short, description) in [
        ("version", 0, tr("Show the version of the program.")),
        (
            "new-window",
            b'w',
            tr("Always open a new window for browsing specified URIs."),
        ),
        ("quit", b'q', tr("Quit Refiled.")),
        (
            "select",
            b's',
            tr("Select specified items in their parent folders."),
        ),
    ] {
        app.add_main_option(
            long,
            glib::Char::from(short),
            glib::OptionFlags::NONE,
            glib::OptionArg::None,
            &description,
            None,
        );
    }
    app.set_option_context_parameter_string(Some("[LOCATION…]"));
    app.add_main_option(
        "file-manager-service",
        glib::Char::from(0),
        glib::OptionFlags::HIDDEN,
        glib::OptionArg::None,
        "",
        None,
    );
    app.connect_handle_local_options(|_, options| {
        if options.contains("version") {
            println!("Refiled {}", env!("CARGO_PKG_VERSION"));
            ControlFlow::Break(glib::ExitCode::SUCCESS)
        } else {
            ControlFlow::Continue(())
        }
    });
    app.connect_command_line(move |app, command| {
        let options = command.options_dict();
        if options.contains("file-manager-service") {
            let hold = app.hold();
            glib::timeout_add_local_once(std::time::Duration::from_secs(10), move || drop(hold));
            return glib::ExitCode::SUCCESS;
        }
        let new_window = options.contains("new-window");
        let select = options.contains("select");
        let files: Vec<_> = command
            .arguments()
            .iter()
            .skip(1)
            .map(|arg| command.create_file_for_arg(arg))
            .collect();
        if options.contains("quit") {
            if new_window || select || !files.is_empty() {
                return command_error(
                    command,
                    &tr("--quit cannot be combined with locations or window options."),
                );
            }
            for window in app.windows().into_iter().rev() {
                window.close();
            }
            if !app.windows().is_empty() {
                return command_error(command, &tr("Some Refiled windows could not be closed."));
            }
        } else if select {
            if files.is_empty() || files.iter().any(|file| file.parent().is_none()) {
                return command_error(
                    command,
                    &tr("--select requires locations with a parent folder."),
                );
            }
            select_files(app, &session, files, new_window);
        } else {
            browse(app, &session, &files, new_window);
        }
        glib::ExitCode::SUCCESS
    });
    app.run()
}

fn command_error(command: &gio::ApplicationCommandLine, message: &str) -> glib::ExitCode {
    // The literal variant requires GLib 2.80. Use a fixed format for older GLib.
    if let Ok(message) = CString::new(message) {
        unsafe {
            gio::ffi::g_application_command_line_printerr(
                command.to_glib_none().0,
                c"%s\n".as_ptr(),
                message.as_ptr(),
            );
        }
    }
    glib::ExitCode::FAILURE
}

fn home() -> gio::File {
    gio::File::for_path(glib::home_dir())
}

fn browse(
    app: &adw::Application,
    session: &Rc<ui::Session>,
    files: &[gio::File],
    new_window: bool,
) {
    if files.is_empty() {
        if new_window {
            ui::Window::open_at(app, session, home());
        } else {
            app.activate();
        }
        return;
    }
    for (index, file) in files.iter().enumerate() {
        if index == 0
            && !new_window
            && let Some(window) = app.active_window().and_downcast::<adw::ApplicationWindow>()
        {
            if let Some(action) = window.lookup_action("open-location") {
                action.activate(Some(&file.uri().as_str().to_variant()));
            }
            window.present();
        } else if index == 0 && !new_window {
            ui::Window::restore_tabs_at(app, session, file.clone());
        } else {
            ui::Window::open_at(app, session, file.clone());
        }
    }
}

fn select_files(
    app: &adw::Application,
    session: &Rc<ui::Session>,
    files: Vec<gio::File>,
    new_window: bool,
) {
    let mut groups: Vec<(gio::File, Vec<gio::File>)> = Vec::new();
    for file in files {
        let Some(parent) = file.parent() else {
            continue;
        };
        if let Some((_, items)) = groups.iter_mut().find(|(folder, _)| folder.equal(&parent)) {
            items.push(file);
        } else {
            groups.push((parent, vec![file]));
        }
    }
    for (index, (parent, files)) in groups.into_iter().enumerate() {
        if index == 0
            && !new_window
            && let Some(window) = app.active_window().and_downcast::<adw::ApplicationWindow>()
        {
            if let Some(action) = window.lookup_action("select-items") {
                let uris: Vec<_> = files.iter().map(|file| file.uri().to_string()).collect();
                action.activate(Some(&uris.to_variant()));
            }
            window.present();
        } else if index == 0 && !new_window {
            ui::Window::restore_tabs_at(app, session, parent).select_items(files);
        } else {
            ui::Window::open_at(app, session, parent).select_items(files);
        }
    }
}
