use super::{Window, icon_button};
use crate::{
    files::{self, Entry},
    storage::Data,
};
use gettextrs::gettext as tr;
use gtk::{gdk, gio, glib, prelude::*};
use std::{cell::RefCell, path::Path, rc::Rc, time::Duration};

const MAX_SUGGESTIONS: usize = 12;

pub(super) struct PathEditor {
    pub stack: gtk::Stack,
    entry: gtk::Entry,
    close: gtk::Button,
    spinner: gtk::Spinner,
    suggestions: gtk::ListBox,
    scroll: gtk::ScrolledWindow,
    popup: gtk::Popover,
    matches: RefCell<Vec<Completion>>,
    cache: RefCell<Option<(gio::File, Vec<Entry>)>>,
    debounce: RefCell<Option<glib::SourceId>>,
    request: RefCell<Option<glib::JoinHandle<()>>>,
}

#[derive(Clone)]
struct Completion {
    entry: Entry,
    input: String,
    prefix: String,
    suffix: String,
}

impl PathEditor {
    pub fn new(breadcrumb: &gtk::Box, data: &Rc<RefCell<Data>>) -> Self {
        let entry = gtk::Entry::builder()
            .hexpand(true)
            .placeholder_text(tr("Enter a location"))
            .secondary_icon_name("edit-clear-symbolic")
            .secondary_icon_tooltip_text(tr("Clear path"))
            .build();
        let close = icon_button("window-close-symbolic", &tr("Close path editor"));
        close.add_css_class("flat");
        let bar = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        bar.add_css_class("path-editor");
        bar.set_valign(gtk::Align::Center);
        bar.append(&entry);
        let spinner = gtk::Spinner::builder()
            .spinning(true)
            .visible(false)
            .margin_start(8)
            .tooltip_text(tr("Loading location…"))
            .build();
        bar.append(&spinner);
        bar.append(&close);
        let stack = gtk::Stack::builder().hexpand(true).build();
        stack.add_named(breadcrumb, Some("breadcrumbs"));
        stack.add_named(&bar, Some("entry"));
        let suggestions = gtk::ListBox::builder()
            .selection_mode(gtk::SelectionMode::Single)
            .activate_on_single_click(true)
            .focusable(false)
            .css_classes(["path-suggestions"])
            .build();
        let scroll = gtk::ScrolledWindow::builder()
            .child(&suggestions)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .max_content_height(280)
            .focusable(false)
            .propagate_natural_height(true)
            .build();
        super::scroll::SmoothScroll::attach(&scroll, data, None);
        let popup = gtk::Popover::builder()
            .child(&scroll)
            .autohide(false)
            .has_arrow(false)
            .position(gtk::PositionType::Bottom)
            .css_classes(["path-popup"])
            .build();
        popup.set_parent(&entry);
        Self {
            stack,
            entry,
            close,
            spinner,
            suggestions,
            scroll,
            popup,
            matches: RefCell::new(Vec::new()),
            cache: RefCell::new(None),
            debounce: RefCell::new(None),
            request: RefCell::new(None),
        }
    }

    fn editing(&self) -> bool {
        self.stack.visible_child_name().as_deref() == Some("entry")
    }

    fn cancel(&self) {
        self.spinner.set_visible(false);
        if let Some(timer) = self.debounce.take() {
            timer.remove();
        }
        if let Some(task) = self.request.take() {
            task.abort();
        }
    }

    fn reset_suggestions(&self) {
        self.popup.popdown();
        self.clear_suggestions();
    }

    fn clear_suggestions(&self) {
        self.matches.borrow_mut().clear();
        while let Some(row) = self.suggestions.first_child() {
            self.suggestions.remove(&row);
        }
    }

    fn selected(&self) -> Option<Completion> {
        let index = self.suggestions.selected_row()?.index() as usize;
        self.matches.borrow().get(index).cloned()
    }
}

impl Drop for PathEditor {
    fn drop(&mut self) {
        self.cancel();
        self.popup.unparent();
    }
}

