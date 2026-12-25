use super::{Entry, Error, Scratch, archive_input, prepare_files, run_7z};
use gettextrs::gettext as tr;
use gtk::{gio, glib, prelude::*};
use std::{
    cell::RefCell,
    collections::{BTreeMap, HashMap},
    path::{Component, Path, PathBuf},
};

struct Member {
    selector: String,
    directory: bool,
    size: i64,
    modified: Option<String>,
}

struct Index {
    members: BTreeMap<PathBuf, Member>,
    children: HashMap<PathBuf, Vec<PathBuf>>,
}

impl Index {
    fn parse(listing: &[u8]) -> Result<Self, Error> {
        let listing = std::str::from_utf8(listing)
            .map_err(|_| Error::Failed(tr("The archive listing is not valid UTF-8.")))?;
        let mut members = BTreeMap::new();
        for block in listing.split("\n\n") {
            let mut fields = block
                .lines()
                .skip_while(|line| line.is_empty() || line.starts_with("Enter password"));
            let Some(raw) = fields.next().and_then(|line| line.strip_prefix("Path = ")) else {
                continue;
            };
            let mut directory = raw.ends_with('/');
            let mut size = None;
            let mut modified = None;
            let mut special = false;
            for (key, value) in fields.filter_map(|line| line.split_once(" = ")) {
                match key {
                    "Folder" => directory = value == "+",
                    "Size" => size = value.parse::<i64>().ok(),
                    "Modified" if !value.is_empty() => modified = Some(value.to_owned()),
                    "Symbolic Link" | "Hard Link" if !value.is_empty() => special = true,
                    "Mode" => special |= !value.starts_with(['d', '-']),
                    "Attributes" => {
                        directory |= value
                            .split_whitespace()
                            .next()
                            .is_some_and(|v| v.starts_with('D'));
                        special |= value
                            .split_whitespace()
                            .any(|v| v.len() == 10 && v.starts_with('l'));
                    }
                    _ => {}
                }
            }
            let path = Path::new(raw);
            if special
                || path
                    .components()
                    .any(|part| !matches!(part, Component::Normal(_) | Component::CurDir))
            {
                continue;
            }
            let relative: PathBuf = path
                .components()
                .filter_map(|part| match part {
                    Component::Normal(name) => Some(name),
                    _ => None,
                })
                .collect();
            if relative.as_os_str().is_empty() {
                continue;
            }
            let selector = raw.trim_end_matches('/');
            let mut parent = relative.parent().unwrap();
            let mut raw_parent = selector;
            while !parent.as_os_str().is_empty() {
                let Some((prefix, _)) = raw_parent.rsplit_once('/') else {
                    break;
                };
                raw_parent = prefix;
                members.entry(parent.to_owned()).or_insert_with(|| Member {
                    selector: raw_parent.to_owned(),
                    directory: true,
                    size: 0,
                    modified: None,
                });
                parent = parent.parent().unwrap();
            }
            members.insert(
                relative,
                Member {
                    selector: selector.to_owned(),
                    directory,
                    size: size.unwrap_or_default(),
                    modified,
                },
            );
        }

        let mut children: HashMap<PathBuf, Vec<PathBuf>> = HashMap::new();
        for path in members.keys() {
            children
                .entry(path.parent().unwrap().to_owned())
                .or_default()
                .push(path.clone());
        }
        Ok(Self { members, children })
    }
}

pub(crate) struct Archive {
    pub root: gio::File,
    pub source: gio::File,
    input: PathBuf,
    input_stamp: InputStamp,
    index: Index,
    password: RefCell<Option<String>>,
    directory: tempfile::TempDir,
}

#[derive(PartialEq, Eq)]
struct InputStamp {
    identity: Option<glib::GString>,
    size: i64,
    modified: u64,
    modified_usec: u32,
}

impl InputStamp {
    async fn read(input: &Path) -> Result<Self, Error> {
        let info = gio::File::for_path(input)
            .query_info_future(
                "id::file,standard::size,time::modified,time::modified-usec",
                gio::FileQueryInfoFlags::NONE,
                glib::Priority::DEFAULT,
            )
            .await?;
        Ok(Self {
            identity: info.attribute_string("id::file"),
            size: info.size(),
            modified: info.attribute_uint64("time::modified"),
            modified_usec: info.attribute_uint32("time::modified-usec"),
        })
    }

    async fn verify(&self, input: &Path) -> Result<(), Error> {
        if &Self::read(input).await? != self {
            return Err(Error::Failed(tr(
                "The archive changed. Open it again to refresh its contents.",
            )));
        }
        Ok(())
    }
}

