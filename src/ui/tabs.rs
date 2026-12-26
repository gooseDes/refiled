use super::{History, Window, icon_button, location_name};
use crate::storage::Data;
use adw::prelude::*;
use gettextrs::gettext as tr;
use gtk::{gio, glib};
use std::cell::{Cell, RefCell};

pub(super) struct Tabs {
    pub bar: gtk::Box,
    pub histories: RefCell<Vec<History>>,
    pub active: Cell<usize>,
    strip: gtk::Box,
    add: gtk::Button,
    buttons: RefCell<Vec<gtk::Button>>,
}

impl History {
    fn new(folder: gio::File) -> Self {
        Self {
            folders: vec![folder],
            index: 0,
        }
    }

    fn current(&self) -> &gio::File {
        &self.folders[self.index]
    }
}

impl Tabs {
    pub fn new(folder: Option<gio::File>, restore: bool, data: &Data) -> Self {
        let (mut folders, mut active) = if restore {
            restore_locations(data)
        } else {
            (Vec::new(), 0)
        };
        if let Some(folder) = folder {
            active = folders
                .iter()
                .position(|saved| saved.equal(&folder))
                .unwrap_or_else(|| {
                    folders.push(folder);
                    folders.len() - 1
                });
        }
        if folders.is_empty() {
            folders.push(gio::File::for_path(glib::home_dir()));
        }
        let strip = gtk::Box::new(gtk::Orientation::Horizontal, 4);
        let scroll = gtk::ScrolledWindow::builder()
            .child(&strip)
            .hexpand(true)
            .hscrollbar_policy(gtk::PolicyType::Automatic)
            .vscrollbar_policy(gtk::PolicyType::Never)
            .build();
        let add = icon_button("list-add-symbolic", &tr("New Tab (Ctrl+T)"));
        add.add_css_class("flat");
        let bar = gtk::Box::new(gtk::Orientation::Horizontal, 4);
        bar.set_margin_start(8);
        bar.set_margin_end(8);
        bar.set_margin_bottom(4);
        bar.append(&scroll);
        bar.append(&add);
        Self {
            bar,
            histories: RefCell::new(folders.into_iter().map(History::new).collect()),
            active: Cell::new(active),
            strip,
            add,
            buttons: RefCell::default(),
        }
    }
}

fn restore_locations(data: &Data) -> (Vec<gio::File>, usize) {
    let mut active = 0;
    let mut folders = Vec::new();
    for (index, uri) in data.tabs.iter().enumerate() {
        if glib::uri_parse_scheme(uri).is_some() {
            if index <= data.active_tab {
                active = folders.len();
            }
            folders.push(gio::File::for_uri(uri));
        }
    }
    (folders, active)
}

impl Window {
    pub(super) fn setup_tabs(&self, window: &adw::ApplicationWindow) {
        let action = gio::SimpleAction::new("new-tab", None);
        let weak = self.weak.clone();
        action.connect_activate(move |_, _| {
            if let Some(state) = weak.upgrade() {
                state.open_in_new_tab(state.current());
            }
        });
        window.add_action(&action);
        self.tabs.add.set_action_name(Some("win.new-tab"));
        self.rebuild_tabs();
    }

    pub(super) fn open_in_new_tab(&self, folder: gio::File) {
        let mut histories = self.tabs.histories.borrow_mut();
        let index = histories.len();
        histories.push(History::new(folder));
        drop(histories);
        self.rebuild_tabs();
        self.switch_tab(index);
    }

    pub(super) fn cycle_tab(&self, forward: bool) {
        let size = self.tabs.histories.borrow().len();
        let index = self.tabs.active.get();
        self.switch_tab((index + if forward { 1 } else { size - 1 }) % size);
        if let Some(tab) = self.tabs.buttons.borrow().get(self.tabs.active.get()) {
            tab.grab_focus();
        }
    }

