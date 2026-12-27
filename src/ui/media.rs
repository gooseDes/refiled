use super::preview;
use gettextrs::gettext as tr;
use gtk::{gio, prelude::*};
use serde_json::Value;
use std::ffi::OsStr;

pub(super) async fn probe(file: &gio::File) -> Option<Value> {
    let path = file.path()?;
    let fields = "format=duration,bit_rate:stream=codec_type,codec_name,width,height,avg_frame_rate,sample_rate,channels:stream_disposition=attached_pic";
    let args = [
        "-v",
        "error",
        "-protocol_whitelist",
        "file,pipe",
        "-show_entries",
        fields,
        "-of",
        "json",
        "-i",
    ];
    let bytes = preview::output(
        "ffprobe",
        args.into_iter().map(OsStr::new).chain([path.as_os_str()]),
    )
    .await?;
    serde_json::from_slice(&bytes).ok()
}

pub(super) fn duration(data: &Value) -> Option<f64> {
    data["format"]["duration"]
        .as_str()?
        .parse::<f64>()
        .ok()
        .filter(|n| n.is_finite() && *n > 0.)
}

pub(super) fn timestamp(seconds: f64) -> String {
    let n = seconds as u64;
    if n >= 3600 {
        format!("{}:{:02}:{:02}", n / 3600, n / 60 % 60, n % 60)
    } else {
        format!("{}:{:02}", n / 60, n % 60)
    }
}

fn frame_rate(rate: &str) -> Option<f64> {
    let (a, b) = rate.split_once('/')?;
    let value = a.parse::<f64>().ok()? / b.parse::<f64>().ok()?;
    (value.is_finite() && value > 0.).then_some(value)
}

pub(super) fn details(data: &Value, image: bool) -> Vec<(String, String)> {
    let mut rows = Vec::new();
    let streams = data["streams"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    if let Some(video) = streams
        .iter()
        .find(|v| v["codec_type"] == "video" && v["disposition"]["attached_pic"] != 1)
    {
        if let (Some(w), Some(h)) = (video["width"].as_u64(), video["height"].as_u64()) {
            rows.push((tr("Resolution"), format!("{w} × {h} px")));
        }
        if let Some(codec) = video["codec_name"].as_str() {
            rows.push((
                if image {
                    tr("Image format")
                } else {
                    tr("Video codec")
                },
                codec.to_uppercase(),
            ));
        }
        if !image && let Some(rate) = video["avg_frame_rate"].as_str().and_then(frame_rate) {
            rows.push((
                tr("Frame rate"),
                format!("{rate:.3}")
                    .trim_end_matches('0')
                    .trim_end_matches('.')
                    .to_owned()
                    + " fps",
            ));
        }
    }
    if image {
        return rows;
    }
    if let Some(seconds) = duration(data) {
        rows.push((tr("Duration"), timestamp(seconds.round())));
    }
    if let Some(rate) = data["format"]["bit_rate"]
        .as_str()
        .and_then(|s| s.parse::<u64>().ok())
    {
        rows.push((tr("Bit rate"), format!("{} kb/s", rate / 1000)));
    }
    if let Some(audio) = streams.iter().find(|v| v["codec_type"] == "audio") {
        if let Some(codec) = audio["codec_name"].as_str() {
            rows.push((tr("Audio codec"), codec.to_uppercase()));
        }
        if let Some(rate) = audio["sample_rate"].as_str() {
            rows.push((tr("Sample rate"), format!("{rate} Hz")));
        }
        if let Some(channels) = audio["channels"].as_u64() {
            rows.push((tr("Channels"), channels.to_string()));
        }
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rates_and_duration() {
        assert_eq!(frame_rate("0/0"), None);
        assert_eq!(frame_rate("1/0"), None);
        assert_eq!(timestamp(3671.), "1:01:11");
        let data = serde_json::json!({"streams":[{"codec_type":"video","avg_frame_rate":"30000/1001","width":1920,"height":1080}]});
        assert_eq!(details(&data, false)[1].1, "29.97 fps");
        assert_eq!(details(&data, true).len(), 1);
    }
}