impl Archive {
    pub(super) async fn browse(
        input: PathBuf,
        source: gio::File,
        password: Option<&str>,
        cancel: &gio::Cancellable,
    ) -> Result<Self, Error> {
        let directory = Scratch::new("refiled-archive-", &glib::user_runtime_dir())?;
        let root = directory
            .path()
            .join("view")
            .join(source.basename().unwrap_or_default());
        let input = archive_input(input, directory.path(), password, cancel).await?;
        let input_stamp = InputStamp::read(&input).await?;
        let listing = run_7z(&input, None, None, password, cancel).await?;
        let index = gio::spawn_blocking(move || Index::parse(&listing))
            .await
            .map_err(|_| Error::Failed(tr("Could not read the archive listing.")))??;
        input_stamp.verify(&input).await?;
        cancel.set_error_if_cancelled()?;
        Ok(Self {
            root: gio::File::for_path(root),
            source,
            input,
            input_stamp,
            index,
            password: RefCell::new(password.map(str::to_owned)),
            directory: directory.into_directory(),
        })
    }

    fn relative(&self, file: &gio::File) -> Option<PathBuf> {
        if file.equal(&self.root) {
            Some(PathBuf::new())
        } else {
            self.root.relative_path(file)
        }
    }

    fn entry_at(&self, path: &Path, member: &Member) -> Entry {
        let file = if path.as_os_str().is_empty() {
            self.root.clone()
        } else {
            self.root.child(path)
        };
        let name = file.basename().unwrap_or_default();
        let display = name.to_string_lossy();
        let info = gio::FileInfo::new();
        info.set_name(&name);
        info.set_display_name(&display);
        info.set_is_hidden(display.starts_with('.'));
        info.set_file_type(if member.directory {
            gio::FileType::Directory
        } else {
            gio::FileType::Regular
        });
        info.set_size(member.size);
        info.set_attribute_boolean("access::can-read", true);
        if !member.directory {
            let (mime, _) = gio::content_type_guess(Some(&name), None);
            info.set_content_type(&mime);
        }
        if let Some(time) = &member.modified
            && let Ok(date) = glib::DateTime::from_iso8601(
                &time.replacen(' ', "T", 1),
                Some(&glib::TimeZone::local()),
            )
        {
            info.set_modification_date_time(&date);
        }
        let entry = Entry { file, info };
        entry.info.set_icon(&entry.icon());
        entry
    }

    pub(crate) fn entry(&self, file: &gio::File) -> Option<Entry> {
        let path = self.relative(file)?;
        if path.as_os_str().is_empty() {
            return Some(self.entry_at(
                &path,
                &Member {
                    directory: true,
                    selector: String::new(),
                    size: 0,
                    modified: None,
                },
            ));
        }
        Some(self.entry_at(&path, self.index.members.get(&path)?))
    }

    pub(crate) async fn scan(
        &self,
        folder: &gio::File,
        mut on_batch: impl FnMut(&[Entry], usize),
    ) -> Result<Vec<Entry>, glib::Error> {
        let not_directory = || {
            glib::Error::new(
                gio::IOErrorEnum::NotDirectory,
                &tr("Folder not found in the archive."),
            )
        };
        let relative = self.relative(folder).ok_or_else(not_directory)?;
        if !relative.as_os_str().is_empty()
            && !self
                .index
                .members
                .get(&relative)
                .is_some_and(|member| member.directory)
        {
            return Err(not_directory());
        }
        let mut entries = Vec::new();
        if let Some(children) = self.index.children.get(&relative) {
            for batch in children.chunks(128) {
                let first = entries.len();
                entries.extend(
                    batch
                        .iter()
                        .map(|path| self.entry_at(path, &self.index.members[path])),
                );
                on_batch(&entries, first);
                if children.len() > 128 {
                    crate::files::yield_to_ui().await;
                }
            }
        }
        Ok(entries)
    }

