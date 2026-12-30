mod archive;
mod back_swipe;
mod batch_rename;
mod bubble;
mod canvas;
mod clipboard;
mod compression;
mod context;
mod conversion;
mod copy_files;
mod details;
mod dialog_backdrop;
mod executable;
mod file_drag;
mod file_model;
mod file_previews;
mod folder_cache;
mod folder_watch;
mod hero;
mod icon_zoom;
mod indexing;
mod kde_connect;
mod material;
mod media;
mod motion;
mod name_dialog;
mod notes;
mod operations;
mod organize;
mod path_entry;
mod places;
mod preferences;
mod preview;
mod properties;
mod quick_look;
mod rounded_icons;
mod scroll;
mod search;
mod shortcuts;
mod sorting;
mod tab_pages;
mod tab_strip;
mod tabs;
mod tools;
mod typeahead;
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
use views::{factory, status};

pub(super) struct History {
    folders: Vec<gio::File>,
    index: usize,
}

#[derive(Default)]
pub struct Session {
    data: OnceCell<Rc<RefCell<Data>>>,
    material_style: OnceCell<Rc<material::MaterialStyle>>,
    rounded_icons: RefCell<Option<rounded_icons::RoundedIcons>>,
    folders: RefCell<folder_cache::FolderCache>,
    name_index: Rc<indexing::NameIndex>,
    archives: Rc<RefCell<Vec<Rc<archive::Archive>>>>,
    kde_mounts: Rc<RefCell<Vec<gio::File>>>,
}

pub struct Window {
    session: Rc<Session>,
    window: glib::WeakRef<adw::ApplicationWindow>,
    weak: Weak<Self>,
    tabs: tabs::Tabs,
    tab_pages: tab_pages::TabPages,
    entries: RefCell<Vec<Entry>>,
    monitor: RefCell<Option<folder_watch::FolderWatch>>,
    reload_timer: RefCell<Option<glib::SourceId>>,
    reload_pending: Cell<bool>,
    loader: RefCell<Option<glib::JoinHandle<()>>>,
    sort_task: RefCell<Option<glib::JoinHandle<()>>>,
    store: file_model::FileModel,
    selection: gtk::MultiSelection,
    file_clipboard: clipboard::FileClipboard,
    sidebar: gtk::Box,
    breadcrumb: gtk::Box,
    path_editor: path_entry::PathEditor,
    panel: gtk::Stack,
    folder_loading: gtk::Box,
    thumbnail_loading: gtk::Box,
    thumbnail_jobs: Cell<usize>,
    file_views: gtk::Stack,
    file_scroll: OnceCell<[Rc<scroll::SmoothScroll>; 2]>,
    view_motion: RefCell<Option<view_motion::Transition>>,
    grid_layout: RefCell<Option<view_motion::GridLayout>>,
    flight_surface: view_motion::FlightSurface,
    folder_origin: Cell<Option<Point>>,
    error: adw::StatusPage,
    back: gtk::Button,
    forward: gtk::Button,
    view_button: gtk::Button,
    sort_button: gtk::MenuButton,
    toasts: adw::ToastOverlay,
    dialog_backdrop: dialog_backdrop::DialogBackdrop,
    native_modals: Cell<usize>,
    show_hidden: Cell<bool>,
    canvas: Canvas,
    canvas_button: gtk::Button,
    body: gtk::Overlay,
    back_swipe: back_swipe::BackSwipe,
    panes: gtk::Paned,
    pane_width: Cell<i32>,
    pane_motion: RefCell<Option<adw::SpringAnimation>>,
    drop_presence: motion::Presence,
    progress_presence: motion::Presence,
    hint_presence: motion::Presence,
    hero_layer: gtk::Fixed,
    list_icons: motion::IconMap,
    grid_icons: motion::IconMap,
    file_previews: file_previews::FilePreviews,
    tools: tools::Tools,
    sizes: details::Sizes,
    row_updates: views::RowUpdates,
    layout: RefCell<Layout>,
    data: Rc<RefCell<Data>>,
    archives: Rc<RefCell<Vec<Rc<archive::Archive>>>>,
    kde_mounts: Rc<RefCell<Vec<gio::File>>>,
    archive_notice: adw::Banner,
    save_timer: RefCell<Option<glib::SourceId>>,
    operations: operations::Operations,
    progress: gtk::ProgressBar,
    bubble: RefCell<Option<bubble::Bubble>>,
    drag_hint: gtk::Label,
    search: search::Search,
    typeahead: typeahead::Typeahead,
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
    pub fn open_at(app: &adw::Application, session: &Rc<Session>, folder: gio::File) -> Rc<Self> {
        Self::open_window(app, session, Some(folder), false)
    }

