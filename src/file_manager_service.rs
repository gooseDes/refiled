use crate::{APP_ID, browse, select_files, ui};
use adw::prelude::*;
use gtk::{gio, glib};
use std::{
    cell::RefCell,
    fs,
    io::{self, Write},
    path::PathBuf,
    rc::Rc,
};

const NAME: &str = "org.freedesktop.FileManager1";
const BUS: &str = "org.freedesktop.DBus";
const BUS_PATH: &str = "/org/freedesktop/DBus";
const MANAGED_HEADER: &str = "# Managed by Refiled\n";
pub const FOLDER_TYPE: &str = "inode/directory";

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
}

impl Drop for Registration {
    fn drop(&mut self) {
        if let Some(changed) = self.changed.take() {
            self.monitor.disconnect(changed);
        }
        let _ = bus_call(&self.connection, "ReleaseName", Some(&(NAME,).to_variant()));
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
    let refresh = {
        let connection = connection.clone();
        move || {
            let is_default = is_folder_default();
            let result = if is_default {
                request_name(&connection).map(|_| ())
            } else {
                bus_call(&connection, "ReleaseName", Some(&(NAME,).to_variant())).map(|_| ())
            };
            if let Err(error) = result {
                eprintln!("FileManager1: {error}");
            }
            if let Err(error) = configure_activation(&connection, is_default, false) {
                eprintln!("FileManager1 activation: {error}");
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
    })
}

pub fn is_folder_default() -> bool {
    gio::AppInfo::default_for_type(FOLDER_TYPE, false)
        .and_then(|app| app.id())
        .is_some_and(|id| id.strip_suffix(".desktop") == Some(APP_ID))
}

pub fn is_bus_default(connection: &gio::DBusConnection) -> bool {
    let owner = bus_call(connection, "GetNameOwner", Some(&(NAME,).to_variant()))
        .ok()
        .and_then(|reply| reply.get::<(String,)>());
    owner.is_some_and(|(owner,)| connection.unique_name().as_deref() == Some(owner.as_str()))
        && activation_config().is_some_and(|(path, content)| {
            fs::read(&path).is_ok_and(|current| current == content.as_bytes())
        })
}

pub fn watch_owner(
    connection: &gio::DBusConnection,
    changed: impl Fn() + 'static,
) -> gio::SignalSubscription {
    connection.subscribe_to_signal(
        Some(BUS),
        Some(BUS),
        Some("NameOwnerChanged"),
        Some(BUS_PATH),
        Some(NAME),
        gio::DBusSignalFlags::NONE,
        move |_| changed(),
    )
}

pub fn set_bus_default(
    connection: &gio::DBusConnection,
) -> Result<bool, Box<dyn std::error::Error>> {
    configure_activation(connection, true, true)?;
    Ok(request_name(connection)?)
}

fn request_name(connection: &gio::DBusConnection) -> Result<bool, glib::Error> {
    let flags = gio::BusNameOwnerFlags::ALLOW_REPLACEMENT | gio::BusNameOwnerFlags::REPLACE;
    let reply = bus_call(
        connection,
        "RequestName",
        Some(&(NAME, flags.bits()).to_variant()),
    )?;
    // PRIMARY_OWNER and ALREADY_OWNER are successful. IN_QUEUE leaves the request pending.
    Ok(matches!(reply.get::<(u32,)>(), Some((1 | 4,))))
}

fn bus_call(
    connection: &gio::DBusConnection,
    method: &str,
    params: Option<&glib::Variant>,
) -> Result<glib::Variant, glib::Error> {
    connection.call_sync(
        Some(BUS),
        BUS_PATH,
        BUS,
        method,
        params,
        None,
        gio::DBusCallFlags::NONE,
        3_000,
        gio::Cancellable::NONE,
    )
}

fn activation_path() -> PathBuf {
    glib::user_data_dir()
        .join("dbus-1/services")
        .join(format!("{NAME}.service"))
}

fn activation_config() -> Option<(PathBuf, String)> {
    let binary = glib::find_program_in_path("refiled")?;
    let exec = glib::shell_quote(binary);
    let content = format!(
        "{MANAGED_HEADER}[D-BUS Service]\nName={NAME}\nExec={} --file-manager-service\n",
        exec.to_string_lossy()
    );
    Some((activation_path(), content))
}

fn configure_activation(
    connection: &gio::DBusConnection,
    is_default: bool,
    replace: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    if !is_default {
        let path = activation_path();
        if fs::symlink_metadata(&path).is_ok_and(|metadata| metadata.is_file())
            && fs::read(&path)?.starts_with(MANAGED_HEADER.as_bytes())
        {
            let backup = path.with_extension("service.refiled-backup");
            match fs::rename(backup, &path) {
                Ok(()) => {}
                Err(error) if error.kind() == io::ErrorKind::NotFound => fs::remove_file(&path)?,
                Err(error) => return Err(error.into()),
            }
            bus_call(connection, "ReloadConfig", None)?;
        }
        return Ok(());
    }

    let Some((path, content)) = activation_config() else {
        if replace {
            return Err(
                io::Error::new(io::ErrorKind::NotFound, "refiled not found in PATH").into(),
            );
        }
        return Ok(());
    };
    let directory = path.parent().expect("activation directory");
    let existing = match fs::symlink_metadata(&path) {
        Ok(metadata) => Some(metadata),
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(error) => return Err(error.into()),
    };
    let managed = if existing.as_ref().is_some_and(|metadata| metadata.is_file()) {
        let current = fs::read(&path)?;
        if current == content.as_bytes() {
            if replace {
                bus_call(connection, "ReloadConfig", None)?;
            }
            return Ok(());
        }
        current.starts_with(MANAGED_HEADER.as_bytes())
    } else {
        false
    };
    if existing.is_some() && !managed && !replace {
        return Ok(());
    }

    fs::create_dir_all(directory)?;
    let mut staging = tempfile::NamedTempFile::new_in(directory)?;
    staging.write_all(content.as_bytes())?;
    if existing.is_some() {
        if !managed {
            // Keep the original entry, including a symlink, before replacing it atomically.
            let backup = path.with_extension("service.refiled-backup");
            if let Err(error) = fs::hard_link(&path, &backup) {
                // A failed publish can leave a backup of this same entry for the next attempt.
                use std::os::unix::fs::MetadataExt;
                let metadata = existing.expect("existing activation entry");
                if error.kind() != io::ErrorKind::AlreadyExists
                    || !fs::symlink_metadata(backup).is_ok_and(|saved| {
                        (saved.dev(), saved.ino()) == (metadata.dev(), metadata.ino())
                    })
                {
                    return Err(error.into());
                }
            }
        }
        staging.persist(path)?;
    } else {
        staging.persist_noclobber(path)?;
    }
    // The bus may have started before the user's service directory existed.
    bus_call(connection, "ReloadConfig", None)?;
    Ok(())
}
