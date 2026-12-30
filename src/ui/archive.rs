use super::{Window, copy_files, operations::Job};
use crate::{
    files::{self, Entry},
    storage::Point,
};
use adw::prelude::*;
use gettextrs::gettext as tr;
use gtk::{gio, glib};
use std::{
    ffi::OsString,
    fs, io,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    rc::Rc,
};

mod create;
mod index;
pub(super) use create::{Format as CreateFormat, create};
pub(super) use index::Archive;

struct Unpacked {
    root: gio::File,
    source: gio::File,
    _directory: Scratch,
}

struct Scratch(Option<tempfile::TempDir>);

impl Scratch {
    fn new(prefix: &str, parent: &Path) -> io::Result<Self> {
        tempfile::Builder::new()
            .prefix(prefix)
            .tempdir_in(parent)
            .map(|dir| Self(Some(dir)))
    }

    fn path(&self) -> &Path {
        self.0.as_ref().unwrap().path()
    }

    fn retain_in_parent(mut self) {
        let _ = self.0.take().unwrap().keep();
    }

    fn into_directory(mut self) -> tempfile::TempDir {
        self.0.take().unwrap()
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        if let Some(directory) = self.0.take() {
            gio::spawn_blocking(move || drop(directory));
        }
    }
}

pub(super) enum Error {
    Password,
    Failed(String),
}

pub(super) enum Action {
    Browse {
        from: gio::File,
        new_window: bool,
    },
    Extract {
        destination: gio::File,
        anchor: Option<Point>,
    },
    Launch {
        ask: bool,
    },
    Copy {
        files: Vec<gio::File>,
    },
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
    run_7z(input, Some(output), None, password, cancel).await?;
    Ok(())
}

fn archiver() -> Option<PathBuf> {
    glib::find_program_in_path("7z").or_else(|| glib::find_program_in_path("7zz"))
}

