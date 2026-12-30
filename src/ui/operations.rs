use super::{
    Window, archive,
    compression::{self, Media},
    conversion::{self, Format},
    file_drag::DroppedFiles,
    hero::{IconPose, Landing},
};
use crate::{
    files::{Entry, Move},
    storage::Point,
};
use gettextrs::gettext as tr;
use gtk::{gdk, gio, glib, prelude::*};
use std::{cell::RefCell, collections::VecDeque};

#[derive(Clone)]
pub struct Change {
    pub movement: Move,
    pub from_position: Option<Point>,
    pub to_position: Option<Point>,
    pub visual: Option<(Entry, Option<Point>)>,
}

impl Change {
    fn reverse(&self) -> Self {
        Self {
            movement: self.movement.reverse(),
            from_position: self.to_position,
            to_position: self.from_position,
            visual: self.visual.as_ref().map(|(entry, _)| (entry.clone(), None)),
        }
    }
}

pub(super) enum Job {
    Move(Vec<Change>),
    RenameBatch(Vec<Change>),
    Undo,
    UndoCopy(gio::File, String),
    Trash(Vec<gio::File>),
    Restore(Change),
    EmptyTrash,
    Convert(gio::File, Format),
    Compress(gio::File, Media, u64),
    CreateArchive(Vec<gio::File>, archive::CreateFormat),
    Archive {
        file: gio::File,
        password: Option<String>,
        action: archive::Action,
    },
    CopyDrop {
        source: DroppedFiles,
        destination: gio::File,
        anchor: Option<Point>,
    },
    Paste {
        files: Vec<gio::File>,
        cut: bool,
        destination: gio::File,
        owner: Option<gdk::ContentProvider>,
    },
}

struct Record {
    title: String,
    file: gio::File,
    stamp: Option<String>,
}

async fn copy_stamp(file: &gio::File) -> Option<String> {
    if !file.is_native() {
        return None;
    }
    let info = file
        .query_info_future(
            "standard::type,id::file,etag::value",
            gio::FileQueryInfoFlags::NOFOLLOW_SYMLINKS,
            glib::Priority::LOW,
        )
        .await
        .ok()?;
    if info.file_type() != gio::FileType::Regular {
        return None;
    }
    Some(format!(
        "{}:{}",
        info.attribute_string("id::file")?,
        info.etag()?
    ))
}

#[derive(Default)]
pub struct Operations {
    records: RefCell<VecDeque<Record>>,
    queue: RefCell<VecDeque<Job>>,
    undo: RefCell<Vec<Vec<Change>>>,
    pub cancel: RefCell<Option<gio::Cancellable>>,
}

impl Window {
    fn log_action(&self, title: String, file: &gio::File, stamp: Option<String>) {
        if !self.feature("history") {
            return;
        }
        let mut log = self.operations.records.borrow_mut();
        log.push_front(Record {
            title,
            file: file.clone(),
            stamp,
        });
        log.truncate(100);
    }

    pub(super) fn clear_history(&self) {
        self.operations.records.borrow_mut().clear();
    }

    pub(super) fn show_history(&self) {
        use adw::prelude::*;
        let Some(parent) = self.window.upgrade() else {
            return;
        };
        let (dialog, body, bar) = super::tools::sheet(&tr("File operations"));
        if let Some(last) = self.operations.undo.borrow().last()
            && let Some(change) = last.first()
        {
            let undo = gtk::Button::with_label(&tr("Undo Move"));
            undo.set_tooltip_text(Some(&change.movement.to.parse_name()));
            undo.set_sensitive(self.operations.cancel.borrow().is_none());
            let weak = self.weak.clone();
            let popup = dialog.downgrade();
            undo.connect_clicked(move |_| {
                if let Some(popup) = popup.upgrade() {
                    popup.close();
                }
                if let Some(state) = weak.upgrade() {
                    state.enqueue(Job::Undo);
                }
            });
            bar.pack_start(&undo);
        }
        let list = super::tools::list();
        for record in self.operations.records.borrow().iter() {
            let row = super::tools::file_row(&record.file);
            row.set_subtitle(&record.title);
            row.set_tooltip_text(Some(&record.file.parse_name()));
            if let Some(stamp) = record.stamp.clone() {
                let button = gtk::Button::builder()
                    .label(tr("Trash Copy"))
                    .valign(gtk::Align::Center)
                    .build();
                let file = record.file.clone();
                let weak = self.weak.clone();
                let popup = dialog.downgrade();
                button.connect_clicked(move |_| {
                    if let Some(popup) = popup.upgrade() {
                        popup.close();
                    }
                    if let Some(state) = weak.upgrade() {
                        state.enqueue(Job::UndoCopy(file.clone(), stamp.clone()));
                    }
                });
                row.add_suffix(&button);
            }
            list.append(&row);
        }
        if list.first_child().is_none() {
            body.append(&super::views::status(
                &tr("No recent operations"),
                "document-open-recent-symbolic",
            ));
        }
        body.append(&list);
        dialog.present(Some(&parent));
    }

