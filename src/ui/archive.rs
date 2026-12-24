use super::{Window, operations::Job};
use crate::files::Entry;
use adw::prelude::*;
use gettextrs::gettext as tr;
use gtk::{gio, glib};
use std::{
    ffi::OsString,
    fs, io,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
};

pub(super) struct Archive {
    pub root: gio::File,
    pub source: gio::File,
    _directory: tempfile::TempDir,
}

pub(super) enum Error {
    Password,
    Failed(String),
}

impl From<io::Error> for Error {
    fn from(error: io::Error) -> Self {
        Self::Failed(error.to_string())
    }
}

impl From<glib::Error> for Error {
    fn from(error: glib::Error) -> Self {
        Self::Failed(error.to_string())
    }
}

pub(super) fn supported(entry: &Entry) -> bool {
    if !entry.file.is_native() || entry.info.file_type() != gio::FileType::Regular {
        return false;
    }
    let name = entry.name().to_ascii_lowercase();
    [
        ".zip",
        ".7z",
        ".rar",
        ".tar",
        ".tar.gz",
        ".tgz",
        ".tar.bz2",
        ".tbz",
        ".tbz2",
        ".tar.xz",
        ".txz",
        ".tar.zst",
        ".tzst",
        ".tar.lzma",
        ".gz",
        ".bz2",
        ".xz",
        ".zst",
        ".cab",
        ".cpio",
        ".ar",
    ]
    .iter()
    .any(|suffix| name.ends_with(suffix))
}

fn compressed_tar(name: &str) -> bool {
    [
        ".tgz",
        ".tbz",
        ".tbz2",
        ".txz",
        ".tzst",
        ".tar.gz",
        ".tar.bz2",
        ".tar.xz",
        ".tar.zst",
        ".tar.lzma",
    ]
    .iter()
    .any(|suffix| name.ends_with(suffix))
}

async fn extract(
    input: &Path,
    output: &Path,
    password: Option<&str>,
    cancel: &gio::Cancellable,
) -> Result<(), Error> {
    let sandbox = glib::find_program_in_path("bwrap")
        .ok_or_else(|| Error::Failed(tr("Bubblewrap is required to open archives.")))?;
    let archiver = glib::find_program_in_path("7z")
        .or_else(|| glib::find_program_in_path("7zz"))
        .ok_or_else(|| Error::Failed(tr("7-Zip is required to open archives.")))?;
    let filename = input
        .file_name()
        .ok_or_else(|| Error::Failed(tr("The archive has no file name.")))?;
    // The extractor only gets the selected file, system binaries, and a private output directory.
    let mut args: Vec<OsString> = [
        "--unshare-all",
        "--die-with-parent",
        "--clearenv",
        "--setenv",
        "LC_ALL",
        "C.UTF-8",
        "--setenv",
        "PATH",
        "/usr/bin",
        "--ro-bind",
        "/usr",
        "/usr",
        "--symlink",
        "usr/bin",
        "/bin",
        "--ro-bind",
        "/lib",
        "/lib",
        "--ro-bind",
        "/lib64",
        "/lib64",
        "--proc",
        "/proc",
        "--dev",
        "/dev",
        "--tmpfs",
        "/tmp",
        "--dir",
        "/input",
        "--ro-bind",
    ]
    .into_iter()
    .map(OsString::from)
    .collect();
    let sandbox_input = Path::new("/input").join(filename);
    args.push(input.into());
    args.push(sandbox_input.clone().into());
    args.push("--bind".into());
    args.push(output.into());
    args.extend(["/output", "--chdir", "/output", "--"].map(OsString::from));
    args.push(archiver.into());
    args.extend(["x", "-y", "-bd", "-bso0", "-bsp0", "--"].map(OsString::from));
    args.push(sandbox_input.into());
    args.insert(0, sandbox.into());

    cancel.set_error_if_cancelled()?;
    let process = gio::Subprocess::newv(
        &args.iter().map(OsString::as_os_str).collect::<Vec<_>>(),
        gio::SubprocessFlags::STDIN_PIPE
            | gio::SubprocessFlags::STDOUT_SILENCE
            | gio::SubprocessFlags::STDERR_PIPE,
    )?;
    let child = process.clone();
    let handler = cancel.connect_cancelled_local(move |_| child.force_exit());
    // 7-Zip reads the password prompt from stdin, so the password never appears in argv.
    let input = glib::Bytes::from_owned(format!("{}\n", password.unwrap_or_default()).into_bytes());
    let result = process.communicate_future(Some(&input)).await;
    if let Some(handler) = handler {
        cancel.disconnect_cancelled(handler);
    }
    cancel.set_error_if_cancelled()?;
    let (_, stderr) = result?;
    if process.is_successful() {
        return Ok(());
    }
    let details = stderr
        .as_ref()
        .map(|bytes| String::from_utf8_lossy(bytes))
        .unwrap_or_default();
    let reason = details.to_ascii_lowercase();
    if reason.contains("wrong password") || reason.contains("password is incorrect") {
        return Err(Error::Password);
    }
    let message = details
        .lines()
        .find(|line| !line.trim().is_empty())
        .map(|line| line.chars().take(250).collect())
        .unwrap_or_else(|| tr("7-Zip could not read this archive."));
    Err(Error::Failed(message))
}