async fn run_7z(
    input: &Path,
    output: Option<&Path>,
    selection: Option<&Path>,
    password: Option<&str>,
    cancel: &gio::Cancellable,
) -> Result<glib::Bytes, Error> {
    let sandbox = glib::find_program_in_path("bwrap")
        .ok_or_else(|| Error::Failed(tr("Bubblewrap is required to open archives.")))?;
    let archiver =
        archiver().ok_or_else(|| Error::Failed(tr("7-Zip is required to open archives.")))?;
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
    if let Some(output) = output {
        args.extend(["--bind".into(), output.into(), "/output".into()]);
        args.extend(["--chdir", "/output"].map(OsString::from));
    }
    if let Some(selection) = selection {
        args.extend(["--ro-bind".into(), selection.into(), "/selection".into()]);
    }
    args.push("--".into());
    args.push(archiver.into());
    if output.is_some() {
        args.extend(["x", "-y", "-bd", "-bso0", "-bsp0", "-spd", "-ssc"].map(OsString::from));
        if selection.is_some() {
            args.extend(["-scsUTF-8", "-i@/selection"].map(OsString::from));
        }
    } else {
        args.extend(["l", "-slt", "-ba", "-sccUTF-8"].map(OsString::from));
    }
    args.push("--".into());
    args.push(sandbox_input.into());
    args.insert(0, sandbox.into());

    cancel.set_error_if_cancelled()?;
    let process = gio::Subprocess::newv(
        &args.iter().map(OsString::as_os_str).collect::<Vec<_>>(),
        gio::SubprocessFlags::STDIN_PIPE
            | if output.is_some() {
                gio::SubprocessFlags::STDOUT_SILENCE
            } else {
                gio::SubprocessFlags::STDOUT_PIPE
            }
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
    let (stdout, stderr) = result?;
    if process.is_successful() {
        return Ok(stdout.unwrap_or_else(|| glib::Bytes::from_static(b"")));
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

async fn archive_input(
    input: PathBuf,
    temp: &Path,
    password: Option<&str>,
    cancel: &gio::Cancellable,
) -> Result<PathBuf, Error> {
    if !compressed_tar(&input.to_string_lossy().to_ascii_lowercase()) {
        return Ok(input);
    }
    let wrapper = temp.join("wrapper");
    fs::create_dir(&wrapper)?;
    extract(&input, &wrapper, password, cancel).await?;
    let mut contents = fs::read_dir(&wrapper)?;
    match contents.next().transpose()? {
        Some(entry) if entry.file_type()?.is_file() && contents.next().is_none() => {
            Ok(entry.path())
        }
        _ => Err(Error::Failed(tr(
            "The compressed file does not contain a single TAR archive.",
        ))),
    }
}

async fn unpack(
    input: PathBuf,
    source: gio::File,
    password: Option<&str>,
    cancel: &gio::Cancellable,
) -> Result<Unpacked, Error> {
    let filename = input
        .file_name()
        .ok_or_else(|| Error::Failed(tr("The archive has no file name.")))?;
    let directory = Scratch::new("refiled-archive-", &glib::user_runtime_dir())?;
    let root = directory.path().join("view").join(filename);
    fs::create_dir_all(&root)?;
    let input = archive_input(input, directory.path(), password, cancel).await?;
    extract(&input, &root, password, cancel).await?;
    let extracted = root.clone();
    gio::spawn_blocking(move || prepare_files(&extracted))
        .await
        .map_err(|_| Error::Failed(tr("Could not prepare the archive contents.")))??;
    cancel.set_error_if_cancelled()?;
    Ok(Unpacked {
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

    pub(super) fn archive_for(&self, file: &gio::File) -> Option<Rc<Archive>> {
        self.archives
            .borrow()
            .iter()
            .find(|archive| file.equal(&archive.root) || file.has_prefix(&archive.root))
            .cloned()
    }

    pub(super) fn archive_contains(&self, file: &gio::File) -> bool {
        self.archive_for(file).is_some()
    }

    async fn archive_file(
        &self,
        file: &gio::File,
        password: Option<&str>,
        cancel: &gio::Cancellable,
    ) -> Result<gio::File, Error> {
        let Some(archive) = self.archive_for(file) else {
            return Ok(file.clone());
        };
        let result = archive
            .materialize(std::slice::from_ref(file), None, cancel)
            .await;
        let files = if matches!(result, Err(Error::Password)) && password.is_some() {
            archive
                .materialize(std::slice::from_ref(file), password, cancel)
                .await?
        } else {
            result?
        };
        Ok(files.into_iter().next().unwrap())
    }

    pub(super) fn in_archive(&self) -> bool {
        self.archive_contains(&self.current())
    }

    pub(super) fn parent_location(&self, file: &gio::File) -> Option<gio::File> {
        self.archive_source(file)
            .map_or_else(|| file.parent(), |archive| archive.parent())
    }

    pub(super) fn open_archive(&self, file: gio::File, new_window: bool) {
        self.enqueue(Job::Archive {
            file,
            password: None,
            action: Action::Browse {
                from: self.current(),
                new_window,
            },
        });
    }

    pub(super) fn extract_archive(&self, file: gio::File, canvas: bool, choose_folder: bool) {
        let Some(parent) = file.parent() else {
            return;
        };
        let anchor = canvas.then(|| self.stored_position(&file)).flatten();
        if !choose_folder {
            self.enqueue(Job::Archive {
                file,
                password: None,
                action: Action::Extract {
                    destination: parent,
                    anchor,
                },
            });
            return;
        }
        let Some(window) = self.window.upgrade() else {
            return;
        };
        let initial = if self.archive_contains(&parent) {
            gio::File::for_path(glib::home_dir())
        } else {
            parent.clone()
        };
        let dialog = gtk::FileDialog::builder()
            .title(tr("Extract To"))
            .accept_label(tr("Extract"))
            .initial_folder(&initial)
            .modal(true)
            .build();
        let blur = self.native_modal();
        let response = dialog.select_folder_future(Some(&window));
        let weak = self.weak.clone();
        glib::spawn_future_local(async move {
            let result = response.await;
            drop(blur);
            let Some(state) = weak.upgrade() else {
                return;
            };
            match result {
                Ok(destination) => {
                    let anchor = anchor.filter(|_| destination.equal(&parent));
                    state.enqueue(Job::Archive {
                        file,
                        password: None,
                        action: Action::Extract {
                            destination,
                            anchor,
                        },
                    });
                }
                Err(error) if error.matches(gtk::DialogError::Failed) => {
                    state.toast(&glib::markup_escape_text(&error.to_string()));
                }
                Err(_) => {}
            }
        });
    }

    pub(super) async fn run_archive(
        &self,
        file: gio::File,
        password: Option<String>,
        action: Action,
        cancel: &gio::Cancellable,
    ) {
        if let Action::Extract { destination, .. } = &action
            && (self.archive_contains(destination) || destination.has_uri_scheme("trash"))
        {
            self.toast(&tr("Choose a writable folder to extract the archive."));
            return;
        }
        let (label, failure) = match &action {
            Action::Extract { .. } => (tr("Extracting archive…"), tr("Could not extract archive:")),
            Action::Browse { .. } => (tr("Reading archive…"), tr("Could not open archive:")),
            Action::Launch { .. } | Action::Copy { .. } => (
                tr("Reading archive items…"),
                tr("Could not read archive items:"),
            ),
        };
        self.progress.set_text(Some(&label));
        let progress = self.progress.clone();
        let mut pulse = Some(glib::timeout_add_local(
            std::time::Duration::from_millis(110),
            move || {
                progress.pulse();
                glib::ControlFlow::Continue
            },
        ));
        let result = self
            .perform_archive_action(&file, password.as_deref(), &action, cancel, &mut pulse)
            .await;
        if let Some(pulse) = pulse {
            pulse.remove();
        }
        if cancel.is_cancelled() {
            return;
        }
        match result {
            Ok(()) => {}
            Err(Error::Password) => self.ask_archive_password(file, action, password.is_some()),
            Err(Error::Failed(error)) => {
                self.toast(&format!("{failure} {}", glib::markup_escape_text(&error)));
            }
        }
    }

    async fn perform_archive_action(
        &self,
        file: &gio::File,
        password: Option<&str>,
        action: &Action,
        cancel: &gio::Cancellable,
        pulse: &mut Option<glib::SourceId>,
    ) -> Result<(), Error> {
        if let Action::Copy { files } = action {
            let mut readable = Vec::with_capacity(files.len());
            let mut groups: Vec<(Rc<Archive>, Vec<gio::File>)> = Vec::new();
            for item in files {
                if let Some(archive) = self.archive_for(item) {
                    if let Some((_, group)) = groups
                        .iter_mut()
                        .find(|(other, _)| Rc::ptr_eq(&archive, other))
                    {
                        group.push(item.clone());
                    } else {
                        groups.push((archive, vec![item.clone()]));
                    }
                } else {
                    readable.push(item.clone());
                }
            }
            for (archive, group) in groups {
                readable.extend(archive.materialize(&group, password, cancel).await?);
            }
            cancel.set_error_if_cancelled()?;
            self.put_on_clipboard(readable, false);
            return Ok(());
        }

        let resolved = self.archive_file(file, password, cancel).await?;
        if let Action::Launch { ask } = action {
            cancel.set_error_if_cancelled()?;
            self.launch_file(&resolved, *ask);
            return Ok(());
        }
        let input = resolved
            .path()
            .ok_or_else(|| Error::Failed(tr("Choose a local archive.")))?;
        match action {
            Action::Browse { from, new_window } => {
                let result = Archive::browse(input, file.clone(), password, cancel).await;
                if *new_window || self.current().equal(from) {
                    let archive = result?;
                    let root = archive.root.clone();
                    self.archives.borrow_mut().push(Rc::new(archive));
                    if *new_window {
                        self.open_in_new_window(root);
                    } else {
                        self.navigate(root);
                    }
                }
            }
            Action::Extract {
                destination,
                anchor,
            } => {
                let archive = unpack(input, file.clone(), password, cancel).await?;
                // The item-copy phase updates determinate progress instead of pulsing.
                if let Some(pulse) = pulse.take() {
                    pulse.remove();
                }
                return self
                    .publish_archive(&archive, destination, *anchor, cancel)
                    .await;
            }
            _ => unreachable!(),
        }
        Ok(())
    }

    async fn publish_archive(
        &self,
        archive: &Unpacked,
        destination: &gio::File,
        anchor: Option<Point>,
        cancel: &gio::Cancellable,
    ) -> Result<(), Error> {
        let entries = files::read_folder(&archive.root).await?;
        let count = entries.len() as f64;
        let mut published = Vec::new();
        let mut result = Ok(());
        for (index, entry) in entries.into_iter().enumerate() {
            if cancel.is_cancelled() {
                break;
            }
            self.progress.set_fraction(index as f64 / count);
            let progress = self.progress.clone();
            match copy_files::copy_to(&entry.file, destination, true, cancel, move |done, size| {
                if size > 0 {
                    progress.set_fraction(
                        ((index as f64 + done as f64 / size as f64) / count).clamp(0.0, 1.0),
                    );
                }
            })
            .await
            {
                Ok(target) => published.push(target),
                Err(error) => {
                    result = Err(error.into());
                    break;
                }
            }
        }
        if let Some(anchor) = anchor
            && !published.is_empty()
        {
            let anchor = self.stored_position(&archive.source).unwrap_or(anchor);
            self.place_files_near(destination, anchor, published);
        }
        if result.is_ok() && !cancel.is_cancelled() {
            self.toast(&tr("Archive extracted."));
        }
        result
    }

    fn ask_archive_password(&self, file: gio::File, action: Action, retry: bool) {
        let Some(window) = self.window.upgrade() else {
            return;
        };
        let (instruction, accept) = match action {
            Action::Browse { .. } => (tr("Enter the password to open this archive."), tr("Open")),
            Action::Extract { .. } => (
                tr("Enter the password to extract this archive."),
                tr("Extract"),
            ),
            Action::Launch { .. } | Action::Copy { .. } => (
                tr("Enter the password to read the selected archive items."),
                tr("Continue"),
            ),
        };
        let dialog = adw::AlertDialog::builder()
            .heading(tr("Archive Password"))
            .body(if retry {
                tr("The password was rejected. Try again.")
            } else {
                instruction
            })
            .build();
        let password = gtk::PasswordEntry::builder()
            .show_peek_icon(true)
            .placeholder_text(tr("Password"))
            .activates_default(true)
            .build();
        dialog.set_extra_child(Some(&password));
        dialog.set_focus(Some(&password));
        dialog.add_responses(&[("cancel", &tr("Cancel")), ("open", &accept)]);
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
                state.enqueue(Job::Archive {
                    file,
                    password: Some(value),
                    action,
                });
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
