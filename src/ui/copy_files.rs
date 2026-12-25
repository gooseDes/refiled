use super::operations::delete_tree;
use crate::files::{self, Move};
use gettextrs::gettext as tr;
use gtk::{gio, glib, prelude::*};
use std::{
    ffi::{OsStr, OsString},
    path::Path,
    pin::Pin,
};

pub(super) async fn copy(
    source: &gio::File,
    destination: &gio::File,
    cancel: &gio::Cancellable,
    progress: impl Fn(i64, i64) + Clone + 'static,
) -> Result<(), glib::Error> {
    copy_to(source, destination, false, cancel, progress)
        .await
        .map(|_| ())
}

pub(super) async fn copy_to(
    source: &gio::File,
    destination: &gio::File,
    rename_conflicts: bool,
    cancel: &gio::Cancellable,
    progress: impl Fn(i64, i64) + Clone + 'static,
) -> Result<gio::File, glib::Error> {
    let name = source.basename().ok_or_else(invalid_destination)?;
    check_destination(source, destination).await?;
    cancel.set_error_if_cancelled()?;

    // Copy into a folder we own. Publish it by renaming only after the whole copy succeeds.
    let staging = staging_folder(destination).await?;
    let staged = staging.child("item");
    let result = copy_tree(source.clone(), staged.clone(), cancel.clone(), progress).await;
    let result = if let Err(error) = result {
        Err(error)
    } else {
        let same_folder = source
            .parent()
            .is_some_and(|parent| parent.equal(destination));
        let commit = gio::Cancellable::new();
        let mut index = u32::from(same_folder);
        loop {
            if let Err(error) = cancel.set_error_if_cancelled() {
                break Err(error);
            }
            let target = if index == 0 {
                destination.child(&name)
            } else {
                destination.child(copy_name(name.as_os_str(), index))
            };
            let result = Move {
                from: staged.clone(),
                to: target.clone(),
            }
            .run(&commit, |_, _| {})
            .await;
            match result {
                Err(error)
                    if (same_folder || rename_conflicts)
                        && error.matches(gio::IOErrorEnum::Exists) =>
                {
                    index += 1;
                }
                result => break result.map(|()| target),
            }
        }
    };
    let cleanup = delete_tree(staging, gio::Cancellable::new()).await;
    result.and_then(|target| cleanup.map(|()| target))
}

pub(super) async fn move_file(
    movement: &Move,
    cancel: &gio::Cancellable,
    progress: impl Fn(i64, i64) + Clone + 'static,
) -> Result<Option<glib::Error>, glib::Error> {
    let result = movement.run(cancel, progress.clone()).await;
    if !result
        .as_ref()
        .is_err_and(|error| error.matches(gio::IOErrorEnum::WouldRecurse))
    {
        return result.map(|()| None);
    }
    cross_filesystem_move(movement, cancel, progress).await
}

async fn cross_filesystem_move(
    movement: &Move,
    cancel: &gio::Cancellable,
    progress: impl Fn(i64, i64) + Clone + 'static,
) -> Result<Option<glib::Error>, glib::Error> {
    let source_parent = movement.from.parent().ok_or_else(invalid_destination)?;
    let destination = movement.to.parent().ok_or_else(invalid_destination)?;
    check_destination(&movement.from, &destination).await?;
    cancel.set_error_if_cancelled()?;

    // Keep the source on its own filesystem until the destination copy is complete.
    let target_stage = staging_folder(&destination).await?;
    let cleanup = gio::Cancellable::new();
    let source_stage = match staging_folder(&source_parent).await {
        Ok(folder) => folder,
        Err(error) => {
            let _ = delete_tree(target_stage, cleanup).await;
            return Err(error);
        }
    };
    let parked = Move {
        from: movement.from.clone(),
        to: source_stage.child("item"),
    };
    if let Err(error) = parked.run(&cleanup, |_, _| {}).await {
        let _ = delete_tree(target_stage, cleanup).await;
        let _ = source_stage.delete_future(glib::Priority::DEFAULT).await;
        return Err(error);
    }

    let staged = target_stage.child("item");
    let result = match copy_tree(parked.to.clone(), staged.clone(), cancel.clone(), progress).await
    {
        Ok(()) => {
            Move {
                from: staged,
                to: movement.to.clone(),
            }
            .run(cancel, |_, _| {})
            .await
        }
        Err(error) => Err(error),
    };
    let target_cleanup = delete_tree(target_stage, cleanup.clone()).await;
    if let Err(error) = result {
        if let Err(restore_error) = parked.reverse().run(&cleanup, |_, _| {}).await {
            let message =
                tr("The source is still saved at {}.").replace("{}", &parked.to.parse_name());
            return Err(glib::Error::new(
                gio::IOErrorEnum::Failed,
                &format!("{message} {restore_error}"),
            ));
        }
        let _ = delete_tree(source_stage, cleanup).await;
        return Err(error);
    }

    let source_cleanup = delete_tree(source_stage, cleanup).await;
    Ok(source_cleanup.and(target_cleanup).err())
}

