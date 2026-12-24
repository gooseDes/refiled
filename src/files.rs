use gio::prelude::*;
use gtk::{gio, glib};

pub const ATTRIBUTES: &str = "standard::name,standard::display-name,standard::type,standard::icon,standard::is-hidden,standard::is-symlink,standard::size,standard::content-type,time::modified,time::modified-usec,thumbnail::path,thumbnail::is-valid,trash::orig-path";

#[derive(Clone, Debug)]
pub struct Entry {
    pub file: gio::File,
    pub info: gio::FileInfo,
}

impl Entry {
    pub fn name(&self) -> glib::GString {
        self.info.display_name()
    }

    pub fn is_folder(&self) -> bool {
        self.info.file_type() == gio::FileType::Directory
    }

    pub fn is_hidden(&self) -> bool {
        self.info.is_hidden()
    }

    pub fn uri(&self) -> glib::GString {
        self.file.uri()
    }
}

pub async fn read_folder(folder: &gio::File) -> Result<Vec<Entry>, glib::Error> {
    let enumerator = folder
        .enumerate_children_future(
            ATTRIBUTES,
            gio::FileQueryInfoFlags::NONE,
            glib::Priority::DEFAULT,
        )
        .await?;
    let mut entries = Vec::new();
    loop {
        let batch = enumerator
            .next_files_future(256, glib::Priority::DEFAULT)
            .await?;
        if batch.is_empty() {
            break;
        }
        entries.extend(batch.into_iter().map(|info| Entry {
            file: enumerator.child(&info),
            info,
        }));
    }
    let mut keyed: Vec<_> = entries
        .into_iter()
        .map(|entry| {
            (
                !entry.is_folder(),
                glib::FilenameCollationKey::from(entry.name()),
                entry,
            )
        })
        .collect();
    keyed.sort_by(|a, b| (&a.0, &a.1).cmp(&(&b.0, &b.1)));
    Ok(keyed.into_iter().map(|(_, _, entry)| entry).collect())
}

#[derive(Clone, Debug)]
pub struct Move {
    pub from: gio::File,
    pub to: gio::File,
}

impl Move {
    pub fn into(from: &gio::File, folder: &gio::File) -> Option<Self> {
        let name = from.basename()?;
        let to = folder.child(name);
        if to.equal(from) || folder.equal(from) || folder.has_prefix(from) {
            return None;
        }
        Some(Self {
            from: from.clone(),
            to,
        })
    }

    pub fn reverse(&self) -> Self {
        Self {
            from: self.to.clone(),
            to: self.from.clone(),
        }
    }

    pub async fn run(
        &self,
        cancel: &gio::Cancellable,
        progress: impl FnMut(i64, i64) + 'static,
    ) -> Result<(), glib::Error> {
        let (tx, rx) = futures_channel::oneshot::channel();
        self.from.move_async(
            &self.to,
            gio::FileCopyFlags::NOFOLLOW_SYMLINKS,
            glib::Priority::DEFAULT,
            Some(cancel),
            Some(Box::new(progress)),
            move |result| {
                let _ = tx.send(result);
            },
        );
        rx.await.unwrap_or_else(|_| {
            Err(glib::Error::new(
                gio::IOErrorEnum::Failed,
                "Move did not complete",
            ))
        })
    }
}

pub fn global_search_roots() -> Vec<gio::File> {
    let mut roots = vec![gio::File::for_path("/"), gio::File::for_path("/run/media")];
    roots.extend(
        gio::VolumeMonitor::get()
            .mounts()
            .into_iter()
            .map(|mount| mount.root())
            .filter(|file| file.path().is_some_and(|path| !excluded_global_path(&path))),
    );
    roots
}

pub fn excluded_global_path(path: &std::path::Path) -> bool {
    path.starts_with("/proc")
        || path.starts_with("/sys")
        || path.starts_with("/dev")
        || (path.starts_with("/run") && !path.starts_with("/run/media"))
}

