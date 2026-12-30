use super::{
    Window, archive,
    compression::Media,
    conversion::{self, Format},
    kde_connect::Device,
    notes::NoteRequest,
    operations::Job,
};
use crate::{files::Entry, storage::Point};
use adw::prelude::*;
use gettextrs::gettext as tr;
use gtk::{gdk, gio, glib};

enum Command {
    New(bool),
    NewNote(Point),
    EditNote(String),
    DeleteNote(String),
    Stack(Vec<gio::File>),
    Pin(Vec<gio::File>, bool),
    Zone(Point, Point, Option<usize>),
    DeleteZone(usize),
    Tag(Vec<gio::File>, Option<u8>),
    Pocket(Vec<gio::File>),
    Paste,
    Terminal,
    Properties(gio::File),
    Open(Entry),
    Run(gio::File),
    OpenInNewWindow(Entry),
    OpenInNewTab(gio::File),
    Place(PlaceTarget, PlaceAction),
    RemoveBookmark(gio::File),
    OpenWith(gio::File),
    Clipboard(Vec<gio::File>, bool),
    Trash(Vec<gio::File>),
    EmptyTrash,
    Rename(gio::File),
    BatchRename(Vec<gio::File>),
    Restore(Entry),
    Submenu(Vec<(String, Command)>),
    Share(Device, Vec<gio::File>),
    Convert(gio::File, Format),
    Compress(Entry, Media),
    CreateArchive(Vec<gio::File>),
    Extract {
        file: gio::File,
        canvas: bool,
        choose_folder: bool,
    },
}

impl Command {
    fn activate(&self, state: &Window) {
        match self {
            Self::New(folder) => state.new_item(*folder),
            Self::NewNote(position) => state.note_dialog(NoteRequest::Create(*position)),
            Self::EditNote(id) => state.note_dialog(NoteRequest::Edit(id.clone())),
            Self::DeleteNote(id) => state.delete_note(id),
            Self::Stack(files) => state.stack_files(files),
            Self::Pin(files, pin) => state.pin(files, *pin),
            Self::Zone(point, size, index) => state.edit_zone(*point, *size, *index),
            Self::DeleteZone(i) => {
                if *i < state.layout.borrow().zones.len() {
                    state.layout.borrow_mut().zones.remove(*i);
                    state.draw_canvas();
                    state.schedule_save();
                }
            }
            Self::Tag(files, color) => state.set_tag(files, *color),
            Self::Pocket(files) => state.collect_files(files),
            Self::Paste => state.paste_files(),
            Self::Terminal => state.open_terminal(),
            Self::Properties(file) => state.show_properties(file.clone()),
            Self::Open(entry) => state.open_entry(entry),
            Self::Run(file) => state.run_program(file.clone()),
            Self::OpenInNewWindow(entry) => state.open_entry_in_new_window(entry),
            Self::OpenInNewTab(file) => state.open_in_new_tab(file.clone()),
            Self::Place(target, action) => match target {
                PlaceTarget::Location { file, .. } => {
                    state.perform_place_action(file.clone(), *action)
                }
                PlaceTarget::Volume(volume) => state.open_volume(volume.clone(), *action),
                PlaceTarget::Device(device) => state.open_kde_device(device.clone(), *action),
            },
            Self::RemoveBookmark(file) => state.modify_bookmark(file.clone(), true),
            Self::OpenWith(file) => state.launch_file(file, true),
            Self::Clipboard(files, cut) => state.put_on_clipboard(files.clone(), *cut),
            Self::Trash(files) => state.enqueue(Job::Trash(files.clone())),
            Self::EmptyTrash => state.confirm_empty_trash(),
            Self::Rename(file) => state.rename_item(file.clone()),
            Self::BatchRename(files) => state.batch_rename_dialog(files.clone()),
            Self::Restore(entry) => state.restore(entry),
            Self::Convert(file, format) => state.enqueue(Job::Convert(file.clone(), *format)),
            Self::Compress(entry, media) => state.compression_dialog(entry, *media),
            Self::CreateArchive(files) => state.create_archive_dialog(files.clone()),
            Self::Extract {
                file,
                canvas,
                choose_folder,
            } => state.extract_archive(file.clone(), *canvas, *choose_folder),
            Self::Share(device, files) => state.share_with_kde(device.clone(), files.clone()),
            Self::Submenu(..) => unreachable!("a submenu opens another menu page"),
        }
    }
}

