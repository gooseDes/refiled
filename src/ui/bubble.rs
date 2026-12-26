use super::{
    Window,
    canvas::{Payload, drag_source},
    motion::{self, Feel},
    views::update_icon,
};
use crate::{
    files::{self, Entry},
    storage::Point,
};
use adw::prelude::AdwApplicationWindowExt;
use gettextrs::gettext as tr;
use gtk::{gio, glib, graphene, prelude::*};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

pub struct Bubble {
    pub anchor: String,
    pub widget: gtk::Box,
    pub loader: glib::JoinHandle<()>,
    _monitor: Option<super::folder_watch::FolderWatch>,
    reload: Option<glib::SourceId>,
    visual: Rc<BubbleVisual>,
    animation: RefCell<Option<adw::SpringAnimation>>,
}

#[derive(Clone, Copy, Default)]
struct Geometry {
    anchor: Point,
    top_left: Point,
    size: Point,
}

struct BubbleVisual {
    layer: gtk::Fixed,
    widget: gtk::Box,
    geometry: Cell<Geometry>,
    value: Cell<f64>,
    interactive: Cell<bool>,
}

impl BubbleVisual {
    fn draw(&self, value: f64) {
        self.value.set(value);
        // Leave the originating folder clickable until the card has moved away from it.
        self.layer
            .set_can_target(self.interactive.get() && value >= 0.60);
        let Geometry {
            anchor,
            top_left,
            size,
        } = self.geometry.get();
        let center = motion::lerp(anchor, top_left.plus(size.scale(0.5)), value);
        let scale = Point::new(
            (0.38 + 0.62 * value).max(0.15),
            (0.24 + 0.76 * value).max(0.15),
        );
        let half = Point::new(size.x * scale.x / 2.0, size.y * scale.y / 2.0);
        let top_left = center.minus(half);
        self.layer
            .set_margin_start(top_left.x.round().max(0.0) as i32);
        self.layer
            .set_margin_top(top_left.y.round().max(0.0) as i32);
        motion::transform(&self.layer, &self.widget, Point::default(), scale);
        self.widget.set_opacity((value * 1.5).clamp(0.0, 1.0));
    }
}