    pub(crate) async fn search(
        &self,
        folder: &gio::File,
        query: &str,
        show_hidden: bool,
        mut publish: impl FnMut(Vec<Entry>),
    ) {
        let Some(relative) = self.relative(folder) else {
            return;
        };
        let query = glib::casefold(query);
        let mut pending = vec![relative];
        let mut matches = Vec::new();
        let mut checked = 0;
        while let Some(folder) = pending.pop() {
            for path in self.index.children.get(&folder).into_iter().flatten() {
                let name = path.file_name().unwrap_or_default().to_string_lossy();
                if show_hidden || !name.starts_with('.') {
                    let member = &self.index.members[path];
                    if member.directory {
                        pending.push(path.clone());
                    }
                    if glib::casefold(&name).contains(query.as_str()) {
                        matches.push(self.entry_at(path, member));
                    }
                }
                checked += 1;
                if checked == 256 {
                    if !matches.is_empty() {
                        publish(std::mem::take(&mut matches));
                    }
                    crate::files::yield_to_ui().await;
                    checked = 0;
                }
            }
        }
        if !matches.is_empty() {
            publish(matches);
        }
    }

    pub(crate) async fn folder_stats(&self, folder: &gio::File) -> (u64, u64) {
        let Some(relative) = self.relative(folder) else {
            return (0, 0);
        };
        let mut count = 0;
        let mut size = 0_u64;
        let mut pending = vec![relative];
        while let Some(folder) = pending.pop() {
            for path in self.index.children.get(&folder).into_iter().flatten() {
                let member = &self.index.members[path];
                if member.directory {
                    pending.push(path.clone());
                }
                count += 1;
                size = size.saturating_add(member.size.max(0) as u64);
                if count % 1024 == 0 {
                    crate::files::yield_to_ui().await;
                }
            }
        }
        (count, size)
    }

    pub(super) async fn materialize(
        &self,
        files: &[gio::File],
        password: Option<&str>,
        cancel: &gio::Cancellable,
    ) -> Result<Vec<gio::File>, Error> {
        cancel.set_error_if_cancelled()?;
        self.input_stamp.verify(&self.input).await?;
        let missing = || Error::Failed(tr("Item not found in the archive."));
        let paths: Vec<_> = files
            .iter()
            .map(|file| self.relative(file).ok_or_else(missing))
            .collect::<Result<_, _>>()?;
        let saved = self.password.borrow().clone();
        let password = password.or(saved.as_deref());
        let transfer = Scratch::new("item-", self.directory.path())?;
        let selection = if paths.iter().any(|path| path.as_os_str().is_empty()) {
            None
        } else {
            let mut selectors = String::new();
            for path in &paths {
                let member = self.index.members.get(path).ok_or_else(missing)?;
                selectors.push_str(&member.selector);
                selectors.push('\n');
            }
            let file = transfer.path().join("selection");
            std::fs::write(&file, selectors)?;
            Some(file)
        };
        // Keep the selector file outside the directory writable by the archive process.
        let output = transfer
            .path()
            .join("contents")
            .join(self.root.basename().unwrap_or_default());
        std::fs::create_dir_all(&output)?;
        run_7z(
            &self.input,
            Some(&output),
            selection.as_deref(),
            password,
            cancel,
        )
        .await?;
        self.input_stamp.verify(&self.input).await?;
        let paths = gio::spawn_blocking(move || {
            prepare_files(&output)?;
            let paths: Vec<_> = paths.into_iter().map(|path| output.join(path)).collect();
            if paths.iter().any(|path| !path.exists()) {
                return Err(Error::Failed(tr(
                    "Item could not be read from the archive.",
                )));
            }
            Ok(paths)
        })
        .await
        .map_err(|_| Error::Failed(tr("Could not prepare the archive contents.")))??;
        cancel.set_error_if_cancelled()?;
        let published = paths.into_iter().map(gio::File::for_path).collect();
        self.password.replace(password.map(str::to_owned));
        transfer.retain_in_parent();
        Ok(published)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn index_infers_directories_and_keeps_literal_selectors() {
        let index = Index::parse(
            b"\nEnter password:\nPath = ./docs/sub/@report*.txt\nSize = 123\nMode = -rw-r--r--\n\n\
              Path = empty\nFolder = +\nSize = 0\n\n\
              Path = ../outside.txt\nSize = 42\n\n\
              Path = /absolute.txt\nSize = 42\n\n\
              Path = link\nAttributes =  lrwxrwxrwx\nSize = 4\n\n",
        )
        .ok()
        .unwrap();
        assert_eq!(
            index.children[Path::new("")],
            [Path::new("docs"), Path::new("empty")]
        );
        assert!(index.members[Path::new("docs")].directory);
        assert_eq!(index.members[Path::new("docs")].selector, "./docs");
        assert_eq!(index.members[Path::new("docs/sub")].selector, "./docs/sub");
        let file = &index.members[Path::new("docs/sub/@report*.txt")];
        assert_eq!(file.selector, "./docs/sub/@report*.txt");
        assert_eq!(file.size, 123);
    }
}
