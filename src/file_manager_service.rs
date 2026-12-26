use crate::{APP_ID, browse, select_files, ui};
use adw::prelude::*;
use gtk::{gio, glib};
use std::{
    cell::RefCell,
    fs,
    io::{self, Write},
    rc::Rc,
};

const NAME: &str = "org.freedesktop.FileManager1";
const PATH: &str = "/org/freedesktop/FileManager1";
const XML: &str = r#"
<node>
  <interface name="org.freedesktop.FileManager1">
    <method name="ShowFolders"><arg type="as" direction="in"/><arg type="s" direction="in"/></method>
    <method name="ShowItems"><arg type="as" direction="in"/><arg type="s" direction="in"/></method>
    <method name="ShowItemProperties"><arg type="as" direction="in"/><arg type="s" direction="in"/></method>
  </interface>
</node>
"#;

pub fn setup(app: &adw::Application, session: &Rc<ui::Session>) {
    let service = Rc::new(RefCell::new(None));
    let runtime = service.clone();
    let session = session.clone();
    app.connect_startup(move |app| {
        match register(app, session.clone()) {
            Ok(registration) => runtime.replace(Some(registration)),
            Err(error) => {
                eprintln!("FileManager1: {error}");
                return;
            }
        };
    });
    app.connect_shutdown(move |_| {
        service.take();
    });
}

struct Registration {
    connection: gio::DBusConnection,
    object: Option<gio::RegistrationId>,
    monitor: gio::AppInfoMonitor,
    changed: Option<glib::SignalHandlerId>,
    owner: Rc<RefCell<Option<gio::OwnerId>>>,
}

impl Drop for Registration {
    fn drop(&mut self) {
        if let Some(changed) = self.changed.take() {
            self.monitor.disconnect(changed);
        }
        if let Some(owner) = self.owner.take() {
            gio::bus_unown_name(owner);
        }
        if let Some(object) = self.object.take() {
            let _ = self.connection.unregister_object(object);
        }
    }
}

fn register(app: &adw::Application, session: Rc<ui::Session>) -> Result<Registration, glib::Error> {
    let connection = app
        .dbus_connection()
        .ok_or_else(|| glib::Error::new(gio::IOErrorEnum::NotConnected, "No session bus"))?;
    let node = gio::DBusNodeInfo::for_xml(XML)?;
    let interface = node.lookup_interface(NAME).expect("FileManager1 interface");
    let weak = app.downgrade();
    let object = connection
        .register_object(PATH, &interface)
        .method_call(move |_, _, _, _, method, params, invocation| {
            let Some(app) = weak.upgrade() else {
                invocation
                    .return_dbus_error("org.freedesktop.DBus.Error.Failed", "Refiled is closing");
                return;
            };
            let Some((uris, startup_id)) = params.get::<(Vec<String>, String)>() else {
                invocation.return_dbus_error(
                    "org.freedesktop.DBus.Error.InvalidArgs",
                    "Expected URIs and a startup ID",
                );
                return;
            };
            if uris.iter().any(|uri| glib::uri_parse_scheme(uri).is_none()) {
                invocation.return_dbus_error(
                    "org.freedesktop.DBus.Error.InvalidArgs",
                    "Expected absolute URIs",
                );
                return;
            }
            let files: Vec<_> = uris.iter().map(|uri| gio::File::for_uri(uri)).collect();
            if files.is_empty() {
                invocation.return_value(None);
                return;
            }
            let previous = app.active_window();
            if let Some(window) = previous.as_ref().filter(|_| !startup_id.is_empty()) {
                window.set_startup_id(&startup_id);
            }
            match method {
                "ShowFolders" => browse(&app, &session, &files, false),
                "ShowItems" => select_files(&app, &session, files, false),
                "ShowItemProperties" => {
                    for file in files {
                        let folder = file.parent().unwrap_or_else(|| file.clone());
                        ui::Window::open_at(&app, &session, folder).show_properties(file);
                    }
                }
                _ => {
                    invocation.return_dbus_error(
                        "org.freedesktop.DBus.Error.UnknownMethod",
                        "Unknown file manager method",
                    );
                    return;
                }
            }
            if previous.is_none()
                && !startup_id.is_empty()
                && let Some(window) = app.active_window()
            {
                window.set_startup_id(&startup_id);
            }
            invocation.return_value(None);
        })
        .build()?;
    let owner = Rc::new(RefCell::new(None));
    let refresh = {
        let connection = connection.clone();
        let owner = owner.clone();
        move || {
            let is_default = gio::AppInfo::default_for_type("inode/directory", false)
                .and_then(|app| app.id())
                .is_some_and(|id| id.strip_suffix(".desktop") == Some(APP_ID));
            match update_activation(is_default) {
                Ok(true) => {
                    // A session bus may have started before the user service directory existed.
                    let connection = connection.clone();
                    glib::spawn_future_local(async move {
                        let _ = connection
                            .call_future(
                                Some("org.freedesktop.DBus"),
                                "/org/freedesktop/DBus",
                                "org.freedesktop.DBus",
                                "ReloadConfig",
                                None,
                                None,
                                gio::DBusCallFlags::NONE,
                                3_000,
                            )
                            .await;
                    });
                }
                Ok(false) => {}
                Err(error) => eprintln!("FileManager1 activation: {error}"),
            }
            if is_default {
                if owner.borrow().is_none() {
                    owner.replace(Some(gio::bus_own_name_on_connection(
                        &connection,
                        NAME,
                        gio::BusNameOwnerFlags::ALLOW_REPLACEMENT | gio::BusNameOwnerFlags::REPLACE,
                        |_, _| {},
                        |_, _| {},
                    )));
                }
            } else if let Some(owner) = owner.take() {
                gio::bus_unown_name(owner);
            }
        }
    };
    refresh();
    let monitor = gio::AppInfoMonitor::get();
    let changed = monitor.connect_changed(move |_| refresh());
    Ok(Registration {
        connection,
        object: Some(object),
        monitor,
        changed: Some(changed),
        owner,
    })
}

fn update_activation(is_default: bool) -> io::Result<bool> {
    let Some(binary) = glib::find_program_in_path("refiled") else {
        return Ok(false);
    };
    let directory = glib::user_data_dir().join("dbus-1/services");
    let path = directory.join(format!("{NAME}.service"));
    let exec = glib::shell_quote(binary);
    let content = format!(
        "# Managed by Refiled\n[D-BUS Service]\nName={NAME}\nExec={} --file-manager-service\n",
        exec.to_string_lossy()
    );
    match fs::symlink_metadata(&path) {
        Ok(metadata) => {
            if !is_default && metadata.is_file() && fs::read(&path)? == content.as_bytes() {
                fs::remove_file(&path)?;
                return Ok(true);
            }
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            if is_default {
                fs::create_dir_all(&directory)?;
                let mut staging = tempfile::NamedTempFile::new_in(&directory)?;
                staging.write_all(content.as_bytes())?;
                match staging.persist_noclobber(path) {
                    Ok(_) => return Ok(true),
                    Err(error) if error.error.kind() == io::ErrorKind::AlreadyExists => {}
                    Err(error) => return Err(error.error),
                }
            }
        }
        Err(error) => return Err(error),
    }
    Ok(false)
}
