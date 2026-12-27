use super::{Window, preview};
use crate::files::Entry;
use gtk::{gdk_pixbuf::Pixbuf, glib, prelude::*};
use std::{
    cell::{Cell, RefCell},
    collections::VecDeque,
    rc::{Rc, Weak},
};

#[derive(Default)]
pub(super) struct FilePreviews {
    queue: RefCell<VecDeque<FilePreview>>,
    running: RefCell<Vec<Rc<FilePreview>>>,
    videos: RefCell<VecDeque<(Entry, Pixbuf)>>,
    scheduled: Cell<bool>,
}

fn same_source(a: &Entry, b: &Entry) -> bool {
    a.file.equal(&b.file) && !preview::source_changed(a, b)
}

impl FilePreviews {
    // Keep decoded frames across GTK row recycling, independent of icon size.
    fn video_frame(&self, entry: &Entry) -> Option<Pixbuf> {
        let mut frames = self.videos.borrow_mut();
        let index = frames
            .iter()
            .position(|(source, _)| same_source(source, entry))?;
        let frame = frames.remove(index)?;
        let image = frame.1.clone();
        frames.push_front(frame);
        Some(image)
    }

    fn remember_video(&self, entry: &Entry, image: &Pixbuf) {
        // At most 16 MiB of 128x128 RGBA frames per window.
        let mut frames = self.videos.borrow_mut();
        frames.push_front((entry.clone(), image.clone()));
        frames.truncate(256);
    }
}

struct FilePreview {
    entry: Entry,
    item: glib::WeakRef<gtk::ListItem>,
    object: glib::WeakRef<glib::BoxedAnyObject>,
    icon: glib::WeakRef<gtk::Image>,
    grid: bool,
    video: bool,
}

impl FilePreview {
    fn is_bound(&self) -> bool {
        self.object.upgrade().is_some_and(|object| {
            self.item.upgrade().and_then(|item| item.item()) == Some(object.clone().upcast()) && {
                let entry = object.borrow::<Entry>();
                same_source(&entry, &self.entry)
            }
        })
    }

    fn in_viewport(&self) -> bool {
        let Some(row) = self.item.upgrade().and_then(|item| item.child()) else {
            return false;
        };
        if !row.is_mapped() {
            return false;
        }
        let Some(scroller) = row.ancestor(gtk::ScrolledWindow::static_type()) else {
            return false;
        };
        row.compute_bounds(&scroller).is_some_and(|bounds| {
            bounds.x() + bounds.width() > 0.0
                && bounds.y() + bounds.height() > 0.0
                && bounds.x() < scroller.width() as f32
                && bounds.y() < scroller.height() as f32
        })
    }
}

pub(super) fn load_preview(
    grid: bool,
    item: &gtk::ListItem,
    object: &glib::BoxedAnyObject,
    icon: &gtk::Image,
    entry: &Entry,
    state: &Weak<Window>,
) {
    let video = preview::is_video(entry);
    if !(grid || video) || !preview::available(entry) {
        return;
    }
    let Some(state) = state.upgrade() else { return };
    if state.uses_remote_storage(&entry.file) || state.archive_contains(&entry.file) {
        return;
    }
    let job = FilePreview {
        entry: entry.clone(),
        item: item.downgrade(),
        object: object.downgrade(),
        icon: icon.downgrade(),
        grid,
        video,
    };
    if video && let Some(frame) = state.file_previews.video_frame(entry) {
        state.show_file_preview(&job, icon, &frame);
        return;
    }
    state.file_previews.queue.borrow_mut().push_back(job);
    state.schedule_file_previews();
}

impl Window {
    pub(super) fn watch_file_previews(&self, scroller: &gtk::ScrolledWindow) {
        let weak = self.weak.clone();
        scroller.connect_map(move |_| {
            if let Some(state) = weak.upgrade() {
                state.schedule_file_previews();
                state.schedule_sizes();
            }
        });
        let weak = self.weak.clone();
        let update = move |_: &gtk::Adjustment| {
            if let Some(state) = weak.upgrade() {
                state.schedule_file_previews();
                state.schedule_sizes();
            }
        };
        scroller.vadjustment().connect_changed(update.clone());
        scroller.vadjustment().connect_value_changed(update);
    }

    fn schedule_file_previews(&self) {
        if self.file_previews.scheduled.replace(true) {
            return;
        }
        let weak = self.weak.clone();
        glib::idle_add_local_once(move || {
            if let Some(state) = weak.upgrade() {
                state.file_previews.scheduled.set(false);
                state.run_file_previews();
            }
        });
    }

