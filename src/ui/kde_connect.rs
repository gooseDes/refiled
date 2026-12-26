use super::context::{PlaceAction, PlaceTarget};
use super::{Window, views::place};
use adw::prelude::*;
use gettextrs::gettext as tr;
use gtk::{gio, glib};
use std::{cell::RefCell, collections::HashMap, path::Path, time::Duration};

const SERVICE: &str = "org.kde.kdeconnect";
const DAEMON_PATH: &str = "/modules/kdeconnect";
const DAEMON: &str = "org.kde.kdeconnect.daemon";
const DEVICE: &str = "org.kde.kdeconnect.device";
const SHARE: &str = "org.kde.kdeconnect.device.share";
const SFTP: &str = "org.kde.kdeconnect.device.sftp";

#[derive(Clone, PartialEq, Eq)]
pub(super) struct Device {
    id: String,
    pub name: String,
    share: bool,
    browse: bool,
}

impl Device {
    fn path(&self) -> String {
        format!("{DAEMON_PATH}/devices/{}", self.id)
    }
}

pub(super) struct Integration {
    pub section: gtk::Box,
    connecting: gtk::Box,
    devices: RefCell<Vec<Device>>,
    refresh: RefCell<Option<glib::JoinHandle<()>>>,
    mounting: RefCell<Option<glib::JoinHandle<()>>>,
    timer: RefCell<Option<glib::SourceId>>,
}

impl Integration {
    pub fn new() -> Self {
        Self {
            section: gtk::Box::builder()
                .orientation(gtk::Orientation::Vertical)
                .spacing(4)
                .visible(false)
                .build(),
            connecting: super::loading_indicator(&tr("Connecting to device…")),
            devices: RefCell::default(),
            refresh: RefCell::default(),
            mounting: RefCell::default(),
            timer: RefCell::default(),
        }
    }

    fn stop(&self) {
        self.connecting.set_visible(false);
        if let Some(timer) = self.timer.take() {
            timer.remove();
        }
        if let Some(refresh) = self.refresh.take() {
            refresh.abort();
        }
        if let Some(mounting) = self.mounting.take() {
            mounting.abort();
        }
    }
}

impl Drop for Integration {
    fn drop(&mut self) {
        self.stop();
    }
}

async fn call<T: glib::variant::FromVariant>(
    bus: &gio::DBusConnection,
    path: &str,
    interface: &str,
    method: &str,
    parameters: Option<&glib::Variant>,
) -> Result<T, glib::Error> {
    let timeout = if method == "mountAndWait" {
        45_000
    } else {
        5_000
    };
    let reply = bus
        .call_future(
            Some(SERVICE),
            path,
            interface,
            method,
            parameters,
            None,
            gio::DBusCallFlags::NONE,
            timeout,
        )
        .await?;
    reply.get().ok_or_else(|| {
        glib::Error::new(
            gio::IOErrorEnum::InvalidData,
            &tr("KDE Connect returned an unexpected response."),
        )
    })
}

async fn available_devices() -> Result<Vec<Device>, glib::Error> {
    let bus = gio::bus_get_future(gio::BusType::Session).await?;
    let (ids,): (Vec<String>,) = call(
        &bus,
        DAEMON_PATH,
        DAEMON,
        "devices",
        Some(&(true, true).to_variant()),
    )
    .await?;
    let mut devices = Vec::new();
    for id in ids {
        if id.is_empty()
            || !id
                .bytes()
                .all(|ch| ch.is_ascii_alphanumeric() || ch == b'_')
        {
            continue;
        }
        let mut device = Device {
            name: id.clone(),
            id,
            share: false,
            browse: false,
        };
        let path = device.path();
        let properties: Result<(HashMap<String, glib::Variant>,), _> = call(
            &bus,
            &path,
            "org.freedesktop.DBus.Properties",
            "GetAll",
            Some(&(DEVICE,).to_variant()),
        )
        .await;
        let Ok((properties,)) = properties else {
            continue;
        };
        if let Some(name) = properties.get("name").and_then(glib::Variant::str)
            && !name.is_empty()
        {
            device.name = name.to_string();
        }
        let plugins: Result<(Vec<String>,), _> =
            call(&bus, &path, DEVICE, "loadedPlugins", None).await;
        let Ok((plugins,)) = plugins else { continue };
        device.share = plugins.iter().any(|plugin| plugin == "kdeconnect_share");
        device.browse = plugins.iter().any(|plugin| plugin == "kdeconnect_sftp");
        devices.push(device);
    }
    devices.sort_by(|a, b| a.name.cmp(&b.name).then_with(|| a.id.cmp(&b.id)));
    Ok(devices)
}

