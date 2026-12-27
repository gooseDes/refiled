use super::{Window, operations::Job};
use crate::storage::Point;
use gettextrs::gettext as tr;
use gtk::{gdk, gio, glib, prelude::*};
use std::{collections::HashSet, path::Path};

const URI_LIST: &str = "text/uri-list";
const PORTAL_FILES: &str = "application/vnd.portal.filetransfer";
const MOZ_IMAGE_URL: &str = "text/x-moz-url-data";
const MOZ_FILE_PROMISE: &str = "application/x-moz-file-promise";
const IMAGE_FORMATS: &[(&str, &str)] = &[
    ("image/png", "png"),
    ("image/jpeg", "jpg"),
    ("image/webp", "webp"),
    ("image/gif", "gif"),
];

pub(super) struct DroppedFiles {
    pub files: Vec<gio::File>,
    pub temporary: Option<tempfile::TempDir>,
}

enum DropFormat {
    Files,
    NamedData {
        mime: String,
        name: String,
    },
    Image {
        mime: &'static str,
        extension: &'static str,
    },
}

impl DropFormat {
    fn offered(formats: &gdk::ContentFormats) -> Option<Self> {
        for mime in formats.mime_types() {
            if let Some(name) = named_data_filename(&mime) {
                return Some(Self::NamedData {
                    mime: mime.to_string(),
                    name,
                });
            }
        }
        // File lists from file managers take precedence over any accompanying preview.
        let files = formats.contains_type(gdk::FileList::static_type())
            || formats.contain_mime_type(PORTAL_FILES)
            || formats.contain_mime_type(URI_LIST);
        if files && !formats.contain_mime_type(MOZ_FILE_PROMISE) {
            return Some(Self::Files);
        }
        for &(mime, extension) in IMAGE_FORMATS {
            if formats.contain_mime_type(mime) {
                return Some(Self::Image { mime, extension });
            }
        }
        files.then_some(Self::Files)
    }

    async fn read(self, drop: &gdk::Drop) -> Result<DroppedFiles, glib::Error> {
        match self {
            Self::Files => {
                let value = drop
                    .read_value_future(gdk::FileList::static_type(), glib::Priority::DEFAULT)
                    .await?;
                let list = value.get::<gdk::FileList>().map_err(|_| invalid_data())?;
                let mut seen = HashSet::new();
                let files = list
                    .files()
                    .into_iter()
                    .filter(|file| seen.insert(file.uri()))
                    .collect::<Vec<_>>();
                if files.is_empty() {
                    return Err(invalid_data());
                }
                Ok(DroppedFiles {
                    files,
                    temporary: None,
                })
            }
            Self::NamedData { mime, name } => receive_data(drop, &mime, &name).await,
            Self::Image { mime, extension } => {
                let stem = image_name(drop).await.unwrap_or_else(|| tr("Image"));
                receive_data(drop, mime, &format!("{stem}.{extension}")).await
            }
        }
    }
}

fn valid_filename(name: &str) -> bool {
    !matches!(name, "." | "..")
        && !name.contains(['/', '\\'])
        && !name.chars().any(char::is_control)
        && !name.trim().is_empty()
        && name.len() <= 240
}

fn named_data_filename(mime: &str) -> Option<String> {
    let name = mime
        .strip_prefix("application/octet-stream;")?
        .trim()
        .strip_prefix("name=")?;
    let name = name
        .strip_prefix('"')
        .and_then(|name| name.strip_suffix('"'))
        .unwrap_or(name);
    let name = name.replace("\\\"", "\"");
    valid_filename(&name).then_some(name)
}

async fn image_name(drop: &gdk::Drop) -> Option<String> {
    if !drop.formats().contain_mime_type(MOZ_IMAGE_URL) {
        return None;
    }
    let (stream, _) = drop
        .read_future(&[MOZ_IMAGE_URL], glib::Priority::DEFAULT)
        .await
        .ok()?;
    let mut bytes = Vec::new();
    loop {
        let chunk = stream
            .read_bytes_future(1024, glib::Priority::DEFAULT)
            .await
            .ok()?;
        if chunk.is_empty() {
            break;
        }
        bytes.extend_from_slice(&chunk);
        if bytes.len() > 8192 {
            return None;
        }
    }
    image_url_stem(&bytes)
}

fn image_url_stem(bytes: &[u8]) -> Option<String> {
    let url = match std::str::from_utf8(bytes) {
        Ok(text) if !text.contains('\0') => text.to_string(),
        _ => {
            let units = bytes.chunks_exact(2);
            if !units.remainder().is_empty() {
                return None;
            }
            let units: Vec<_> = units
                .map(|pair| u16::from_ne_bytes([pair[0], pair[1]]))
                .collect();
            String::from_utf16(&units).ok()?
        }
    };
    let uri = glib::Uri::parse(
        url.trim_matches(['\u{feff}', '\0']).trim(),
        glib::UriFlags::NONE,
    )
    .ok()?;
    let path = uri.path();
    let stem = Path::new(path.as_str()).file_stem()?.to_str()?;
    valid_filename(stem).then(|| stem.to_string())
}