    fn show_file_preview(&self, job: &FilePreview, icon: &gtk::Image, image: &Pixbuf) {
        let icons = if job.grid {
            &self.grid_icons
        } else {
            &self.list_icons
        };
        if let Some(bound) = icons.borrow_mut().get_mut(job.entry.uri().as_str())
            && bound.image.upgrade().as_ref() == Some(icon)
        {
            bound.preview = Some(image.clone());
            preview::show(icon, image, icon.pixel_size());
        }
    }

    async fn decode_file_preview(weak: &Weak<Self>, job: &FilePreview) -> Option<Pixbuf> {
        if !job.is_bound() {
            return None;
        }
        let activity = {
            let state = weak.upgrade()?;
            // Another binding may have finished decoding while this row waited.
            if job.video
                && let Some(frame) = state.file_previews.video_frame(&job.entry)
            {
                return Some(frame);
            }
            state.loading_thumbnail()
        };
        let image = preview::load(&job.entry, false).await?;
        drop(activity);
        if job.video
            && let Some(state) = weak.upgrade()
        {
            state.file_previews.remember_video(&job.entry, &image);
        }
        Some(image)
    }

    async fn present_file_preview(weak: &Weak<Self>, job: &FilePreview, preview: Pixbuf) {
        while job.is_bound() {
            let Some(icon) = job.icon.upgrade() else {
                return;
            };
            if icon
                .parent()
                .is_some_and(|row| row.has_css_class("cut-item"))
            {
                return;
            }
            let landing = icon.opacity() == 0.0
                && weak
                    .upgrade()
                    .is_some_and(|state| state.view_motion.borrow().is_some());
            if !landing {
                if let Some(state) = weak.upgrade() {
                    state.show_file_preview(job, &icon, &preview);
                }
                return;
            }
            drop(icon);
            // Keep the live image identical to the captured one through the handoff.
            glib::timeout_future(std::time::Duration::from_millis(30)).await;
        }
    }

    fn run_file_previews(&self) {
        const PARALLEL_PREVIEWS: usize = 3;
        let jobs = &self.file_previews;
        let mut queue = jobs.queue.borrow_mut();
        queue.retain(FilePreview::is_bound);
        while jobs.running.borrow().len() < PARALLEL_PREVIEWS {
            // GTK binds a buffer of rows outside the viewport. Decode video once it reaches view.
            let Some(index) = queue.iter().rposition(|job| {
                !job.video
                    || (job.in_viewport()
                        && !jobs
                            .running
                            .borrow()
                            .iter()
                            .any(|active| same_source(&active.entry, &job.entry)))
            }) else {
                break;
            };
            let job = Rc::new(queue.remove(index).unwrap());
            jobs.running.borrow_mut().push(job.clone());
            let weak = self.weak.clone();
            glib::spawn_future_local(async move {
                let preview = Self::decode_file_preview(&weak, &job).await;
                if let Some(state) = weak.upgrade() {
                    state
                        .file_previews
                        .running
                        .borrow_mut()
                        .retain(|active| !Rc::ptr_eq(active, &job));
                    state.schedule_file_previews();
                }
                if let Some(image) = preview {
                    Self::present_file_preview(&weak, &job, image).await;
                }
            });
        }
    }
}