impl Window {
    pub(super) fn setup_kde_connect(&self, window: &adw::ApplicationWindow) {
        let enabled = self.data.borrow().kde_connect;
        let action = gio::SimpleAction::new_stateful("kde-connect", None, &enabled.to_variant());
        let weak = self.weak.clone();
        action.connect_change_state(move |action, value| {
            if let Some(state) = weak.upgrade()
                && let Some(value) = value
                && let Some(enabled) = value.get::<bool>()
            {
                action.set_state(value);
                state.enable_kde_connect(enabled);
            }
        });
        let weak = self.weak.clone();
        action.connect_activate(move |_, _| {
            let Some(state) = weak.upgrade() else { return };
            let enabled = !state.data.borrow().kde_connect;
            state.data.borrow_mut().kde_connect = enabled;
            state.write_data();
            if let Some(app) = state
                .window
                .upgrade()
                .and_then(|window| window.application())
            {
                let value = enabled.to_variant();
                for window in app
                    .windows()
                    .into_iter()
                    .filter_map(|window| window.downcast::<adw::ApplicationWindow>().ok())
                {
                    if let Some(action) = window.lookup_action("kde-connect") {
                        action.change_state(&value);
                    }
                }
            }
        });
        window.add_action(&action);
        self.enable_kde_connect(enabled);
    }

    fn enable_kde_connect(&self, enabled: bool) {
        self.kde_connect.stop();
        self.kde_connect.section.set_visible(enabled);
        if !enabled {
            self.kde_connect.devices.borrow_mut().clear();
            return;
        }
        self.show_kde_devices(&tr("Looking for devices…"), true);
        self.refresh_kde_devices();
        let weak = self.weak.clone();
        self.kde_connect.timer.replace(Some(glib::timeout_add_local(
            Duration::from_secs(7),
            move || {
                let Some(state) = weak.upgrade() else {
                    return glib::ControlFlow::Break;
                };
                state.refresh_kde_devices();
                glib::ControlFlow::Continue
            },
        )));
    }

    fn refresh_kde_devices(&self) {
        if self.kde_connect.refresh.borrow().is_some() {
            return;
        }
        let weak = self.weak.clone();
        self.kde_connect
            .refresh
            .replace(Some(glib::spawn_future_local(async move {
                let result = available_devices().await;
                let Some(state) = weak.upgrade() else { return };
                state.kde_connect.refresh.take();
                match result {
                    Ok(devices) => {
                        let changed =
                            devices.is_empty() || *state.kde_connect.devices.borrow() != devices;
                        if changed {
                            state.kde_connect.devices.replace(devices);
                            state.show_kde_devices(&tr("No paired devices online"), false);
                        }
                    }
                    Err(_) => {
                        state.kde_connect.devices.borrow_mut().clear();
                        state.show_kde_devices(&tr("KDE Connect is unavailable"), false);
                    }
                }
            })));
    }