    pub(super) fn enqueue(&self, job: Job) {
        let changes_archive = match &job {
            Job::Move(changes) | Job::RenameBatch(changes) => changes.iter().any(|change| {
                self.archive_contains(&change.movement.from)
                    || self.archive_contains(&change.movement.to)
            }),
            Job::Trash(files) | Job::CreateArchive(files, _) => {
                files.iter().any(|file| self.archive_contains(file))
            }
            Job::CopyDrop { destination, .. } => self.archive_contains(destination),
            Job::Paste {
                files,
                cut,
                destination,
                ..
            } => {
                self.archive_contains(destination)
                    || (*cut && files.iter().any(|file| self.archive_contains(file)))
            }
            Job::Convert(file, _) | Job::Compress(file, ..) => self.archive_contains(file),
            _ => false,
        };
        if changes_archive {
            self.toast(&tr("Copy files out of the archive before making changes."));
            return;
        }
        if matches!(job, Job::Undo)
            && self.operations.cancel.borrow().is_none()
            && self.operations.undo.borrow().is_empty()
        {
            return;
        }
        self.operations.queue.borrow_mut().push_back(job);
        self.run_queue();
    }

    fn run_queue(&self) {
        if self.operations.cancel.borrow().is_some() {
            return;
        }
        let Some(job) = self.operations.queue.borrow_mut().pop_front() else {
            return;
        };
        let cancel = gio::Cancellable::new();
        self.operations.cancel.replace(Some(cancel.clone()));
        let weak = self.weak.clone();
        glib::spawn_future_local(async move {
            let Some(state) = weak.upgrade() else {
                return;
            };
            state.progress_presence.show(&state.body, true);
            state.progress.pulse();
            match job {
                Job::Move(changes) => {
                    let (completed, _) = state.run_changes(changes, &cancel).await;
                    if !completed.is_empty() {
                        state.operations.undo.borrow_mut().push(completed);
                    }
                }
                Job::RenameBatch(changes) => {
                    let validation =
                        super::batch_rename::validate_destinations(&changes, &cancel).await;
                    match validation {
                        Ok(()) => {
                            let (completed, _) = state.run_changes(changes, &cancel).await;
                            for change in &completed {
                                state.update_cut_location(
                                    &change.movement.from,
                                    &change.movement.to,
                                );
                            }
                            if !completed.is_empty() {
                                let current = state.current();
                                state.pending_selection.replace(
                                    completed
                                        .iter()
                                        .map(|change| &change.movement.to)
                                        .filter(|file| {
                                            file.parent()
                                                .is_some_and(|parent| parent.equal(&current))
                                        })
                                        .cloned()
                                        .collect(),
                                );
                                state.operations.undo.borrow_mut().push(completed);
                            }
                        }
                        Err(error) => state.operation_error(&error),
                    }
                }
                Job::UndoCopy(file, stamp) => {
                    if copy_stamp(&file).await.as_ref() == Some(&stamp) {
                        match file.trash_future(glib::Priority::DEFAULT).await {
                            Ok(()) => {
                                state.operations.records.borrow_mut().retain(|r| {
                                    !r.file.equal(&file) || r.stamp.as_ref() != Some(&stamp)
                                });
                            }
                            Err(error) => state.operation_error(&error),
                        }
                    } else {
                        state.toast(&tr("The copy has changed or is missing."));
                    }
                }
                Job::Undo => {
                    let last = state.operations.undo.borrow_mut().pop();
                    if let Some(changes) = last {
                        let (_, remaining) = state
                            .run_changes(
                                changes
                                    .into_iter()
                                    .rev()
                                    .map(|change| change.reverse())
                                    .collect(),
                                &cancel,
                            )
                            .await;
                        if !remaining.is_empty() {
                            state.operations.undo.borrow_mut().push(
                                remaining
                                    .into_iter()
                                    .rev()
                                    .map(|change| change.reverse())
                                    .collect(),
                            );
                        }
                    }
                }
                Job::Restore(change) => {
                    state.run_changes(vec![change], &cancel).await;
                }
                Job::Trash(files) => {
                    state.progress.set_text(Some(&tr("Moving to Trash…")));
                    let count = files.len();
                    for (index, file) in files.into_iter().enumerate() {
                        if cancel.is_cancelled() {
                            break;
                        }
                        state.progress.set_fraction(index as f64 / count as f64);
                        let (tx, rx) = futures_channel::oneshot::channel();
                        file.trash_async(glib::Priority::DEFAULT, Some(&cancel), move |result| {
                            let _ = tx.send(result);
                        });
                        if let Ok(Err(error)) = rx.await {
                            state.operation_error(&error);
                        }
                    }
                }
                Job::CopyDrop {
                    source:
                        DroppedFiles {
                            files,
                            temporary: _temporary,
                        },
                    destination,
                    anchor,
                } => {
                    let copied = state.run_copies(files, &destination, true, &cancel).await;
                    if let Some(anchor) = anchor.filter(|_| !copied.is_empty()) {
                        state.place_files_near(&destination, anchor, copied);
                    }
                }
                Job::Paste {
                    files,
                    cut,
                    destination,
                    owner,
                } => {
                    state
                        .run_paste(files, cut, &destination, owner, &cancel)
                        .await;
                }
                Job::EmptyTrash => {
                    state.progress.set_text(Some(&tr("Emptying Trash…")));
                    state.empty_trash(&cancel).await;
                }
                Job::Archive {
                    file,
                    password,
                    action,
                } => {
                    state.run_archive(file, password, action, &cancel).await;
                }
                job @ (Job::Convert(..) | Job::Compress(..) | Job::CreateArchive(..)) => {
                    let compressing = matches!(job, Job::Compress(..) | Job::CreateArchive(..));
                    let (label, failure) = if compressing {
                        (tr("Compressing…"), tr("Compression failed:"))
                    } else {
                        (tr("Converting…"), tr("Conversion failed:"))
                    };
                    state.progress.set_text(Some(&label));
                    let progress = state.progress.clone();
                    let pulse =
                        glib::timeout_add_local(std::time::Duration::from_millis(110), move || {
                            progress.pulse();
                            glib::ControlFlow::Continue
                        });
                    let result = match job {
                        Job::Convert(file, format) => {
                            conversion::convert(&file, format, &cancel).await.map(Some)
                        }
                        Job::Compress(file, media, limit) => {
                            compression::compress(&file, media, limit, &cancel).await
                        }
                        Job::CreateArchive(files, format) => {
                            archive::create(&files, format, &cancel).await.map(Some)
                        }
                        _ => unreachable!(),
                    };
                    pulse.remove();
                    match result {
                        Ok(Some(output)) => {
                            let name = output.basename().unwrap_or_default();
                            state.toast(&format!(
                                "{} {}",
                                tr("Created"),
                                glib::markup_escape_text(&name.to_string_lossy())
                            ));
                        }
                        Ok(None) => {
                            state.toast(&tr("The file already fits within the selected size."))
                        }
                        Err(error) if !cancel.is_cancelled() => {
                            state.toast(&format!(
                                "{} {}",
                                failure,
                                glib::markup_escape_text(&error.to_string())
                            ));
                        }
                        Err(_) => {}
                    }
                }
            }
            state.progress_presence.show(&state.body, false);
            state.operations.cancel.take();
            state.load(false);
            state.run_queue();
        });
    }

