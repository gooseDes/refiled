use crate::files;
use gtk::{gio, glib};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::{self, BufReader, BufWriter, Write},
    os::unix::ffi::{OsStrExt, OsStringExt},
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
};

#[derive(Serialize, Deserialize)]
pub(crate) struct Snapshot {
    deferred: Vec<PathBuf>,
    #[serde(default)]
    hidden_folders: Vec<PathBuf>,
    rows: Vec<Record>,
}

#[derive(Serialize, Deserialize)]
struct Record {
    #[serde(with = "path_bytes")]
    path: PathBuf,
    name: String,
    hidden: bool,
}

mod path_bytes {
    use super::*;

    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Data {
        Text(String),
        Bytes(Vec<u8>),
    }

    pub(super) fn serialize<S: serde::Serializer>(
        path: &Path,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        if let Some(text) = path.to_str() {
            serializer.serialize_str(text)
        } else {
            serializer.serialize_bytes(path.as_os_str().as_bytes())
        }
    }

    pub(super) fn deserialize<'de, D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> Result<PathBuf, D::Error> {
        Ok(match Data::deserialize(deserializer)? {
            Data::Text(value) => value.into(),
            Data::Bytes(value) => std::ffi::OsString::from_vec(value).into(),
        })
    }
}

pub(crate) fn index_path() -> PathBuf {
    glib::user_cache_dir().join("refiled/name-index-v1.json")
}

pub(crate) fn deferred_paths(mounts: impl IntoIterator<Item = PathBuf>) -> Vec<PathBuf> {
    let mut deferred = vec![PathBuf::from("/mnt"), "/media".into(), "/run/media".into()];
    deferred.extend(
        mounts
            .into_iter()
            .filter(|path| path != Path::new("/") && !files::excluded_global_path(path)),
    );
    if let Ok(table) = fs::read_to_string("/proc/self/mountinfo") {
        deferred.extend(table.lines().filter_map(|line| {
            let (fields, filesystem) = line.split_once(" - ")?;
            let kind = filesystem.split_whitespace().next()?;
            let remote = kind.starts_with("fuse.")
                || matches!(
                    kind,
                    "autofs" | "cifs" | "smb3" | "nfs" | "nfs4" | "9p" | "ceph" | "davfs"
                );
            if !remote {
                return None;
            }
            let encoded = fields.split_whitespace().nth(4)?;
            let mut decoded = Vec::new();
            let mut bytes = encoded.bytes();
            while let Some(byte) = bytes.next() {
                if byte == b'\\' {
                    let digits: Vec<_> = bytes.by_ref().take(3).collect();
                    let octal = std::str::from_utf8(&digits).ok()?;
                    decoded.push(u8::from_str_radix(octal, 8).ok()?);
                } else {
                    decoded.push(byte);
                }
            }
            let path = PathBuf::from(std::ffi::OsString::from_vec(decoded));
            (path != Path::new("/") && !files::excluded_global_path(&path)).then_some(path)
        }));
    }
    coalesce_paths(deferred)
}

pub(crate) fn coalesce_paths(mut paths: Vec<PathBuf>) -> Vec<PathBuf> {
    paths.sort_unstable();
    let mut roots: Vec<PathBuf> = Vec::new();
    for path in paths {
        if !roots.last().is_some_and(|root| path.starts_with(root)) {
            roots.push(path);
        }
    }
    roots
}

impl Snapshot {
    pub(crate) fn build(
        root: PathBuf,
        deferred: Vec<PathBuf>,
        cancel: &AtomicBool,
    ) -> Option<Self> {
        let mut rows = Vec::new();
        let mut hidden_folders = Vec::new();
        let mut pending = vec![root];
        while let Some(folder) = pending.pop() {
            if cancel.load(Ordering::Relaxed) {
                return None;
            }
            let Ok(children) = fs::read_dir(folder) else {
                continue;
            };
            for child in children.flatten() {
                if cancel.load(Ordering::Relaxed) {
                    return None;
                }
                let path = child.path();
                if files::excluded_global_path(&path)
                    || deferred.iter().any(|root| path.starts_with(root))
                {
                    continue;
                }
                let name = child.file_name();
                let hidden = name.as_bytes().starts_with(b".");
                if child.file_type().is_ok_and(|kind| kind.is_dir()) {
                    if hidden {
                        hidden_folders.push(path.clone());
                    } else {
                        pending.push(path.clone());
                    }
                }
                rows.push(Record {
                    path,
                    name: glib::casefold(name.to_string_lossy()).to_string(),
                    hidden,
                });
            }
        }
        Some(Self {
            deferred,
            hidden_folders,
            rows,
        })
    }

    pub(crate) fn read(path: &Path) -> Option<Self> {
        serde_json::from_reader(BufReader::new(fs::File::open(path).ok()?)).ok()
    }

    pub(crate) fn save(&self, path: &Path, cancel: &AtomicBool) -> io::Result<()> {
        let parent = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
        fs::create_dir_all(parent)?;
        let mut temporary = tempfile::NamedTempFile::new_in(parent)?;
        {
            let mut file = BufWriter::new(temporary.as_file_mut());
            serde_json::to_writer(&mut file, self)?;
            file.flush()?;
        }
        if !cancel.load(Ordering::Relaxed) {
            temporary.persist(path)?;
        }
        Ok(())
    }

    pub(crate) fn matches(
        &self,
        query: &str,
        show_hidden: bool,
        current: Vec<PathBuf>,
    ) -> (Vec<gio::File>, Vec<PathBuf>) {
        let query = glib::casefold(query);
        let deferred = coalesce_paths(self.deferred.iter().cloned().chain(current).collect());
        let matches = self
            .rows
            .iter()
            .filter(|row| {
                (show_hidden || !row.hidden)
                    && row.name.contains(query.as_str())
                    && !deferred.iter().any(|root| row.path.starts_with(root))
            })
            .map(|row| gio::File::for_path(&row.path))
            .collect();
        let live = if show_hidden {
            coalesce_paths(
                deferred
                    .into_iter()
                    .chain(self.hidden_folders.iter().cloned())
                    .collect(),
            )
        } else {
            deferred
        };
        (matches, live)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gio::prelude::FileExt;

    #[test]
    fn persisted_index_matches_names_and_defers_mounts() {
        let fixture = tempfile::tempdir().unwrap();
        let root = fixture.path();
        for directory in ["nested", ".hidden", "mount"] {
            fs::create_dir(root.join(directory)).unwrap();
            fs::write(root.join(directory).join("Фото.txt"), "").unwrap();
        }
        let output = root.join("index");
        let cancel = AtomicBool::new(false);
        let index = Snapshot::build(root.to_owned(), vec![root.join("mount")], &cancel).unwrap();
        index.save(&output, &cancel).unwrap();
        let reloaded = Snapshot::read(&output).unwrap();
        let (matches, deferred) = reloaded.matches("ФОТО", false, Vec::new());
        assert_eq!(matches.len(), 1);
        assert_eq!(matches[0].path(), Some(root.join("nested/Фото.txt")));
        assert_eq!(deferred, [root.join("mount")]);
        let (matches, live) = reloaded.matches("фото", true, Vec::new());
        assert_eq!(matches.len(), 1);
        assert!(live.contains(&root.join(".hidden")));
        assert!(
            reloaded
                .matches("фото", false, vec![root.join("nested")])
                .0
                .is_empty()
        );
        cancel.store(true, Ordering::Relaxed);
        assert!(Snapshot::build(root.to_owned(), Vec::new(), &cancel).is_none());
    }
}