#[derive(Clone, Copy)]
pub(super) enum PlaceAction {
    Open,
    NewWindow,
    Properties,
}

#[derive(Clone)]
pub(super) enum PlaceTarget {
    Location { file: gio::File, bookmarked: bool },
    Volume(gio::Volume),
    Device(Device),
}

impl Window {
    pub(super) fn perform_place_action(&self, file: gio::File, action: PlaceAction) {
        match action {
            PlaceAction::Open => self.navigate(file),
            PlaceAction::NewWindow => self.open_in_new_window(file),
            PlaceAction::Properties => self.show_properties(file),
        }
    }

    pub(super) fn setup_location_menu(
        &self,
        widget: &impl IsA<gtk::Widget>,
        file: gio::File,
        bookmarked: bool,
    ) {
        self.setup_place_menu(widget, PlaceTarget::Location { file, bookmarked });
    }

    pub(super) fn setup_place_menu(&self, widget: &impl IsA<gtk::Widget>, target: PlaceTarget) {
        let click = gtk::GestureClick::new();
        click.set_button(3);
        let weak = self.weak.clone();
        click.connect_pressed(move |gesture, _, x, y| {
            if let (Some(state), Some(widget)) = (weak.upgrade(), gesture.widget()) {
                gesture.set_state(gtk::EventSequenceState::Claimed);
                let mut sections = vec![vec![
                    (
                        tr("Open"),
                        Command::Place(target.clone(), PlaceAction::Open),
                    ),
                    (
                        tr("Open in New Window"),
                        Command::Place(target.clone(), PlaceAction::NewWindow),
                    ),
                    (
                        tr("Properties"),
                        Command::Place(target.clone(), PlaceAction::Properties),
                    ),
                ]];
                if let PlaceTarget::Location { file, bookmarked } = &target {
                    if file.has_uri_scheme("trash") {
                        sections.push(vec![(tr("Empty Trash…"), Command::EmptyTrash)]);
                    } else if *bookmarked {
                        sections.push(vec![(
                            tr("Remove Bookmark"),
                            Command::RemoveBookmark(file.clone()),
                        )]);
                    }
                }
                state.show_commands(&widget, x, y, sections);
            }
        });
        widget.add_controller(click);
    }

    pub(super) fn file_row_menu(
        row: &impl IsA<gtk::Widget>,
        item: &gtk::ListItem,
        state: std::rc::Weak<Window>,
    ) {
        let item = item.downgrade();
        let click = gtk::GestureClick::new();
        click.set_button(3);
        click.connect_pressed(move |click, _, x, y| {
            if let (Some(state), Some(item), Some(widget)) =
                (state.upgrade(), item.upgrade(), click.widget())
                && let Some(entry) = item.item().and_downcast::<glib::BoxedAnyObject>()
            {
                click.set_state(gtk::EventSequenceState::Claimed);
                state.file_menu(&widget, &entry.borrow::<Entry>(), x, y, false);
            }
        });
        row.add_controller(click);
    }

    pub(super) fn setup_empty_menu(&self) {
        let click = gtk::GestureClick::new();
        click.set_button(3);
        let weak = self.weak.clone();
        click.connect_pressed(move |gesture, _, x, y| {
            let (Some(state), Some(widget)) = (weak.upgrade(), gesture.widget()) else {
                return;
            };
            if state.search.scope.get().is_some() {
                return;
            }
            let mut picked = widget.pick(x, y, gtk::PickFlags::DEFAULT);
            while let Some(child) = picked {
                if child.has_css_class("file-row") || child.has_css_class("file-tile") {
                    return;
                }
                if child == widget {
                    break;
                }
                picked = child.parent();
            }
            state.empty_menu(&widget, x, y, None);
        });
        self.panel.add_controller(click);
    }

