use super::{
    Window,
    views::{entry_at, update_icon},
};
use crate::{
    files::{self, Entry},
    storage::Point,
};
use futures_util::{StreamExt, stream};
use gettextrs::gettext as tr;
use gtk::{gio, glib, prelude::*};
use std::{
    cell::{Cell, RefCell},
    collections::HashSet,
    time::Duration,
};

pub struct Search {
    pub revealer: gtk::Revealer,
    pub entry: gtk::SearchEntry,
    pub scope: Cell<Option<bool>>,
    pub timer: RefCell<Option<glib::SourceId>>,
    pub worker: RefCell<Option<glib::JoinHandle<()>>>,
    pub results: gio::ListStore,
    pub view: gtk::ListView,
    pub status: gtk::Label,
    spinner: gtk::Spinner,
}

impl Search {
    pub fn new() -> Self {
        let bar = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        bar.add_css_class("search-controls");
        let revealer = gtk::Revealer::builder()
            .child(&bar)
            .transition_type(gtk::RevealerTransitionType::SlideDown)
            .transition_duration(235)
            .build();
        let entry = gtk::SearchEntry::builder().hexpand(true).build();
        bar.append(&entry);
        let results = gio::ListStore::new::<glib::BoxedAnyObject>();
        let factory = gtk::SignalListItemFactory::new();
        factory.connect_setup(|_, object| {
            let item = object.downcast_ref::<gtk::ListItem>().unwrap();
            let row = gtk::Box::new(gtk::Orientation::Horizontal, 10);
            row.add_css_class("search-result");
            let details = gtk::Box::new(gtk::Orientation::Vertical, 2);
            for class in ["heading", "dim-label"] {
                details.append(
                    &gtk::Label::builder()
                        .xalign(0.0)
                        .ellipsize(if class == "dim-label" {
                            gtk::pango::EllipsizeMode::Middle
                        } else {
                            gtk::pango::EllipsizeMode::End
                        })
                        .css_classes([class])
                        .build(),
                );
            }
            row.append(&gtk::Image::new());
            row.append(&details);
            item.set_child(Some(&row));
        });
        factory.connect_bind(|_, object| {
            let item = object.downcast_ref::<gtk::ListItem>().unwrap();
            let row = item.child().and_downcast::<gtk::Box>().unwrap();
            let icon = row.first_child().and_downcast::<gtk::Image>().unwrap();
            let details = icon.next_sibling().and_downcast::<gtk::Box>().unwrap();
            let title = details.first_child().and_downcast::<gtk::Label>().unwrap();
            let path = title.next_sibling().and_downcast::<gtk::Label>().unwrap();
            let object = item.item().and_downcast::<glib::BoxedAnyObject>().unwrap();
            let entry = object.borrow::<Entry>();
            super::views::mark_hidden(&row, entry.is_hidden());
            update_icon(&icon, &entry, 28);
            title.set_label(&entry.name());
            let location = entry
                .file
                .parent()
                .map(|file| file.parse_name())
                .unwrap_or_default();
            path.set_label(&location);
            path.set_tooltip_text(Some(&location));
        });
        let view = gtk::ListView::builder()
            .model(&gtk::SingleSelection::new(Some(results.clone())))
            .factory(&factory)
            .single_click_activate(true)
            .build();
        let status = gtk::Label::builder()
            .xalign(0.0)
            .css_classes(["dim-label", "search-status"])
            .build();
        Self {
            revealer,
            entry,
            scope: Cell::new(None),
            timer: RefCell::new(None),
            worker: RefCell::new(None),
            results,
            view,
            status,
            spinner: gtk::Spinner::builder()
                .margin_start(12)
                .spinning(true)
                .visible(false)
                .build(),
        }
    }

    fn cancel(&self) {
        self.spinner.set_visible(false);
        if let Some(timer) = self.timer.take() {
            timer.remove();
        }
        if let Some(worker) = self.worker.take() {
            worker.abort();
        }
    }
}