    async fn run_paste(
        &self,
        files: Vec<gio::File>,
        cut: bool,
        destination: &gio::File,
        owner: Option<gdk::ContentProvider>,
        cancel: &gio::Cancellable,
    ) {
        if cut {
            let changes = files
                .into_iter()
                .filter_map(|file| {
                    let movement = Move::into(&file, destination)?;
                    let parent = file.parent()?;
                    let uri = file.uri();
                    let from_position = if parent.equal(&self.current()) {
                        self.layout.borrow().positions.get(uri.as_str()).copied()
                    } else {
                        self.data
                            .borrow()
                            .folders
                            .get(parent.uri().as_str())
                            .and_then(|layout| layout.positions.get(uri.as_str()))
                            .copied()
                    };
                    Some(Change {
                        movement,
                        from_position,
                        to_position: None,
                        visual: None,
                    })
                })
                .collect();
            let (completed, _) = self.run_changes(changes, cancel).await;
            if !completed.is_empty() {
                let moved: Vec<_> = completed
                    .iter()
                    .map(|change| change.movement.from.clone())
                    .collect();
                self.operations.undo.borrow_mut().push(completed);
                if owner.is_none() {
                    self.tools
                        .pocket
                        .borrow_mut()
                        .retain(|item| !moved.iter().any(|file| item.equal(file)));
                }
                self.finish_cut(owner, &moved);
            }
            return;
        }
        self.run_copies(files, destination, false, cancel).await;
    }