async fn receive_data(
    drop: &gdk::Drop,
    mime: &str,
    name: &str,
) -> Result<DroppedFiles, glib::Error> {
    let (input, _) = drop.read_future(&[mime], glib::Priority::DEFAULT).await?;
    let temporary = tempfile::tempdir()
        .map_err(|error| glib::Error::new(gio::IOErrorEnum::Failed, &error.to_string()))?;
    let file = gio::File::for_path(temporary.path().join(name));
    let output = file
        .create_future(gio::FileCreateFlags::PRIVATE, glib::Priority::DEFAULT)
        .await?;
    let copied = output
        .splice_future(
            &input,
            gio::OutputStreamSpliceFlags::CLOSE_SOURCE | gio::OutputStreamSpliceFlags::CLOSE_TARGET,
            glib::Priority::DEFAULT,
        )
        .await?;
    if copied == 0 && mime.starts_with("image/") {
        return Err(invalid_data());
    }
    Ok(DroppedFiles {
        files: vec![file],
        temporary: Some(temporary),
    })
}

fn invalid_data() -> glib::Error {
    glib::Error::new(
        gio::IOErrorEnum::InvalidData,
        &tr("The drop contained no file data."),
    )
}

pub(super) fn file_content(files: &[gio::File]) -> gdk::ContentProvider {
    let mut uris = String::new();
    for file in files {
        uris.push_str(&file.uri());
        uris.push_str("\r\n");
    }
    gdk::ContentProvider::new_union(&[
        gdk::ContentProvider::for_value(&gdk::FileList::from_array(files).to_value()),
        gdk::ContentProvider::for_bytes(URI_LIST, &glib::Bytes::from_owned(uris)),
    ])
}

impl Window {
    pub(super) fn file_drop_target(
        &self,
        destination: impl Fn(&Window, Point) -> Option<(gio::File, Option<Point>)> + 'static,
    ) -> gtk::DropTargetAsync {
        let target = gtk::DropTargetAsync::new(None, gdk::DragAction::COPY);
        let weak = self.weak.clone();
        target.connect_accept(move |_, drop| {
            weak.upgrade().is_some_and(|state| {
                !super::canvas::local_drag(drop).is_some_and(|drag| drag.origin.ptr_eq(&state.weak))
                    && !state.in_trash()
                    && !state.in_archive()
                    && DropFormat::offered(&drop.formats()).is_some()
            })
        });
        let weak = self.weak.clone();
        target.connect_drop(move |_, drop, x, y| {
            let Some(state) = weak.upgrade() else {
                return false;
            };
            if state.in_trash() || state.in_archive() {
                return false;
            }
            let Some((destination, anchor)) = destination(&state, Point::new(x, y)) else {
                return false;
            };
            let Some(format) = DropFormat::offered(&drop.formats()) else {
                return false;
            };
            let drop = drop.clone();
            let weak = weak.clone();
            glib::spawn_future_local(async move {
                let result = format.read(&drop).await;
                let state = weak.upgrade();
                let action = if result.is_ok() && state.is_some() {
                    gdk::DragAction::COPY
                } else {
                    gdk::DragAction::empty()
                };
                drop.finish(action);
                if let Some(state) = state {
                    match result {
                        Ok(source) => state.enqueue(Job::CopyDrop {
                            source,
                            destination,
                            anchor,
                        }),
                        Err(error) => state.operation_error(&error),
                    }
                }
            });
            true
        });
        target
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn named_payloads_require_a_single_filename() {
        assert_eq!(
            named_data_filename(r#"application/octet-stream;name="Test #1.png""#).as_deref(),
            Some("Test #1.png")
        );
        assert_eq!(
            named_data_filename(r#"application/octet-stream;name="with \"quotes\".png""#)
                .as_deref(),
            Some(r#"with "quotes".png"#)
        );
        for name in ["../test.png", "/tmp/test.png", r"C:\test.png", "..", ""] {
            assert!(
                named_data_filename(&format!("application/octet-stream;name={name}")).is_none()
            );
        }
    }

    #[test]
    fn browser_image_names_use_the_url_path_without_the_query() {
        let url = "https://example.com/picture%20one.jpg?size=full";
        assert_eq!(
            image_url_stem(url.as_bytes()).as_deref(),
            Some("picture one")
        );
        let utf16: Vec<_> = url.encode_utf16().flat_map(u16::to_ne_bytes).collect();
        assert_eq!(image_url_stem(&utf16).as_deref(), Some("picture one"));
    }
}
