mod archive;
mod bubble;
mod canvas;
mod clipboard;
mod context;
mod conversion;
mod copy_files;
mod hero;
mod kde_connect;
mod motion;
mod name_dialog;
mod notes;
mod operations;
mod path_entry;
mod places;
mod preview;
mod properties;
mod search;
mod shortcuts;
mod view_motion;
mod views;

use crate::{
    files::{self, Entry},
    storage::{self, Data, Layout, Point},
};
use adw::prelude::*;
use canvas::Canvas;
use gettextrs::gettext as tr;
use gtk::{gdk, gio, glib};
use std::{
    cell::{Cell, OnceCell, RefCell},
    rc::{Rc, Weak},
    time::Duration,
};
use views::{entry_at, factory, scroller, status};

struct History {
    folders: Vec<gio::File>,
    index: usize,
}

#[derive(Default)]
pub struct Session {
    data: OnceCell<Rc<RefCell<Data>>>,
    archives: Rc<RefCell<Vec<archive::Archive>>>,
}

pub struct Window {
    window: glib::WeakRef<adw::ApplicationWindow>,
    weak: Weak<Self>,
    history: RefCell<History>,
    entries: RefCell<Vec<Entry>>,
    monitor: RefCell<Option<gio::FileMonitor>>,
    reload_timer: RefCell<Option<glib::SourceId>>,
    reload_pending: Cell<bool>,
    loader: RefCell<Option<glib::JoinHandle<()>>>,
    store: gio::ListStore,
    selection: gtk::MultiSelection,
    file_clipboard: clipboard::FileClipboard,
    sidebar: gtk::Box,
    breadcrumb: gtk::Box,
    path_editor: path_entry::PathEditor,
    panel: gtk::Stack,
    file_views: gtk::Stack,
    view_motion: RefCell<Option<view_motion::Transition>>,
    grid_layout: RefCell<Option<view_motion::GridLayout>>,
    flight_surface: view_motion::FlightSurface,
    folder_origin: Cell<Option<Point>>,
    error: adw::StatusPage,
    back: gtk::Button,
    forward: gtk::Button,
    view_button: gtk::Button,
    toasts: adw::ToastOverlay,
    show_hidden: Cell<bool>,
    canvas: Canvas,
    canvas_button: gtk::Button,
    body: gtk::Overlay,
    panes: gtk::Paned,
    pane_width: Cell<i32>,
    pane_motion: RefCell<Option<adw::SpringAnimation>>,
    drop_presence: motion::Presence,
    progress_presence: motion::Presence,
    hint_presence: motion::Presence,
    hero_layer: gtk::Fixed,
    list_icons: motion::IconMap,
    grid_icons: motion::IconMap,
    layout: RefCell<Layout>,
    data: Rc<RefCell<Data>>,
    archives: Rc<RefCell<Vec<archive::Archive>>>,
    archive_notice: adw::Banner,
    save_timer: RefCell<Option<glib::SourceId>>,
    operations: operations::Operations,
    progress: gtk::ProgressBar,
    bubble: RefCell<Option<bubble::Bubble>>,
    drag_hint: gtk::Label,
    search: search::Search,
    global_search_button: gtk::Button,
    local_search_button: gtk::Button,
    pending_reveal: RefCell<Option<String>>,
    pending_selection: RefCell<Vec<gio::File>>,
    menu: gtk::MenuButton,
    bookmarks: gtk::Box,
    place_buttons: RefCell<Vec<(gio::File, glib::WeakRef<gtk::Button>)>>,
    devices: gtk::Box,
    kde_connect: kde_connect::Integration,
    volume_monitor: gio::VolumeMonitor,
    bookmarks_monitor: Option<gio::FileMonitor>,
    bookmarks_loader: RefCell<Option<glib::JoinHandle<()>>>,
}

pub fn icon_button(icon: &str, tooltip: &str) -> gtk::Button {
    gtk::Button::builder()
        .icon_name(icon)
        .tooltip_text(tooltip)
        .build()
}