    pub(super) fn file_menu(
        &self,
        widget: &gtk::Widget,
        entry: &Entry,
        x: f64,
        y: f64,
        canvas: bool,
    ) {
        let file = entry.file.clone();
        let archived = self.archive_contains(&file);
        let trashed = file.has_uri_scheme("trash");
        let mut sections = Vec::new();
        if trashed {
            sections.push(vec![(tr("Restore"), Command::Restore(entry.clone()))]);
        } else {
            let files = self.context_files(entry, canvas);
            let mut open = vec![(tr("Open"), Command::Open(entry.clone()))];
            if files.len() == 1 && self.can_run(entry) {
                open.insert(0, (tr("Run"), Command::Run(file.clone())));
            }
            if entry.is_folder() || archive::supported(entry) {
                open.push((
                    tr("Open in New Window"),
                    Command::OpenInNewWindow(entry.clone()),
                ));
            }
            if entry.is_folder() {
                open.push((tr("Open in New Tab"), Command::OpenInNewTab(file.clone())));
            }
            if !entry.is_folder() {
                open.push((tr("Open With…"), Command::OpenWith(file.clone())));
            }
            if archive::supported(entry) {
                open.extend(
                    [(tr("Extract Here"), false), (tr("Extract To…"), true)]
                        .into_iter()
                        .filter(|(_, choose_folder)| !archived || *choose_folder)
                        .map(|(label, choose_folder)| {
                            (
                                label,
                                Command::Extract {
                                    file: file.clone(),
                                    canvas,
                                    choose_folder,
                                },
                            )
                        }),
                );
            }
            let formats = if archived {
                Vec::new()
            } else {
                conversion::formats(entry)
            };
            if !formats.is_empty() {
                open.push((
                    tr("Convert To…"),
                    Command::Submenu(
                        formats
                            .into_iter()
                            .map(|format| (format.label(), Command::Convert(file.clone(), format)))
                            .collect(),
                    ),
                ));
            }
            if !archived && let Some(media) = Media::for_entry(entry) {
                open.push((
                    tr("Compress to Size…"),
                    Command::Compress(entry.clone(), media),
                ));
            }
            if files.iter().all(|file| {
                file.is_native()
                    && file.parent().is_some()
                    && !self.archive_contains(file)
                    && !self.uses_remote_storage(file)
            }) {
                open.push((tr("Compress…"), Command::CreateArchive(files.clone())));
            }
            if !archived
                && entry.info.file_type() == gio::FileType::Regular
                && files.iter().all(gio::File::is_native)
            {
                let devices = self.kde_share_devices();
                if !devices.is_empty() {
                    open.push((
                        tr("Send to Device…"),
                        Command::Submenu(
                            devices
                                .into_iter()
                                .map(|device| {
                                    (device.name.clone(), Command::Share(device, files.clone()))
                                })
                                .collect(),
                        ),
                    ));
                }
            }
            sections.push(open);
            let mut actions = vec![(tr("Copy"), Command::Clipboard(files.clone(), false))];
            if !archived {
                if canvas {
                    let layout = self.layout.borrow();
                    let pinned = layout.pins.contains(file.uri().as_str());
                    if !layout
                        .stacks
                        .iter()
                        .any(|g| g.iter().any(|s| s == file.uri().as_str()))
                    {
                        actions.push((
                            if pinned {
                                tr("Unpin")
                            } else {
                                tr("Pin in Place")
                            },
                            Command::Pin(files.clone(), !pinned),
                        ));
                        if files.len() > 1 && !pinned {
                            actions.push((tr("Stack Selected"), Command::Stack(files.clone())));
                        }
                    }
                }
                let mut tags: Vec<_> = super::organize::colors()
                    .into_iter()
                    .enumerate()
                    .map(|(i, label)| (label, Command::Tag(files.clone(), Some(i as u8))))
                    .collect();
                tags.push((tr("Remove Tag"), Command::Tag(files.clone(), None)));
                actions.push((tr("Color Tag"), Command::Submenu(tags)));
                if self.feature("pocket") {
                    actions.push((tr("Add to Pocket"), Command::Pocket(files.clone())));
                }
                if self.batch_rename_parent(&files).is_some() {
                    actions.push((tr("Rename Selected…"), Command::BatchRename(files.clone())));
                }
                actions.insert(0, (tr("Cut"), Command::Clipboard(files, true)));
                actions.push((tr("Rename…"), Command::Rename(file.clone())));
            }
            sections.push(actions);
        }
        let mut last = vec![(tr("Properties"), Command::Properties(file.clone()))];
        if !trashed && !archived {
            last.push((
                tr("Move to Trash"),
                Command::Trash(self.context_files(entry, canvas)),
            ));
        }
        sections.push(last);
        self.show_commands(widget, x, y, sections);
    }