impl Window {
    pub(super) fn setup_search(&self) {
        if let Some(factory) = self
            .search
            .view
            .factory()
            .and_downcast::<gtk::SignalListItemFactory>()
        {
            let weak = self.weak.clone();
            factory.connect_setup(move |_, object| {
                let item = object.downcast_ref::<gtk::ListItem>().unwrap();
                if let Some(row) = item.child() {
                    Window::file_row_menu(&row, item, weak.clone());
                }
            });
        }
        let results = gtk::Box::new(gtk::Orientation::Vertical, 0);
        let header = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        header.append(&self.search.spinner);
        header.append(&self.search.status);
        results.append(&header);
        results.append(&self.scroller(&self.search.view));
        self.panel.add_named(&results, Some("search"));
        let weak = self.weak.clone();
        self.search.entry.connect_search_changed(move |_| {
            if let Some(state) = weak.upgrade() {
                state.queue_search();
            }
        });
        let weak = self.weak.clone();
        self.search.entry.connect_stop_search(move |_| {
            if let Some(state) = weak.upgrade() {
                state.close_search(true);
            }
        });
        let weak = self.weak.clone();
        self.search.view.connect_activate(move |_, position| {
            if let Some(state) = weak.upgrade()
                && let Some(entry) = entry_at(&state.search.results, position)
            {
                state.show_result(&entry);
            }
        });
        for (button, global) in [
            (&self.global_search_button, true),
            (&self.local_search_button, false),
        ] {
            let weak = self.weak.clone();
            button.connect_clicked(move |_| {
                if let Some(state) = weak.upgrade() {
                    state.toggle_search(global);
                }
            });
        }
        if let Some(window) = self.window.upgrade() {
            for (name, global) in [("search-folder", false), ("search-device", true)] {
                let action = gio::SimpleAction::new(name, None);
                let weak = self.weak.clone();
                action.connect_activate(move |_, _| {
                    if let Some(state) = weak.upgrade() {
                        state.toggle_search(global);
                    }
                });
                window.add_action(&action);
            }
        }
    }

    pub(super) fn close_search(&self, refresh: bool) {
        if self.search.scope.replace(None).is_none() {
            return;
        }
        self.search.cancel();
        self.search.revealer.set_reveal_child(false);
        self.search.entry.set_text("");
        self.search.results.remove_all();
        if refresh {
            self.update_files();
        }
    }

    fn toggle_search(&self, global: bool) {
        if self.search.scope.get() == Some(global) {
            self.close_search(true);
            return;
        }
        self.search.scope.set(Some(global));
        self.search.entry.set_placeholder_text(Some(&if global {
            tr("Search this device")
        } else {
            tr("Search this folder and subfolders")
        }));
        self.search.revealer.set_reveal_child(true);
        self.search.entry.grab_focus();
        self.queue_search();
    }

    pub(super) fn queue_search(&self) {
        let Some(global) = self.search.scope.get() else {
            return;
        };
        self.search.cancel();
        let query = self.search.entry.text().trim().to_string();
        self.search.results.remove_all();
        self.panel.set_visible_child_name("search");
        if query.is_empty() {
            self.search
                .status
                .set_label(&tr("Enter a file or folder name"));
            return;
        }
        self.search.status.set_label(&tr("Searching…"));
        self.search.spinner.set_visible(true);
        let weak = self.weak.clone();
        let folder = self.current();
        self.search.timer.replace(Some(glib::timeout_add_local_once(
            Duration::from_millis(120),
            move || {
                let Some(state) = weak.upgrade() else {
                    return;
                };
                state.search.timer.take();
                let show_hidden = state.show_hidden.get();
                let archive = (!global).then(|| state.archive_for(&folder)).flatten();
                let indexed = global && state.data.borrow().search_index;
                if indexed {
                    state.refresh_name_index();
                }
                let snapshot = indexed
                    .then(|| state.session.name_index.snapshot())
                    .flatten();
                let mounts = if snapshot.is_some() {
                    state.index_mounts()
                } else {
                    Vec::new()
                };
                let dirty = if snapshot.is_some() {
                    state.session.name_index.dirty_paths()
                } else {
                    Vec::new()
                };
                let kde_mounts = if global {
                    state.kde_mounts.borrow().clone()
                } else {
                    Vec::new()
                };
                if snapshot.is_some() {
                    state
                        .search
                        .status
                        .set_label(&tr("Searching indexed names…"));
                }
                let weak = state.weak.clone();
                state
                    .search
                    .worker
                    .replace(Some(glib::spawn_future_local(async move {
                        let output = weak.clone();
                        let mut seen = HashSet::new();
                        let mut publish = move |batch: Vec<Entry>| {
                            if let Some(state) = output.upgrade() {
                                let items: Vec<_> = batch
                                    .into_iter()
                                    .filter(|entry| seen.insert(entry.uri()))
                                    .map(glib::BoxedAnyObject::new)
                                    .collect();
                                if !items.is_empty() {
                                    state.search.results.splice(
                                        state.search.results.n_items(),
                                        0,
                                        &items,
                                    );
                                }
                            }
                        };
                        if let Some(archive) = archive {
                            archive.search(&folder, &query, show_hidden, publish).await;
                        } else if global {
                            let roots = if let Some(index) = snapshot {
                                let name = query.clone();
                                match gio::spawn_blocking(move || {
                                    let deferred = crate::search_index::deferred_paths(mounts);
                                    index.matches(&name, show_hidden, deferred)
                                })
                                .await
                                {
                                    Ok((matches, deferred)) => {
                                        let mut indexed = stream::iter(matches)
                                            .map(|file| async move {
                                                let info = file
                                                    .query_info_future(
                                                        files::ATTRIBUTES,
                                                        gio::FileQueryInfoFlags::NONE,
                                                        glib::Priority::LOW,
                                                    )
                                                    .await
                                                    .ok()?;
                                                (show_hidden || !info.is_hidden())
                                                    .then_some(Entry { file, info })
                                            })
                                            .buffered(16)
                                            .filter_map(std::future::ready)
                                            .chunks(32);
                                        while let Some(batch) = indexed.next().await {
                                            publish(batch);
                                        }
                                        crate::search_index::coalesce_paths(
                                            deferred.into_iter().chain(dirty).collect(),
                                        )
                                        .into_iter()
                                        .filter(|path| {
                                            show_hidden
                                                || !path.components().any(|part| {
                                                    part.as_os_str()
                                                        .as_encoded_bytes()
                                                        .starts_with(b".")
                                                })
                                        })
                                        .map(gio::File::for_path)
                                        .collect()
                                    }
                                    Err(_) => files::global_search_roots(),
                                }
                            } else {
                                files::global_search_roots()
                            };
                            if !roots.is_empty() {
                                files::search(
                                    roots,
                                    query.clone(),
                                    show_hidden,
                                    true,
                                    &mut publish,
                                )
                                .await;
                            }
                            if !kde_mounts.is_empty() {
                                files::search(kde_mounts, query, show_hidden, false, publish).await;
                            }
                        } else {
                            files::search(vec![folder], query, show_hidden, false, publish).await;
                        }
                        if let Some(state) = weak.upgrade() {
                            state.search.worker.take();
                            state.search.spinner.set_visible(false);
                            state.search.status.set_label(
                                &if state.search.results.n_items() == 0 {
                                    tr("No matching files")
                                } else {
                                    tr("Search complete")
                                },
                            );
                        }
                    })));
            },
        )));
    }