    async fn run_copies(
        &self,
        files: Vec<gio::File>,
        destination: &gio::File,
        rename_conflicts: bool,
        cancel: &gio::Cancellable,
    ) -> Vec<gio::File> {
        let count = files.len() as f64;
        let mut copied_files = Vec::new();
        for (index, file) in files.into_iter().enumerate() {
            if cancel.is_cancelled() {
                break;
            }
            self.progress.set_text(Some(&format!(
                "{} ({}/{count})",
                file.basename().unwrap_or_default().to_string_lossy(),
                index + 1
            )));
            self.progress.set_fraction(index as f64 / count);
            let progress = self.progress.clone();
            let result = super::copy_files::copy_to(
                &file,
                destination,
                rename_conflicts,
                cancel,
                move |copied, size| {
                    if size > 0 {
                        progress.set_fraction(
                            ((index as f64 + copied as f64 / size as f64) / count).clamp(0.0, 1.0),
                        );
                    }
                },
            )
            .await;
            match result {
                Ok(file) => {
                    if self.feature("history") {
                        let stamp = copy_stamp(&file).await;
                        self.log_action(
                            format!("{} · {}", tr("Copied to"), destination.parse_name()),
                            &file,
                            stamp,
                        );
                    }
                    copied_files.push(file);
                }
                Err(error) => self.operation_error(&error),
            }
        }
        copied_files
    }

    async fn run_changes(
        &self,
        changes: Vec<Change>,
        cancel: &gio::Cancellable,
    ) -> (Vec<Change>, Vec<Change>) {
        let count = changes.len();
        let mut completed = Vec::new();
        let mut remaining = Vec::new();
        for (index, change) in changes.into_iter().enumerate() {
            if cancel.is_cancelled() {
                remaining.push(change);
                continue;
            }
            let name = change.movement.from.basename().unwrap_or_default();
            self.progress.set_text(Some(&format!(
                "{} ({}/{count})",
                name.to_string_lossy(),
                index + 1
            )));
            self.progress.set_fraction(index as f64 / count as f64);
            let progress = self.progress.clone();
            match super::copy_files::move_file(&change.movement, cancel, move |done, total| {
                if total > 0 {
                    progress.set_fraction(
                        ((index as f64 + done as f64 / total as f64) / count as f64)
                            .clamp(0.0, 1.0),
                    );
                } else {
                    progress.pulse();
                }
            })
            .await
            {
                Ok(cleanup_error) => {
                    if let Some(error) = cleanup_error {
                        self.operation_error(&error);
                    }
                    self.log_move(&change.movement.from, &change.movement.to);
                    let transfer = self.operation_transfer(&change);
                    self.apply_position(&change.movement.from, None);
                    self.apply_position(&change.movement.to, change.to_position);
                    if let Some((entry, pose, destination)) = transfer {
                        self.draw_canvas();
                        self.transfer(entry, pose, destination);
                    }
                    completed.push(change);
                }
                Err(error) => {
                    self.operation_error(&error);
                    remaining.push(change);
                }
            }
        }
        self.schedule_save();
        (completed, remaining)
    }