    fn show_kde_devices(&self, status: &str, loading: bool) {
        let section = &self.kde_connect.section;
        while let Some(child) = section.first_child() {
            section.remove(&child);
        }
        section.append(
            &gtk::Label::builder()
                .label(tr("KDE Connect"))
                .xalign(0.0)
                .css_classes(["sidebar-heading"])
                .build(),
        );
        let devices = self.kde_connect.devices.borrow();
        if loading {
            let activity = super::loading_indicator(status);
            activity.set_margin_start(10);
            activity.set_visible(true);
            section.append(&activity);
        } else if devices.is_empty() {
            section.append(
                &gtk::Label::builder()
                    .label(status)
                    .xalign(0.0)
                    .wrap(true)
                    .margin_start(10)
                    .margin_end(10)
                    .css_classes(["dim-label"])
                    .build(),
            );
        }
        for device in devices.iter().cloned() {
            let button = place(&device.name, "phone-symbolic");
            button.set_tooltip_text(Some(&if device.browse {
                tr("Browse files on this device")
            } else {
                tr("This device does not offer file browsing")
            }));
            self.setup_place_menu(&button, PlaceTarget::Device(device.clone()));
            let weak = self.weak.clone();
            button.connect_clicked(move |_| {
                if let Some(state) = weak.upgrade() {
                    state.open_kde_device(device.clone(), PlaceAction::Open);
                }
            });
            section.append(&button);
        }
        self.kde_connect.connecting.set_margin_start(10);
        section.append(&self.kde_connect.connecting);
    }

    pub(super) fn kde_share_devices(&self) -> Vec<Device> {
        self.kde_connect
            .devices
            .borrow()
            .iter()
            .filter(|device| device.share)
            .cloned()
            .collect()
    }

    pub(super) fn share_with_kde(&self, device: Device, files: Vec<gio::File>) {
        if !self.data.borrow().kde_connect {
            return;
        }
        let weak = self.weak.clone();
        glib::spawn_future_local(async move {
            let result = send_files(&device, &files).await;
            if let Some(state) = weak.upgrade() {
                match result {
                    Ok(()) => state.toast(&tr("Files handed off to KDE Connect.")),
                    Err(error) => state.kde_error(&tr("Could not send files"), &error),
                }
            }
        });
    }

    pub(super) fn open_kde_device(&self, device: Device, action: PlaceAction) {
        if matches!(action, PlaceAction::Properties) {
            self.show_place_info(
                &device.name,
                &if device.browse {
                    tr("KDE Connect device with filesystem browsing enabled.")
                } else {
                    tr("KDE Connect device with filesystem browsing disabled.")
                },
            );
            return;
        }
        if !device.browse {
            self.toast(&tr(
                "Enable filesystem browsing on this device in KDE Connect.",
            ));
            return;
        }
        if self.kde_connect.mounting.borrow().is_some() {
            return;
        }
        self.kde_connect.connecting.set_visible(true);
        let weak = self.weak.clone();
        let from = self.current();
        self.kde_connect
            .mounting
            .replace(Some(glib::spawn_future_local(async move {
                let result = mount_device(&device).await;
                let Some(state) = weak.upgrade() else { return };
                state.kde_connect.mounting.take();
                state.kde_connect.connecting.set_visible(false);
                if state.data.borrow().kde_connect
                    && (matches!(action, PlaceAction::NewWindow) || state.current().equal(&from))
                {
                    match result {
                        Ok((root, folders)) => {
                            let mut mounts = state.kde_mounts.borrow_mut();
                            if !mounts.iter().any(|known| known.equal(&root)) {
                                mounts.push(root);
                            }
                            drop(mounts);
                            state.choose_kde_folder(&device.name, folders, action);
                        }
                        Err(error) => state.kde_error(&tr("Could not browse the device"), &error),
                    }
                }
            })));
    }