impl Window {
    pub fn open_at(app: &adw::Application, session: &Session, folder: gio::File) -> Rc<Self> {
        let mut load_error = None;
        let data = session.data.get_or_init(|| {
            let css = gtk::CssProvider::new();
            css.load_from_string(include_str!("style.css"));
            gtk::style_context_add_provider_for_display(
                &gdk::Display::default().unwrap(),
                &css,
                gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
            );
            let data = Data::load_state().unwrap_or_else(|error| {
                load_error = Some(error);
                Data::default()
            });
            Rc::new(RefCell::new(data))
        });
        let window = adw::ApplicationWindow::builder()
            .application(app)
            .title(tr("Refiled"))
            .icon_name(crate::APP_ID)
            .default_width(1140)
            .default_height(740)
            .build();
        let sidebar = gtk::Box::new(gtk::Orientation::Vertical, 4);
        sidebar.add_css_class("navigation-sidebar");
        sidebar.set_width_request(202);
        let sidebar_shell = gtk::Box::new(gtk::Orientation::Vertical, 0);
        sidebar_shell.add_css_class("sidebar");
        sidebar_shell.set_hexpand(false);
        let sidebar_header = adw::HeaderBar::builder()
            .show_start_title_buttons(false)
            .show_end_title_buttons(false)
            .title_widget(
                &gtk::Label::builder()
                    .label(tr("Refiled"))
                    .css_classes(["heading"])
                    .build(),
            )
            .build();
        let global_search_button = icon_button("system-search-symbolic", &tr("Search this device"));
        sidebar_header.pack_start(&global_search_button);
        let menu = gtk::MenuButton::builder()
            .icon_name("open-menu-symbolic")
            .tooltip_text(tr("Main menu"))
            .build();
        sidebar_header.pack_end(&menu);
        sidebar_shell.append(&sidebar_header);
        let places = scroller(&sidebar);
        places.set_hexpand(false);
        sidebar_shell.append(&places);

        let back = icon_button("go-previous-symbolic", &tr("Back"));
        let forward = icon_button("go-next-symbolic", &tr("Forward"));
        let nav = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        back.add_css_class("flat");
        forward.add_css_class("flat");
        nav.append(&back);
        nav.append(&forward);
        let breadcrumb = gtk::Box::new(gtk::Orientation::Horizontal, 2);
        breadcrumb.add_css_class("breadcrumbs");
        breadcrumb.set_hexpand(true);
        breadcrumb.set_valign(gtk::Align::Center);
        let view_button = icon_button("view-grid-symbolic", &tr("Switch to grid view"));
        let canvas_button = icon_button("view-dual-symbolic", &tr("Open canvas"));
        let local_search_button = icon_button(
            "folder-saved-search-symbolic",
            &tr("Search this folder and subfolders"),
        );
        let controls = gtk::WindowControls::new(gtk::PackType::End);
        controls.set_decoration_layout(Some(":minimize,close"));
        let toolbar = gtk::Box::new(gtk::Orientation::Horizontal, 7);
        toolbar.set_hexpand(true);
        toolbar.append(&nav);
        let path_editor = path_entry::PathEditor::new(&breadcrumb);
        toolbar.append(&path_editor.stack);
        toolbar.append(&local_search_button);
        toolbar.append(&canvas_button);
        toolbar.append(&view_button);
        toolbar.append(&controls);
        let header = adw::HeaderBar::builder()
            .show_start_title_buttons(false)
            .show_end_title_buttons(false)
            .title_widget(&toolbar)
            .build();

        let panel = gtk::Stack::new();
        panel.set_hexpand(true);
        panel.set_vexpand(true);
        panel.set_width_request(220);
        panel.set_transition_type(gtk::StackTransitionType::Crossfade);
        panel.set_transition_duration(165);
        let file_views = gtk::Stack::new();
        let error = status("", "dialog-error-symbolic");
        panel.add_named(&file_views, Some("files"));
        panel.add_named(&error, Some("error"));
        panel.add_named(
            &status(&tr("Folder is empty"), "folder-symbolic"),
            Some("empty"),
        );
        panel.add_named(
            &status(&tr("No unplaced items"), "view-dual-symbolic"),
            Some("placed"),
        );
        let spinner = gtk::Spinner::builder()
            .spinning(true)
            .halign(gtk::Align::Center)
            .valign(gtk::Align::Center)
            .build();
        panel.add_named(&spinner, Some("loading"));

        let content = gtk::Box::new(gtk::Orientation::Vertical, 0);
        content.set_hexpand(true);
        content.append(&header);
        let search = search::Search::new();
        let archive_notice = adw::Banner::new(&tr("Archive preview. Copy files out to edit them."));
        content.append(&archive_notice);
        content.append(&search.revealer);
        let canvas = Canvas::new();
        let panes = gtk::Paned::new(gtk::Orientation::Horizontal);
        panes.set_wide_handle(true);
        panes.set_resize_start_child(true);
        panes.set_shrink_start_child(false);
        panes.set_shrink_end_child(false);
        panes.set_resize_end_child(false);
        panes.set_position(640);
        panes.set_start_child(Some(&canvas.root));
        panes.set_end_child(Some(&panel));
        let body = gtk::Overlay::new();
        body.set_child(Some(&panes));
        body.set_hexpand(true);
        body.set_vexpand(true);
        let drop_edge = gtk::Box::new(gtk::Orientation::Vertical, 0);
        drop_edge.add_css_class("canvas-drop-edge");
        drop_edge.set_width_request(30);
        drop_edge.set_halign(gtk::Align::Start);
        drop_edge.set_can_target(false);
        drop_edge.set_visible(false);
        body.add_overlay(&drop_edge);
        let operation_ui = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        operation_ui.add_css_class("operation-progress");
        operation_ui.set_halign(gtk::Align::Center);
        operation_ui.set_valign(gtk::Align::End);
        operation_ui.set_margin_bottom(12);
        operation_ui.set_visible(false);
        let progress = gtk::ProgressBar::builder()
            .show_text(true)
            .width_request(240)
            .build();
        let cancel_button = gtk::Button::with_label(&tr("Cancel"));
        operation_ui.append(&progress);
        operation_ui.append(&cancel_button);
        body.add_overlay(&operation_ui);
        let drag_hint = gtk::Label::builder()
            .halign(gtk::Align::Center)
            .valign(gtk::Align::Start)
            .margin_top(12)
            .visible(false)
            .css_classes(["operation-progress"])
            .build();
        drag_hint.set_can_target(false);
        body.add_overlay(&drag_hint);
        let hero_layer = motion::layer(&body);
        let flight_surface = view_motion::FlightSurface::attach(&body);
        content.append(&body);
        let layout = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        layout.append(&sidebar_shell);
        layout.append(&gtk::Separator::new(gtk::Orientation::Vertical));
        layout.append(&content);
        let toasts = adw::ToastOverlay::new();
        toasts.set_child(Some(&layout));
        window.set_content(Some(&toasts));

        let store = gio::ListStore::new::<glib::BoxedAnyObject>();
        let state = Rc::new_cyclic(|weak| Self {
            window: window.downgrade(),
            weak: weak.clone(),
            history: RefCell::new(History {
                folders: vec![folder],
                index: 0,
            }),
            entries: RefCell::new(Vec::new()),
            monitor: RefCell::new(None),
            reload_timer: RefCell::new(None),
            reload_pending: Cell::new(false),
            loader: RefCell::new(None),
            selection: gtk::MultiSelection::new(Some(store.clone())),
            file_clipboard: clipboard::FileClipboard::default(),
            store,
            sidebar,
            breadcrumb,
            path_editor,
            panel,
            file_views,
            view_motion: RefCell::new(None),
            grid_layout: RefCell::new(None),
            flight_surface,
            folder_origin: Cell::new(None),
            error,
            back,
            forward,
            view_button,
            toasts,
            show_hidden: Cell::new(data.borrow().show_hidden),
            canvas,
            canvas_button,
            body,
            panes,
            pane_width: Cell::new(640),
            pane_motion: RefCell::new(None),
            drop_presence: motion::Presence::decoration(&drop_edge),
            progress_presence: motion::Presence::new(&operation_ui),
            hint_presence: motion::Presence::decoration(&drag_hint),
            hero_layer,
            list_icons: motion::IconMap::default(),
            grid_icons: motion::IconMap::default(),
            layout: RefCell::new(Layout::default()),
            data: data.clone(),
            archives: session.archives.clone(),
            archive_notice,
            save_timer: RefCell::new(None),
            operations: operations::Operations::default(),
            progress,
            bubble: RefCell::new(None),
            drag_hint,
            search,
            global_search_button,
            local_search_button,
            pending_reveal: RefCell::new(None),
            pending_selection: RefCell::new(Vec::new()),
            menu,
            bookmarks: gtk::Box::new(gtk::Orientation::Vertical, 2),
            devices: gtk::Box::new(gtk::Orientation::Vertical, 2),
            kde_connect: kde_connect::Integration::new(),
            volume_monitor: gio::VolumeMonitor::get(),
            bookmarks_monitor: places::bookmark_monitor(),
            bookmarks_loader: RefCell::new(None),
            place_buttons: RefCell::new(Vec::new()),
        });
        window.connect_close_request({
            let state = state.clone();
            move |_| {
                if state.operations.cancel.borrow().is_some() {
                    state.toast(&tr(
                        "Wait for the file operation to finish, or cancel it first.",
                    ));
                    return glib::Propagation::Stop;
                }
                state.close_search(false);
                state.close_path_editor();
                state.stop_file_motion();
                state.stop_flight();
                state.interrupt_camera();
                state.cancel_reload();
                state.flush_save();
                glib::Propagation::Proceed
            }
        });
        let weak = state.weak.clone();
        cancel_button.connect_clicked(move |_| {
            if let Some(state) = weak.upgrade()
                && let Some(cancel) = state.operations.cancel.borrow().as_ref()
            {
                cancel.cancel();
            }
        });
        let weak = state.weak.clone();
        let action = gio::SimpleAction::new("undo", None);
        action.connect_activate(move |_, _| {
            if let Some(state) = weak.upgrade() {
                state.enqueue(operations::Job::Undo);
            }
        });
        window.add_action(&action);
        let location = gio::SimpleAction::new("open-location", Some(glib::VariantTy::STRING));
        let weak = state.weak.clone();
        location.connect_activate(move |_, value| {
            if let Some(state) = weak.upgrade()
                && let Some(uri) = value.and_then(glib::Variant::str)
            {
                state.navigate(gio::File::for_uri(uri));
            }
        });
        window.add_action(&location);
        let select = gio::SimpleAction::new("select-items", Some(glib::VariantTy::STRING_ARRAY));
        let weak = state.weak.clone();
        select.connect_activate(move |_, value| {
            if let Some(state) = weak.upgrade()
                && let Some(uris) = value.and_then(glib::Variant::get::<Vec<String>>)
            {
                state.select_items(uris.iter().map(|uri| gio::File::for_uri(uri)).collect());
            }
        });
        window.add_action(&select);
        state.setup_path_editor();
        state.setup_file_clipboard();
        state.setup_shortcuts();
        state.setup_empty_menu();
        state.setup();
        state.open_location();
        window.present();
        if let Some(error) = load_error {
            state.toast(&format!("{}: {error}", tr("Could not read saved settings")));
        }
        state
    }

