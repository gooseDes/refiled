use super::{Window, icon_button, motion, preview};
use crate::files::Entry;
use adw::prelude::*;
use gettextrs::gettext as tr;
use gtk::{gdk, glib};
use std::{
    cell::{Cell, RefCell},
    ffi::OsStr,
    rc::Rc,
};

fn supported(e: &Entry) -> bool {
    preview::available(e)
        && e.content_type().is_some_and(|mime| {
            ["video/", "image/", "text/", "audio/"]
                .iter()
                .any(|prefix| mime.starts_with(prefix))
                || matches!(
                    mime.as_str(),
                    "application/pdf" | "application/json" | "application/xml"
                )
        })
}

async fn render(entry: Entry) -> Option<gtk::Widget> {
    let mime = entry.content_type()?;
    let file = entry.file;
    if mime.starts_with("video/") || mime.starts_with("audio/") {
        let video = gtk::Video::for_file(Some(&file));
        video.set_autoplay(true);
        video.connect_unmap(|video| {
            if let Some(stream) = video.media_stream() {
                stream.pause();
            }
        });
        return Some(video.upcast());
    }
    let image = if mime == "application/pdf" {
        let path = file.path()?;
        let args = [
            "-f",
            "1",
            "-l",
            "1",
            "-singlefile",
            "-scale-to",
            "1600",
            "-png",
        ];
        let bytes = preview::output(
            "pdftoppm",
            args.into_iter().map(OsStr::new).chain([path.as_os_str()]),
        )
        .await?;
        preview::decode_bytes(bytes, 1600).await?
    } else if mime.starts_with("image/") {
        preview::decode_file(file, 1800).await?
    } else {
        let stream = file.read_future(glib::Priority::LOW).await.ok()?;
        let bytes = stream
            .read_bytes_future(256 * 1024, glib::Priority::LOW)
            .await
            .ok()?;
        let text = gtk::TextView::builder()
            .editable(false)
            .monospace(true)
            .wrap_mode(gtk::WrapMode::WordChar)
            .top_margin(20)
            .bottom_margin(20)
            .left_margin(20)
            .right_margin(20)
            .build();
        text.buffer()
            .set_text(&String::from_utf8_lossy(&bytes).replace('\0', "�"));
        return Some(gtk::ScrolledWindow::builder().child(&text).build().upcast());
    };
    let picture = gtk::Picture::for_paintable(&gdk::Texture::for_pixbuf(&image));
    picture.set_can_shrink(true);
    Some(picture.upcast())
}

impl Window {
    pub(super) fn quick_look(&self, canvas: bool) -> bool {
        let Some(parent) = self.window.upgrade() else {
            return false;
        };
        let Some(file) = self.selected_files(canvas).into_iter().next() else {
            return false;
        };
        if self.uses_remote_storage(&file) || self.in_archive() || !self.feature("quick-look") {
            return false;
        }
        let entries: Vec<_> = self
            .entries
            .borrow()
            .iter()
            .filter(|e| supported(e) && (self.show_hidden.get() || !e.is_hidden()))
            .cloned()
            .collect();
        let Some(index) = entries.iter().position(|e| e.file.equal(&file)) else {
            return false;
        };
        let index = Cell::new(index);
        let dialog = adw::Dialog::builder()
            .title(tr("Quick Look"))
            .content_width(820)
            .content_height(580)
            .build();
        let body = gtk::Box::new(gtk::Orientation::Vertical, 0);
        let title = adw::WindowTitle::new("", "");
        let header = adw::HeaderBar::builder().title_widget(&title).build();
        let previous = icon_button("go-previous-symbolic", &tr("Previous file"));
        let next = icon_button("go-next-symbolic", &tr("Next file"));
        header.pack_start(&previous);
        header.pack_start(&next);
        previous.set_sensitive(entries.len() > 1);
        next.set_sensitive(entries.len() > 1);
        body.append(&header);
        let stage = gtk::Stack::builder()
            .hexpand(true)
            .vexpand(true)
            .overflow(gtk::Overflow::Hidden)
            .hhomogeneous(false)
            .vhomogeneous(false)
            .transition_duration(if motion::enabled(&parent) { 190 } else { 0 })
            .css_classes(["preview-stage"])
            .build();
        body.append(&stage);
        dialog.set_child(Some(&body));
        let task = Rc::new(RefCell::new(None::<glib::JoinHandle<()>>));
        let pending = task.clone();
        let show = Rc::new(move |step: i32| {
            if let Some(job) = pending.take() {
                job.abort();
            }
            let pos = (index.get() as i32 + step).rem_euclid(entries.len() as i32) as usize;
            index.set(pos);
            let entry = entries[pos].clone();
            title.set_title(&entry.name());
            let hint = if entry.content_type().as_deref() == Some("application/pdf") {
                tr("First page")
            } else {
                glib::format_size(entry.info.size().max(0) as u64).to_string()
            };
            title.set_subtitle(&format!("{} / {}   ·   {}", pos + 1, entries.len(), hint));
            let stage = stage.clone();
            pending.replace(Some(glib::spawn_future_local(async move {
                let view = render(entry).await.unwrap_or_else(|| {
                    super::views::status(&tr("Preview unavailable"), "image-missing-symbolic")
                        .upcast()
                });
                while let Some(child) = stage.first_child() {
                    if Some(&child) == stage.visible_child().as_ref() {
                        break;
                    }
                    stage.remove(&child);
                }
                stage.set_transition_type(if step < 0 {
                    gtk::StackTransitionType::SlideRight
                } else {
                    gtk::StackTransitionType::SlideLeft
                });
                stage.add_child(&view);
                stage.set_visible_child(&view);
            })));
        });
        show(0);
        for (button, step) in [(previous, -1), (next, 1)] {
            let show = show.clone();
            button.connect_clicked(move |_| show(step));
        }
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = dialog.downgrade();
        keys.connect_key_pressed(move |_, key, _, _| {
            match key {
                gdk::Key::Left => show(-1),
                gdk::Key::Right => show(1),
                gdk::Key::space | gdk::Key::Escape => {
                    if let Some(dialog) = weak.upgrade() {
                        dialog.close();
                    }
                }
                _ => return glib::Propagation::Proceed,
            }
            glib::Propagation::Stop
        });
        dialog.add_controller(keys);
        dialog.connect_closed(move |_| {
            if let Some(job) = task.take() {
                job.abort();
            }
        });
        dialog.present(Some(&parent));
        true
    }
}
