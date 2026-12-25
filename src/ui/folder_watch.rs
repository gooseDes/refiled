use futures_channel::{mpsc, oneshot};
use futures_util::StreamExt;
use gtk::{gio, glib, prelude::*};
use std::sync::OnceLock;

pub(super) enum Event {
    Ready,
    Changed(gio::File, Option<gio::File>, gio::FileMonitorEvent),
}

pub(super) struct FolderWatch {
    cancel: gio::Cancellable,
    stop: Option<oneshot::Sender<()>>,
    events: glib::JoinHandle<()>,
}

fn worker_context() -> Option<&'static glib::MainContext> {
    static CONTEXT: OnceLock<Option<glib::MainContext>> = OnceLock::new();
    CONTEXT
        .get_or_init(|| {
            let context = glib::MainContext::new();
            let worker = context.clone();
            std::thread::Builder::new()
                .name("refiled-folder-watcher".into())
                .spawn(move || {
                    let _ = worker
                        .with_thread_default(|| glib::MainLoop::new(Some(&worker), false).run());
                })
                .ok()?;
            Some(context)
        })
        .as_ref()
}

impl FolderWatch {
    pub(super) fn start(
        folder: gio::File,
        mut on_event: impl FnMut(Event) + 'static,
    ) -> Option<Self> {
        let context = worker_context()?;
        let cancel = gio::Cancellable::new();
        let worker_cancel = cancel.clone();
        let (sender, mut events) = mpsc::unbounded();
        let (stop, stopped) = oneshot::channel();
        // Monitor creation can do synchronous filesystem I/O. Keep the monitor and
        // its signal handlers on the worker context, and send just the events to GTK.
        context.spawn(async move {
            if worker_cancel.is_cancelled() {
                return;
            }
            let Ok(monitor) =
                folder.monitor_directory(gio::FileMonitorFlags::WATCH_MOVES, Some(&worker_cancel))
            else {
                return;
            };
            let _ = sender.unbounded_send(Event::Ready);
            monitor.connect_changed(move |_, file, other, kind| {
                let _ = sender.unbounded_send(Event::Changed(file.clone(), other.cloned(), kind));
            });
            glib::spawn_future_local(async move {
                let _ = stopped.await;
                monitor.cancel();
            });
        });
        let events = glib::spawn_future_local(async move {
            let mut batch = 0;
            while let Some(event) = events.next().await {
                on_event(event);
                batch += 1;
                if batch == 128 {
                    crate::files::yield_to_ui().await;
                    batch = 0;
                }
            }
        });
        Some(Self {
            cancel,
            stop: Some(stop),
            events,
        })
    }
}

impl Drop for FolderWatch {
    fn drop(&mut self) {
        self.events.abort();
        self.cancel.cancel();
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures_util::future::{self, Either};
    use std::time::Duration;

    #[test]
    fn forwards_filesystem_changes_to_the_callers_context() {
        let directory = tempfile::tempdir().unwrap();
        let file = directory.path().join("added.txt");
        let context = glib::MainContext::new();
        context
            .with_thread_default(|| {
                context.block_on(async {
                    let (observed, result) = oneshot::channel();
                    let mut observed = Some(observed);
                    let watch =
                        FolderWatch::start(gio::File::for_path(directory.path()), move |event| {
                            match event {
                                Event::Ready => std::fs::write(&file, b"contents").unwrap(),
                                Event::Changed(changed, _, _)
                                    if changed.path().as_ref() == Some(&file) =>
                                {
                                    if let Some(observed) = observed.take() {
                                        let _ = observed.send(());
                                    }
                                }
                                _ => {}
                            }
                        })
                        .unwrap();
                    assert!(matches!(
                        future::select(result, glib::timeout_future(Duration::from_secs(3))).await,
                        Either::Left((Ok(()), _))
                    ));
                    drop(watch);
                })
            })
            .unwrap();
    }
}
