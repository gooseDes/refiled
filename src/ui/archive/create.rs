use super::{Scratch, archiver};
use crate::ui::{
    Window,
    conversion::{self, Result},
    operations::Job,
    tools,
};
use adw::prelude::*;
use gettextrs::gettext as tr;
use gtk::{gio, glib};
use std::{ffi::OsStr, io, path::Path};

#[derive(Clone, Copy)]
pub(in crate::ui) enum Format {
    Zip,
    SevenZip,
}

impl Format {
    fn extension(self) -> &'static str {
        match self {
            Self::Zip => "zip",
            Self::SevenZip => "7z",
        }
    }
}

impl Window {
    pub(in crate::ui) fn create_archive_dialog(&self, files: Vec<gio::File>) {
        let Some(window) = self.window.upgrade() else {
            return;
        };
        let formats = [Format::Zip, Format::SevenZip];
        let format = adw::ComboRow::builder()
            .title(tr("Archive Format"))
            .model(&gtk::StringList::new(&["ZIP (.zip)", "7z (.7z)"]))
            .build();
        let list = tools::list();
        list.append(&format);
        let dialog = adw::AlertDialog::builder()
            .heading(tr("Compress Files"))
            .extra_child(&list)
            .build();
        dialog.add_responses(&[("cancel", &tr("Cancel")), ("compress", &tr("Compress"))]);
        dialog.set_close_response("cancel");
        dialog.set_default_response(Some("compress"));
        dialog.set_response_appearance("compress", adw::ResponseAppearance::Suggested);

        let weak = self.weak.clone();
        let response = dialog.choose_future(Some(&window));
        glib::spawn_future_local(async move {
            if response.await == "compress"
                && let Some(state) = weak.upgrade()
                && let Some(selected) = formats.get(format.selected() as usize)
            {
                state.enqueue(Job::CreateArchive(files, *selected));
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, process::Command};

    #[test]
    fn archives_selected_files_and_folders_without_replacing_an_existing_archive() {
        let Some(program) = archiver() else {
            return;
        };
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        fs::create_dir(root.join("folder")).unwrap();
        fs::write(root.join("folder/item"), b"nested").unwrap();
        fs::write(root.join("@file[*]"), b"literal").unwrap();

        let selection = [
            gio::File::for_path(root.join("folder")),
            gio::File::for_path(root.join("@file[*]")),
        ];
        let context = glib::MainContext::new();
        context
            .with_thread_default(|| {
                context.block_on(async {
                    let cancel = gio::Cancellable::new();
                    for format in [Format::Zip, Format::SevenZip] {
                        let ext = format.extension();
                        let existing = root.join(format!("Archive.{ext}"));
                        fs::write(&existing, b"existing").unwrap();
                        let output = create(&selection, format, &cancel).await.unwrap();
                        assert_eq!(
                            output.path().unwrap(),
                            root.join(format!("Archive (2).{ext}"))
                        );
                        assert_eq!(fs::read(&existing).unwrap(), b"existing");
                        let listing = Command::new(&program)
                            .args(["l", "-slt", "--"])
                            .arg(output.path().unwrap())
                            .output()
                            .unwrap();
                        assert!(listing.status.success());
                        let listing = String::from_utf8(listing.stdout).unwrap();
                        assert!(listing.lines().any(|line| line == "Path = @file[*]"));
                        assert!(listing.lines().any(|line| line == "Path = folder/item"));
                    }
                });
            })
            .unwrap();
    }
}

pub(in crate::ui) async fn create(
    files: &[gio::File],
    format: Format,
    cancel: &gio::Cancellable,
) -> Result<gio::File> {
    let paths = files
        .iter()
        .map(gio::File::path)
        .collect::<Option<Vec<_>>>()
        .ok_or_else(|| io::Error::other(tr("Select local files or folders to compress.")))?;
    let parent = paths
        .first()
        .and_then(|path| path.parent())
        .and_then(|parent| {
            parent.ancestors().find(|parent| {
                paths
                    .iter()
                    .all(|path| path != parent && path.starts_with(parent))
            })
        })
        .ok_or_else(|| io::Error::other(tr("The selection has no common parent folder.")))?;
    let stem = if let [path] = paths.as_slice() {
        path.file_stem().unwrap_or(path.as_os_str())
    } else {
        OsStr::new("Archive")
    };
    let program =
        archiver().ok_or_else(|| io::Error::other(tr("7-Zip is required to create archives.")))?;
    let directory = Scratch::new(".refiled-compress-", parent)?;
    let output = directory
        .path()
        .join("archive")
        .with_extension(format.extension());
    let kind = format!("-t{}", format.extension());
    let mut args: Vec<&OsStr> = ["a", &kind, "-snl", "-spd", "-sse", "--"]
        .into_iter()
        .map(OsStr::new)
        .collect();
    args.push(output.as_os_str());
    args.extend(paths.iter().filter_map(|path| {
        // Selecting a directory already includes any selected descendants.
        if paths
            .iter()
            .any(|other| path != other && path.starts_with(other))
        {
            return None;
        }
        path.strip_prefix(parent).ok().map(Path::as_os_str)
    }));
    conversion::communicate(
        &program,
        &args,
        Some(parent),
        gio::SubprocessFlags::STDOUT_SILENCE,
        cancel,
    )
    .await?;
    conversion::save_output(&output, parent, stem, format.extension(), cancel).await
}
