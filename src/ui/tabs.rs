use super::{History, Window, icon_button, location_name, motion, tab_strip::TabStrip};
use crate::storage::Data;
use adw::prelude::*;
use gettextrs::gettext as tr;
use gtk::{gio, glib};
use std::cell::{Cell, RefCell};

pub(super) struct Tabs {
    pub bar: gtk::Revealer,
    pub add: gtk::Button,
    pub histories: RefCell<Vec<History>>,
    pub active: Cell<usize>,
    closed: RefCell<std::collections::VecDeque<History>>,
    strip: TabStrip,
    scroll: gtk::Adjustment,
    items: RefCell<Vec<Tab>>,
}

struct Tab {
    slot: gtk::Viewport,
    button: gtk::Button,
    label: gtk::Label,
    animation: Option<adw::SpringAnimation>,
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
        let strip = TabStrip::new();
        let viewport = gtk::Viewport::builder()
            .scroll_to_focus(true)
            .child(&strip)
            .build();
        let scroll = gtk::ScrolledWindow::builder()
            .child(&viewport)
            .hexpand(true)
            .hscrollbar_policy(gtk::PolicyType::Automatic)
            .vscrollbar_policy(gtk::PolicyType::Never)
            .build();
        let add = icon_button("list-add-symbolic", &tr("New Tab (Ctrl+T)"));
        add.add_css_class("flat");
        let content = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        content.add_css_class("folder-tab-bar");
        content.append(&scroll);
        let bar = gtk::Revealer::builder()
            .child(&content)
            .transition_type(gtk::RevealerTransitionType::SlideDown)
            .transition_duration(235)
            .reveal_child(folders.len() > 1)
            .build();
        Self {
            bar,
            histories: RefCell::new(folders.into_iter().map(History::new).collect()),
            active: Cell::new(active),
            closed: RefCell::default(),
            strip,
            scroll: scroll.hadjustment(),
            add,
            items: RefCell::default(),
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
        let weak = self.weak.clone();
        self.tabs.scroll.connect_changed(move |_| {
            if let Some(state) = weak.upgrade() {
                state.reveal_active_tab();
            }
        });
        let count = self.tabs.histories.borrow().len();
        for _ in 0..count {
            self.append_tab(false);
        }
        self.update_tab_titles();
    }

    pub(super) fn open_in_new_tab(&self, folder: gio::File) {
        self.open_history(History::new(folder));
    }

    pub(super) fn reopen_tab(&self) {
        let history = self.tabs.closed.borrow_mut().pop_front();
        if let Some(history) = history {
            self.open_history(history);
        }
    }

    fn open_history(&self, history: History) {
        let mut histories = self.tabs.histories.borrow_mut();
        let index = histories.len();
        histories.push(history);
        drop(histories);
        self.append_tab(true);
        self.tabs.bar.set_reveal_child(true);
        self.switch_tab(index);
        self.focus_active_tab();
    }

