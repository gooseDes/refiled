use crate::files::Entry;
use gtk::{gdk, gdk_pixbuf as pixbuf, gio, glib, prelude::*};
use std::{ffi::OsStr, time::Duration};

const MAX_IMAGE_BYTES: i64 = 64 * 1024 * 1024;
const PREVIEW_SIZE: i32 = 128;

pub(super) fn source_changed(previous: &Entry, next: &Entry) -> bool {
    previous.info.size() != next.info.size()
        || previous.info.file_type() != next.info.file_type()
        || previous.content_type() != next.content_type()
        || previous.info.attribute_uint64("time::modified")
            != next.info.attribute_uint64("time::modified")
        || previous.info.attribute_uint32("time::modified-usec")
            != next.info.attribute_uint32("time::modified-usec")
}

async fn cached(file: &gio::File) -> Option<gio::File> {
    let info = file
        .query_info_future(
            "thumbnail::path,thumbnail::is-valid",
            gio::FileQueryInfoFlags::NONE,
            glib::Priority::LOW,
        )
        .await
        .ok()?;
    info.attribute_byte_string("thumbnail::path")
        .filter(|_| info.boolean("thumbnail::is-valid"))
        .map(gio::File::for_path)
}

pub(super) fn available(entry: &Entry) -> bool {
    entry.file.is_native() && entry.info.file_type() == gio::FileType::Regular
}

pub(super) fn is_video(entry: &Entry) -> bool {
    entry
        .content_type()
        .is_some_and(|content| content.starts_with("video/"))
}

pub(super) async fn load(entry: &Entry, canvas: bool) -> Option<pixbuf::Pixbuf> {
    if entry.info.file_type() != gio::FileType::Regular {
        return None;
    }
    let size = PREVIEW_SIZE;
    if let Some(file) = cached(&entry.file).await
        && let Some(preview) = decode_file(file, size).await
    {
        return Some(preview);
    }

    let content = entry.content_type()?;
    let path = entry.file.path()?;
    let direct = if canvas {
        content.starts_with("image/") && entry.info.size() <= MAX_IMAGE_BYTES
    } else {
        entry.info.size() <= 12 * 1024 * 1024
            && matches!(
                content.as_str(),
                "image/jpeg" | "image/png" | "image/webp" | "image/gif"
            )
    };
    if direct && let Some(preview) = decode_file(entry.file.clone(), size).await {
        return Some(preview);
    }
    let video = content.starts_with("video/");
    if !canvas && !video {
        return None;
    }

    let size = PREVIEW_SIZE.to_string();
    let (program, args): (&str, Vec<&OsStr>) = if content == "application/pdf" {
        (
            "pdftoppm",
            [
                "-f",
                "1",
                "-l",
                "1",
                "-singlefile",
                "-scale-to",
                &size,
                "-png",
            ]
            .into_iter()
            .map(OsStr::new)
            .chain([path.as_os_str()])
            .collect(),
        )
    } else if video
        || content.starts_with("audio/")
        || (content.starts_with("image/") && entry.info.size() <= MAX_IMAGE_BYTES)
    {
        let scale = format!("scale={size}:{size}:force_original_aspect_ratio=decrease");
        let flags = [
            "-nostdin",
            "-v",
            "error",
            "-protocol_whitelist",
            "file,pipe",
            "-i",
        ];
        let stream = if video { "0:V:0" } else { "0:v:0" };
        let options = [
            "-map",
            stream,
            "-an",
            "-frames:v",
            "1",
            "-vf",
            &scale,
            "-threads",
            "1",
            "-c:v",
            "png",
            "-f",
            "image2pipe",
            "pipe:1",
        ];
        return preview_command(
            "ffmpeg",
            flags
                .into_iter()
                .map(OsStr::new)
                .chain([path.as_os_str()])
                .chain(options.into_iter().map(OsStr::new)),
        )
        .await;
    } else {
        return None;
    };
    preview_command(program, args).await
}