pub async fn search(
    roots: Vec<gio::File>,
    query: String,
    show_hidden: bool,
    global: bool,
    mut batch: impl FnMut(Vec<Entry>),
) {
    use std::collections::{HashSet, VecDeque};
    let query = glib::casefold(query);
    let mut pending: VecDeque<_> = roots.into();
    let mut visited = HashSet::new();
    while let Some(folder) = pending.pop_front() {
        if !visited.insert(folder.uri()) {
            continue;
        }
        let Ok(enumerator) = folder
            .enumerate_children_future(
                ATTRIBUTES,
                gio::FileQueryInfoFlags::NONE,
                glib::Priority::LOW,
            )
            .await
        else {
            continue;
        };
        while let Ok(infos) = enumerator.next_files_future(128, glib::Priority::LOW).await {
            if infos.is_empty() {
                break;
            }
            let mut matches = Vec::new();
            for info in infos {
                let entry = Entry {
                    file: enumerator.child(&info),
                    info,
                };
                if (!show_hidden && entry.is_hidden())
                    || (global
                        && entry
                            .file
                            .path()
                            .is_some_and(|path| excluded_global_path(&path)))
                {
                    continue;
                }
                if entry.is_folder() && !entry.info.is_symlink() {
                    pending.push_back(entry.file.clone());
                }
                if glib::casefold(entry.name()).contains(query.as_str()) {
                    matches.push(entry);
                }
            }
            if !matches.is_empty() {
                batch(matches);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn directory_listing_move_conflict_and_undo() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        fs::create_dir(root.join("folder")).unwrap();
        fs::write(root.join("data"), "original").unwrap();
        fs::write(root.join("folder/data"), "existing").unwrap();
        let context = glib::MainContext::new();
        context
            .with_thread_default(|| {
                context.block_on(async {
                    let base = gio::File::for_path(root);
                    let entries = read_folder(&base).await.unwrap();
                    assert!(entries[0].is_folder());
                    assert!(
                        Move::into(&base.child("folder"), &base.child("folder/nested")).is_none()
                    );
                    let movement = Move::into(&entries[1].file, &entries[0].file).unwrap();
                    let cancel = gio::Cancellable::new();
                    let error = movement.run(&cancel, |_, _| {}).await.unwrap_err();
                    assert!(error.matches(gio::IOErrorEnum::Exists));
                    assert_eq!(
                        fs::read_to_string(root.join("folder/data")).unwrap(),
                        "existing"
                    );
                    fs::remove_file(root.join("folder/data")).unwrap();
                    movement.run(&cancel, |_, _| {}).await.unwrap();
                    assert!(!root.join("data").exists());
                    movement.reverse().run(&cancel, |_, _| {}).await.unwrap();
                    assert_eq!(fs::read_to_string(root.join("data")).unwrap(), "original");
                })
            })
            .unwrap();
    }

    #[test]
    fn large_folders_and_nested_search_use_gio() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        fs::create_dir(root.join("folder")).unwrap();
        fs::write(root.join("folder/Target.txt"), "").unwrap();
        fs::write(root.join("folder/.target-hidden"), "").unwrap();
        for index in 0..10_000 {
            fs::File::create(root.join(format!("entry-{index:05}"))).unwrap();
        }
        let context = glib::MainContext::new();
        context
            .with_thread_default(|| {
                context.block_on(async {
                    let root = gio::File::for_path(root);
                    assert_eq!(read_folder(&root).await.unwrap().len(), 10_001);
                    for (show_hidden, expected) in [(false, 1), (true, 2)] {
                        let mut results = Vec::new();
                        search(
                            vec![root.clone()],
                            "target".into(),
                            show_hidden,
                            false,
                            |batch| results.extend(batch),
                        )
                        .await;
                        assert_eq!(results.len(), expected);
                        assert!(results.iter().all(|entry| {
                            entry.file.parent().unwrap().equal(&root.child("folder"))
                        }));
                    }
                })
            })
            .unwrap();
    }

    #[test]
    fn keeps_mounted_media_when_excluding_virtual_roots() {
        use std::path::Path;
        for path in ["/proc/1", "/sys/devices", "/dev/pts", "/run/user/1000"] {
            assert!(excluded_global_path(Path::new(path)));
        }
        for path in [
            "/run/media/user/disk",
            "/media/disk",
            "/run-media",
            "/devnote",
        ] {
            assert!(!excluded_global_path(Path::new(path)));
        }
    }
}