async fn staging_folder(parent: &gio::File) -> Result<gio::File, glib::Error> {
    let folder = parent.child(format!(".refiled-transfer-{}", glib::uuid_string_random()));
    folder
        .make_directory_future(glib::Priority::DEFAULT)
        .await?;
    if folder.is_native() {
        let info = gio::FileInfo::new();
        info.set_attribute_uint32("unix::mode", 0o700);
        let _ = folder
            .set_attributes_future(
                &info,
                gio::FileQueryInfoFlags::NOFOLLOW_SYMLINKS,
                glib::Priority::DEFAULT,
            )
            .await;
    }
    Ok(folder)
}

async fn check_destination(source: &gio::File, destination: &gio::File) -> Result<(), glib::Error> {
    if destination.equal(source) || destination.has_prefix(source) {
        return Err(invalid_destination());
    }
    if let (Some(source), Some(destination)) = (source.path(), destination.path()) {
        let inside = gio::spawn_blocking(move || {
            if !source
                .symlink_metadata()
                .is_ok_and(|metadata| metadata.is_dir())
            {
                return false;
            }
            match (source.canonicalize(), destination.canonicalize()) {
                (Ok(source), Ok(destination)) => destination.starts_with(source),
                _ => false,
            }
        })
        .await
        .unwrap_or(false);
        if inside {
            return Err(invalid_destination());
        }
    }
    Ok(())
}

fn invalid_destination() -> glib::Error {
    glib::Error::new(
        gio::IOErrorEnum::InvalidArgument,
        &tr("A folder cannot be copied into itself."),
    )
}

fn copy_name(name: &OsStr, index: u32) -> OsString {
    let path = Path::new(name);
    let mut copy = path.file_stem().unwrap_or(name).to_os_string();
    let suffix = if index == 1 {
        tr(" (copy)")
    } else {
        tr(" (copy {})").replace("{}", &index.to_string())
    };
    copy.push(suffix);
    if let Some(extension) = path.extension() {
        copy.push(".");
        copy.push(extension);
    }
    copy
}

