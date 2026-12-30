use crate::files::Entry;
use gettextrs::gettext as tr;
use gtk::{gio, glib, prelude::*};
use std::{
    error::Error,
    ffi::{OsStr, OsString},
    io,
    path::{Path, PathBuf},
};

pub(super) type Result<T> = std::result::Result<T, Box<dyn Error>>;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Backend {
    Ffmpeg(&'static [&'static str]),
    PdfPage(&'static str),
    PdfText,
    ImagePdf,
    Pandoc(&'static str, &'static str),
    Office(&'static str),
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Format {
    extension: &'static str,
    label: &'static str,
    backend: Backend,
}

impl Format {
    pub(super) fn label(self) -> String {
        tr(self.label)
    }
}

const fn ff(
    extension: &'static str,
    label: &'static str,
    options: &'static [&'static str],
) -> Format {
    Format {
        extension,
        label,
        backend: Backend::Ffmpeg(options),
    }
}

const IMAGES: &[Format] = &[
    ff("png", "PNG", &["-frames:v", "1", "-c:v", "png"]),
    ff(
        "jpg",
        "JPEG",
        &["-frames:v", "1", "-c:v", "mjpeg", "-q:v", "3"],
    ),
    ff(
        "webp",
        "WebP",
        &["-frames:v", "1", "-c:v", "libwebp", "-quality", "85"],
    ),
    ff("gif", "GIF", &["-frames:v", "1", "-c:v", "gif"]),
    ff("bmp", "BMP", &["-frames:v", "1", "-c:v", "bmp"]),
    ff("tiff", "TIFF", &["-frames:v", "1", "-c:v", "tiff"]),
    ff(
        "avif",
        "AVIF",
        &[
            "-frames:v",
            "1",
            "-c:v",
            "libaom-av1",
            "-still-picture",
            "1",
            "-pix_fmt",
            "yuv420p",
        ],
    ),
    ff("jxl", "JPEG XL", &["-frames:v", "1", "-c:v", "libjxl"]),
    ff(
        "ico",
        "ICO",
        &[
            "-frames:v",
            "1",
            "-vf",
            "scale=256:256:force_original_aspect_ratio=decrease",
            "-c:v",
            "png",
        ],
    ),
    Format {
        extension: "pdf",
        label: "PDF",
        backend: Backend::ImagePdf,
    },
];

const AUDIO: &[Format] = &[
    ff("mp3", "MP3", &["-c:a", "libmp3lame", "-q:a", "2"]),
    ff("m4a", "M4A (AAC)", &["-c:a", "aac", "-b:a", "192k"]),
    ff("flac", "FLAC", &["-c:a", "flac"]),
    ff("wav", "WAV", &["-c:a", "pcm_s16le"]),
    ff("ogg", "Ogg Vorbis", &["-c:a", "libvorbis", "-q:a", "5"]),
    ff("opus", "Opus", &["-c:a", "libopus", "-b:a", "128k"]),
    ff("aiff", "AIFF", &["-c:a", "pcm_s16be"]),
    ff("wma", "WMA", &["-c:a", "wmav2", "-b:a", "192k"]),
    ff("m4a", "M4A (Apple Lossless)", &["-c:a", "alac"]),
];

const VIDEO: &[Format] = &[
    ff(
        "mp4",
        "MP4",
        &[
            "-c:v",
            "libx264",
            "-pix_fmt",
            "yuv420p",
            "-c:a",
            "aac",
            "-movflags",
            "+faststart",
        ],
    ),
    ff(
        "webm",
        "WebM",
        &[
            "-c:v",
            "libvpx-vp9",
            "-pix_fmt",
            "yuv420p",
            "-c:a",
            "libopus",
        ],
    ),
    ff(
        "mkv",
        "MKV",
        &["-c:v", "libx264", "-pix_fmt", "yuv420p", "-c:a", "aac"],
    ),
    ff(
        "mov",
        "MOV",
        &["-c:v", "libx264", "-pix_fmt", "yuv420p", "-c:a", "aac"],
    ),
    ff(
        "avi",
        "AVI",
        &["-c:v", "mpeg4", "-q:v", "4", "-c:a", "libmp3lame"],
    ),
    ff("mpg", "MPEG", &["-c:v", "mpeg2video", "-c:a", "mp2"]),
    ff(
        "ts",
        "MPEG-TS",
        &["-c:v", "libx264", "-pix_fmt", "yuv420p", "-c:a", "aac"],
    ),
    ff(
        "gif",
        "Animated GIF",
        &["-vf", "fps=12,scale='min(720,iw)':-2", "-an", "-c:v", "gif"],
    ),
];

const FRAMES: &[Format] = &[
    ff(
        "png",
        "PNG (first frame)",
        &["-frames:v", "1", "-an", "-c:v", "png"],
    ),
    ff(
        "jpg",
        "JPEG (first frame)",
        &["-frames:v", "1", "-an", "-c:v", "mjpeg", "-q:v", "3"],
    ),
];

const PDF: &[Format] = &[
    Format {
        extension: "txt",
        label: "Plain text (all pages)",
        backend: Backend::PdfText,
    },
    Format {
        extension: "png",
        label: "PNG (first page)",
        backend: Backend::PdfPage("png"),
    },
    Format {
        extension: "jpg",
        label: "JPEG (first page)",
        backend: Backend::PdfPage("jpeg"),
    },
    Format {
        extension: "tiff",
        label: "TIFF (first page)",
        backend: Backend::PdfPage("tiff"),
    },
    Format {
        extension: "svg",
        label: "SVG (first page)",
        backend: Backend::PdfPage("svg"),
    },
    Format {
        extension: "eps",
        label: "EPS (first page)",
        backend: Backend::PdfPage("eps"),
    },
    Format {
        extension: "ps",
        label: "PostScript (all pages)",
        backend: Backend::PdfPage("ps"),
    },
];

pub(super) fn formats(entry: &Entry) -> Vec<Format> {
    if entry.info.file_type() != gio::FileType::Regular || !entry.file.is_native() {
        return Vec::new();
    }
    let Some(content) = entry.content_type() else {
        return Vec::new();
    };
    let path = entry.file.path().unwrap_or_default();
    let extension = path
        .extension()
        .and_then(OsStr::to_str)
        .unwrap_or("")
        .to_ascii_lowercase();
    let mut formats = Vec::new();
    let ffmpeg = glib::find_program_in_path("ffmpeg").is_some();
    if content.starts_with("image/") {
        formats.extend(
            IMAGES
                .iter()
                .copied()
                .filter(|format| ffmpeg || format.backend == Backend::ImagePdf),
        );
    } else if content.starts_with("audio/") && ffmpeg {
        formats.extend_from_slice(AUDIO);
    } else if ffmpeg && is_video(&content, &extension) {
        formats.extend_from_slice(VIDEO);
        formats.extend_from_slice(FRAMES);
        formats.extend_from_slice(AUDIO);
    } else if content == "application/pdf" {
        formats.extend(PDF.iter().copied().filter(|format| match format.backend {
            Backend::PdfText => glib::find_program_in_path("pdftotext").is_some(),
            _ => glib::find_program_in_path("pdftocairo").is_some(),
        }));
    } else {
        document_formats(&extension, &mut formats);
    }

    let canonical = match extension.as_str() {
        "jpeg" | "jpe" => "jpg",
        "tif" => "tiff",
        "aif" => "aiff",
        "m4v" => "mp4",
        "mpeg" => "mpg",
        other => other,
    };
    formats.retain(|format| format.extension != canonical || format.extension == "m4a");
    formats
}

pub(super) fn is_video(content: &str, extension: &str) -> bool {
    content.starts_with("video/") || matches!(extension, "mkv" | "webm" | "mp4" | "avi" | "mov")
}

fn document_formats(extension: &str, formats: &mut Vec<Format>) {
    let document = matches!(
        extension,
        "doc" | "docx" | "odt" | "rtf" | "html" | "htm" | "txt" | "md" | "markdown" | "rst"
    );
    let spreadsheet = matches!(extension, "xls" | "xlsx" | "ods" | "csv" | "tsv");
    let presentation = matches!(extension, "ppt" | "pptx" | "odp");
    if office_program().is_some() && (document || spreadsheet || presentation) {
        let exports: &[(&str, &str, &str)] = if spreadsheet {
            &[
                ("pdf", "PDF", "pdf"),
                ("xlsx", "Excel (XLSX)", "xlsx"),
                ("ods", "OpenDocument Spreadsheet", "ods"),
                ("csv", "CSV", "csv"),
            ]
        } else if presentation {
            &[
                ("pdf", "PDF", "pdf"),
                ("pptx", "PowerPoint (PPTX)", "pptx"),
                ("odp", "OpenDocument Presentation", "odp"),
            ]
        } else {
            &[
                ("pdf", "PDF", "pdf"),
                ("docx", "Word (DOCX)", "docx"),
                ("odt", "OpenDocument Text", "odt"),
                ("rtf", "RTF", "rtf"),
                ("txt", "Plain text", "txt:Text"),
            ]
        };
        formats.extend(exports.iter().map(|&(extension, label, filter)| Format {
            extension,
            label,
            backend: Backend::Office(filter),
        }));
    }

    let input = match extension {
        "md" | "markdown" | "txt" => "markdown",
        "html" | "htm" => "html",
        "rst" => "rst",
        "rtf" => "rtf",
        "docx" => "docx",
        "odt" => "odt",
        "epub" => "epub",
        "org" => "org",
        "tex" => "latex",
        _ => return,
    };
    if glib::find_program_in_path("pandoc").is_none() {
        return;
    }
    for (extension, label, output) in [
        ("html", "HTML", "html"),
        ("md", "Markdown", "markdown"),
        ("docx", "Word (DOCX)", "docx"),
        ("odt", "OpenDocument Text", "odt"),
        ("epub", "EPUB", "epub"),
        ("rtf", "RTF", "rtf"),
        ("txt", "Plain text", "plain"),
        ("rst", "reStructuredText", "rst"),
        ("org", "Org Mode", "org"),
        ("tex", "LaTeX", "latex"),
    ] {
        if input != output && !formats.iter().any(|format| format.extension == extension) {
            formats.push(Format {
                extension,
                label,
                backend: Backend::Pandoc(input, output),
            });
        }
    }
}

fn office_program() -> Option<PathBuf> {
    glib::find_program_in_path("libreoffice").or_else(|| glib::find_program_in_path("soffice"))
}

pub(super) async fn convert(
    file: &gio::File,
    format: Format,
    cancel: &gio::Cancellable,
) -> Result<gio::File> {
    let input = file
        .path()
        .ok_or_else(|| io::Error::other(tr("Choose a local file to convert.")))?;
    let parent = input
        .parent()
        .ok_or_else(|| io::Error::other(tr("The file has no parent folder.")))?;
    let stem = input
        .file_stem()
        .ok_or_else(|| io::Error::other(tr("The file has no name.")))?;
    let staging = tempfile::Builder::new()
        .prefix(".refiled-convert-")
        .tempdir_in(parent)?;
    let output = staging.path().join(format!("output.{}", format.extension));

    let output = match format.backend {
        Backend::Ffmpeg(options) => {
            let mut args = args(&[
                "-nostdin",
                "-hide_banner",
                "-loglevel",
                "error",
                "-protocol_whitelist",
                "file,pipe",
                "-i",
            ]);
            args.push(input.as_os_str());
            let audio = AUDIO.contains(&format);
            let image = IMAGES.contains(&format);
            let frame = FRAMES.contains(&format);
            if audio {
                args.extend(["-map", "0:a:0"].map(OsStr::new));
            } else if image || frame {
                let stream = if image { "0:v:0" } else { "0:V:0" };
                args.extend(["-map", stream].map(OsStr::new));
            } else {
                args.extend(["-map", "0:V:0", "-map", "0:a:0?"].map(OsStr::new));
                if format.extension != "gif" {
                    args.extend(["-vf", "pad=ceil(iw/2)*2:ceil(ih/2)*2"].map(OsStr::new));
                }
            }
            args.extend(options.iter().map(OsStr::new));
            args.push(output.as_os_str());
            run("ffmpeg", &args, cancel).await?;
            output
        }
        Backend::PdfText => {
            run(
                "pdftotext",
                &[OsStr::new("-layout"), input.as_os_str(), output.as_os_str()],
                cancel,
            )
            .await?;
            output
        }
        Backend::PdfPage(kind) => {
            let flag = format!("-{kind}");
            let mut args = args(&[&flag]);
            let raster = matches!(kind, "png" | "jpeg" | "tiff");
            let prefix = staging.path().join("output");
            if kind != "ps" {
                args.extend(["-f", "1", "-l", "1"].map(OsStr::new));
            }
            if raster {
                args.push(OsStr::new("-singlefile"));
            }
            args.extend([
                input.as_os_str(),
                if raster {
                    prefix.as_os_str()
                } else {
                    output.as_os_str()
                },
            ]);
            run("pdftocairo", &args, cancel).await?;
            if kind == "jpeg" {
                prefix.with_extension("jpg")
            } else {
                output
            }
        }
        Backend::ImagePdf => {
            let target = output.clone();
            let source = input.clone();
            gio::spawn_blocking(move || image_to_pdf(&source, &target))
                .await
                .map_err(|_| io::Error::other(tr("The image could not be converted.")))??;
            output
        }
        Backend::Pandoc(from, to) => {
            let mut args = args(&[
                "--sandbox",
                "--standalone",
                "--from",
                from,
                "--to",
                to,
                "-o",
            ]);
            args.extend([output.as_os_str(), input.as_os_str()]);
            run("pandoc", &args, cancel).await?;
            output
        }
        Backend::Office(filter) => {
            let program = office_program()
                .ok_or_else(|| io::Error::other(tr("LibreOffice is unavailable.")))?;
            let profile = gio::File::for_path(staging.path().join("profile")).uri();
            let profile = format!("-env:UserInstallation={profile}");
            let mut args = args(&[&profile, "--headless", "--convert-to", filter, "--outdir"]);
            args.extend([staging.path().as_os_str(), input.as_os_str()]);
            run_program(&program, &args, cancel).await?;
            let mut name = stem.to_os_string();
            name.push(".");
            name.push(format.extension);
            staging.path().join(name)
        }
    };
    if !output.is_file() {
        return Err(io::Error::other(tr("The converter did not create an output file.")).into());
    }
    save_output(&output, parent, stem, format.extension, cancel).await
}

fn image_to_pdf(input: &Path, output: &Path) -> io::Result<()> {
    let image = gtk::gdk_pixbuf::Pixbuf::from_file(input).map_err(io::Error::other)?;
    let image = image.apply_embedded_orientation().unwrap_or(image);
    let surface =
        cairo::PdfSurface::new(f64::from(image.width()), f64::from(image.height()), output)
            .map_err(io::Error::other)?;
    let context = cairo::Context::new(&surface).map_err(io::Error::other)?;
    context.set_source_pixbuf(&image, 0.0, 0.0);
    context.paint().map_err(io::Error::other)?;
    context.show_page().map_err(io::Error::other)?;
    surface.finish();
    surface.status().map_err(io::Error::other)
}

fn args<'a>(flags: &[&'a str]) -> Vec<&'a OsStr> {
    flags.iter().copied().map(OsStr::new).collect()
}