    pub fn restore_tabs(app: &adw::Application, session: &Rc<Session>) -> Rc<Self> {
        Self::open_window(app, session, None, true)
    }

    pub fn restore_tabs_at(
        app: &adw::Application,
        session: &Rc<Session>,
        folder: gio::File,
    ) -> Rc<Self> {
        Self::open_window(app, session, Some(folder), true)
    }

    fn open_window(
        app: &adw::Application,
        session: &Rc<Session>,
        folder: Option<gio::File>,
        restore_tabs: bool,
    ) -> Rc<Self> {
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
            .css_classes(["refiled-window"])
            .build();
        session
            .material_style
            .get_or_init(|| material::MaterialStyle::new(data));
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
        sidebar_header.add_css_class("sidebar-toolbar");
        sidebar_shell.append(&sidebar_header);
        let places = scroll::scroller(&sidebar, data);
        places.set_hexpand(false);
        sidebar_shell.append(&places);

        let back = icon_button("go-previous-symbolic", &tr("Back"));
        let forward = icon_button("go-next-symbolic", &tr("Forward"));
        let nav = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        nav.add_css_class("navigation-buttons");
        back.add_css_class("flat");
        forward.add_css_class("flat");
        nav.append(&back);
        nav.append(&forward);
        let breadcrumb = gtk::Box::new(gtk::Orientation::Horizontal, 2);
        breadcrumb.add_css_class("breadcrumbs");
        breadcrumb.set_hexpand(true);
        breadcrumb.set_valign(gtk::Align::Center);
        let view_button = icon_button("view-grid-symbolic", &tr("Switch to grid view"));
        let sort_button = gtk::MenuButton::builder()
            .icon_name("view-sort-ascending-symbolic")
            .tooltip_text(tr("Sort files"))
            .build();
        let canvas_button = icon_button("view-dual-symbolic", &tr("Open canvas"));
        let local_search_button = icon_button(
            "folder-saved-search-symbolic",
            &tr("Search this folder and subfolders"),
        );
        let controls = gtk::WindowControls::new(gtk::PackType::End);
        controls.set_decoration_layout(Some(":minimize,close"));
        let tabs = tabs::Tabs::new(folder, restore_tabs, &data.borrow());
        let toolbar = gtk::Box::new(gtk::Orientation::Horizontal, 7);
        toolbar.add_css_class("file-toolbar");
        toolbar.set_hexpand(true);
        toolbar.append(&nav);
        let path_editor = path_entry::PathEditor::new(&breadcrumb, data);
        toolbar.append(&path_editor.stack);
        toolbar.append(&local_search_button);
        toolbar.append(&canvas_button);
        toolbar.append(&view_button);
        toolbar.append(&sort_button);
        toolbar.append(&tabs.add);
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
        content.append(&tabs.bar);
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
        let file_pane = gtk::Overlay::new();
        file_pane.add_css_class("file-pane");
        file_pane.set_child(Some(&panel));
        let folder_loading = loading_indicator(&tr("Loading files…"));
        folder_loading.set_halign(gtk::Align::End);
        folder_loading.set_valign(gtk::Align::End);
        folder_loading.set_margin_end(12);
        folder_loading.set_margin_bottom(12);
        folder_loading.set_can_target(false);
        folder_loading.add_css_class("operation-progress");
        file_pane.add_overlay(&folder_loading);
        panes.set_end_child(Some(&file_pane));
        let body = gtk::Overlay::new();
        let split = gtk::Revealer::builder()
            .transition_type(gtk::RevealerTransitionType::SlideLeft)
            .transition_duration(245)
            .build();
        split.connect_child_revealed_notify(|pane| {
            if !pane.reveals_child() && !pane.is_child_revealed() {
                pane.set_child(gtk::Widget::NONE);
            }
        });
        let halves = gtk::Paned::new(gtk::Orientation::Horizontal);
        halves.set_start_child(Some(&panes));
        halves.set_end_child(Some(&split));
        halves.set_resize_start_child(true);
        halves.set_resize_end_child(true);
        halves.set_shrink_end_child(false);
        body.set_child(Some(&halves));
        body.set_hexpand(true);
        body.set_vexpand(true);
        let thumbnail_loading = loading_indicator(&tr("Loading previews…"));
        thumbnail_loading.set_halign(gtk::Align::Start);
        thumbnail_loading.set_valign(gtk::Align::End);
        thumbnail_loading.set_margin_start(12);
        thumbnail_loading.set_margin_bottom(12);
        thumbnail_loading.set_can_target(false);
        thumbnail_loading.add_css_class("operation-progress");
        body.add_overlay(&thumbnail_loading);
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
        let typeahead = typeahead::Typeahead::attach(&body);
        let hero_layer = motion::layer(&body);
        let flight_surface = view_motion::FlightSurface::attach(&body);
        let back_swipe = back_swipe::BackSwipe::attach(&body);
        let tab_pages = tab_pages::TabPages::new(&body);
        content.append(&tab_pages.stack);
        let layout = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        layout.append(&sidebar_shell);
        layout.append(&gtk::Separator::new(gtk::Orientation::Vertical));
        layout.append(&content);
        let toasts = adw::ToastOverlay::new();
        toasts.set_child(Some(&layout));
        let dialog_backdrop = dialog_backdrop::DialogBackdrop::new(&toasts);
        window.set_content(Some(&dialog_backdrop));

        let store = file_model::FileModel::new();
        let state = Rc::new_cyclic(|weak| Self {
            session: session.clone(),
            window: window.downgrade(),
            weak: weak.clone(),
            tabs,
            tab_pages,
            entries: RefCell::new(Vec::new()),
            monitor: RefCell::new(None),
            reload_timer: RefCell::new(None),
            reload_pending: Cell::new(false),
            loader: RefCell::new(None),
            sort_task: RefCell::new(None),
            selection: gtk::MultiSelection::new(Some(store.clone())),
            file_clipboard: clipboard::FileClipboard::default(),
            store,
            sidebar,
            breadcrumb,
            path_editor,
            panel,
            folder_loading,
            thumbnail_loading,
            thumbnail_jobs: Cell::new(0),
            file_views,
            file_scroll: OnceCell::new(),
            view_motion: RefCell::new(None),
            grid_layout: RefCell::new(None),
            flight_surface,
            folder_origin: Cell::new(None),
            error,
            back,
            forward,
            view_button,
            sort_button,
            toasts,
            dialog_backdrop,
            native_modals: Cell::new(0),
            show_hidden: Cell::new(data.borrow().show_hidden),
            canvas,
            canvas_button,
            body,
            back_swipe,
            panes,
            pane_width: Cell::new(640),
            pane_motion: RefCell::new(None),
            drop_presence: motion::Presence::decoration(&drop_edge),
            progress_presence: motion::Presence::new(&operation_ui),
            hint_presence: motion::Presence::decoration(&drag_hint),
            hero_layer,
            list_icons: motion::IconMap::default(),
            grid_icons: motion::IconMap::default(),
            file_previews: file_previews::FilePreviews::default(),
            tools: tools::Tools::default(),
            sizes: details::Sizes::default(),
            row_updates: views::RowUpdates::default(),
            layout: RefCell::new(Layout::default()),
            data: data.clone(),
            archives: session.archives.clone(),
            kde_mounts: session.kde_mounts.clone(),
            archive_notice,
            save_timer: RefCell::new(None),
            operations: operations::Operations::default(),
            progress,
            bubble: RefCell::new(None),
            drag_hint,
            search,
            typeahead,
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
            move |window| {
                if state.operations.cancel.borrow().is_some() {
                    state.toast(&tr(
                        "Wait for the file operation to finish, or cancel it first.",
                    ));
                    return glib::Propagation::Stop;
                }
                state.close_search(false);
                state.clear_typeahead();
                state.close_path_editor();
                state.stop_file_motion();
                state.stop_flight();
                state.interrupt_camera();
                state.cancel_reload();
                state.monitor.take();
                state.row_updates.cancel();
                state.sizes.clear();
                state.close_bubble();
                if window.application().is_some_and(|app| {
                    app.windows()
                        .iter()
                        .filter(|window| window.is::<adw::ApplicationWindow>())
                        .count()
                        == 1
                }) {
                    state.save_tabs();
                }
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
        state.setup_dialog_backdrop(&window);
        state.setup_icon_zoom(&window);
        state.setup_back_swipe(&window);
        state.setup_shortcuts();
        state.setup_typeahead(&window);
        state.setup_empty_menu();
        state.setup();
        state.tools.split.replace(Some(split));
        state.setup_tools(&window);
        state.setup_sorting(&window);
        state.setup_tabs(&window);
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
            .factory(&factory(true, self.weak.clone()))
            .max_columns(16)
            .build();
        list.set_single_click_activate(false);
        grid.set_single_click_activate(false);
        views::enable_rubberband(&list);
        views::enable_rubberband(&grid);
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
        let add_view = |child: &gtk::Widget, name| {
            let view = scroll::build(child);
            self.watch_file_previews(&view);
            if name == "list" {
                let weak = self.weak.clone();
                view.connect_unmap(move |_| {
                    if let Some(state) = weak.upgrade() {
                        state.sizes.stop();
                    }
                });
            }
            let motion = scroll::SmoothScroll::attach(&view, &self.data, Some(self.weak.clone()));
            self.file_views.add_named(&view, Some(name));
            motion
        };
        let _ = self.file_scroll.set([
            add_view(list.upcast_ref(), "list"),
            add_view(grid.upcast_ref(), "grid"),
        ]);
        self.view_button.connect_clicked({
            let weak = self.weak.clone();
            move |button| {
                if let Some(state) = weak.upgrade() {
                    let grid = state.file_views.visible_child_name().as_deref() != Some("grid");
                    state.switch_file_view(grid);
                    if state.feature("folder-views") {
                        state
                            .data
                            .borrow_mut()
                            .folder_views
                            .insert(state.current().uri().to_string(), grid);
                    } else {
                        state.data.borrow_mut().grid = grid;
                    }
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
        self.sidebar.append(&self.place_button(
            label,
            &gio::ThemedIcon::new(icon).upcast(),
            file,
            false,
        ));
    }

    fn current(&self) -> gio::File {
        let histories = self.tabs.histories.borrow();
        let history = &histories[self.tabs.active.get()];
        history.folders[history.index].clone()
    }

    fn navigate(&self, file: gio::File) {
        self.navigate_to(file, None);
    }

    fn open_in_new_window(&self, folder: gio::File) {
        if let Some(app) = self
            .window
            .upgrade()
            .and_then(|window| window.application())
            .and_downcast::<adw::Application>()
        {
            Self::open_at(&app, &self.session, folder);
        }
    }

    fn navigate_to(&self, file: gio::File, origin: Option<Point>) {
        if self.current().equal(&file) {
            return;
        }
        self.stop_file_motion();
        self.folder_origin.set(origin);
        self.stop_flight();
        self.interrupt_camera();
        let mut histories = self.tabs.histories.borrow_mut();
        let history = &mut histories[self.tabs.active.get()];
        let next = history.index + 1;
        history.folders.truncate(next);
        history.folders.push(file);
        history.index = next;
        drop(histories);
        self.open_location();
    }

    fn step(&self, direction: isize) {
        let next = {
            let histories = self.tabs.histories.borrow();
            let history = &histories[self.tabs.active.get()];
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
            self.tabs.histories.borrow_mut()[self.tabs.active.get()].index = index;
            self.open_location();
        }
    }

    fn open_location(&self) {
        self.back_swipe.cancel();
        self.sizes.clear();
        self.row_updates.cancel();
        if let Some(scrolls) = self.file_scroll.get() {
            for scroll in scrolls {
                scroll.cancel();
            }
        }
        self.clear_typeahead();
        self.pending_selection.borrow_mut().clear();
        self.sync_sort_menu();
        self.grid_layout.take();
        self.close_path_editor();
        self.close_search(false);
        let folder = self.current();
        let grid = {
            let data = self.data.borrow();
            if self.feature("folder-views") {
                data.folder_views
                    .get(folder.uri().as_str())
                    .copied()
                    .unwrap_or(data.grid)
            } else {
                data.grid
            }
        };
        if grid != (self.file_views.visible_child_name().as_deref() == Some("grid")) {
            self.stop_file_motion();
            self.activate_file_view(if grid { "grid" } else { "list" });
            self.view_button.set_icon_name(if grid {
                "view-list-symbolic"
            } else {
                "view-grid-symbolic"
            });
            self.view_button.set_tooltip_text(Some(&if grid {
                tr("Switch to list view")
            } else {
                tr("Switch to grid view")
            }));
        }
        let archived = self.archive_contains(&folder);
        self.archive_notice.set_revealed(archived);
        self.canvas_button.set_visible(!archived);
        self.highlight_current_place(&folder);
        let histories = self.tabs.histories.borrow();
        let history = &histories[self.tabs.active.get()];
        self.back.set_sensitive(history.index > 0);
        self.forward
            .set_sensitive(history.index + 1 < history.folders.len());
        drop(histories);
        self.update_tab_titles();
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
        self.monitor.take();
        if !archived && !self.uses_remote_storage(&folder) {
            let weak = self.weak.clone();
            self.monitor.replace(folder_watch::FolderWatch::start(
                folder.clone(),
                move |event| {
                    if let Some(state) = weak.upgrade() {
                        state.on_folder_watch(event);
                    }
                },
            ));
        }
        let cached = if archived || self.in_trash() {
            None
        } else {
            self.session
                .folders
                .borrow_mut()
                .get(folder.uri().as_str(), self.folder_sort())
        };
        if let Some(entries) = cached {
            self.entries.replace(entries);
            self.show_loaded_files(self.folder_origin.take());
            self.load(false);
        } else {
            self.entries.borrow_mut().clear();
            self.canvas
                .bind(&self.layout.borrow(), &[], self.show_hidden.get());
            self.store.replace(Vec::new());
            self.load(true);
        }
    }

    fn on_folder_watch(&self, event: folder_watch::Event) {
        use folder_watch::Event;

        if matches!(event, Event::Changed(..))
            && self.data.borrow().search_index
            && let Some(path) = self.current().path()
        {
            self.session.name_index.folder_changed(path);
        }
        match event {
            Event::Ready if self.entries.borrow().is_empty() && self.loader.borrow().is_some() => {
                return;
            }
            Event::Changed(file, Some(other), gio::FileMonitorEvent::Renamed)
                if other
                    .parent()
                    .is_some_and(|parent| parent.equal(&self.current())) =>
            {
                let mut layout = self.layout.borrow_mut();
                if let Some(position) = layout.positions.remove(file.uri().as_str()) {
                    layout.positions.insert(other.uri().to_string(), position);
                    drop(layout);
                    self.schedule_save();
                }
            }
            _ => {}
        }
        if self.reload_timer.borrow().is_none() {
            let weak = self.weak.clone();
            self.reload_timer.replace(Some(glib::timeout_add_local_once(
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
                self.setup_location_menu(&part, file.clone(), false);
                self.breadcrumb.append(&part);
            } else {
                let button = gtk::Button::builder()
                    .action_name("win.open-location")
                    .action_target(&file.uri().as_str().to_variant())
                    .child(&part)
                    .tooltip_text(tooltip)
                    .css_classes(["flat", "path-parent"])
                    .build();
                self.setup_location_menu(&button, file.clone(), false);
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
        menu.append(Some(&tr("Open in New Tab")), Some("win.new-tab"));
        menu.append(Some(&tr("Open in New Window")), Some("win.new-window"));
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
        self.breadcrumb.append(&other);
    }

    fn cancel_reload(&self) {
        self.folder_loading.set_visible(false);
        self.cancel_sort();
        if let Some(timer) = self.reload_timer.take() {
            timer.remove();
        }
        if let Some(loader) = self.loader.take() {
            loader.abort();
        }
    }

    fn uses_remote_storage(&self, file: &gio::File) -> bool {
        (!file.is_native() && !file.has_uri_scheme("trash"))
            || self
                .kde_mounts
                .borrow()
                .iter()
                .any(|root| file.equal(root) || file.has_prefix(root))
    }

    fn load(&self, loading: bool) {
        if self.loader.borrow().is_some() || (!loading && self.view_motion.borrow().is_some()) {
            self.reload_pending.set(true);
            return;
        }
        self.cancel_sort();
        self.folder_loading.set_visible(!loading);
        if loading {
            self.panel.set_visible_child_name("loading");
        }
        let folder = self.current();
        let remote = self.uses_remote_storage(&folder);
        let archive = self.archive_for(&folder);
        let cacheable = archive.is_none() && !self.in_trash();
        let weak = self.weak.clone();
        self.loader
            .replace(Some(glib::spawn_future_local(async move {
                let mut progressive = false;
                let mut append = |entries: &[Entry], first_new| {
                    if loading
                        && (remote || entries.len() >= 256)
                        && let Some(state) = weak.upgrade()
                    {
                        state.append_listing(&entries[if progressive { first_new } else { 0 }..]);
                        progressive = true;
                    }
                };
                let result = if let Some(archive) = archive {
                    archive.scan(&folder, append).await
                } else {
                    files::scan_folder(&folder, remote, &mut append).await
                };
                let result = match result {
                    Ok(mut entries) => loop {
                        let Some(order) = weak.upgrade().map(|state| state.folder_sort()) else {
                            return;
                        };
                        match files::sort_entries(entries, order).await {
                            Ok(sorted)
                                if weak
                                    .upgrade()
                                    .is_some_and(|state| state.folder_sort() != order) =>
                            {
                                entries = sorted;
                            }
                            result => break result.map(|entries| (entries, order)),
                        }
                    },
                    Err(error) => Err(error),
                };
                if let Some(state) = weak.upgrade() {
                    state.loader.take();
                    state.folder_loading.set_visible(false);
                    if !loading && state.view_motion.borrow().is_some() {
                        state.reload_pending.set(true);
                        return;
                    }
                    match result {
                        Ok((entries, order)) => {
                            if cacheable {
                                state.session.folders.borrow_mut().put(
                                    folder.uri().to_string(),
                                    order,
                                    &entries,
                                );
                            }
                            let mut layout = state.layout.borrow_mut();
                            if !layout.positions.is_empty()
                                || !layout.stacks.is_empty()
                                || !layout.pins.is_empty()
                            {
                                let valid: std::collections::HashSet<_> =
                                    entries.iter().map(Entry::uri).collect();
                                let count = layout.positions.len();
                                layout
                                    .positions
                                    .retain(|uri, _| valid.contains(uri.as_str()));
                                let changed =
                                    layout.prune_groups() || count != layout.positions.len();
                                drop(layout);
                                if changed {
                                    state.schedule_save();
                                }
                            } else {
                                drop(layout);
                            }
                            let previous = state.entries.replace(entries);
                            if loading && progressive {
                                state.folder_origin.take();
                                let selected = state
                                    .selected_files(false)
                                    .into_iter()
                                    .map(|file| file.uri())
                                    .collect();
                                state.update_files();
                                state.restore_file_selection(&selected);
                            } else if loading {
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
                            if cacheable {
                                state
                                    .session
                                    .folders
                                    .borrow_mut()
                                    .remove(folder.uri().as_str());
                            }
                            if loading {
                                state.folder_origin.take();
                            }
                            state.error.set_title(&tr("Could not open folder"));
                            state.error.set_description(Some(&error.to_string()));
                            if progressive && state.store.n_items() > 0 {
                                state.toast(&tr("Some files could not be listed."));
                                state.resort_folder();
                            } else if state.search.scope.get().is_none() {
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

    fn append_listing(&self, entries: &[Entry]) {
        self.folder_loading.set_visible(true);
        self.entries.borrow_mut().extend_from_slice(entries);
        let items = self.file_model_items(entries, &self.layout.borrow());
        if !items.is_empty() {
            self.store.append(items);
            if self.search.scope.get().is_none() {
                self.panel.set_visible_child_name("files");
            }
        }
    }

    fn file_model_items(&self, entries: &[Entry], layout: &Layout) -> Vec<Entry> {
        let hide_canvas_items = layout.open && !layout.positions.is_empty();
        entries
            .iter()
            .filter(|entry| self.show_hidden.get() || !entry.is_hidden())
            .filter(|entry| {
                !hide_canvas_items || !layout.positions.contains_key(entry.uri().as_str())
            })
            .cloned()
            .collect()
    }

    fn update_files(&self) {
        self.stop_file_motion();
        let entries = self.entries.borrow();
        let layout = self.layout.borrow();
        self.canvas.bind(&layout, &entries, self.show_hidden.get());
        self.canvas.mark_cut(&self.file_clipboard);
        self.canvas.draw(&layout, &self.weak);
        let items = self.file_model_items(&entries, &layout);
        let empty = items.is_empty();
        self.update_file_model(items);
        if self.search.scope.get().is_none() {
            self.panel.set_visible_child_name(if empty {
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

    fn update_file_model(&self, items: Vec<Entry>) {
        if self.store.remove_missing(&items) {
            return;
        }
        if items.len() > 4096 && self.store.n_items() > 4096 {
            // Keep GTK's viewport and existing row widgets when reordering a large model.
            self.selection.unselect_all();
            let mut bound = Vec::new();
            for (grid, icons) in [(false, &self.list_icons), (true, &self.grid_icons)] {
                bound.extend(
                    icons
                        .take()
                        .into_values()
                        .filter_map(|icon| Some((grid, icon.item.upgrade()?))),
                );
            }
            self.store.update_slots(items);
            for (grid, item) in bound {
                self.update_file_row(&item, grid);
            }
        } else {
            self.store.replace(items);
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
        self.schedule_data_save();
    }

    fn schedule_data_save(&self) {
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
        if let Some(entry) = self.store.entry(position) {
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
        } else if archive::supported(entry) && !entry.file.has_uri_scheme("trash") {
            self.open_archive(entry.file.clone(), false);
        } else {
            self.launch_file(&entry.file, false);
        }
    }

    fn open_entry_in_new_window(&self, entry: &Entry) {
        if entry.is_folder() {
            self.open_in_new_window(entry.file.clone());
        } else if archive::supported(entry) && !entry.file.has_uri_scheme("trash") {
            self.open_archive(entry.file.clone(), true);
        }
    }

    fn launch_file(&self, file: &gio::File, ask: bool) {
        if self.archive_contains(file) {
            self.enqueue(operations::Job::Archive {
                file: file.clone(),
                password: None,
                action: archive::Action::Launch { ask },
            });
            return;
        }
        let Some(window) = self.window.upgrade() else {
            return;
        };
        if !ask {
            let file = file.clone();
            let context = gtk::prelude::WidgetExt::display(&window).app_launch_context();
            let weak = self.weak.clone();
            glib::spawn_future_local(async move {
                let result = async {
                    let app = file
                        .query_default_handler_future(glib::Priority::DEFAULT)
                        .await?;
                    app.launch_uris_future(&[&file.uri()], Some(&context)).await
                }
                .await;
                if let (Err(error), Some(state)) = (result, weak.upgrade()) {
                    state.toast(&format!(
                        "{} {}",
                        tr("Could not open file:"),
                        glib::markup_escape_text(&error.to_string())
                    ));
                }
            });
            return;
        }
        let launcher = gtk::FileLauncher::new(Some(file));
        launcher.set_always_ask(true);
        let blur = self.native_modal();
        let weak = self.weak.clone();
        launcher.launch(Some(&window), gio::Cancellable::NONE, move |result| {
            drop(blur);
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

fn loading_indicator(text: &str) -> gtk::Box {
    let indicator = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    let spinner = gtk::Spinner::new();
    spinner.set_spinning(true);
    indicator.append(&spinner);
    indicator.append(&gtk::Label::new(Some(text)));
    indicator.set_visible(false);
    indicator
}

struct ThumbnailActivity(Weak<Window>);

impl Window {
    fn loading_thumbnail(&self) -> ThumbnailActivity {
        self.thumbnail_jobs.set(self.thumbnail_jobs.get() + 1);
        if self.thumbnail_jobs.get() == 1 {
            let weak = self.weak.clone();
            glib::timeout_add_local_once(Duration::from_millis(220), move || {
                if let Some(state) = weak.upgrade()
                    && state.thumbnail_jobs.get() != 0
                {
                    state.thumbnail_loading.set_visible(true);
                }
            });
        }
        ThumbnailActivity(self.weak.clone())
    }
}

impl Drop for ThumbnailActivity {
    fn drop(&mut self) {
        if let Some(state) = self.0.upgrade() {
            state.thumbnail_jobs.set(state.thumbnail_jobs.get() - 1);
            if state.thumbnail_jobs.get() == 0 {
                state.thumbnail_loading.set_visible(false);
            }
        }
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