pub(super) fn attach_scrub(
    item: &gtk::ListItem,
    icon: &gtk::Image,
    weak: Weak<Window>,
    grid: bool,
) {
    use std::ffi::OsStr;
    let motion = gtk::EventControllerMotion::new();
    let item = item.downgrade();
    let fraction = Rc::new(Cell::new(None::<u8>));
    let running = Rc::new(RefCell::new(None::<glib::JoinHandle<()>>));
    // Sleep until the next pointer event instead of polling stationary thumbnails.
    let wake = Rc::new(RefCell::new(None::<futures_channel::oneshot::Sender<()>>));
    let wake_on_leave = wake.clone();
    let reset = running.clone();
    let cursor = fraction.clone();
    let state = weak.clone();
    let row = item.clone();
    motion.connect_leave(move |_| {
        wake_on_leave.take();
        if let Some(job) = reset.take() {
            job.abort();
        }
        if cursor.take().is_none() {
            return;
        }
        if let (Some(state), Some(item)) = (state.upgrade(), row.upgrade())
            && let Some(object) = item.item().and_downcast::<glib::BoxedAnyObject>()
        {
            let key = object.borrow::<Entry>().uri();
            let icons = if grid {
                &state.grid_icons
            } else {
                &state.list_icons
            };
            if let Some(bound) = icons.borrow().get(key.as_str())
                && bound.item.upgrade().as_ref() == Some(&item)
                && let (Some(image), Some(frame)) = (bound.image.upgrade(), &bound.preview)
                && image.parent().is_some_and(|r| !r.has_css_class("cut-item"))
            {
                preview::show(&image, frame, image.pixel_size());
            }
        }
    });
    motion.connect_motion(move |controller, x, _| {
        let (Some(state), Some(item), Some(icon)) = (
            weak.upgrade(),
            item.upgrade(),
            controller.widget().and_downcast::<gtk::Image>(),
        ) else {
            return;
        };
        if !state.feature("video-scrub") || icon.width() < 1 {
            return;
        }
        let Some(object) = item.item().and_downcast::<glib::BoxedAnyObject>() else {
            return;
        };
        let entry = object.borrow::<Entry>().clone();
        if !preview::is_video(&entry)
            || state.uses_remote_storage(&entry.file)
            || state.archive_contains(&entry.file)
        {
            return;
        }
        let Some(path) = entry.file.path() else {
            return;
        };
        fraction.set(Some(
            ((x / f64::from(icon.width())).clamp(0., 1.) * 48.).round() as u8,
        ));
        if let Some(tx) = wake.take() {
            let _ = tx.send(());
        }
        if running.borrow().is_some() {
            return;
        }
        let item = item.downgrade();
        let icon = icon.downgrade();
        let fraction = fraction.clone();
        let wake = Rc::downgrade(&wake);
        let weak = weak.clone();
        running.replace(Some(glib::spawn_future_local(async move {
            glib::timeout_future(std::time::Duration::from_millis(200)).await;
            let Some(duration) = super::media::probe(&entry.file)
                .await
                .as_ref()
                .and_then(super::media::duration)
            else {
                return;
            };
            let mut last = None;
            loop {
                let Some(pos) = fraction.get() else { return };
                if last != Some(pos) {
                    last = Some(pos);
                    let time = format!("{:.3}", f64::from(pos) / 48. * (duration - 0.08).max(0.));
                    let args = [
                        "-nostdin",
                        "-v",
                        "error",
                        "-protocol_whitelist",
                        "file,pipe",
                        "-ss",
                        &time,
                        "-i",
                    ];
                    let options = [
                        "-map",
                        "0:V:0",
                        "-frames:v",
                        "1",
                        "-vf",
                        "scale=160:160:force_original_aspect_ratio=decrease",
                        "-threads",
                        "1",
                        "-c:v",
                        "png",
                        "-f",
                        "image2pipe",
                        "pipe:1",
                    ];
                    let Some(bytes) = preview::output(
                        "ffmpeg",
                        args.into_iter()
                            .map(OsStr::new)
                            .chain([path.as_os_str()])
                            .chain(options.into_iter().map(OsStr::new)),
                    )
                    .await
                    else {
                        return;
                    };
                    let Some(frame) = preview::decode_bytes(bytes, 160).await else {
                        return;
                    };
                    let Some(icon) = icon.upgrade() else { return };
                    if item.upgrade().and_then(|i| i.item()).as_ref() != Some(object.upcast_ref())
                        || !icon.is_mapped()
                        || !weak.upgrade().is_some_and(|w| w.feature("video-scrub"))
                        || icon.parent().is_some_and(|r| r.has_css_class("cut-item"))
                    {
                        return;
                    }
                    preview::show(&icon, &frame, icon.pixel_size());
                }
                if fraction.get() == last {
                    let (tx, rx) = futures_channel::oneshot::channel();
                    let Some(signal) = wake.upgrade() else { return };
                    signal.replace(Some(tx));
                    drop(signal);
                    if rx.await.is_err() {
                        return;
                    }
                }
                glib::timeout_future(std::time::Duration::from_millis(35)).await;
            }
        })));
    });
    icon.add_controller(motion);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn video_frame_survives_rebinding_until_source_changes() {
        let jobs = FilePreviews::default();
        let entry = |path: &str, usec| {
            let info = gio::FileInfo::new();
            info.set_size(1024);
            info.set_file_type(gio::FileType::Regular);
            info.set_content_type("video/mp4");
            info.set_attribute_uint32("time::modified-usec", usec);
            Entry {
                file: gio::File::for_path(path),
                info,
            }
        };
        let image = Pixbuf::new(gtk::gdk_pixbuf::Colorspace::Rgb, true, 8, 8, 8).unwrap();
        jobs.remember_video(&entry("/a.mp4", 1), &image);
        assert_eq!(jobs.video_frame(&entry("/a.mp4", 1)), Some(image));
        assert!(jobs.video_frame(&entry("/b.mp4", 1)).is_none());
        assert!(jobs.video_frame(&entry("/a.mp4", 2)).is_none());
    }
}