    fn setup(&self) {
        let selection = self.selection.clone();
        let list = gtk::ListView::new(
            Some(selection.clone()),
            Some(factory(false, self.weak.clone())),
        );
        let grid = gtk::GridView::builder()
            .model(&selection)
            .factory(&factory(true, self.weak.clone()))
            .max_columns(16)
            .build();
        list.set_single_click_activate(false);
        grid.set_single_click_activate(false);
        let pointer = track_pointer_activation(&list);
        let weak = self.weak.clone();
        list.connect_activate(move |_, p| {
            if let Some(state) = weak.upgrade() {
                state.activate(p, pointer.get());
            }
        });
        let pointer = track_pointer_activation(&grid);
        let weak = self.weak.clone();
        grid.connect_activate(move |_, p| {
            if let Some(state) = weak.upgrade() {
                state.activate(p, pointer.get());
            }
        });
        self.watch_grid_layout(&grid);
        for (view, name) in [(scroller(&list), "list"), (scroller(&grid), "grid")] {
            self.interrupt_motion_on_input(&view);
            self.file_views.add_named(&view, Some(name));
        }
        self.view_button.connect_clicked({
            let weak = self.weak.clone();
            move |button| {
                if let Some(state) = weak.upgrade() {
                    let grid = state.file_views.visible_child_name().as_deref() != Some("grid");
                    state.switch_file_view(grid);
                    state.data.borrow_mut().grid = grid;
                    state.schedule_save();
                    button.set_icon_name(if grid {
                        "view-list-symbolic"
                    } else {
                        "view-grid-symbolic"
                    });
                    button.set_tooltip_text(Some(&if grid {
                        tr("Switch to list view")
                    } else {
                        tr("Switch to grid view")
                    }));
                }
            }
        });
        for (button, direction) in [(&self.back, -1isize), (&self.forward, 1)] {
            let weak = self.weak.clone();
            button.connect_clicked(move |_| {
                if let Some(state) = weak.upgrade() {
                    state.step(direction);
                }
            });
        }
        if self.data.borrow().grid {
            self.view_button.emit_clicked();
        }
        self.populate_sidebar();
        self.setup_canvas();
        self.setup_bubble();
        self.setup_search();
        self.setup_places();
    }

