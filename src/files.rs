use gio::prelude::*;
use gtk::{gio, glib};

pub const ATTRIBUTES: &str = "standard::name,standard::display-name,standard::type,standard::is-hidden,standard::is-symlink,standard::size,standard::fast-content-type,time::modified,time::modified-usec,trash::orig-path,access::can-execute,unix::mode";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SortField {
    #[default]
    Name,
    Modified,
    Size,
    Type,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(default)]
pub struct SortOrder {
    pub field: SortField,
    pub descending: bool,
    pub folders_first: bool,
}

impl Default for SortOrder {
    fn default() -> Self {
        Self {
            field: SortField::Name,
            descending: false,
            folders_first: true,
        }
    }
}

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

    pub fn content_type(&self) -> Option<glib::GString> {
        self.info
            .attribute_string("standard::content-type")
            .or_else(|| self.info.attribute_string("standard::fast-content-type"))
    }

    pub fn icon(&self) -> gio::Icon {
        if self.is_folder() {
            special_folder_icon(&self.file, false)
                .unwrap_or_else(|| gio::ThemedIcon::new("folder").upcast())
        } else {
            self.content_type()
                .map(|mime| gio::content_type_get_icon(&mime))
                .unwrap_or_else(|| gio::ThemedIcon::new("text-x-generic").upcast())
        }
    }

    pub fn uri(&self) -> glib::GString {
        self.file.uri()
    }
}

pub fn special_folder_icon(file: &gio::File, symbolic: bool) -> Option<gio::Icon> {
    use glib::UserDirectory::*;
    thread_local! {
        static LOCATIONS: Vec<(gio::File, &'static str)> = {
            let home = glib::home_dir();
            let mut folders = vec![(gio::File::for_path(&home), "user-home")];
            folders.extend([
                (Desktop, "user-desktop"),
                (Documents, "folder-documents"),
                (Downloads, "folder-download"),
                (Music, "folder-music"),
                (Pictures, "folder-pictures"),
                (PublicShare, "folder-publicshare"),
                (Templates, "folder-templates"),
                (Videos, "folder-videos"),
            ].into_iter().filter_map(|(dir, icon)| {
                let path = glib::user_special_dir(dir).filter(|path| *path != home)?;
                Some((gio::File::for_path(path), icon))
            }));
            folders
        };
    }
    if !file.is_native() {
        return None;
    }
    LOCATIONS.with(|folders| {
        let (_, name) = folders.iter().find(|(folder, _)| folder.equal(file))?;
        let symbolic_name = format!("{name}-symbolic");
        let names = if symbolic {
            [symbolic_name.as_str(), "folder-symbolic", *name, "folder"]
        } else {
            [*name, "folder", symbolic_name.as_str(), "folder-symbolic"]
        };
        Some(gio::ThemedIcon::from_names(&names).upcast())
    })
}

pub async fn read_folder(folder: &gio::File) -> Result<Vec<Entry>, glib::Error> {
    read_sorted_folder(folder, SortOrder::default()).await
}

pub async fn read_sorted_folder(
    folder: &gio::File,
    order: SortOrder,
) -> Result<Vec<Entry>, glib::Error> {
    let entries = scan_folder(folder, false, |_, _| {}).await?;
    sort_entries(entries, order).await
}

pub async fn scan_folder(
    folder: &gio::File,
    remote: bool,
    mut on_batch: impl FnMut(&[Entry], usize),
) -> Result<Vec<Entry>, glib::Error> {
    let enumerator = folder
        .enumerate_children_future(
            ATTRIBUTES,
            gio::FileQueryInfoFlags::NONE,
            glib::Priority::LOW,
        )
        .await?;
    let mut entries = Vec::new();
    loop {
        let first_new = entries.len();
        let size = if remote && first_new == 0 {
            32
        } else if remote {
            128
        } else {
            256
        };
        let batch = enumerator
            .next_files_future(size, glib::Priority::LOW)
            .await?;
        if batch.is_empty() {
            break;
        }
        for info in batch {
            let entry = Entry {
                file: enumerator.child(&info),
                info,
            };
            entries.push(entry);
        }
        on_batch(&entries, first_new);
    }

    Ok(entries)
}

#[derive(PartialEq, Eq, PartialOrd, Ord)]
enum SortValue {
    Name,
    Modified(u64, u32),
    Size(i64),
    Type(String),
}