impl Window {
    pub(super) fn setup_bubble(&self) {
        let Some(window) = self.window.upgrade() else {
            return;
        };
        let click = gtk::GestureClick::new();
        click.set_button(0);
        click.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = self.weak.clone();
        click.connect_pressed(move |gesture, _, x, y| {
            let Some(state) = weak.upgrade() else {
                return;
            };
            let location = graphene::Point::new(x as f32, y as f32);
            let keep_open = state.bubble.borrow().as_ref().is_some_and(|bubble| {
                let Some(widget) = gesture.widget() else {
                    return false;
                };
                if widget
                    .compute_point(&bubble.widget, &location)
                    .is_some_and(|point| {
                        point.x() >= 0.0
                            && point.y() >= 0.0
                            && point.x() < bubble.widget.width() as f32
                            && point.y() < bubble.widget.height() as f32
                    })
                {
                    return true;
                }
                widget
                    .compute_point(&state.canvas.root, &location)
                    .is_some_and(|point| {
                        state
                            .canvas
                            .match_item(
                                &state.layout.borrow(),
                                Point::new(point.x().into(), point.y().into()),
                            )
                            .is_some_and(|uri| uri == bubble.anchor)
                    })
            });
            if !keep_open {
                state.close_bubble();
            }
        });
        window.add_controller(click);
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = self.weak.clone();
        keys.connect_key_pressed(move |_, key, _, _| {
            if key == gtk::gdk::Key::Escape
                && let Some(state) = weak.upgrade()
                && state
                    .window
                    .upgrade()
                    .is_some_and(|window| window.visible_dialog().is_none())
                && state.bubble.borrow().is_some()
            {
                state.close_bubble();
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        window.add_controller(keys);
    }

    pub(super) fn close_bubble(&self) {
        if let Some(bubble) = self.bubble.take() {
            bubble.loader.abort();
            if let Some(reload) = bubble.reload {
                reload.remove();
            }
            motion::cancel(&bubble.animation);
            let visual = bubble.visual;
            visual.interactive.set(false);
            visual.layer.set_can_target(false);
            let canvas = self.canvas.root.clone();
            let from = visual.value.get();
            let frame = visual.clone();
            motion::play(
                &self.body,
                Feel::Surface,
                from,
                0.0,
                move |value| frame.draw(value),
                move || {
                    canvas.remove_overlay(&visual.layer);
                },
            );
        }
    }

    pub(super) fn position_bubble(&self) {
        let bubble = self.bubble.borrow();
        let Some(bubble) = bubble.as_ref() else {
            return;
        };
        let layout = self.layout.borrow();
        let Some(world) = layout.positions.get(&bubble.anchor) else {
            return;
        };
        let point = layout.screen(*world);
        let width = self.canvas.root.width();
        let height = self.canvas.root.height();
        let card_width = (width - 16).clamp(200, 290);
        let card_height = (height - 16).clamp(120, 224);
        let x = (point.x as i32 - card_width / 2).clamp(8, (width - card_width - 8).max(8));
        let above = point.y as i32 - (45.0 * layout.zoom) as i32 - card_height;
        let below = point.y as i32 + (45.0 * layout.zoom) as i32;
        let y = if above >= 8 { above } else { below }.clamp(8, (height - card_height - 8).max(8));
        bubble.widget.set_size_request(card_width, card_height);
        bubble.visual.geometry.set(Geometry {
            anchor: point,
            top_left: Point::new(x.into(), y.into()),
            size: Point::new(card_width.into(), card_height.into()),
        });
        bubble.visual.draw(bubble.visual.value.get());
    }

    pub(super) fn open_bubble(&self, entry: &Entry) {
        if self
            .bubble
            .borrow()
            .as_ref()
            .is_some_and(|bubble| bubble.anchor == entry.uri())
        {
            return;
        }
        self.close_bubble();
        let widget = gtk::Box::new(gtk::Orientation::Vertical, 8);
        widget.set_halign(gtk::Align::Start);
        widget.set_valign(gtk::Align::Start);
        widget.add_css_class("folder-bubble");
        let title = gtk::Label::builder()
            .label(entry.name())
            .xalign(0.0)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .css_classes(["heading"])
            .build();
        widget.append(&title);
        let model = gio::ListStore::new::<glib::BoxedAnyObject>();
        let factory = gtk::SignalListItemFactory::new();
        let folder_name = entry.name().to_string();
        let weak = self.weak.clone();
        factory.connect_setup(move |_, object| {
            let item = object.downcast_ref::<gtk::ListItem>().unwrap();
            let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
            row.add_css_class("file-row");
            row.append(&gtk::Image::new());
            row.append(
                &gtk::Label::builder()
                    .xalign(0.0)
                    .ellipsize(gtk::pango::EllipsizeMode::End)
                    .build(),
            );
            let item_ref = item.downgrade();
            let from = folder_name.clone();
            let source = drag_source(&row, move || {
                let object = item_ref
                    .upgrade()?
                    .item()
                    .and_downcast::<glib::BoxedAnyObject>()?;
                let entry = object.borrow::<Entry>().clone();
                Some(Payload {
                    entry,
                    from_folder: Some(from.clone()),
                })
            });
            let state = weak.clone();
            let message = tr("Move from {}").replace("{}", &folder_name);
            source.connect_drag_begin(move |_, _| {
                if let Some(state) = state.upgrade() {
                    state.drag_hint.set_label(&message);
                    state.hint_presence.show(&state.body, true);
                }
            });
            let state = weak.clone();
            source.connect_drag_end(move |_, _, _| {
                if let Some(state) = state.upgrade() {
                    state.hint_presence.show(&state.body, false);
                }
            });
            row.add_controller(source);
            Window::file_row_menu(&row, item, weak.clone());
            item.set_child(Some(&row));
        });
        factory.connect_bind(|_, object| {
            let item = object.downcast_ref::<gtk::ListItem>().unwrap();
            let row = item.child().and_downcast::<gtk::Box>().unwrap();
            let image = row.first_child().and_downcast::<gtk::Image>().unwrap();
            let label = image.next_sibling().and_downcast::<gtk::Label>().unwrap();
            let object = item.item().and_downcast::<glib::BoxedAnyObject>().unwrap();
            let entry = object.borrow::<Entry>();
            super::views::mark_hidden(&row, entry.is_hidden());
            update_icon(&image, &entry, 22);
            label.set_label(&entry.name());
        });
        let view = gtk::ListView::new(
            Some(gtk::NoSelection::new(Some(model.clone()))),
            Some(factory),
        );
        let list = self.scroller(&view);
        widget.append(&list);
        let location = entry.file.clone();
        let label = gtk::Label::new(None);
        label.set_wrap(true);
        label.add_css_class("dim-label");
        label.set_visible(false);
        widget.append(&label);
        let activity = super::loading_indicator(&tr("Loading files…"));
        widget.append(&activity);
        let loader = load_contents(
            location.clone(),
            model.clone(),
            label.clone(),
            activity.clone(),
            self.show_hidden.get(),
            self.sort_for_folder(&location),
        );
        let monitor = if self.uses_remote_storage(&location) {
            None
        } else {
            let weak = self.weak.clone();
            let uri = entry.uri().to_string();
            super::folder_watch::FolderWatch::start(location.clone(), move |event| {
                if matches!(event, super::folder_watch::Event::Ready) && model.n_items() == 0 {
                    return;
                }
                if let Some(state) = weak.upgrade()
                    && let Some(bubble) = state
                        .bubble
                        .borrow_mut()
                        .as_mut()
                        .filter(|bubble| bubble.anchor == uri && bubble.reload.is_none())
                {
                    let (weak, location, model, label, activity, uri) = (
                        weak.clone(),
                        location.clone(),
                        model.clone(),
                        label.clone(),
                        activity.clone(),
                        uri.clone(),
                    );
                    bubble.reload = Some(glib::timeout_add_local_once(
                        std::time::Duration::from_millis(160),
                        move || {
                            if let Some(state) = weak.upgrade()
                                && let Some(bubble) = state
                                    .bubble
                                    .borrow_mut()
                                    .as_mut()
                                    .filter(|bubble| bubble.anchor == uri)
                            {
                                bubble.reload.take();
                                bubble.loader.abort();
                                bubble.loader = load_contents(
                                    location.clone(),
                                    model,
                                    label,
                                    activity,
                                    state.show_hidden.get(),
                                    state.sort_for_folder(&location),
                                );
                            }
                        },
                    ));
                }
            })
        };
        let layer = gtk::Fixed::new();
        layer.set_halign(gtk::Align::Start);
        layer.set_valign(gtk::Align::Start);
        self.canvas.root.add_overlay(&layer);
        self.canvas.root.set_clip_overlay(&layer, true);
        let visual = Rc::new(BubbleVisual {
            layer,
            widget: widget.clone(),
            geometry: Cell::new(Geometry::default()),
            value: Cell::new(0.0),
            interactive: Cell::new(true),
        });
        visual.layer.put(&widget, 0.0, 0.0);
        self.bubble.replace(Some(Bubble {
            anchor: entry.uri().to_string(),
            widget,
            loader,
            _monitor: monitor,
            reload: None,
            visual: visual.clone(),
            animation: RefCell::new(None),
        }));
        self.position_bubble();
        let animation = motion::play(
            &self.body,
            Feel::Surface,
            0.0,
            1.0,
            move |value| visual.draw(value),
            || {},
        );
        if let Some(bubble) = self.bubble.borrow().as_ref() {
            bubble.animation.replace(animation);
        }
    }
}

fn load_contents(
    folder: gio::File,
    model: gio::ListStore,
    label: gtk::Label,
    activity: gtk::Box,
    show_hidden: bool,
    sort: files::SortOrder,
) -> glib::JoinHandle<()> {
    activity.set_visible(true);
    glib::spawn_future_local(async move {
        let result = files::read_sorted_folder(&folder, sort).await;
        activity.set_visible(false);
        match result {
            Ok(entries) => {
                let entries: Vec<_> = entries
                    .into_iter()
                    .filter(|entry| show_hidden || !entry.is_hidden())
                    .map(glib::BoxedAnyObject::new)
                    .collect();
                model.splice(0, model.n_items(), &entries);
                label.set_label(&tr("Folder is empty"));
                label.set_visible(entries.is_empty());
            }
            Err(error) => {
                label.set_label(&error.to_string());
                label.set_visible(true);
            }
        }
    })
}
