use super::{
    Window,
    conversion::{self, Result},
    operations::Job,
};
use crate::files::Entry;
use adw::prelude::*;
use gettextrs::gettext as tr;
use gtk::{gio, glib};
use serde::Deserialize;
use std::{
    ffi::OsStr,
    fs, io,
    path::{Path, PathBuf},
};

const MB: u64 = 1_000_000;

#[derive(Clone, Copy)]
pub(super) enum Media {
    Image,
    Video,
}

impl Media {
    pub(super) fn for_entry(entry: &Entry) -> Option<Self> {
        if entry.info.file_type() != gio::FileType::Regular
            || !entry.file.is_native()
            || glib::find_program_in_path("ffmpeg").is_none()
        {
            return None;
        }
        let content = entry.content_type()?;
        if content.starts_with("image/") {
            return Some(Self::Image);
        }
        let path = entry.file.path()?;
        let extension = path.extension().and_then(OsStr::to_str).unwrap_or("");
        (conversion::is_video(&content, &extension.to_ascii_lowercase())
            && glib::find_program_in_path("ffprobe").is_some())
        .then_some(Self::Video)
    }
}

impl Window {
    pub(super) fn compression_dialog(&self, entry: &Entry, media: Media) {
        let Some(window) = self.window.upgrade() else {
            return;
        };
        let original_mb = entry.info.size().max(0) as f64 / MB as f64;
        let size = adw::SpinRow::with_range(0.001, original_mb.ceil().max(1.0), 0.001);
        size.set_title(&tr("Maximum file size (MB)"));
        size.set_digits(3);
        size.set_numeric(true);
        size.set_value((original_mb / 2.0).max(0.001));

        let dialog = adw::AlertDialog::builder()
            .heading(tr("Compress with Hardware Acceleration"))
            .body(match media {
                Media::Image => {
                    tr("Saves the first frame as a JPEG or AVIF copy without transparency.")
                }
                Media::Video => tr("Saves an MP4 copy with the first audio track, if present."),
            })
            .extra_child(&size)
            .build();
        dialog.add_responses(&[("cancel", &tr("Cancel")), ("compress", &tr("Compress"))]);
        dialog.set_close_response("cancel");
        dialog.set_default_response(Some("compress"));
        dialog.set_response_appearance("compress", adw::ResponseAppearance::Suggested);
        dialog.set_focus(Some(&size));

        let file = entry.file.clone();
        let weak = self.weak.clone();
        let response = dialog.choose_future(Some(&window));
        glib::spawn_future_local(async move {
            if response.await == "compress"
                && let Some(state) = weak.upgrade()
            {
                size.update();
                let limit = (size.value() * MB as f64).round() as u64;
                state.enqueue(Job::Compress(file, media, limit));
            }
        });
    }
}

struct Encoder {
    name: &'static str,
    device: Option<PathBuf>,
    extension: &'static str,
}

impl Encoder {
    fn new(name: &'static str, extension: &'static str) -> Self {
        Self {
            name,
            device: None,
            extension,
        }
    }

    fn candidates(media: Media) -> Vec<Self> {
        let mut devices: Vec<_> = fs::read_dir("/dev/dri")
            .into_iter()
            .flatten()
            .filter_map(|entry| entry.ok())
            .map(|entry| entry.path())
            .filter(|path| {
                path.file_name()
                    .is_some_and(|name| name.as_encoded_bytes().starts_with(b"renderD"))
            })
            .collect();
        devices.sort();
        let (name, extension) = match media {
            Media::Image => ("mjpeg_vaapi", "jpg"),
            Media::Video => ("h264_vaapi", "mp4"),
        };
        let mut encoders: Vec<_> = devices
            .into_iter()
            .map(|device| Self {
                name,
                device: Some(device),
                extension,
            })
            .collect();
        match media {
            Media::Image => {
                encoders.push(Self::new("mjpeg_qsv", "jpg"));
                encoders.push(Self::new("av1_nvenc", "avif"));
                encoders.push(Self::new("av1_amf", "avif"));
            }
            Media::Video => {
                encoders.insert(0, Self::new("h264_nvenc", "mp4"));
                encoders.push(Self::new("h264_qsv", "mp4"));
                encoders.push(Self::new("h264_amf", "mp4"));
            }
        }
        encoders
    }