    fn choose_kde_folder(
        &self,
        name: &str,
        folders: Vec<(String, gio::File)>,
        action: PlaceAction,
    ) {
        if let [(_, folder)] = folders.as_slice() {
            self.perform_place_action(folder.clone(), action);
            return;
        }
        let Some(window) = self.window.upgrade() else {
            return;
        };
        let dialog = adw::AlertDialog::builder()
            .heading(name)
            .body(tr("Choose a shared folder."))
            .build();
        dialog.add_response("cancel", &tr("Cancel"));
        dialog.set_close_response("cancel");
        let choices = gtk::Box::new(gtk::Orientation::Vertical, 4);
        let scroll = self.scroller(&choices);
        scroll.set_max_content_height(280);
        scroll.set_propagate_natural_height(true);
        for (label, folder) in folders {
            let button = place(&label, "folder-remote-symbolic");
            let weak = self.weak.clone();
            let dialog = dialog.downgrade();
            button.connect_clicked(move |_| {
                if let Some(dialog) = dialog.upgrade() {
                    dialog.close();
                }
                if let Some(state) = weak.upgrade()
                    && state.data.borrow().kde_connect
                {
                    state.perform_place_action(folder.clone(), action);
                }
            });
            choices.append(&button);
        }
        dialog.set_extra_child(Some(&scroll));
        dialog.present(Some(&window));
    }

    fn kde_error(&self, message: &str, error: &glib::Error) {
        self.toast(&format!(
            "{message}: {}",
            glib::markup_escape_text(error.message())
        ));
    }
}

async fn send_files(device: &Device, files: &[gio::File]) -> Result<(), glib::Error> {
    let mut uris = Vec::with_capacity(files.len());
    for file in files {
        if !file.is_native()
            || file
                .query_info_future(
                    "standard::type",
                    gio::FileQueryInfoFlags::NONE,
                    glib::Priority::DEFAULT,
                )
                .await?
                .file_type()
                != gio::FileType::Regular
        {
            return Err(glib::Error::new(
                gio::IOErrorEnum::NotSupported,
                &tr("Choose local files to send."),
            ));
        }
        uris.push(file.uri().to_string());
    }
    let bus = gio::bus_get_future(gio::BusType::Session).await?;
    call(
        &bus,
        &format!("{}/share", device.path()),
        SHARE,
        "shareUrls",
        Some(&(uris,).to_variant()),
    )
    .await
}

async fn mount_device(
    device: &Device,
) -> Result<(gio::File, Vec<(String, gio::File)>), glib::Error> {
    let bus = gio::bus_get_future(gio::BusType::Session).await?;
    let path = format!("{}/sftp", device.path());
    let (mounted,): (bool,) = call(&bus, &path, SFTP, "mountAndWait", None).await?;
    if !mounted {
        let reason: Result<(String,), _> = call(&bus, &path, SFTP, "getMountError", None).await;
        let message = match reason {
            Ok((reason,)) if !reason.is_empty() => reason,
            _ => tr("Check the device’s storage permissions and whether SSHFS is installed."),
        };
        return Err(glib::Error::new(gio::IOErrorEnum::Failed, &message));
    }
    let (folder,): (String,) = call(&bus, &path, SFTP, "mountPoint", None).await?;
    if !Path::new(&folder).is_absolute() {
        return Err(glib::Error::new(
            gio::IOErrorEnum::InvalidData,
            &tr("KDE Connect returned an invalid mount point."),
        ));
    }
    let root = Path::new(&folder);
    let directories: Result<(HashMap<String, glib::Variant>,), _> =
        call(&bus, &path, SFTP, "getDirectories", None).await;
    let mut folders = Vec::new();
    if let Ok((directories,)) = directories {
        for (path, label) in &directories {
            let path = Path::new(path);
            if path.starts_with(root)
                && !path
                    .components()
                    .any(|part| part == std::path::Component::ParentDir)
                && let Some(label) = label.str()
            {
                folders.push((label.to_string(), gio::File::for_path(path)));
            }
        }
    }
    if folders.is_empty() {
        folders.push((device.name.clone(), gio::File::for_path(root)));
    } else {
        folders.sort_by(|a, b| a.0.cmp(&b.0));
    }
    Ok((gio::File::for_path(root), folders))
}