    fn populate_sidebar(&self) {
        self.add_place(
            &tr("Home"),
            "user-home-symbolic",
            gio::File::for_path(glib::home_dir()),
        );
        for (directory, label, icon) in [
            (
                glib::UserDirectory::Desktop,
                tr("Desktop"),
                "user-desktop-symbolic",
            ),
            (
                glib::UserDirectory::Documents,
                tr("Documents"),
                "folder-documents-symbolic",
            ),
            (
                glib::UserDirectory::Downloads,
                tr("Downloads"),
                "folder-download-symbolic",
            ),
            (
                glib::UserDirectory::Music,
                tr("Music"),
                "folder-music-symbolic",
            ),
            (
                glib::UserDirectory::Pictures,
                tr("Pictures"),
                "folder-pictures-symbolic",
            ),
            (
                glib::UserDirectory::Videos,
                tr("Videos"),
                "folder-videos-symbolic",
            ),
        ] {
            if let Some(path) =
                glib::user_special_dir(directory).filter(|path| path != &glib::home_dir())
            {
                self.add_place(&label, icon, gio::File::for_path(path));
            }
        }
        self.add_place(
            &tr("Trash"),
            "user-trash-symbolic",
            gio::File::for_uri("trash:///"),
        );
        self.add_place(
            &tr("File System"),
            "drive-harddisk-symbolic",
            gio::File::for_path("/"),
        );
    }