    fn show_result(&self, entry: &Entry) {
        let Some(folder) = entry.file.parent() else {
            return;
        };
        let uri = entry.uri().to_string();
        self.close_search(false);
        if !folder.equal(&self.current()) {
            self.pending_reveal.replace(Some(uri));
            self.navigate(folder);
        } else {
            self.update_files();
            self.reveal(&uri);
        }
    }

    pub fn select_items(&self, files: Vec<gio::File>) {
        let Some(parent) = files.first().and_then(gio::File::parent) else {
            return;
        };
        self.close_search(parent.equal(&self.current()));
        self.navigate(parent);
        if self.loader.borrow().is_some() {
            self.pending_selection.replace(files);
        } else {
            self.reveal_selection(&files);
        }
    }

    pub(super) fn reveal_selection(&self, files: &[gio::File]) {
        let uris: std::collections::HashSet<_> = files.iter().map(gio::File::uri).collect();
        if !self.show_hidden.get()
            && self
                .entries
                .borrow()
                .iter()
                .any(|entry| entry.is_hidden() && uris.contains(&entry.uri()))
        {
            self.show_hidden.set(true);
            if let Some(hidden) = self
                .window
                .upgrade()
                .and_then(|window| window.lookup_action("hidden"))
                .and_downcast::<gio::SimpleAction>()
            {
                hidden.set_state(&true.to_variant());
            }
            self.update_files();
        }

        if let Some(first) = files.iter().find(|file| {
            self.entries
                .borrow()
                .iter()
                .any(|entry| entry.file.equal(*file))
        }) {
            self.reveal(first.uri().as_str());
        }
        self.selection.unselect_all();
        for position in 0..self.store.n_items() {
            if self
                .store
                .entry(position)
                .is_some_and(|entry| uris.contains(&entry.uri()))
            {
                self.selection.select_item(position, false);
            }
        }
        let open = self.layout.borrow().open;
        self.canvas.selected.replace(
            uris.into_iter()
                .map(|uri| uri.to_string())
                .filter(|uri| open && self.canvas.entry(uri).is_some())
                .collect(),
        );
        self.draw_canvas();
    }