pub(super) async fn decode_file(file: gio::File, size: i32) -> Option<pixbuf::Pixbuf> {
    decode_off_thread(move || {
        let stream = file.read(gio::Cancellable::NONE).ok()?;
        decode(&stream, size)
    })
    .await
}

fn decode(stream: &impl IsA<gio::InputStream>, size: i32) -> Option<pixbuf::Pixbuf> {
    let image =
        pixbuf::Pixbuf::from_stream_at_scale(stream, size, size, true, gio::Cancellable::NONE)
            .ok()?;
    Some(image.apply_embedded_orientation().unwrap_or(image))
}

async fn decode_off_thread(
    load: impl FnOnce() -> Option<pixbuf::Pixbuf> + Send + 'static,
) -> Option<pixbuf::Pixbuf> {
    let (bytes, alpha, width, height, stride) = gio::spawn_blocking(move || {
        let image = load()?;
        Some((
            image.read_pixel_bytes(),
            image.has_alpha(),
            image.width(),
            image.height(),
            image.rowstride(),
        ))
    })
    .await
    .ok()??;
    Some(pixbuf::Pixbuf::from_bytes(
        &bytes,
        pixbuf::Colorspace::Rgb,
        alpha,
        8,
        width,
        height,
        stride,
    ))
}

async fn preview_command<'a>(
    program: &str,
    args: impl IntoIterator<Item = &'a OsStr>,
) -> Option<pixbuf::Pixbuf> {
    let bytes = output(program, args).await?;
    decode_bytes(bytes, PREVIEW_SIZE).await
}

pub(super) async fn decode_bytes(bytes: glib::Bytes, size: i32) -> Option<pixbuf::Pixbuf> {
    decode_off_thread(move || decode(&gio::MemoryInputStream::from_bytes(&bytes), size)).await
}

pub(super) async fn output<'a>(
    program: &str,
    args: impl IntoIterator<Item = &'a OsStr>,
) -> Option<glib::Bytes> {
    let program = glib::find_program_in_path(program)?;
    let mut owned = vec![program.into_os_string()];
    owned.extend(args.into_iter().map(OsStr::to_os_string));
    let argv: Vec<_> = owned.iter().map(|arg| arg.as_os_str()).collect();
    let process = gio::Subprocess::newv(
        &argv,
        gio::SubprocessFlags::STDOUT_PIPE | gio::SubprocessFlags::STDERR_SILENCE,
    )
    .ok()?;
    // Leaving a thumbnail or closing a preview cancels the child as well.
    struct Guard(Option<gio::Subprocess>);
    impl Drop for Guard {
        fn drop(&mut self) {
            if let Some(process) = self.0.take() {
                process.force_exit();
            }
        }
    }
    let mut guard = Guard(Some(process.clone()));
    let timeout = glib::timeout_future(Duration::from_secs(6));
    let result = match futures_util::future::select(process.communicate_future(None), timeout).await
    {
        futures_util::future::Either::Left((result, _)) => result,
        futures_util::future::Either::Right(_) => return None,
    };
    guard.0.take();
    let (Some(bytes), _) = result.ok()? else {
        return None;
    };
    if !process.is_successful() || bytes.is_empty() {
        return None;
    }
    Some(bytes)
}

pub(super) fn show(icon: &gtk::Image, preview: &pixbuf::Pixbuf, size: i32) {
    let ratio = f64::from(size) / f64::from(preview.width().max(preview.height()));
    let width = (f64::from(preview.width()) * ratio).round().max(1.0) as i32;
    let height = (f64::from(preview.height()) * ratio).round().max(1.0) as i32;
    let Some(scaled) = preview.scale_simple(width, height, pixbuf::InterpType::Bilinear) else {
        return;
    };
    let Some(square) = pixbuf::Pixbuf::new(pixbuf::Colorspace::Rgb, true, 8, size, size) else {
        return;
    };
    square.fill(0);
    scaled.copy_area(
        0,
        0,
        width,
        height,
        &square,
        (size - width) / 2,
        (size - height) / 2,
    );
    icon.set_paintable(Some(&gdk::Texture::for_pixbuf(&square)));
}