fn copy_tree(
    source: gio::File,
    target: gio::File,
    cancel: gio::Cancellable,
    progress: impl Fn(i64, i64) + Clone + 'static,
) -> Pin<Box<dyn Future<Output = Result<(), glib::Error>>>> {
    Box::pin(async move {
        cancel.set_error_if_cancelled()?;
        let info = source
            .query_info_future(
                "standard::type",
                gio::FileQueryInfoFlags::NOFOLLOW_SYMLINKS,
                glib::Priority::DEFAULT,
            )
            .await?;
        if info.file_type() == gio::FileType::Directory {
            target
                .make_directory_future(glib::Priority::DEFAULT)
                .await?;
            for entry in files::read_folder(&source).await? {
                copy_tree(
                    entry.file,
                    target.child(entry.info.name()),
                    cancel.clone(),
                    progress.clone(),
                )
                .await?;
            }
            return Ok(());
        }
        let (tx, rx) = futures_channel::oneshot::channel();
        source.copy_async(
            &target,
            gio::FileCopyFlags::NOFOLLOW_SYMLINKS,
            glib::Priority::DEFAULT,
            Some(&cancel),
            Some(Box::new(progress)),
            move |result| {
                let _ = tx.send(result);
            },
        );
        rx.await.unwrap_or_else(|_| {
            Err(glib::Error::new(
                gio::IOErrorEnum::Failed,
                &tr("Copy did not complete."),
            ))
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn copies_a_directory_without_overwriting_or_following_symlinks() {
        let temporary = tempfile::tempdir().unwrap();
        let path = temporary.path();
        fs::create_dir_all(path.join("folder/child")).unwrap();
        fs::write(path.join("folder/child/file"), "original").unwrap();
        std::os::unix::fs::symlink("child", path.join("folder/link")).unwrap();
        std::os::unix::fs::symlink(path.join("folder/child"), path.join("alias")).unwrap();
        let root = gio::File::for_path(path);
        let source = root.child("folder");
        let cancel = gio::Cancellable::new();
        let context = glib::MainContext::new();
        context
            .with_thread_default(|| {
                context.block_on(async {
                    assert!(
                        copy(&source, &root.child("alias"), &cancel, |_, _| {})
                            .await
                            .is_err()
                    );
                    copy(&source, &root, &cancel, |_, _| {}).await.unwrap();
                    let destination = path.join("folder (copy)");
                    assert_eq!(
                        fs::read_to_string(destination.join("child/file")).unwrap(),
                        "original"
                    );
                    assert!(fs::read_link(destination.join("link")).is_ok());
                    fs::write(destination.join("child/file"), "independent").unwrap();
                    copy(&source, &root, &cancel, |_, _| {}).await.unwrap();
                    assert_eq!(
                        fs::read_to_string(destination.join("child/file")).unwrap(),
                        "independent"
                    );
                    assert!(path.join("folder (copy 2)/child/file").exists());
                    fs::create_dir(path.join("destination")).unwrap();
                    fs::create_dir(path.join("destination/folder")).unwrap();
                    let result =
                        copy(&source, &root.child("destination"), &cancel, |_, _| {}).await;
                    assert!(result.is_err());
                    assert_eq!(
                        path.join("destination/folder").read_dir().unwrap().count(),
                        0
                    );
                    assert_eq!(path.join("destination").read_dir().unwrap().count(), 1);
                })
            })
            .unwrap();
    }

    #[test]
    fn moves_and_undoes_a_folder_between_local_filesystems() {
        use std::os::unix::fs::MetadataExt;
        let source_root = tempfile::tempdir().unwrap();
        let Ok(destination_root) = tempfile::tempdir_in("/dev/shm") else {
            return;
        };
        if fs::metadata(source_root.path()).unwrap().dev()
            == fs::metadata(destination_root.path()).unwrap().dev()
        {
            return;
        }
        let source = source_root.path().join("folder");
        let destination = destination_root.path().join("folder");
        fs::create_dir_all(source.join("subfolder")).unwrap();
        fs::write(source.join("subfolder/file"), "test").unwrap();
        let change = Move {
            from: gio::File::for_path(&source),
            to: gio::File::for_path(&destination),
        };
        let cancel = gio::Cancellable::new();
        let context = glib::MainContext::new();
        context
            .with_thread_default(|| {
                context.block_on(async {
                    assert!(
                        move_file(&change, &cancel, |_, _| {})
                            .await
                            .unwrap()
                            .is_none()
                    );
                    assert!(!source.exists());
                    assert_eq!(
                        fs::read_to_string(destination.join("subfolder/file")).unwrap(),
                        "test"
                    );
                    assert!(
                        move_file(&change.reverse(), &cancel, |_, _| {})
                            .await
                            .unwrap()
                            .is_none()
                    );
                    assert!(!destination.exists());
                    assert_eq!(
                        fs::read_to_string(source.join("subfolder/file")).unwrap(),
                        "test"
                    );
                })
            })
            .unwrap();
    }
}