pub async fn sort_entries(
    entries: Vec<Entry>,
    order: SortOrder,
) -> Result<Vec<Entry>, glib::Error> {
    // FileInfo stays on its owning thread. Only plain sort data moves to the worker.
    let mut input = Vec::with_capacity(entries.len());
    for (batch, chunk) in entries.chunks(1024).enumerate() {
        if batch != 0 {
            yield_to_ui().await;
        }
        input.extend(chunk.iter().map(|entry| {
            let folder = entry.is_folder();
            let value = match order.field {
                SortField::Name => SortValue::Name,
                SortField::Modified => SortValue::Modified(
                    entry.info.attribute_uint64("time::modified"),
                    entry.info.attribute_uint32("time::modified-usec"),
                ),
                SortField::Size => SortValue::Size(if folder { 0 } else { entry.info.size() }),
                SortField::Type => SortValue::Type(if folder {
                    "inode/directory".to_string()
                } else {
                    entry
                        .content_type()
                        .map(|mime| mime.to_string())
                        .unwrap_or_default()
                }),
            };
            (
                order.folders_first && !folder,
                entry.name().to_string(),
                value,
            )
        }));
    }
    let sort = move || {
        let mut keyed: Vec<_> = input
            .into_iter()
            .enumerate()
            .map(|(index, (group, name, value))| {
                (group, glib::FilenameCollationKey::from(name), value, index)
            })
            .collect();
        keyed.sort_unstable_by(|a, b| {
            let primary = if order.field == SortField::Name {
                a.1.cmp(&b.1)
            } else {
                a.2.cmp(&b.2)
            };
            a.0.cmp(&b.0)
                .then(if order.descending {
                    primary.reverse()
                } else {
                    primary
                })
                .then_with(|| a.1.cmp(&b.1))
                .then_with(|| a.3.cmp(&b.3))
        });
        keyed
            .into_iter()
            .map(|(_, _, _, index)| index)
            .collect::<Vec<_>>()
    };
    let indices = if entries.len() <= 512 {
        sort()
    } else {
        gio::spawn_blocking(sort)
            .await
            .map_err(|_| glib::Error::new(gio::IOErrorEnum::Failed, "Could not sort the folder"))?
    };
    let mut entries: Vec<_> = entries.into_iter().map(Some).collect();
    let mut sorted = Vec::with_capacity(entries.len());
    for (batch, chunk) in indices.chunks(2048).enumerate() {
        if batch != 0 {
            yield_to_ui().await;
        }
        sorted.extend(chunk.iter().map(|&index| entries[index].take().unwrap()));
    }
    Ok(sorted)
}

pub(crate) async fn yield_to_ui() {
    glib::timeout_future_with_priority(glib::Priority::LOW, std::time::Duration::ZERO).await;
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
    fn sort_fields_respect_direction_and_keep_folder_groups_independent() {
        fn entry(name: &str, folder: bool, size: i64, modified: u64, mime: &str) -> Entry {
            let info = gio::FileInfo::new();
            info.set_display_name(name);
            info.set_file_type(if folder {
                gio::FileType::Directory
            } else {
                gio::FileType::Regular
            });
            info.set_size(size);
            info.set_attribute_uint64("time::modified", modified);
            info.set_content_type(mime);
            Entry {
                file: gio::File::for_path(format!("/tmp/{name}")),
                info,
            }
        }

        let context = glib::MainContext::new();
        context
            .with_thread_default(|| {
                context.block_on(async {
                    let entries = [
                        entry("file10.png", false, 20, 2, "image/png"),
                        entry("file2.txt", false, 10, 4, "text/plain"),
                        entry("z-folder", true, 4000, 3, "inode/directory"),
                    ];
                    for (field, descending, folders_first, expected) in [
                        (
                            SortField::Name,
                            false,
                            true,
                            ["z-folder", "file2.txt", "file10.png"],
                        ),
                        (
                            SortField::Name,
                            true,
                            true,
                            ["z-folder", "file10.png", "file2.txt"],
                        ),
                        (
                            SortField::Modified,
                            true,
                            false,
                            ["file2.txt", "z-folder", "file10.png"],
                        ),
                        (
                            SortField::Size,
                            true,
                            false,
                            ["file10.png", "file2.txt", "z-folder"],
                        ),
                        (
                            SortField::Type,
                            false,
                            true,
                            ["z-folder", "file10.png", "file2.txt"],
                        ),
                    ] {
                        let order = SortOrder {
                            field,
                            descending,
                            folders_first,
                        };
                        let names: Vec<_> = sort_entries(entries.to_vec(), order)
                            .await
                            .unwrap()
                            .iter()
                            .map(|entry| entry.name().to_string())
                            .collect();
                        assert_eq!(names, expected);
                    }
                })
            })
            .unwrap();
    }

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
                    let mut received = 0;
                    let entries = scan_folder(&root, true, |entries, first_new| {
                        assert_eq!(first_new, received);
                        if received == 0 {
                            assert_eq!(entries.len(), 32);
                        }
                        assert!(!entries[first_new..].is_empty());
                        received = entries.len();
                    })
                    .await
                    .unwrap();
                    let entries = sort_entries(entries, SortOrder::default()).await.unwrap();
                    assert_eq!(received, 10_001);
                    assert_eq!(entries.len(), received);
                    assert!(entries[0].is_folder());
                    assert_eq!(entries[1].name(), "entry-00000");
                    assert_eq!(entries.last().unwrap().name(), "entry-09999");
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
