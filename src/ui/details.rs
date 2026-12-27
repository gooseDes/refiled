use super::{Window, properties};
use crate::files::Entry;
use gtk::{glib, prelude::*};
use std::{cell::RefCell, collections::HashMap};

#[derive(Default)]
pub(super) struct Sizes {
    values: RefCell<HashMap<String, (Entry, String)>>,
    worker: RefCell<Option<glib::JoinHandle<()>>>,
}

impl Sizes {
    pub(super) fn clear(&self) {
        self.stop();
        self.values.borrow_mut().clear();
    }
    pub(super) fn stop(&self) {
        if let Some(worker) = self.worker.take() {
            worker.abort();
        }
    }
    fn get(&self, entry: &Entry) -> Option<String> {
        self.values
            .borrow()
            .get(entry.uri().as_str())
            .filter(|(old, _)| !super::preview::source_changed(old, entry))
            .map(|(_, v)| v.clone())
    }
}

pub(super) fn columns() -> gtk::Box {
    let details = gtk::Box::new(gtk::Orientation::Horizontal, 16);
    details.add_css_class("dim-label");
    details.add_css_class("numeric");
    details.add_css_class("caption");
    for width in [10, 18] {
        details.append(&gtk::Label::builder().width_chars(width).xalign(1.).build());
    }
    details
}

pub(super) fn fill(details: &gtk::Box, entry: &Entry, state: &Window) {
    let size = details.first_child().and_downcast::<gtk::Label>().unwrap();
    let date = details.last_child().and_downcast::<gtk::Label>().unwrap();
    date.set_visible(state.feature("modified-dates"));
    let modified = entry
        .info
        .modification_date_time()
        .and_then(|d| d.to_local().ok())
        .and_then(|d| d.format("%Y-%m-%d  %H:%M").ok());
    date.set_label(modified.as_deref().unwrap_or("—"));
    if !entry.is_folder() {
        size.set_label(&glib::format_size(entry.info.size().max(0) as u64));
    } else if !state.can_measure(entry) {
        size.set_label("—");
    } else if let Some(value) = state.sizes.get(entry) {
        size.set_label(&value);
    } else {
        size.set_label("…");
        state.schedule_sizes();
    }
}

impl Window {
    fn can_measure(&self, entry: &Entry) -> bool {
        self.feature("folder-sizes")
            && entry.file.is_native()
            && !entry.info.boolean("standard::is-symlink")
            && !entry.file.path().is_some_and(|p| {
                ["/proc", "/dev", "/sys"]
                    .iter()
                    .any(|path| p.starts_with(path))
            })
            && !self.uses_remote_storage(&entry.file)
    }
    fn bound_details(&self) -> Vec<(Entry, gtk::Box)> {
        self.list_icons
            .borrow()
            .values()
            .filter_map(|bound| {
                let item = bound.item.upgrade()?;
                let object = item.item()?.downcast::<glib::BoxedAnyObject>().ok()?;
                let details = item.child()?.last_child()?.downcast::<gtk::Box>().ok()?;
                Some((object.borrow::<Entry>().clone(), details))
            })
            .collect()
    }
    pub(super) fn refresh_details(&self) {
        self.sizes.clear();
        for (entry, details) in self.bound_details() {
            fill(&details, &entry, self);
        }
    }
    pub(super) fn schedule_sizes(&self) {
        if !self.feature("folder-sizes")
            || self.file_views.visible_child_name().as_deref() != Some("list")
            || self.sizes.worker.borrow().is_some()
        {
            return;
        }
        let weak = self.weak.clone();
        let worker = glib::spawn_future_local(async move {
            glib::timeout_future(std::time::Duration::from_millis(145)).await;
            loop {
                let Some(state) = weak.upgrade() else { return };
                let next = state.bound_details().into_iter().find(|(entry, details)| {
                    entry.is_folder()
                        && state.can_measure(entry)
                        && state.sizes.get(entry).is_none()
                        && details.is_mapped()
                        && details
                            .ancestor(gtk::ScrolledWindow::static_type())
                            .is_some_and(|view| {
                                details.compute_bounds(&view).is_some_and(|b| {
                                    b.y() + b.height() > 0. && b.y() < view.height() as f32
                                })
                            })
                });
                let Some((entry, _)) = next else {
                    state.sizes.worker.take();
                    return;
                };
                let archive = state.archive_for(&entry.file);
                drop(state);
                let value = if let Some(archive) = archive {
                    Some(archive.folder_stats(&entry.file).await.1)
                } else {
                    properties::measure(entry.file.clone(), true)
                        .await
                        .map(|(_, size)| size)
                };
                let Some(state) = weak.upgrade() else { return };
                let value = value
                    .map(|v| glib::format_size(v).to_string())
                    .unwrap_or_else(|| "—".into());
                state
                    .sizes
                    .values
                    .borrow_mut()
                    .insert(entry.uri().to_string(), (entry.clone(), value));
                for (current, details) in state.bound_details() {
                    if current.file.equal(&entry.file) {
                        fill(&details, &current, &state);
                    }
                }
            }
        });
        self.sizes.worker.replace(Some(worker));
    }
}