    pub(super) fn close_current_tab(&self) {
        if self.tabs.histories.borrow().len() == 1 {
            if let Some(window) = self.window.upgrade() {
                window.close();
            }
        } else {
            self.close_tab(self.tabs.active.get());
        }
    }

    fn switch_tab(&self, index: usize) {
        if self.tabs.active.get() != index {
            self.stop_tab_motion();
            self.tabs.active.set(index);
            self.open_location();
        } else {
            self.update_tab_titles();
        }
    }

    fn close_tab(&self, index: usize) {
        if self.tabs.histories.borrow().len() == 1 {
            return;
        }
        let active = self.tabs.active.get();
        if index == active {
            self.stop_tab_motion();
        }
        let mut histories = self.tabs.histories.borrow_mut();
        histories.remove(index);
        let next = if index < active {
            active - 1
        } else {
            active.min(histories.len() - 1)
        };
        self.tabs.active.set(next);
        drop(histories);
        self.rebuild_tabs();
        if index == active {
            self.open_location();
            self.tabs.buttons.borrow()[next].grab_focus();
        }
    }

    fn stop_tab_motion(&self) {
        self.stop_file_motion();
        self.stop_flight();
        self.interrupt_camera();
        self.folder_origin.set(None);
        self.pending_reveal.take();
    }

    fn rebuild_tabs(&self) {
        while let Some(child) = self.tabs.strip.first_child() {
            self.tabs.strip.remove(&child);
        }
        let count = self.tabs.histories.borrow().len();
        let mut buttons = self.tabs.buttons.borrow_mut();
        buttons.clear();
        for index in 0..count {
            let tab = gtk::Button::builder().css_classes(["flat"]).build();
            let weak = self.weak.clone();
            tab.connect_clicked(move |_| {
                if let Some(state) = weak.upgrade() {
                    state.switch_tab(index);
                }
            });
            let item = gtk::Box::new(gtk::Orientation::Horizontal, 0);
            item.add_css_class("linked");
            item.append(&tab);
            if count > 1 {
                let close = icon_button("window-close-symbolic", &tr("Close Tab"));
                close.add_css_class("flat");
                let weak = self.weak.clone();
                close.connect_clicked(move |_| {
                    if let Some(state) = weak.upgrade() {
                        state.close_tab(index);
                    }
                });
                item.append(&close);
            }
            self.tabs.strip.append(&item);
            buttons.push(tab);
        }
        drop(buttons);
        self.update_tab_titles();
    }

    pub(super) fn update_tab_titles(&self) {
        let home = gio::File::for_path(glib::home_dir());
        for (index, (tab, history)) in self
            .tabs
            .buttons
            .borrow()
            .iter()
            .zip(self.tabs.histories.borrow().iter())
            .enumerate()
        {
            let location = history.current();
            let label = gtk::Label::builder()
                .label(location_name(location, &home))
                .max_width_chars(24)
                .ellipsize(gtk::pango::EllipsizeMode::Middle)
                .build();
            tab.set_child(Some(&label));
            tab.set_tooltip_text(Some(&location.parse_name()));
            if index == self.tabs.active.get() {
                tab.add_css_class("suggested-action");
            } else {
                tab.remove_css_class("suggested-action");
            }
        }
    }

    pub(super) fn save_tabs(&self) {
        let mut data = self.data.borrow_mut();
        let active = self.tabs.active.get();
        let mut saved_active = 0;
        data.tabs = self
            .tabs
            .histories
            .borrow()
            .iter()
            .enumerate()
            .filter_map(|(index, history)| {
                let location = history.current();
                if self.archive_contains(location) {
                    return None;
                }
                if index < active {
                    saved_active += 1;
                }
                Some(location.uri().to_string())
            })
            .collect();
        data.active_tab = saved_active.min(data.tabs.len().saturating_sub(1));
        drop(data);
        self.schedule_data_save();
    }
}