impl Window {
    pub(super) fn setup_path_editor(&self) {
        let Some(window) = self.window.upgrade() else {
            return;
        };
        let editor = &self.path_editor;
        let edit = gio::SimpleAction::new("edit-path", None);
        let weak = self.weak.clone();
        edit.connect_activate(move |_, _| {
            if let Some(state) = weak.upgrade() {
                state.open_path_editor();
            }
        });
        window.add_action(&edit);

        let weak = self.weak.clone();
        editor.close.connect_clicked(move |_| {
            if let Some(state) = weak.upgrade() {
                state.close_path_editor();
            }
        });
        editor.entry.connect_icon_release(|entry, position| {
            if position == gtk::EntryIconPosition::Secondary {
                entry.set_text("");
            }
        });
        let weak = self.weak.clone();
        editor.entry.connect_changed(move |_| {
            if let Some(state) = weak.upgrade() {
                state.queue_path_suggestions();
            }
        });
        let weak = self.weak.clone();
        editor.entry.connect_activate(move |_| {
            if let Some(state) = weak.upgrade() {
                if let Some(completion) = state.path_editor.selected() {
                    state.open_path_completion(completion);
                } else {
                    state.submit_path();
                }
            }
        });
        let weak = self.weak.clone();
        editor.suggestions.connect_row_activated(move |_, row| {
            if let Some(state) = weak.upgrade() {
                let completion = state
                    .path_editor
                    .matches
                    .borrow()
                    .get(row.index() as usize)
                    .cloned();
                if let Some(completion) = completion {
                    state.open_path_completion(completion);
                }
            }
        });
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = self.weak.clone();
        keys.connect_key_pressed(move |_, key, _, mods| {
            let Some(state) = weak.upgrade() else {
                return glib::Propagation::Proceed;
            };
            let editor = &state.path_editor;
            match key {
                gdk::Key::Escape => state.close_path_editor(),
                gdk::Key::Tab if !mods.contains(gdk::ModifierType::SHIFT_MASK) => {
                    let completion = editor
                        .selected()
                        .or_else(|| editor.matches.borrow().first().cloned());
                    let Some(completion) = completion else {
                        return glib::Propagation::Proceed;
                    };
                    editor.entry.set_text(&completion.input);
                    editor.entry.set_position(-1);
                }
                gdk::Key::Down | gdk::Key::Up if editor.popup.is_visible() => {
                    let selected = editor.suggestions.selected_row();
                    let next = if key == gdk::Key::Down {
                        selected.as_ref().map_or(0, |r| r.index() + 1)
                    } else {
                        selected
                            .as_ref()
                            .map_or(editor.matches.borrow().len() as i32 - 1, |r| r.index() - 1)
                    };
                    if next < 0 {
                        editor.suggestions.unselect_all();
                    } else if let Some(row) = editor.suggestions.row_at_index(next) {
                        editor.suggestions.select_row(Some(&row));
                        if let Some(bounds) = row.compute_bounds(&editor.suggestions) {
                            editor.scroll.vadjustment().clamp_page(
                                f64::from(bounds.y()),
                                f64::from(bounds.y() + bounds.height()),
                            );
                        }
                    }
                }
                _ => return glib::Propagation::Proceed,
            }
            glib::Propagation::Stop
        });
        editor.entry.add_controller(keys);
    }

    fn open_path_editor(&self) {
        let editor = &self.path_editor;
        if !editor.editing() {
            let file = self.current();
            let mut location = file
                .path()
                .and_then(|path| path.to_str().map(str::to_owned))
                .unwrap_or_else(|| file.uri().to_string());
            if !location.ends_with('/') {
                location.push('/');
            }
            editor.entry.set_text(&location);
            editor.stack.set_visible_child_name("entry");
            self.queue_path_suggestions();
        }
        editor.entry.grab_focus();
        editor.entry.set_position(-1);
    }

    pub(super) fn close_path_editor(&self) {
        let editor = &self.path_editor;
        if !editor.editing() {
            return;
        }
        editor.cancel();
        editor.reset_suggestions();
        editor.cache.take();
        editor.stack.set_visible_child_name("breadcrumbs");
    }

    fn queue_path_suggestions(&self) {
        let editor = &self.path_editor;
        if !editor.editing() {
            return;
        }
        editor.cancel();
        editor.entry.remove_css_class("error");
        let input = editor.entry.text();
        let (prefix, leaf) = completion_parts(&input);
        let parent = resolve_path(&self.current(), prefix);
        let choices = editor
            .cache
            .borrow()
            .as_ref()
            .filter(|(folder, _)| folder.equal(&parent))
            .map(|(_, entries)| completions(entries, prefix, leaf, self.show_hidden.get()));
        if let Some(choices) = choices {
            self.show_path_suggestions(choices);
            return;
        }
        editor.reset_suggestions();
        let weak = self.weak.clone();
        editor.debounce.replace(Some(glib::timeout_add_local_once(
            Duration::from_millis(85),
            move || {
                if let Some(state) = weak.upgrade() {
                    state.path_editor.debounce.take();
                    state.complete_path();
                }
            },
        )));
    }

    fn complete_path(&self) {
        let editor = &self.path_editor;
        let input = editor.entry.text();
        let (prefix, _) = completion_parts(&input);
        let parent = resolve_path(&self.current(), prefix);
        let archive = self.archive_for(&parent);
        editor.spinner.set_visible(true);
        let weak = self.weak.clone();
        editor
            .request
            .replace(Some(glib::spawn_future_local(async move {
                let entries = if let Some(archive) = archive {
                    match archive.scan(&parent, |_, _| {}).await {
                        Ok(entries) => {
                            files::sort_entries(entries, files::SortOrder::default()).await
                        }
                        Err(error) => Err(error),
                    }
                } else {
                    files::read_folder(&parent).await
                };
                let Some(state) = weak.upgrade() else {
                    return;
                };
                let editor = &state.path_editor;
                editor.request.take();
                editor.spinner.set_visible(false);
                if let Ok(entries) = entries {
                    let (prefix, leaf) = completion_parts(&input);
                    let choices = completions(&entries, prefix, leaf, state.show_hidden.get());
                    editor.cache.replace(Some((parent, entries)));
                    state.show_path_suggestions(choices);
                }
            })));
    }