pub(super) async fn run(program: &str, args: &[&OsStr], cancel: &gio::Cancellable) -> Result<()> {
    let path = glib::find_program_in_path(program)
        .ok_or_else(|| io::Error::other(format!("{} {}", tr("Converter unavailable:"), program)))?;
    run_program(&path, args, cancel).await
}

async fn run_program(program: &Path, args: &[&OsStr], cancel: &gio::Cancellable) -> Result<()> {
    communicate(
        program,
        args,
        None,
        gio::SubprocessFlags::STDOUT_SILENCE,
        cancel,
    )
    .await?;
    Ok(())
}

pub(super) async fn capture(
    program: &str,
    args: &[&OsStr],
    cancel: &gio::Cancellable,
) -> Result<glib::Bytes> {
    let path = glib::find_program_in_path(program)
        .ok_or_else(|| io::Error::other(format!("{} {}", tr("Converter unavailable:"), program)))?;
    communicate(&path, args, None, gio::SubprocessFlags::STDOUT_PIPE, cancel)
        .await?
        .ok_or_else(|| io::Error::other(tr("The converter returned no data.")).into())
}

pub(super) async fn communicate(
    program: &Path,
    args: &[&OsStr],
    directory: Option<&Path>,
    stdout: gio::SubprocessFlags,
    cancel: &gio::Cancellable,
) -> Result<Option<glib::Bytes>> {
    cancel.set_error_if_cancelled()?;
    let argv: Vec<_> = std::iter::once(program.as_os_str())
        .chain(args.iter().copied())
        .collect();
    let launcher = gio::SubprocessLauncher::new(stdout | gio::SubprocessFlags::STDERR_PIPE);
    if let Some(directory) = directory {
        launcher.set_cwd(directory);
    }
    let process = launcher.spawn(&argv)?;
    let child = process.clone();
    let handler = cancel.connect_cancelled_local(move |_| child.force_exit());
    let result = process.communicate_future(None).await;
    if let Some(handler) = handler {
        cancel.disconnect_cancelled(handler);
    }
    cancel.set_error_if_cancelled()?;
    let (stdout, stderr) = result?;
    if process.is_successful() {
        return Ok(stdout);
    }
    let message = stderr.as_ref().map(|bytes| String::from_utf8_lossy(bytes));
    let detail = message
        .as_deref()
        .and_then(|message| message.lines().find(|line| !line.trim().is_empty()));
    Err(io::Error::other(detail.map_or_else(
        || tr("The program exited with an error."),
        |line| line.chars().take(260).collect(),
    ))
    .into())
}