    fn add_place(&self, label: &str, icon: &str, file: gio::File) {
        self.sidebar.append(&self.place_button(label, icon, file));
    }

    fn current(&self) -> gio::File {
        let history = self.history.borrow();
        history.folders[history.index].clone()
    }

    fn navigate(&self, file: gio::File) {
        self.navigate_to(file, None);
    }

    fn navigate_to(&self, file: gio::File, origin: Option<Point>) {
        if self.current().equal(&file) {
            return;
        }
        self.stop_file_motion();
        self.folder_origin.set(origin);
        self.stop_flight();
        self.interrupt_camera();
        let mut history = self.history.borrow_mut();
        let next = history.index + 1;
        history.folders.truncate(next);
        history.folders.push(file);
        history.index = next;
        drop(history);
        self.open_location();
    }

    fn step(&self, direction: isize) {
        let next = {
            let history = self.history.borrow();
            history
                .index
                .checked_add_signed(direction)
                .filter(|index| *index < history.folders.len())
        };
        if let Some(index) = next {
            self.stop_file_motion();
            self.folder_origin.set(None);
            self.stop_flight();
            self.interrupt_camera();
            self.history.borrow_mut().index = index;
            self.open_location();
        }
    }

    fn open_location(&self) {
        self.pending_selection.borrow_mut().clear();
        self.grid_layout.take();
        self.close_path_editor();
        self.close_search(false);
        let folder = self.current();
        let archived = self.archive_contains(&folder);
        self.archive_notice.set_revealed(archived);
        self.canvas_button.set_visible(!archived);
        self.highlight_current_place(&folder);
        let history = self.history.borrow();
        self.back.set_sensitive(history.index > 0);
        self.forward
            .set_sensitive(history.index + 1 < history.folders.len());
        drop(history);
        self.canvas.selected.borrow_mut().clear();
        self.layout.replace(
            self.data
                .borrow()
                .folders
                .get(folder.uri().as_str())
                .cloned()
                .unwrap_or_default(),
        );
        self.refresh_canvas_visibility(false);
        self.close_bubble();
        self.draw_canvas();
        self.update_breadcrumb(&folder);
        self.cancel_reload();
        self.reload_pending.set(false);
        self.monitor.replace(
            folder
                .monitor_directory(gio::FileMonitorFlags::WATCH_MOVES, gio::Cancellable::NONE)
                .ok(),
        );
        if let Some(monitor) = self.monitor.borrow().as_ref() {
            let weak = self.weak.clone();
            monitor.connect_changed(move |_, file, other, event| {
                if let Some(state) = weak.upgrade() {
                    if event == gio::FileMonitorEvent::Renamed
                        && let Some(other) = other
                        && other
                            .parent()
                            .is_some_and(|parent| parent.equal(&state.current()))
                    {
                        let mut layout = state.layout.borrow_mut();
                        if let Some(position) = layout.positions.remove(file.uri().as_str()) {
                            layout.positions.insert(other.uri().to_string(), position);
                            drop(layout);
                            state.schedule_save();
                        }
                    }
                    if state.reload_timer.borrow().is_none() {
                        let weak = state.weak.clone();
                        state
                            .reload_timer
                            .replace(Some(glib::timeout_add_local_once(
                                Duration::from_millis(160),
                                move || {
                                    if let Some(state) = weak.upgrade() {
                                        state.reload_timer.take();
                                        state.load(false);
                                    }
                                },
                            )));
                    }
                }
            });
        }
        self.entries.borrow_mut().clear();
        self.canvas
            .bind(&self.layout.borrow(), &[], self.show_hidden.get());
        self.store.remove_all();
        self.load(true);
    }