    fn show_path_suggestions(&self, choices: Vec<Completion>) {
        let editor = &self.path_editor;
        if choices.is_empty() || !editor.editing() {
            editor.reset_suggestions();
            return;
        }
        editor.clear_suggestions();
        for choice in &choices {
            let label = gtk::Label::builder()
                .xalign(0.0)
                .ellipsize(gtk::pango::EllipsizeMode::Middle)
                .build();
            label.set_markup(&format!(
                "<span alpha=\"60%\">{}</span>{}",
                glib::markup_escape_text(&choice.prefix),
                glib::markup_escape_text(&choice.suffix)
            ));
            let row = gtk::ListBoxRow::builder()
                .child(&label)
                .focusable(false)
                .build();
            editor.suggestions.append(&row);
        }
        editor.matches.replace(choices);
        editor.suggestions.unselect_all();
        editor.popup.set_width_request(editor.entry.width() + 16);
        editor.popup.popup();
    }

    fn open_path_completion(&self, completion: Completion) {
        self.close_path_editor();
        self.open_entry(&completion.entry);
    }

    fn submit_path(&self) {
        let editor = &self.path_editor;
        let input = editor.entry.text();
        if input.is_empty() {
            return;
        }
        editor.cancel();
        editor.reset_suggestions();
        let file = resolve_path(&self.current(), &input);
        let archive = self.archive_for(&file);
        editor.spinner.set_visible(true);
        let weak = self.weak.clone();
        editor
            .request
            .replace(Some(glib::spawn_future_local(async move {
                let result = if let Some(archive) = archive {
                    archive.entry(&file).map(|entry| entry.info).ok_or_else(|| {
                        glib::Error::new(
                            gio::IOErrorEnum::NotFound,
                            &tr("Item not found in the archive."),
                        )
                    })
                } else {
                    file.query_info_future(
                        files::ATTRIBUTES,
                        gio::FileQueryInfoFlags::NONE,
                        glib::Priority::DEFAULT,
                    )
                    .await
                };
                let Some(state) = weak.upgrade() else {
                    return;
                };
                state.path_editor.request.take();
                state.path_editor.spinner.set_visible(false);
                match result {
                    Ok(info) => {
                        state.close_path_editor();
                        state.open_entry(&Entry { file, info });
                    }
                    Err(error) => {
                        state.path_editor.entry.add_css_class("error");
                        state.toast(&format!("{}: {error}", tr("Could not open location")));
                    }
                }
            })));
    }
}

fn resolve_path(base: &gio::File, input: &str) -> gio::File {
    if input.contains("://") && glib::Uri::parse_scheme(input).is_some() {
        gio::File::for_uri(input)
    } else if input == "~" {
        gio::File::for_path(glib::home_dir())
    } else if let Some(relative) = input.strip_prefix("~/") {
        gio::File::for_path(glib::home_dir().join(relative.trim_start_matches('/')))
    } else if Path::new(input).is_absolute() {
        gio::File::for_path(input)
    } else if input.is_empty() {
        base.clone()
    } else {
        base.resolve_relative_path(input)
    }
}

fn completion_parts(input: &str) -> (&str, &str) {
    let boundary = input.rfind('/').map_or(0, |index| index + 1);
    input.split_at(boundary)
}

fn completions(entries: &[Entry], prefix: &str, leaf: &str, show_hidden: bool) -> Vec<Completion> {
    let uri = prefix.contains("://");
    let decoded = uri
        .then(|| glib::Uri::unescape_string(leaf, Some("/")))
        .flatten();
    let leaf = decoded.as_deref().unwrap_or(leaf);
    let query = glib::casefold(leaf);
    entries
        .iter()
        .filter_map(|entry| {
            if entry.is_hidden() && !show_hidden && !leaf.starts_with('.') {
                return None;
            }
            let basename = entry.file.basename()?;
            let display_name = entry.name();
            let utf8 = basename.to_str();
            let name = utf8.unwrap_or(&display_name);
            if !glib::casefold(name).starts_with(query.as_str()) {
                return None;
            }
            let slash = if entry.is_folder() { "/" } else { "" };
            let suffix = format!("{name}{slash}");
            let input = if uri || utf8.is_none() {
                format!("{}{slash}", entry.file.uri())
            } else {
                format!("{prefix}{suffix}")
            };
            Some(Completion {
                entry: entry.clone(),
                input,
                prefix: prefix.to_string(),
                suffix,
            })
        })
        .take(MAX_SUGGESTIONS)
        .collect()
}