pub(super) async fn save_output(
    output: &Path,
    parent: &Path,
    stem: &OsStr,
    extension: &str,
    cancel: &gio::Cancellable,
) -> Result<gio::File> {
    let source = gio::File::for_path(output);
    for index in 1.. {
        cancel.set_error_if_cancelled()?;
        let mut name = OsString::from(stem);
        if index > 1 {
            name.push(format!(" ({index})"));
        }
        name.push(format!(".{extension}"));
        let destination = gio::File::for_path(parent.join(name));
        let (send, receive) = futures_channel::oneshot::channel();
        source.move_async(
            &destination,
            gio::FileCopyFlags::NONE,
            glib::Priority::DEFAULT,
            Some(cancel),
            None,
            move |result| {
                let _ = send.send(result);
            },
        );
        match receive.await? {
            Ok(()) => return Ok(destination),
            Err(error) if error.matches(gio::IOErrorEnum::Exists) => continue,
            Err(error) => return Err(error.into()),
        }
    }
    unreachable!("the output suffix iterator is unbounded")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn publishes_conversion_without_replacing_a_sibling() {
        glib::MainContext::new()
            .with_thread_default(|| {
                let folder = tempfile::tempdir().unwrap();
                let output = folder.path().join("staged");
                let existing = folder.path().join("picture.jpg");
                std::fs::write(&output, b"converted data").unwrap();
                std::fs::write(&existing, b"original data").unwrap();

                let cancel = gio::Cancellable::new();
                let destination = glib::MainContext::ref_thread_default()
                    .block_on(save_output(
                        &output,
                        folder.path(),
                        OsStr::new("picture"),
                        "jpg",
                        &cancel,
                    ))
                    .unwrap();
                assert_eq!(
                    destination.path().unwrap(),
                    folder.path().join("picture (2).jpg")
                );
                assert_eq!(
                    std::fs::read(destination.path().unwrap()).unwrap(),
                    b"converted data"
                );
                assert_eq!(std::fs::read(existing).unwrap(), b"original data");
            })
            .unwrap();
    }
}