    pub(super) fn cycle_tab(&self, forward: bool) {
        let size = self.tabs.histories.borrow().len();
        if size == 1 {
            return;
        }
        let index = self.tabs.active.get();
        self.switch_tab((index + if forward { 1 } else { size - 1 }) % size);
        self.focus_active_tab();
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
            let toward_end = index > self.tabs.active.get();
            let frame = self.tab_pages.capture();
            self.stop_tab_motion();
            self.tabs.active.set(index);
            self.open_location();
            self.tab_pages.slide(frame, toward_end);
        } else {
            self.update_tab_titles();
        }
    }

    fn close_tab(&self, index: usize) {
        if self.tabs.histories.borrow().len() == 1 {
            return;
        }
        let active = self.tabs.active.get();
        let was_active = index == active;
        let toward_end = active + 1 < self.tabs.histories.borrow().len();
        let frame = if was_active {
            let frame = self.tab_pages.capture();
            self.stop_tab_motion();
            frame
        } else {
            None
        };
        let mut histories = self.tabs.histories.borrow_mut();
        let mut closed = self.tabs.closed.borrow_mut();
        closed.push_front(histories.remove(index));
        closed.truncate(20);
        drop(closed);
        let next = if index < active {
            active - 1
        } else {
            active.min(histories.len() - 1)
        };
        self.tabs.active.set(next);
        drop(histories);
        let removed = self.tabs.items.borrow_mut().remove(index);
        if let Some(animation) = removed.animation {
            animation.pause();
        }
        removed.slot.unparent();
        self.tabs
            .bar
            .set_reveal_child(self.tabs.histories.borrow().len() > 1);
        if was_active {
            self.open_location();
            self.tab_pages.slide(frame, toward_end);
        } else {
            self.update_tab_titles();
        }
        self.focus_active_tab();
    }

    fn focus_active_tab(&self) {
        if self.tabs.bar.reveals_child() {
            self.tabs.items.borrow()[self.tabs.active.get()]
                .button
                .grab_focus();
            self.reveal_active_tab();
        } else {
            self.tabs.add.grab_focus();
        }
    }

    fn reveal_active_tab(&self) {
        let scroll = &self.tabs.scroll;
        if !self.tabs.bar.reveals_child() || scroll.upper() <= scroll.page_size() {
            return;
        }
        let active = self.tabs.items.borrow()[self.tabs.active.get()]
            .slot
            .clone();
        self.tabs
            .strip
            .with_positions(scroll.upper(), |child, start, end| {
                if child == active.upcast_ref::<gtk::Widget>() {
                    scroll.clamp_page(f64::from(start), f64::from(end));
                }
            });
    }

    fn stop_tab_motion(&self) {
        self.stop_file_motion();
        self.stop_flight();
        self.interrupt_camera();
        self.folder_origin.set(None);
        self.pending_reveal.take();
    }

    fn append_tab(&self, animate: bool) {
        let label = gtk::Label::builder()
            .margin_start(32)
            .margin_end(32)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .build();
        let button = gtk::Button::builder()
            .accessible_role(gtk::AccessibleRole::Tab)
            .css_classes(["folder-tab"])
            .child(&label)
            .build();
        let item = gtk::Overlay::builder().child(&button).build();
        let close = icon_button("window-close-symbolic", &tr("Close Tab"));
        close.add_css_class("folder-tab-close");
        close.set_halign(gtk::Align::End);
        close.set_valign(gtk::Align::Center);
        close.set_margin_end(4);
        item.add_overlay(&close);
        // Clip the controls while the tab is narrower than their minimum width.
        let slot = gtk::Viewport::builder().child(&item).build();

        let weak = self.weak.clone();
        let target = slot.downgrade();
        button.connect_clicked(move |_| {
            if let Some(state) = weak.upgrade()
                && let Some(index) = target.upgrade().and_then(|target| state.tab_index(&target))
            {
                state.switch_tab(index);
            }
        });
        let weak = self.weak.clone();
        let target = slot.downgrade();
        close.connect_clicked(move |_| {
            if let Some(state) = weak.upgrade()
                && let Some(index) = target.upgrade().and_then(|target| state.tab_index(&target))
            {
                state.close_tab(index);
            }
        });
        slot.set_parent(&self.tabs.strip);
        self.tabs.items.borrow_mut().push(Tab {
            slot: slot.clone(),
            button,
            label,
            animation: None,
        });

        if animate {
            let target = slot.downgrade();
            let strip = self.tabs.strip.downgrade();
            let animation = motion::play(
                &self.tabs.bar,
                motion::Feel::Layout,
                0.0,
                1.0,
                move |progress| {
                    if let (Some(target), Some(strip)) = (target.upgrade(), strip.upgrade()) {
                        target.set_opacity(progress.clamp(0.0, 1.0));
                        strip.queue_resize();
                    }
                },
                || {},
            );
            self.tabs.items.borrow_mut().last_mut().unwrap().animation = animation;
        }
    }

    fn tab_index(&self, target: &gtk::Viewport) -> Option<usize> {
        self.tabs
            .items
            .borrow()
            .iter()
            .position(|tab| tab.slot == *target)
    }

    pub(super) fn update_tab_titles(&self) {
        let home = gio::File::for_path(glib::home_dir());
        for (index, (tab, history)) in self
            .tabs
            .items
            .borrow()
            .iter()
            .zip(self.tabs.histories.borrow().iter())
            .enumerate()
        {
            let location = history.current();
            tab.label.set_label(&location_name(location, &home));
            tab.button.set_tooltip_text(Some(&location.parse_name()));
            let selected = index == self.tabs.active.get();
            tab.button
                .update_state(&[gtk::accessible::State::Selected(Some(selected))]);
            if selected {
                tab.button.add_css_class("active");
            } else {
                tab.button.remove_css_class("active");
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