    fn update_breadcrumb(&self, folder: &gio::File) {
        while let Some(child) = self.breadcrumb.first_child() {
            self.breadcrumb.remove(&child);
        }
        let mut path = Vec::new();
        let mut segment = Some(folder.clone());
        let home = gio::File::for_path(glib::home_dir());
        while let Some(file) = segment {
            segment = if file.equal(&home) {
                None
            } else {
                self.parent_location(&file)
            };
            path.push(file);
        }
        path.reverse();
        let current = path.len() - 1;
        let first_visible = current.saturating_sub(2);
        for (index, file) in path.iter().enumerate().skip(first_visible) {
            if index > first_visible {
                self.breadcrumb.append(
                    &gtk::Label::builder()
                        .label("/")
                        .css_classes(["path-divider", "dim-label"])
                        .build(),
                );
            }
            let label = gtk::Label::builder()
                .label(location_name(file, &home))
                .ellipsize(gtk::pango::EllipsizeMode::Middle)
                .max_width_chars(if index == current { 26 } else { 14 })
                .build();
            let part = gtk::Box::new(gtk::Orientation::Horizontal, 6);
            if file.equal(&home) {
                part.append(&gtk::Image::from_icon_name("user-home-symbolic"));
            }
            part.append(&label);
            let tooltip = file.parse_name();
            if index == current {
                part.add_css_class("path-current");
                part.add_css_class("heading");
                part.set_tooltip_text(Some(&tooltip));
                self.breadcrumb.append(&part);
            } else {
                let button = gtk::Button::builder()
                    .action_name("win.open-location")
                    .action_target(&file.uri().as_str().to_variant())
                    .child(&part)
                    .tooltip_text(tooltip)
                    .css_classes(["flat", "path-parent"])
                    .build();
                self.breadcrumb.append(&button);
            }
        }

        let spacer = gtk::Button::builder()
            .hexpand(true)
            .action_name("win.edit-path")
            .css_classes(["flat", "path-spacer"])
            .tooltip_text(tr("Edit path"))
            .build();
        self.breadcrumb.append(&spacer);
        let menu = gio::Menu::new();
        for file in &path[..current] {
            let item = gio::MenuItem::new(Some(&location_name(file, &home)), None);
            item.set_action_and_target_value(
                Some("win.open-location"),
                Some(&file.uri().as_str().to_variant()),
            );
            menu.append_item(&item);
        }
        let other = gtk::MenuButton::builder()
            .icon_name("view-more-symbolic")
            .tooltip_text(tr("Path options"))
            .menu_model(&menu)
            .css_classes(["flat", "path-menu"])
            .build();
        other.set_sensitive(current > 0);
        self.breadcrumb.append(&other);
    }

