use super::Window;
use crate::files::Entry;
use adw::prelude::*;
use gettextrs::gettext as tr;
use gtk::{gio, glib};
use std::{ffi::OsStr, io};

const MODE: &str = "unix::mode";
const EXECUTE: u32 = 0o111;
const INFO: &str = "standard::type,standard::is-symlink,unix::mode,access::can-execute";

fn extension(entry: &Entry) -> String {
    entry
        .file
        .basename()
        .and_then(|name| name.extension().map(OsStr::to_ascii_lowercase))
        .map(|extension| extension.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn is_program(entry: &Entry) -> bool {
    matches!(
        extension(entry).as_str(),
        "appimage" | "exe" | "com" | "run" | "bin" | "sh" | "bash" | "zsh" | "fish"
    ) || entry.content_type().is_some_and(|mime| {
        matches!(
            mime.as_str(),
            "application/x-executable"
                | "application/x-pie-executable"
                | "application/x-iso9660-appimage"
        ) || gio::content_type_is_a(&mime, "application/x-shellscript")
    })
}

fn regular_file(info: &gio::FileInfo) -> bool {
    info.file_type() == gio::FileType::Regular && !info.is_symlink() && info.has_attribute(MODE)
}

impl Window {
    fn local_program_file(&self, file: &gio::File) -> bool {
        file.is_native() && !self.uses_remote_storage(file) && !self.archive_contains(file)
    }

    pub(super) fn can_run(&self, entry: &Entry) -> bool {
        self.local_program_file(&entry.file)
            && regular_file(&entry.info)
            && entry.info.boolean("access::can-execute")
            && entry.info.attribute_uint32(MODE) & EXECUTE != 0
    }

    pub(super) fn executable_switch(
        &self,
        entry: &Entry,
        mode_row: &adw::ActionRow,
    ) -> Option<adw::SwitchRow> {
        if !self.local_program_file(&entry.file)
            || !regular_file(&entry.info)
            || !(is_program(entry) || entry.info.attribute_uint32(MODE) & EXECUTE != 0)
        {
            return None;
        }
        let row = adw::SwitchRow::builder()
            .title(tr("Execute as Program"))
            .active(entry.info.attribute_uint32(MODE) & EXECUTE != 0)
            .build();
        let file = entry.file.clone();
        let mode_row = mode_row.clone();
        let weak = self.weak.clone();
        row.connect_active_notify(move |row| {
            if !row.is_sensitive() {
                return;
            }
            let active = row.is_active();
            row.set_sensitive(false);
            row.set_subtitle("");
            let row = row.clone();
            let file = file.clone();
            let mode_row = mode_row.clone();
            let weak = weak.clone();
            glib::spawn_future_local(async move {
                match set_executable(&file, active).await {
                    Ok(mode) => {
                        mode_row.set_subtitle(&format!("{:04o}", mode & 0o7777));
                        if let Some(state) = weak.upgrade() {
                            state.load(false);
                        }
                    }
                    Err(error) => {
                        row.set_active(!active);
                        row.set_subtitle(&error.to_string());
                    }
                }
                row.set_sensitive(true);
            });
        });
        Some(row)
    }

    pub(super) fn run_program(&self, file: gio::File) {
        let weak = self.weak.clone();
        glib::spawn_future_local(async move {
            let Some(state) = weak.upgrade() else {
                return;
            };
            let result: Result<(), Box<dyn std::error::Error>> = async {
                let info = file
                    .query_info_future(
                        INFO,
                        gio::FileQueryInfoFlags::NOFOLLOW_SYMLINKS,
                        glib::Priority::DEFAULT,
                    )
                    .await?;
                let entry = Entry { file, info };
                if !state.can_run(&entry) {
                    return Err(io::Error::other(tr("The file is no longer executable.")).into());
                }
                let path = entry.file.path().unwrap();
                let launcher = gio::SubprocessLauncher::new(gio::SubprocessFlags::NONE);
                if let Some(parent) = path.parent() {
                    launcher.set_cwd(parent);
                }
                if matches!(extension(&entry).as_str(), "exe" | "com") {
                    let wine = glib::find_program_in_path("wine").ok_or_else(|| {
                        io::Error::other(tr("Wine is required to run Windows programs."))
                    })?;
                    launcher.spawn(&[wine.as_os_str(), path.as_os_str()])?;
                } else {
                    launcher.spawn(&[path.as_os_str()])?;
                }
                Ok(())
            }
            .await;
            if let Err(error) = result {
                state.toast(&format!(
                    "{} {}",
                    tr("Could not run program:"),
                    glib::markup_escape_text(&error.to_string())
                ));
            }
        });
    }
}

async fn set_executable(file: &gio::File, active: bool) -> Result<u32, glib::Error> {
    let flags = gio::FileQueryInfoFlags::NOFOLLOW_SYMLINKS;
    let info = file
        .query_info_future(INFO, flags, glib::Priority::DEFAULT)
        .await?;
    if !regular_file(&info) {
        return Err(glib::Error::new(
            gio::IOErrorEnum::NotSupported,
            &tr("The file does not support executable permissions."),
        ));
    }
    let mode = info.attribute_uint32(MODE);
    let mode = if active {
        mode | 0o100
    } else {
        mode & !EXECUTE
    };
    let changes = gio::FileInfo::new();
    changes.set_attribute_uint32(MODE, mode & 0o7777);
    file.set_attributes_future(&changes, flags, glib::Priority::DEFAULT)
        .await?;
    Ok(mode)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, os::unix::fs::PermissionsExt};

    #[test]
    fn changes_execute_bits_without_changing_read_write_permissions() {
        let file = tempfile::NamedTempFile::new().unwrap();
        fs::set_permissions(file.path(), fs::Permissions::from_mode(0o640)).unwrap();
        let context = glib::MainContext::new();
        let target = gio::File::for_path(file.path());
        context
            .with_thread_default(|| {
                context.block_on(async {
                    set_executable(&target, true).await.unwrap();
                    assert_eq!(
                        file.as_file().metadata().unwrap().permissions().mode() & 0o777,
                        0o740
                    );
                    fs::set_permissions(file.path(), fs::Permissions::from_mode(0o751)).unwrap();
                    set_executable(&target, false).await.unwrap();
                    assert_eq!(
                        file.as_file().metadata().unwrap().permissions().mode() & 0o777,
                        0o640
                    );
                });
            })
            .unwrap();
    }
}