fn prepare_files(folder: &Path) -> io::Result<()> {
    fs::set_permissions(folder, fs::Permissions::from_mode(0o700))?;
    for entry in fs::read_dir(folder)? {
        let entry = entry?;
        let kind = entry.file_type()?;
        let path = entry.path();
        if kind.is_dir() {
            prepare_files(&path)?;
        } else if kind.is_file() {
            fs::set_permissions(&path, fs::Permissions::from_mode(0o600))?;
        } else {
            fs::remove_file(&path)?;
        }
    }
    Ok(())
}

pub(super) async fn open(
    source: gio::File,
    password: Option<&str>,
    cancel: &gio::Cancellable,
) -> Result<Archive, Error> {
    let input = source
        .path()
        .ok_or_else(|| Error::Failed(tr("Choose a local archive.")))?;
    let filename = input
        .file_name()
        .ok_or_else(|| Error::Failed(tr("The archive has no file name.")))?;
    let directory = tempfile::Builder::new()
        .prefix("refiled-archive-")
        .tempdir_in(glib::user_runtime_dir())?;
    let root = directory.path().join("view").join(filename);
    fs::create_dir_all(&root)?;
    if compressed_tar(&filename.to_string_lossy().to_ascii_lowercase()) {
        let wrapper = directory.path().join("wrapper");
        fs::create_dir(&wrapper)?;
        extract(&input, &wrapper, password, cancel).await?;
        let mut contents = fs::read_dir(&wrapper)?;
        let first = contents.next().transpose()?;
        let inner: PathBuf = match first {
            Some(entry) if entry.file_type()?.is_file() && contents.next().is_none() => {
                entry.path()
            }
            _ => {
                return Err(Error::Failed(tr(
                    "The compressed file does not contain a single TAR archive.",
                )));
            }
        };
        extract(&inner, &root, password, cancel).await?;
        fs::remove_file(inner)?;
    } else {
        extract(&input, &root, password, cancel).await?;
    }
    let extracted = root.clone();
    gio::spawn_blocking(move || prepare_files(&extracted))
        .await
        .map_err(|_| Error::Failed(tr("Could not prepare the archive contents.")))??;
    cancel.set_error_if_cancelled()?;
    Ok(Archive {
        root: gio::File::for_path(root),
        source,
        _directory: directory,
    })
}

impl Window {
    pub(super) fn archive_source(&self, root: &gio::File) -> Option<gio::File> {
        self.archives
            .borrow()
            .iter()
            .find(|archive| root.equal(&archive.root))
            .map(|archive| archive.source.clone())
    }

    pub(super) fn archive_contains(&self, file: &gio::File) -> bool {
        self.archives
            .borrow()
            .iter()
            .any(|archive| file.equal(&archive.root) || file.has_prefix(&archive.root))
    }

    pub(super) fn in_archive(&self) -> bool {
        self.archive_contains(&self.current())
    }

    pub(super) fn parent_location(&self, file: &gio::File) -> Option<gio::File> {
        self.archive_source(file)
            .map_or_else(|| file.parent(), |archive| archive.parent())
    }

    pub(super) fn open_archive(&self, file: gio::File, password: Option<String>) {
        self.enqueue(Job::OpenArchive {
            file,
            password,
            from: self.current(),
        });
    }

    pub(super) fn ask_archive_password(&self, file: gio::File, retry: bool) {
        let Some(window) = self.window.upgrade() else {
            return;
        };
        let dialog = adw::AlertDialog::builder()
            .heading(tr("Archive Password"))
            .body(if retry {
                tr("The password was rejected. Try again.")
            } else {
                tr("Enter the password to open this archive.")
            })
            .build();
        let password = gtk::PasswordEntry::builder()
            .show_peek_icon(true)
            .placeholder_text(tr("Password"))
            .activates_default(true)
            .build();
        dialog.set_extra_child(Some(&password));
        dialog.set_focus(Some(&password));
        dialog.add_responses(&[("cancel", &tr("Cancel")), ("open", &tr("Open"))]);
        dialog.set_close_response("cancel");
        dialog.set_default_response(Some("open"));
        dialog.set_response_appearance("open", adw::ResponseAppearance::Suggested);
        let weak = self.weak.clone();
        let response = dialog.choose_future(Some(&window));
        glib::spawn_future_local(async move {
            if response.await == "open"
                && let Some(state) = weak.upgrade()
            {
                let value = password.text().to_string();
                password.set_text("");
                state.open_archive(file, Some(value));
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    #[test]
    fn preview_keeps_regular_files_and_discards_symbolic_links() {
        let directory = tempfile::tempdir().unwrap();
        let archive = directory.path().join("contents");
        fs::create_dir(&archive).unwrap();
        let external = directory.path().join("external");
        fs::write(&external, "outside").unwrap();
        let entry = archive.join("file");
        fs::write(&entry, "inside").unwrap();
        fs::set_permissions(&entry, fs::Permissions::from_mode(0o755)).unwrap();
        let link = archive.join("link");
        symlink(&external, &link).unwrap();

        prepare_files(&archive).unwrap();

        assert_eq!(fs::read_to_string(entry).unwrap(), "inside");
        assert_eq!(fs::read_to_string(external).unwrap(), "outside");
        assert!(!link.is_symlink());
    }
}
