use super::Window;
use crate::search_index::{self, Snapshot};
use futures_channel::mpsc;
use futures_util::StreamExt;
use gtk::{gio, glib, prelude::*};
use std::{
    cell::{Cell, RefCell},
    collections::BTreeMap,
    path::PathBuf,
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

const RESCAN: Duration = Duration::from_secs(600);
const MAX_DIRTY: usize = 128;

#[derive(Default)]
pub(super) struct NameIndex {
    snapshot: RefCell<Option<Arc<Snapshot>>>,
    running: RefCell<Option<Arc<AtomicBool>>>,
    checked: Cell<Option<Instant>>,
    dirty: RefCell<BTreeMap<PathBuf, Instant>>,
    timer: RefCell<Option<glib::SourceId>>,
}

impl NameIndex {
    pub(super) fn snapshot(&self) -> Option<Arc<Snapshot>> {
        self.snapshot.borrow().clone()
    }

    pub(super) fn dirty_paths(&self) -> Vec<PathBuf> {
        search_index::coalesce_paths(self.dirty.borrow().keys().cloned().collect())
    }

    pub(super) fn folder_changed(&self, path: PathBuf) {
        let mut dirty = self.dirty.borrow_mut();
        if dirty.len() >= MAX_DIRTY && !dirty.contains_key(&path) {
            // Rebuild on the next search rather than accumulating live scan roots.
            self.checked.set(None);
        } else {
            dirty.insert(path, Instant::now());
        }
    }

    fn stop(&self) {
        if let Some(timer) = self.timer.take() {
            timer.remove();
        }
        if let Some(cancel) = self.running.take() {
            cancel.store(true, Ordering::Relaxed);
        }
        self.snapshot.take();
        self.checked.set(None);
        self.dirty.borrow_mut().clear();
    }

    fn refresh(self: &Rc<Self>, mounts: Vec<PathBuf>) {
        if self.running.borrow().is_some()
            || self
                .checked
                .get()
                .is_some_and(|checked| checked.elapsed() < RESCAN)
        {
            return;
        }
        let started = Instant::now();
        self.checked.set(Some(started));
        let load_saved = self.snapshot.borrow().is_none();
        let cancel = Arc::new(AtomicBool::new(false));
        self.running.replace(Some(cancel.clone()));
        let worker_cancel = cancel.clone();
        let (send, mut updates) = mpsc::unbounded();
        let worker = std::thread::Builder::new()
            .name("refiled-name-index".into())
            .spawn(move || {
                let path = search_index::index_path();
                if load_saved && let Some(saved) = Snapshot::read(&path) {
                    let _ = send.unbounded_send((Arc::new(saved), false));
                }
                let deferred = search_index::deferred_paths(mounts);
                if let Some(fresh) = Snapshot::build(PathBuf::from("/"), deferred, &worker_cancel) {
                    let fresh = Arc::new(fresh);
                    if !worker_cancel.load(Ordering::Relaxed) {
                        let _ = send.unbounded_send((fresh.clone(), true));
                        // A failed cache write still leaves the current in-memory index available.
                        let _ = fresh.save(&path, &worker_cancel);
                    }
                }
            });
        if worker.is_err() {
            self.running.take();
            return;
        }
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            while let Some((snapshot, refreshed)) = updates.next().await {
                if cancel.load(Ordering::Relaxed) {
                    return;
                }
                let Some(index) = weak.upgrade() else { return };
                index.snapshot.replace(Some(snapshot));
                if refreshed {
                    index
                        .dirty
                        .borrow_mut()
                        .retain(|_, changed| *changed >= started);
                }
            }
            if let Some(index) = weak.upgrade()
                && !cancel.load(Ordering::Relaxed)
            {
                index.running.take();
            }
        });
    }
}

impl Drop for NameIndex {
    fn drop(&mut self) {
        self.stop();
    }
}

impl Window {
    pub(super) fn index_mounts(&self) -> Vec<PathBuf> {
        self.volume_monitor
            .mounts()
            .into_iter()
            .map(|mount| mount.root().path())
            .chain(self.kde_mounts.borrow().iter().map(gio::File::path))
            .flatten()
            .collect()
    }

    pub(super) fn refresh_name_index(&self) {
        if !self.data.borrow().search_index {
            return;
        }
        let service = &self.session.name_index;
        service.refresh(self.index_mounts());
        if service.timer.borrow().is_none() {
            let session = Rc::downgrade(&self.session);
            service.timer.replace(Some(glib::timeout_add_local(
                Duration::from_secs(60),
                move || {
                    let Some(session) = session.upgrade() else {
                        return glib::ControlFlow::Break;
                    };
                    let mounts = gio::VolumeMonitor::get()
                        .mounts()
                        .into_iter()
                        .map(|mount| mount.root().path())
                        .chain(session.kde_mounts.borrow().iter().map(gio::File::path))
                        .flatten()
                        .collect();
                    session.name_index.refresh(mounts);
                    glib::ControlFlow::Continue
                },
            )));
        }
    }

    pub(super) fn setup_name_index(&self, window: &adw::ApplicationWindow) {
        let enabled = self.data.borrow().search_index;
        let action =
            gio::SimpleAction::new_stateful("index-file-names", None, &enabled.to_variant());
        let weak = self.weak.clone();
        action.connect_change_state(move |action, value| {
            let (Some(state), Some(value)) = (weak.upgrade(), value) else {
                return;
            };
            let Some(enabled) = value.get::<bool>() else {
                return;
            };
            action.set_state(value);
            state.data.borrow_mut().search_index = enabled;
            state.schedule_data_save();
            if enabled {
                state.refresh_name_index();
            } else {
                state.session.name_index.stop();
            }
            if let Some(app) = state
                .window
                .upgrade()
                .and_then(|window| window.application())
            {
                for window in app.windows() {
                    if let Some(action) = window
                        .downcast_ref::<adw::ApplicationWindow>()
                        .and_then(|window| window.lookup_action("index-file-names"))
                        .and_downcast::<gio::SimpleAction>()
                    {
                        action.set_state(value);
                    }
                }
            }
            state.queue_search();
        });
        window.add_action(&action);
        self.refresh_name_index();
    }
}