    async fn encode(
        &self,
        input: &Path,
        output: &Path,
        filter: &str,
        options: &[&str],
        cancel: &gio::Cancellable,
    ) -> Result<u64> {
        let filter = if self.name == "mjpeg_vaapi" {
            // JPEG uses full-range samples, but FFmpeg's VA-API NV12 link negotiates limited range.
            format!("{filter}:out_range=pc,format=nv12,setparams=range=limited,hwupload")
        } else if self.device.is_some() {
            format!("{filter},format=nv12,hwupload")
        } else {
            format!("{filter},format=nv12")
        };
        let mut args = [
            "-nostdin",
            "-hide_banner",
            "-loglevel",
            "error",
            "-xerror",
            "-y",
        ]
        .into_iter()
        .map(OsStr::new)
        .collect::<Vec<_>>();
        if let Some(device) = &self.device {
            args.extend([OsStr::new("-vaapi_device"), device.as_os_str()]);
        }
        args.extend(["-protocol_whitelist", "file,pipe", "-i"].map(OsStr::new));
        args.push(input.as_os_str());
        args.extend(
            [
                "-map_metadata",
                "-1",
                "-map_chapters",
                "-1",
                "-vf",
                &filter,
                "-c:v",
                self.name,
            ]
            .map(OsStr::new),
        );
        args.extend(options.iter().map(OsStr::new));
        args.push(output.as_os_str());
        conversion::run("ffmpeg", &args, cancel).await?;
        let size = fs::metadata(output)?.len();
        if size == 0 {
            return Err(io::Error::other(tr("The encoder produced an empty file.")).into());
        }
        Ok(size)
    }
}

pub(super) async fn compress(
    file: &gio::File,
    media: Media,
    limit: u64,
    cancel: &gio::Cancellable,
) -> Result<Option<gio::File>> {
    cancel.set_error_if_cancelled()?;
    let input = file
        .path()
        .ok_or_else(|| io::Error::other(tr("Choose a local file to compress.")))?;
    if fs::metadata(&input)?.len() <= limit {
        return Ok(None);
    }
    let parent = input
        .parent()
        .ok_or_else(|| io::Error::other(tr("The file has no parent folder.")))?;
    let stem = input
        .file_stem()
        .ok_or_else(|| io::Error::other(tr("The file has no name.")))?;
    let staging = tempfile::Builder::new()
        .prefix(".refiled-compress-")
        .tempdir_in(parent)?;
    let video = match media {
        Media::Image => None,
        Media::Video => Some(probe_video(&input, cancel).await?),
    };

    let mut oversized = false;
    let mut failure = None;
    for encoder in Encoder::candidates(media) {
        let output = staging.path().join(format!("output.{}", encoder.extension));
        let result = if let Some(video) = video {
            compress_video(&encoder, &input, &output, video, limit, cancel).await
        } else {
            compress_image(&encoder, &input, &output, limit, cancel).await
        };
        match result {
            Ok(true) => {
                return conversion::save_output(&output, parent, stem, encoder.extension, cancel)
                    .await
                    .map(Some);
            }
            Ok(false) => oversized = true,
            Err(error) => {
                cancel.set_error_if_cancelled()?;
                failure.get_or_insert(error);
            }
        }
    }
    if oversized {
        return Err(
            io::Error::other(tr("Could not reach the selected size. Try a larger limit.")).into(),
        );
    }
    let message = tr("No hardware encoder could compress this file.");
    Err(io::Error::other(match failure {
        Some(error) => format!("{message} {error}"),
        None => message,
    })
    .into())
}

async fn compress_image(
    encoder: &Encoder,
    input: &Path,
    output: &Path,
    limit: u64,
    cancel: &gio::Cancellable,
) -> Result<bool> {
    let mut scale = 1.0;
    let mut options = vec!["-map", "0:v:0", "-frames:v", "1"];
    match encoder.name {
        "av1_nvenc" => options.extend(["-rc", "constqp", "-qp", "28"]),
        "av1_amf" => options.extend(["-rc", "cqp", "-qp_i", "28"]),
        _ => options.extend(["-q:v", "5", "-f", "mjpeg"]),
    }
    for _ in 0..8 {
        let filter = scaled_dimensions(scale, 8192);
        let size = encoder
            .encode(input, output, &filter, &options, cancel)
            .await?;
        if size <= limit {
            return Ok(true);
        }
        // Encoded size roughly follows pixel count. Leave room for JPEG/AVIF headers.
        scale *= ((limit as f64 / size as f64).sqrt() * 0.95).clamp(0.25, 0.85);
    }
    Ok(false)
}