    pub(super) fn reveal(&self, uri: &str) {
        let layout = self.layout.borrow();
        if let Some(point) = layout.positions.get(uri).copied().filter(|_| layout.open) {
            let zoom = layout.zoom;
            drop(layout);
            self.canvas.selected.borrow_mut().clear();
            self.canvas.selected.borrow_mut().insert(uri.to_string());
            let to = Point::new(
                f64::from(self.canvas.root.width()) / 2.0,
                f64::from(self.canvas.root.height()) / 2.0,
            )
            .minus(point.scale(zoom));
            self.move_camera(to, zoom);
            return;
        }
        drop(layout);
        if let Some(position) = (0..self.store.n_items()).find(|&position| {
            self.store
                .entry(position)
                .is_some_and(|entry| entry.uri() == uri)
        }) {
            self.reveal_file_row(position, uri);
        }
    }

    fn reveal_file_row(&self, position: u32, uri: &str) {
        let Some(viewport) = self
            .file_views
            .visible_child()
            .and_downcast::<gtk::ScrolledWindow>()
        else {
            return;
        };
        let Some(view) = viewport.child() else {
            return;
        };
        let grid = view.is::<gtk::GridView>();
        let scroll = self
            .file_scroll
            .get()
            .map(|scrolls| &scrolls[usize::from(grid)]);
        let complete = move |view: &gtk::Widget, focus: bool| {
            let mut flags = gtk::ListScrollFlags::SELECT;
            flags.set(gtk::ListScrollFlags::FOCUS, focus);
            if let Some(list) = view.downcast_ref::<gtk::ListView>() {
                list.scroll_to(position, flags, None);
            } else if let Some(grid) = view.downcast_ref::<gtk::GridView>() {
                grid.scroll_to(position, flags, None);
            }
        };

        if let Some(scroll) = scroll
            && scroll.enabled(&viewport)
            && let Some(target) = self.file_row_target(&viewport, &view, grid, position, uri)
        {
            self.stop_file_motion();
            self.selection.select_item(position, false);
            let view = view.downgrade();
            let weak = self.weak.clone();
            let uri = uri.to_owned();
            scroll.scroll_to(
                target,
                Some(Box::new(move || {
                    if let (Some(state), Some(view)) = (weak.upgrade(), view.upgrade())
                        && state.selection.is_selected(position)
                        && state
                            .store
                            .entry(position)
                            .is_some_and(|entry| entry.uri() == uri)
                    {
                        let focus = state
                            .window
                            .upgrade()
                            .and_then(|window| gtk::prelude::GtkWindowExt::focus(&window));
                        complete(
                            &view,
                            focus.is_none_or(|focus| focus == view || focus.is_ancestor(&view)),
                        );
                    }
                })),
            );
        } else {
            if let Some(scroll) = scroll {
                scroll.cancel();
            }
            complete(&view, true);
        }
    }

    fn file_row_target(
        &self,
        viewport: &gtk::ScrolledWindow,
        view: &gtk::Widget,
        grid: bool,
        position: u32,
        uri: &str,
    ) -> Option<f64> {
        let adjustment = viewport.vadjustment();
        let page = adjustment.page_size();
        let extent = adjustment.upper() - adjustment.lower();
        if page <= 0.0 || extent <= page {
            return None;
        }
        let icons = if grid {
            &self.grid_icons
        } else {
            &self.list_icons
        }
        .borrow();
        let bounds = |bound: &super::motion::BoundIcon| {
            let cell = bound.image.upgrade()?.parent()?.parent()?;
            cell.compute_bounds(view)
        };

        let columns = if grid {
            let width = icons.values().find_map(|bound| {
                bounds(bound)
                    .map(|rect| rect.width())
                    .filter(|width| *width > 0.0)
            })?;
            (view.width() as f32 / width).round().clamp(1.0, 16.0) as u32
        } else {
            1
        };
        let rows = self.store.n_items().div_ceil(columns);
        let stride = extent / f64::from(rows);
        let estimated_top = adjustment.lower() + f64::from(position / columns) * stride;
        // GTK also binds some offscreen items. Their allocations need not reflect
        // their model positions until the viewport has scrolled to that part of the model.
        let relative_top = estimated_top - adjustment.value();
        if relative_top >= -stride
            && relative_top < page
            && let Some(rect) = icons.get(uri).and_then(bounds)
            && rect.height() > 0.0
            && (f64::from(rect.y()) - relative_top).abs() <= stride
        {
            let top = f64::from(rect.y());
            let bottom = top + f64::from(rect.height());
            let offset = if top < 0.0 {
                top
            } else {
                (bottom - page).max(0.0)
            };
            return Some(adjustment.value() + offset);
        }
        Some(estimated_top + (stride - page) / 2.0)
    }
}