    pub(super) fn empty_menu(&self, widget: &gtk::Widget, x: f64, y: f64, canvas: Option<Point>) {
        let folder = self.current();
        let mut sections = Vec::new();
        let writable = !self.in_trash() && !self.in_archive();
        let mut create = Vec::new();
        if writable {
            create.extend([
                (tr("New File…"), Command::New(false)),
                (tr("New Folder…"), Command::New(true)),
            ]);
        }
        if let Some(position) = canvas {
            if let Some((i, zone)) =
                self.layout
                    .borrow()
                    .zones
                    .iter()
                    .enumerate()
                    .rev()
                    .find(|(_, z)| {
                        let p = position.minus(z.start);
                        p.x >= 0. && p.y >= 0. && p.x <= z.size.x && p.y <= z.size.y
                    })
            {
                create.push((
                    tr("Edit Zone…"),
                    Command::Zone(zone.start, zone.size, Some(i)),
                ));
                create.push((tr("Remove Zone"), Command::DeleteZone(i)));
            } else {
                create.push((
                    tr("New Color Zone…"),
                    Command::Zone(position, Point::new(350., 240.), None),
                ));
            }
            create.push((tr("New Note…"), Command::NewNote(position)));
        }
        if !create.is_empty() {
            sections.push(create);
        }
        if writable {
            let mut actions = Vec::new();
            if folder.is_native() {
                actions.push((tr("Open in Terminal"), Command::Terminal));
            }
            if self.can_paste_files() {
                actions.push((tr("Paste"), Command::Paste));
            }
            if !actions.is_empty() {
                sections.push(actions);
            }
        }
        sections.push(vec![
            (tr("Open in New Tab"), Command::OpenInNewTab(folder.clone())),
            (
                tr("Open in New Window"),
                Command::Place(
                    PlaceTarget::Location {
                        file: folder.clone(),
                        bookmarked: false,
                    },
                    PlaceAction::NewWindow,
                ),
            ),
            (tr("Properties"), Command::Properties(folder)),
        ]);
        self.show_commands(widget, x, y, sections);
    }

    pub(super) fn note_menu(&self, widget: &gtk::Widget, x: f64, y: f64, id: String) {
        self.show_commands(
            widget,
            x,
            y,
            vec![vec![
                (tr("Edit Note…"), Command::EditNote(id.clone())),
                (tr("Delete Note"), Command::DeleteNote(id)),
            ]],
        );
    }