#[derive(Clone, Copy)]
struct Video {
    seconds: f64,
    audio: bool,
}

#[derive(Deserialize)]
struct Probe {
    streams: Vec<Stream>,
    format: Timing,
}

#[derive(Deserialize)]
struct Stream {
    codec_type: Option<String>,
    disposition: Disposition,
    #[serde(flatten)]
    timing: Timing,
}

#[derive(Deserialize)]
struct Disposition {
    #[serde(default)]
    attached_pic: u8,
}

#[derive(Deserialize)]
struct Timing {
    duration: Option<String>,
}

impl Timing {
    fn seconds(&self) -> Option<f64> {
        self.duration
            .as_deref()?
            .parse::<f64>()
            .ok()
            .filter(|s| s.is_finite() && *s > 0.0)
    }
}

async fn probe_video(input: &Path, cancel: &gio::Cancellable) -> Result<Video> {
    let mut args = [
        "-v",
        "error",
        "-protocol_whitelist",
        "file,pipe",
        "-show_entries",
        "stream=codec_type,duration:stream_disposition=attached_pic:format=duration",
        "-of",
        "json",
    ]
    .map(OsStr::new)
    .to_vec();
    args.push(input.as_os_str());
    let data = conversion::capture("ffprobe", &args, cancel).await?;
    let probe: Probe = serde_json::from_slice(&data)?;
    let video = probe
        .streams
        .iter()
        .find(|stream| {
            stream.codec_type.as_deref() == Some("video") && stream.disposition.attached_pic == 0
        })
        .ok_or_else(|| io::Error::other(tr("No video stream was found.")))?;
    let audio = probe
        .streams
        .iter()
        .find(|stream| stream.codec_type.as_deref() == Some("audio"));
    let seconds = video
        .timing
        .seconds()
        .and_then(|seconds| match audio {
            Some(audio) => audio.timing.seconds().map(|audio| seconds.max(audio)),
            None => Some(seconds),
        })
        .or_else(|| probe.format.seconds())
        .ok_or_else(|| io::Error::other(tr("The video's duration could not be determined.")))?;
    Ok(Video {
        seconds,
        audio: audio.is_some(),
    })
}

async fn compress_video(
    encoder: &Encoder,
    input: &Path,
    output: &Path,
    video: Video,
    limit: u64,
    cancel: &gio::Cancellable,
) -> Result<bool> {
    let mut bitrate = limit as f64 * 8.0 * 0.94 / video.seconds;
    for scale in [1.0, 1.0, 0.75, 0.5] {
        let audio_rate = if video.audio {
            (bitrate * 0.15).clamp(16_000.0, 128_000.0)
        } else {
            0.0
        };
        let video_rate = (bitrate - audio_rate).clamp(16_000.0, 160_000_000.0) as u64;
        let buffer = (video_rate * 2).to_string();
        let video_rate = video_rate.to_string();
        let audio_rate = (audio_rate as u64).to_string();
        let mut options = vec![
            "-map",
            "0:V:0",
            "-b:v",
            &video_rate,
            "-maxrate",
            &video_rate,
            "-bufsize",
            &buffer,
            "-movflags",
            "+faststart",
        ];
        if video.audio {
            options.extend(["-map", "0:a:0", "-c:a", "aac", "-b:a", &audio_rate]);
        }
        let filter = scaled_dimensions(scale, 4096);
        let size = encoder
            .encode(input, output, &filter, &options, cancel)
            .await?;
        if size <= limit {
            return Ok(true);
        }
        bitrate *= (limit as f64 / size as f64) * 0.90;
    }
    Ok(false)
}

fn scaled_dimensions(scale: f64, max_side: u32) -> String {
    let factor = format!("min({scale:.10},{max_side}/max(iw,ih))");
    format!("scale=w='max(2,trunc(iw*{factor}/2)*2)':h='max(2,trunc(ih*{factor}/2)*2)'")
}