    fn cancel_reload(&self) {
        if let Some(timer) = self.reload_timer.take() {
            timer.remove();
        }
        if let Some(loader) = self.loader.take() {
            loader.abort();
        }
    }

    fn load(&self, loading: bool) {
        if self.loader.borrow().is_some() || (!loading && self.view_motion.borrow().is_some()) {
            self.reload_pending.set(true);
            return;
        }
        if loading {
            self.panel.set_visible_child_name("loading");
        }
        let folder = self.current();
        let weak = self.weak.clone();
        self.loader
            .replace(Some(glib::spawn_future_local(async move {
                let result = files::read_folder(&folder).await;
                if let Some(state) = weak.upgrade() {
                    state.loader.take();
                    if !loading && state.view_motion.borrow().is_some() {
                        state.reload_pending.set(true);
                        return;
                    }
                    match result {
                        Ok(entries) => {
                            let mut layout = state.layout.borrow_mut();
                            if !layout.positions.is_empty() {
                                let valid: std::collections::HashSet<_> =
                                    entries.iter().map(Entry::uri).collect();
                                let count = layout.positions.len();
                                layout
                                    .positions
                                    .retain(|uri, _| valid.contains(uri.as_str()));
                                let changed = count != layout.positions.len();
                                drop(layout);
                                if changed {
                                    state.schedule_save();
                                }
                            } else {
                                drop(layout);
                            }
                            let previous = state.entries.replace(entries);
                            if loading {
                                state.show_loaded_files(state.folder_origin.take());
                            } else {
                                state.show_refreshed_files(&previous);
                            }
                            if let Some(uri) = state.pending_reveal.take() {
                                state.reveal(&uri);
                            }
                            let selection = state.pending_selection.take();
                            if !selection.is_empty() {
                                state.reveal_selection(&selection);
                            }
                        }
                        Err(error) => {
                            if loading {
                                state.folder_origin.take();
                            }
                            state.error.set_title(&tr("Could not open folder"));
                            state.error.set_description(Some(&error.to_string()));
                            if state.search.scope.get().is_none() {
                                state.panel.set_visible_child_name("error");
                            }
                        }
                    }
                    if state.reload_pending.replace(false) {
                        state.load(false);
                    }
                }
            })));
    }

    fn update_files(&self) {
        self.stop_file_motion();
        let entries = self.entries.borrow();
        let layout = self.layout.borrow();
        self.canvas.bind(&layout, &entries, self.show_hidden.get());
        self.canvas.mark_cut(&self.file_clipboard);
        self.canvas.draw(&layout, &self.weak);
        let items: Vec<_> = entries
            .iter()
            .filter(|e| self.show_hidden.get() || !e.is_hidden())
            .filter(|e| !layout.open || !layout.positions.contains_key(e.uri().as_str()))
            .cloned()
            .map(glib::BoxedAnyObject::new)
            .collect();
        self.store.splice(0, self.store.n_items(), &items);
        if self.search.scope.get().is_none() {
            self.panel.set_visible_child_name(if items.is_empty() {
                if layout.open && !layout.positions.is_empty() {
                    "placed"
                } else {
                    "empty"
                }
            } else {
                "files"
            });
        }
    }