    fn operation_transfer<'a>(&self, change: &'a Change) -> Option<(&'a Entry, IconPose, Landing)> {
        let (entry, pointer) = change.visual.as_ref()?;
        let layout = self.layout.borrow();
        if !layout.open {
            return None;
        }
        let from_parent = change.movement.from.parent()?;
        let to_parent = change.movement.to.parent()?;
        let current = self.current();
        let from = change.movement.from.uri();
        let moving_out = from_parent.equal(&current);
        let from_world = layout.positions.get(from.as_str()).copied();
        drop(layout);
        if moving_out {
            let pose = self
                .canvas_pose(from.as_str())
                .or_else(|| from_world.map(|point| self.canvas_pose_at(point)))?;
            let folder = to_parent.uri();
            self.canvas_pose(folder.as_str())?;
            Some((entry, pose, Landing::Folder(folder.to_string())))
        } else if to_parent.equal(&current) {
            let position = change.to_position?;
            let pose = pointer
                .map(|center| IconPose { center, size: 42.0 })
                .or_else(|| self.canvas_pose(from_parent.uri().as_str()))?;
            Some((
                entry,
                pose,
                Landing::Canvas(change.movement.to.uri().to_string(), position),
            ))
        } else {
            None
        }
    }

    pub(super) fn stored_position(&self, file: &gio::File) -> Option<Point> {
        let parent = file.parent()?;
        let uri = file.uri();
        if parent.equal(&self.current()) {
            self.layout.borrow().positions.get(uri.as_str()).copied()
        } else {
            self.data
                .borrow()
                .folders
                .get(parent.uri().as_str())?
                .positions
                .get(uri.as_str())
                .copied()
        }
    }

    fn log_move(&self, from: &gio::File, to: &gio::File) {
        let action = if from.parent() == to.parent() {
            tr("Renamed from")
        } else {
            tr("Moved from")
        };
        self.log_action(format!("{} · {}", action, from.parse_name()), to, None);
        if from.parent() == to.parent()
            && from
                .parent()
                .is_some_and(|parent| parent.equal(&self.current()))
        {
            let mut layout = self.layout.borrow_mut();
            if layout.pins.remove(from.uri().as_str()) {
                layout.pins.insert(to.uri().to_string());
            }
            for member in layout.stacks.iter_mut().flatten() {
                if member == from.uri().as_str() {
                    *member = to.uri().to_string();
                }
            }
        }
        let tag = self.data.borrow_mut().tags.remove(from.uri().as_str());
        if let Some(tag) = tag {
            self.data
                .borrow_mut()
                .tags
                .insert(to.uri().to_string(), tag);
        }
    }

    pub(super) fn record_rename(&self, from: gio::File, to: gio::File, position: Option<Point>) {
        if from.equal(&to) {
            return;
        }
        self.log_move(&from, &to);
        self.apply_position(&from, None);
        self.apply_position(&to, position);
        self.update_cut_location(&from, &to);
        if position.is_some() {
            let mut selected = self.canvas.selected.borrow_mut();
            if selected.remove(from.uri().as_str()) {
                selected.insert(to.uri().to_string());
            }
        } else if to
            .parent()
            .is_some_and(|parent| parent.equal(&self.current()))
        {
            self.pending_reveal.replace(Some(to.uri().to_string()));
        }
        self.operations.undo.borrow_mut().push(vec![Change {
            movement: Move { from, to },
            from_position: position,
            to_position: position,
            visual: None,
        }]);
        self.schedule_save();
    }

    fn apply_position(&self, file: &gio::File, position: Option<Point>) {
        let Some(parent) = file.parent() else {
            return;
        };
        let update = |layout: &mut crate::storage::Layout| {
            if let Some(position) = position {
                layout.positions.insert(file.uri().to_string(), position);
            } else {
                layout.positions.remove(file.uri().as_str());
            }
        };
        if parent.equal(&self.current()) {
            update(&mut self.layout.borrow_mut());
        } else {
            update(
                self.data
                    .borrow_mut()
                    .folders
                    .entry(parent.uri().to_string())
                    .or_default(),
            );
        }
    }

    pub(super) fn operation_error(&self, error: &glib::Error) {
        if error.matches(gio::IOErrorEnum::Cancelled) {
            return;
        }
        if error.matches(gio::IOErrorEnum::Exists) {
            self.toast(&tr(
                "A file with that name already exists. The item was skipped.",
            ));
        } else {
            self.toast(&error.to_string());
        }
    }

    async fn empty_trash(&self, cancel: &gio::Cancellable) {
        let trash = gio::File::for_uri("trash:///");
        match crate::files::read_folder(&trash).await {
            Ok(entries) => {
                let total = entries.len();
                for (index, entry) in entries.into_iter().enumerate() {
                    if cancel.is_cancelled() {
                        break;
                    }
                    self.progress.set_fraction(index as f64 / total as f64);
                    if let Err(error) = delete_tree(entry.file, cancel.clone()).await {
                        self.operation_error(&error);
                    }
                }
            }
            Err(error) => self.operation_error(&error),
        }
    }
}

pub(super) fn delete_tree(
    file: gio::File,
    cancel: gio::Cancellable,
) -> std::pin::Pin<Box<dyn Future<Output = Result<(), glib::Error>>>> {
    Box::pin(async move {
        let info = file
            .query_info_future(
                "standard::type",
                gio::FileQueryInfoFlags::NOFOLLOW_SYMLINKS,
                glib::Priority::DEFAULT,
            )
            .await?;
        if info.file_type() == gio::FileType::Directory {
            let entries = crate::files::read_folder(&file).await?;
            for entry in entries {
                delete_tree(entry.file, cancel.clone()).await?;
            }
        }
        let (tx, rx) = futures_channel::oneshot::channel();
        file.delete_async(glib::Priority::DEFAULT, Some(&cancel), move |result| {
            let _ = tx.send(result);
        });
        rx.await.unwrap_or_else(|_| {
            Err(glib::Error::new(
                gio::IOErrorEnum::Failed,
                "Delete did not complete",
            ))
        })
    })
}

#[cfg(test)]
mod integration;