    fn show_commands(
        &self,
        widget: &gtk::Widget,
        x: f64,
        y: f64,
        sections: Vec<Vec<(String, Command)>>,
    ) {
        let content = gtk::Box::new(gtk::Orientation::Vertical, 2);
        content.add_css_class("file-context-menu");
        let pages = gtk::Stack::builder()
            .transition_type(gtk::StackTransitionType::SlideLeftRight)
            .transition_duration(140)
            .vhomogeneous(false)
            .interpolate_size(true)
            .build();
        let commands = self.scroller(&content);
        commands.set_propagate_natural_width(true);
        commands.set_propagate_natural_height(true);
        commands.set_max_content_height(520);
        pages.add_named(&commands, Some("commands"));
        let popover = gtk::Popover::builder()
            .has_arrow(false)
            .child(&pages)
            .build();
        popover.set_parent(widget);
        popover.set_pointing_to(Some(&gdk::Rectangle::new(x as i32, y as i32, 1, 1)));
        for (index, commands) in sections.into_iter().enumerate() {
            if index > 0 {
                content.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
            }
            for (label, command) in commands {
                let button = context_button(&label);
                if let Command::Submenu(choices) = command {
                    let options = gtk::Box::new(gtk::Orientation::Vertical, 2);
                    let back = context_button(&tr("Back"));
                    options.append(&back);
                    options.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
                    let choices_list = gtk::Box::new(gtk::Orientation::Vertical, 2);
                    let scroll = self.scroller(&choices_list);
                    scroll.set_max_content_height(320);
                    scroll.set_propagate_natural_height(true);
                    options.append(&scroll);
                    for (label, command) in choices {
                        let choice = context_button(&label);
                        self.connect_command(&choice, &popover, command);
                        choices_list.append(&choice);
                    }
                    pages.add_child(&options);
                    let stack = pages.downgrade();
                    let target = options.downgrade();
                    let first = choices_list.first_child().map(|button| button.downgrade());
                    button.connect_clicked(move |_| {
                        if let (Some(stack), Some(target)) = (stack.upgrade(), target.upgrade()) {
                            stack.set_visible_child(&target);
                            if let Some(first) = first.as_ref().and_then(glib::WeakRef::upgrade) {
                                first.grab_focus();
                            }
                        }
                    });
                    let stack = pages.downgrade();
                    let opener = button.downgrade();
                    back.connect_clicked(move |_| {
                        if let Some(stack) = stack.upgrade() {
                            stack.set_visible_child_name("commands");
                            if let Some(opener) = opener.upgrade() {
                                opener.grab_focus();
                            }
                        }
                    });
                } else {
                    self.connect_command(&button, &popover, command);
                }
                content.append(&button);
            }
        }
        popover.connect_closed(|popover| popover.unparent());
        popover.popup();
    }

    fn connect_command(&self, button: &gtk::Button, popover: &gtk::Popover, command: Command) {
        let weak = self.weak.clone();
        let popover = popover.downgrade();
        button.connect_clicked(move |_| {
            if let Some(popover) = popover.upgrade() {
                popover.popdown();
            }
            if let Some(state) = weak.upgrade() {
                command.activate(&state);
            }
        });
    }

    pub(super) fn open_terminal(&self) {
        if self.in_archive() {
            return;
        }
        let Some(directory) = self.current().path() else {
            return;
        };
        let candidates = [
            "xdg-terminal-exec",
            "kitty",
            "foot",
            "alacritty",
            "kgx",
            "gnome-terminal",
            "konsole",
            "xfce4-terminal",
            "xterm",
        ];
        let Some(terminal) = candidates.into_iter().find_map(glib::find_program_in_path) else {
            self.toast(&tr("No terminal emulator was found."));
            return;
        };
        let launcher = gio::SubprocessLauncher::new(gio::SubprocessFlags::NONE);
        launcher.set_cwd(&directory);
        let mut args = vec![terminal.as_os_str()];
        if terminal.ends_with("gnome-terminal") || terminal.ends_with("xfce4-terminal") {
            args.extend([
                std::ffi::OsStr::new("--working-directory"),
                directory.as_os_str(),
            ]);
        }
        if let Err(error) = launcher.spawn(&args) {
            self.toast(&error.to_string());
        }
    }
}

fn context_button(label: &str) -> gtk::Button {
    gtk::Button::builder()
        .css_classes(["flat", "file-context-action"])
        .child(&gtk::Label::builder().label(label).xalign(0.0).build())
        .build()
}