    fn schedule_save(&self) {
        if self.in_archive() {
            return;
        }
        self.data.borrow_mut().folders.insert(
            self.current().uri().to_string(),
            self.layout.borrow().clone(),
        );
        if let Some(timer) = self.save_timer.take() {
            timer.remove();
        }
        let weak = self.weak.clone();
        self.save_timer.replace(Some(glib::timeout_add_local_once(
            Duration::from_millis(250),
            move || {
                if let Some(state) = weak.upgrade() {
                    state.save_timer.take();
                    state.write_data();
                }
            },
        )));
    }

    fn flush_save(&self) {
        if let Some(timer) = self.save_timer.take() {
            timer.remove();
            self.write_data();
        }
    }

    fn write_data(&self) {
        if let Err(error) = self.data.borrow().save(&storage::data_path()) {
            self.toast(&format!("{}: {error}", tr("Could not save settings")));
        }
    }

    fn activate(&self, position: u32, double_click: bool) {
        if let Some(entry) = entry_at(&self.store, position) {
            if double_click {
                self.open_entry_from_double_click(&entry);
            } else {
                self.open_entry(&entry);
            }
        }
    }

    fn open_entry_from_double_click(&self, entry: &Entry) {
        if entry.is_folder() {
            self.navigate_to(
                entry.file.clone(),
                self.folder_launch_origin(entry.uri().as_str()),
            );
        } else {
            self.open_entry(entry);
        }
    }

    fn open_entry(&self, entry: &Entry) {
        if entry.is_folder() {
            self.navigate(entry.file.clone());
        } else if archive::supported(entry) && !self.in_trash() {
            self.open_archive(entry.file.clone(), None);
        } else {
            self.launch_file(&entry.file, false);
        }
    }

    fn launch_file(&self, file: &gio::File, ask: bool) {
        let Some(window) = self.window.upgrade() else {
            return;
        };
        let launcher = gtk::FileLauncher::new(Some(file));
        launcher.set_always_ask(ask);
        let weak = self.weak.clone();
        launcher.launch(Some(&window), gio::Cancellable::NONE, move |result| {
            if let (Err(error), Some(state)) = (result, weak.upgrade())
                && !error.matches(gtk::DialogError::Dismissed)
            {
                state.toast(&error.to_string());
            }
        });
    }

    fn toast(&self, message: &str) {
        self.toasts.add_toast(adw::Toast::new(message));
    }
}

fn track_pointer_activation(view: &impl IsA<gtk::Widget>) -> Rc<Cell<bool>> {
    let current = Rc::new(Cell::new(false));
    let pointer = current.clone();
    let events = gtk::EventControllerLegacy::new();
    events.set_propagation_phase(gtk::PropagationPhase::Capture);
    events.connect_event(move |_, event| {
        // Both views use GTK's double-click recognition. Enter also emits activate,
        // so associate its origin with the pointer event currently being dispatched.
        let primary = event
            .downcast_ref::<gdk::ButtonEvent>()
            .is_some_and(|event| event.button() == 1);
        pointer.set(primary);
        if primary {
            let pointer = pointer.clone();
            glib::idle_add_local_once(move || pointer.set(false));
        }
        glib::Propagation::Proceed
    });
    view.add_controller(events);
    current
}

fn location_name(file: &gio::File, home: &gio::File) -> String {
    if file.equal(home) {
        tr("Home")
    } else if file.uri() == "trash:///" {
        tr("Trash")
    } else if file.path().is_some_and(|p| p == std::path::Path::new("/")) {
        tr("File System")
    } else {
        file.basename().map_or_else(
            || file.parse_name().to_string(),
            |p| p.to_string_lossy().into_owned(),
        )
    }
}
