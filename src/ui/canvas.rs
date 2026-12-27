use super::{
    Window,
    hero::{IconPose, Landing},
    icon_button,
    motion::{self, Feel},
    notes::{NOTE_HEIGHT, NOTE_WIDTH, NoteRequest, Notes},
    operations::{Change, Job},
    preview,
    views::update_icon,
};
use crate::{
    files::{Entry, Move},
    physics,
    storage::{Layout, Point},
};
use gettextrs::gettext as tr;
use gtk::{gdk, gio, glib, prelude::*};
use std::{
    cell::{Cell, RefCell},
    collections::{BTreeMap, BTreeSet, HashSet, VecDeque},
    rc::{Rc, Weak},
    time::Instant,
};

const TILE_WIDTH: f64 = 104.0;
const TILE_HEIGHT: f64 = 82.0;

fn tile_size(zoom: f64) -> Point {
    Point::new(
        ((TILE_WIDTH - 8.0) * zoom).max(16.0),
        ((TILE_HEIGHT - 8.0) * zoom).max(16.0),
    )
}

fn free_tile_positions(layout: &Layout, center: Point) -> impl Iterator<Item = Point> + use<> {
    let width = TILE_WIDTH.max(16.0 / layout.zoom);
    let height = TILE_HEIGHT.max(16.0 / layout.zoom);
    let step = Point::new(width + 12.0, height + 12.0);
    let mut blocked = HashSet::new();
    let mut reserve = |position: Point, occupied_width: f64, occupied_height: f64| {
        let offset = position.minus(center);
        let half_width = (width + occupied_width) / 2.0 + 6.0;
        let half_height = (height + occupied_height) / 2.0 + 6.0;
        let left = ((offset.x - half_width) / step.x).ceil() as i32;
        let right = ((offset.x + half_width) / step.x).floor() as i32;
        let top = ((offset.y - half_height) / step.y).ceil() as i32;
        let bottom = ((offset.y + half_height) / step.y).floor() as i32;
        for column in left..=right {
            for row in top..=bottom {
                blocked.insert((column, row));
            }
        }
    };
    for position in layout.positions.values() {
        reserve(*position, width, height);
    }
    for note in &layout.notes {
        reserve(
            note.position
                .plus(Point::new(NOTE_WIDTH / 2.0, NOTE_HEIGHT / 2.0)),
            NOTE_WIDTH,
            NOTE_HEIGHT,
        );
    }
    std::iter::once((0, 0))
        .chain((1_i32..).flat_map(|ring| {
            (0..ring).chain(-ring..0).flat_map(move |offset| {
                [
                    (ring, offset),
                    (-offset, ring),
                    (-ring, -offset),
                    (offset, -ring),
                ]
            })
        }))
        .filter(move |cell| !blocked.contains(cell))
        .map(move |(x, y)| center.plus(Point::new(f64::from(x) * step.x, f64::from(y) * step.y)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::Note;

    #[test]
    fn extracted_tiles_avoid_files_notes_and_each_other() {
        let center = Point::new(-24.0, 18.0);
        let obstacle = Point::new(125.0, 42.0);
        let note = Point::new(-140.0, 83.0);
        let layout = Layout {
            positions: BTreeMap::from([("archive".into(), center), ("existing".into(), obstacle)]),
            notes: vec![Note {
                id: "note".into(),
                position: note,
                text: "Keep clear".into(),
            }],
            ..Layout::default()
        };
        let mut occupied = vec![center, obstacle];
        for point in free_tile_positions(&layout, center).take(80) {
            assert!(occupied.iter().all(|other| {
                (point.x - other.x).abs() >= TILE_WIDTH || (point.y - other.y).abs() >= TILE_HEIGHT
            }));
            assert!(
                point.x + TILE_WIDTH / 2.0 <= note.x
                    || point.x - TILE_WIDTH / 2.0 >= note.x + NOTE_WIDTH
                    || point.y + TILE_HEIGHT / 2.0 <= note.y
                    || point.y - TILE_HEIGHT / 2.0 >= note.y + NOTE_HEIGHT
            );
            occupied.push(point);
        }
    }
}

impl Window {
    pub(super) fn place_files_near(
        &self,
        folder: &gio::File,
        anchor: Point,
        files: Vec<gio::File>,
    ) {
        let place = |layout: &mut Layout, viewport: Option<Point>| {
            let mut positions = free_tile_positions(layout, anchor);
            let mut nearby: Vec<_> = positions.by_ref().take(files.len()).collect();
            if let Some(viewport) = viewport {
                let fits = |position: Point| {
                    let p = layout.screen(position);
                    let half_width = (TILE_WIDTH * layout.zoom).max(16.0) / 2.0;
                    let half_height = (TILE_HEIGHT * layout.zoom).max(16.0) / 2.0;
                    p.x >= half_width
                        && p.y >= half_height
                        && p.x <= viewport.x - half_width
                        && p.y <= viewport.y - half_height
                };
                if fits(anchor) && nearby.iter().any(|&position| !fits(position)) {
                    // Prefer visible spaces nearby when the archive is at the edge of the canvas.
                    nearby.extend(positions.take(24));
                    nearby.sort_by_key(|&position| !fits(position));
                }
            }
            layout.positions.extend(
                files
                    .into_iter()
                    .zip(nearby)
                    .map(|(file, position)| (file.uri().to_string(), position)),
            );
        };
        if self.current().equal(folder) {
            // A listing started before copying finished may still be missing some of the files.
            self.cancel_reload();
            place(
                &mut self.layout.borrow_mut(),
                Some(Point::new(
                    f64::from(self.canvas.root.width()),
                    f64::from(self.canvas.root.height()),
                )),
            );
            self.schedule_save();
        } else {
            place(
                self.data
                    .borrow_mut()
                    .folders
                    .entry(folder.uri().to_string())
                    .or_default(),
                None,
            );
            self.schedule_data_save();
        }
    }
}

#[derive(Clone)]
pub struct Payload {
    pub entry: Entry,
    pub from_folder: Option<String>,
}

pub struct Canvas {
    pub root: gtk::Overlay,
    backdrop: gtk::DrawingArea,
    fixed: gtk::Fixed,
    notes: Notes,
    rubber_layer: gtk::Fixed,
    rubber: gtk::Box,
    rubber_presence: motion::Presence,
    fit: gtk::Button,
    nodes: RefCell<BTreeMap<String, CanvasItem>>,
    preview_jobs: Cell<usize>,
    pub selected: RefCell<BTreeSet<String>>,
    gesture: RefCell<Option<Motion>>,
    pointer: Cell<Point>,
    drag_origin: Cell<Point>,
    samples: RefCell<VecDeque<(Instant, Point)>>,
    target: RefCell<Option<String>>,
    flight: RefCell<Option<Flight>>,
    flight_tick: RefCell<Option<gtk::TickCallbackId>>,
    stopped_click: Cell<bool>,
    camera_motion: RefCell<Option<adw::SpringAnimation>>,
    camera_target: Cell<Option<(Point, f64)>>,
    lift: Cell<f64>,
    lifted: RefCell<BTreeSet<String>>,
    lift_motion: RefCell<Option<adw::SpringAnimation>>,
}

struct CanvasItem {
    entry: Entry,
    widget: gtk::Box,
    icon: gtk::Image,
    label: gtk::Label,
    thumbnail: Rc<RefCell<Thumbnail>>,
}

#[derive(Default)]
enum Thumbnail {
    #[default]
    New,
    Loading,
    Unavailable,
    Ready(gtk::gdk_pixbuf::Pixbuf),
}

struct Flight {
    anchor: String,
    original: Vec<(String, Point)>,
    velocity: Point,
    time: Instant,
}

enum Motion {
    Pan(Point),
    Select,
    Items {
        anchor: String,
        original: Vec<(String, Point)>,
    },
}

impl Canvas {
    pub fn new() -> Self {
        let root = gtk::Overlay::new();
        root.add_css_class("workspace");
        root.set_hexpand(true);
        root.set_vexpand(true);
        root.set_size_request(260, -1);
        root.set_overflow(gtk::Overflow::Hidden);
        let backdrop = gtk::DrawingArea::new();
        backdrop.set_focusable(true);
        root.set_child(Some(&backdrop));
        let fixed = gtk::Fixed::new();
        fixed.set_can_target(false);
        root.add_overlay(&fixed);
        root.set_clip_overlay(&fixed, true);
        let rubber_layer = motion::layer(&root);
        let rubber = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        rubber.set_can_target(false);
        rubber.add_css_class("rubberband");
        rubber.set_visible(false);
        let rubber_presence = motion::Presence::decoration(&rubber);
        rubber_layer.put(&rubber, 0.0, 0.0);
        let notes = Notes::attach(&root);
        let fit = icon_button("zoom-fit-best-symbolic", &tr("Show all canvas items"));
        fit.add_css_class("osd");
        fit.set_halign(gtk::Align::End);
        fit.set_valign(gtk::Align::Start);
        fit.set_margin_top(12);
        fit.set_margin_end(12);
        root.add_overlay(&fit);
        Self {
            root,
            backdrop,
            fixed,
            notes,
            rubber_layer,
            rubber,
            rubber_presence,
            fit,
            nodes: RefCell::new(BTreeMap::new()),
            preview_jobs: Cell::new(0),
            selected: RefCell::new(BTreeSet::new()),
            gesture: RefCell::new(None),
            pointer: Cell::new(Point::default()),
            drag_origin: Cell::new(Point::default()),
            samples: RefCell::new(VecDeque::new()),
            target: RefCell::new(None),
            flight: RefCell::new(None),
            flight_tick: RefCell::new(None),
            stopped_click: Cell::new(false),
            camera_motion: RefCell::new(None),
            camera_target: Cell::new(None),
            lift: Cell::new(0.0),
            lifted: RefCell::new(BTreeSet::new()),
            lift_motion: RefCell::new(None),
        }
    }

    pub fn setup(&self, weak: Weak<Window>) {
        let state = weak.clone();
        self.fit.connect_clicked(move |_| {
            if let Some(state) = state.upgrade() {
                state.fit_canvas();
            }
        });
        let state = weak.clone();
        self.backdrop.set_draw_func(move |area, cr, width, height| {
            let Some(state) = state.upgrade() else {
                return;
            };
            let layout = state.layout.borrow();
            let step = 24.0 * layout.zoom.max(0.75);
            let color = area.color();
            cr.set_source_rgba(
                color.red().into(),
                color.green().into(),
                color.blue().into(),
                0.20,
            );
            let mut x = layout.camera.x.rem_euclid(step);
            while x < f64::from(width) {
                let mut y = layout.camera.y.rem_euclid(step);
                while y < f64::from(height) {
                    cr.rectangle(x, y, 1.25, 1.25);
                    y += step;
                }
                x += step;
            }
            let _ = cr.fill();
        });
        let state = weak.clone();
        self.backdrop.connect_resize(move |_, _, _| {
            if let Some(state) = state.upgrade() {
                state.draw_canvas();
            }
        });
        let motion = gtk::EventControllerMotion::new();
        let state = weak.clone();
        motion.connect_motion(move |_, x, y| {
            if let Some(state) = state.upgrade() {
                state.canvas.pointer.set(Point::new(x, y));
            }
        });
        self.root.add_controller(motion);
        let scroll = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::VERTICAL);
        let state = weak.clone();
        scroll.connect_scroll(move |controller, _, dy| {
            if !controller
                .current_event_state()
                .contains(gdk::ModifierType::CONTROL_MASK)
            {
                return glib::Propagation::Proceed;
            }
            if dy != 0.0
                && let Some(state) = state.upgrade()
            {
                let scale = if controller.unit() == gdk::ScrollUnit::Surface {
                    0.003
                } else {
                    0.16
                };
                state.zoom_canvas(state.canvas.pointer.get(), (-scale * dy).exp());
            }
            glib::Propagation::Stop
        });
        self.root.add_controller(scroll);

        let pinch = gtk::GestureZoom::new();
        let state = weak.clone();
        let last_scale = Rc::new(Cell::new(1.0));
        let initial_scale = last_scale.clone();
        pinch.connect_begin(move |_, _| {
            initial_scale.set(1.0);
            if let Some(state) = state.upgrade() {
                state.interrupt_camera();
            }
        });
        let state = weak.clone();
        pinch.connect_scale_changed(move |pinch, scale| {
            let (Some(state), Some((x, y))) = (state.upgrade(), pinch.bounding_box_center()) else {
                return;
            };
            if !scale.is_finite() || scale <= 0.0 {
                return;
            }
            pinch.set_state(gtk::EventSequenceState::Claimed);
            let factor = scale / last_scale.replace(scale);
            let mut layout = state.layout.borrow_mut();
            let zoom = layout.zoom * factor;
            layout.zoom_at(Point::new(x, y), zoom);
            drop(layout);
            state.draw_canvas();
            state.schedule_save();
        });
        self.root.add_controller(pinch);

        let drag = gtk::GestureDrag::new();
        drag.set_button(0);
        let claimed = Rc::new(Cell::new(false));
        let reset_claimed = claimed.clone();
        let state = weak.clone();
        drag.connect_drag_begin(move |drag, x, y| {
            reset_claimed.set(false);
            let button = drag.current_button();
            if button != 1 && button != 2 {
                drag.set_state(gtk::EventSequenceState::Denied);
                return;
            }
            if let Some(state) = state.upgrade() {
                state.begin_canvas_drag(Point::new(x, y), drag.current_event_state(), button == 2);
            }
        });
        let state = weak.clone();
        drag.connect_drag_update(move |drag, x, y| {
            if (claimed.get() || x.hypot(y) >= 5.0)
                && let Some(state) = state.upgrade()
                && state.canvas.gesture.borrow().is_some()
            {
                drag.set_state(gtk::EventSequenceState::Claimed);
                claimed.set(true);
                state.update_canvas_drag(Point::new(x, y));
            }
        });
        let state = weak.clone();
        drag.connect_drag_end(move |_, x, y| {
            if let Some(state) = state.upgrade() {
                state.finish_canvas_drag(state.canvas.drag_origin.get(), Point::new(x, y));
            }
        });
        let state = weak.clone();
        drag.connect_cancel(move |_, _| {
            if let Some(state) = state.upgrade() {
                state.canvas.cancel_rubberband();
            }
        });
        self.backdrop.add_controller(drag);

        let state = weak.clone();
        let source = drag_source(&self.backdrop, weak.clone(), false, move |source, point| {
            let state = state.upgrade()?;
            if !source
                .current_event_state()
                .contains(gdk::ModifierType::CONTROL_MASK)
                || state.in_archive()
                || state.in_trash()
                || state.canvas.gesture.borrow().is_some()
            {
                return None;
            }
            let uri = state.canvas_item_at(point)?;
            let entry = state.canvas.entry(&uri)?;
            let files = state.context_files(&entry, true);
            Some((
                Payload {
                    entry,
                    from_folder: None,
                },
                files,
            ))
        });
        self.backdrop.add_controller(source);

        let menu = gtk::GestureClick::new();
        menu.set_button(3);
        let state = weak.clone();
        menu.connect_pressed(move |gesture, _, x, y| {
            let (Some(state), Some(widget)) = (state.upgrade(), gesture.widget()) else {
                return;
            };
            let screen = Point::new(x, y);
            let layout = state.layout.borrow();
            if let Some(id) = state.canvas.notes.hit(&layout, screen) {
                state.note_menu(&widget, x, y, id);
                return;
            }
            let uri = state.canvas.match_item(&layout, screen);
            if let Some(entry) = uri.and_then(|uri| state.canvas.entry(&uri)) {
                state.file_menu(&widget, &entry, x, y, true);
            } else {
                state.empty_menu(&widget, x, y, Some(layout.world(screen)));
            }
        });
        self.backdrop.add_controller(menu);

        let click = gtk::GestureClick::new();
        click.set_button(1);
        click.connect_released(move |gesture, count, x, y| {
            if let Some(state) = weak.upgrade() {
                state.click_canvas(Point::new(x, y), count, gesture.current_event_state());
            }
        });
        self.backdrop.add_controller(click);
    }

    pub fn bind(&self, layout: &Layout, entries: &[Entry], show_hidden: bool) {
        let expected: BTreeMap<_, _> = entries
            .iter()
            .take(if layout.positions.is_empty() {
                0
            } else {
                entries.len()
            })
            .filter(|entry| {
                (show_hidden || !entry.is_hidden())
                    && layout.positions.contains_key(entry.uri().as_str())
            })
            .map(|entry| (entry.uri().to_string(), entry.clone()))
            .collect();
        let mut nodes = self.nodes.borrow_mut();
        nodes.retain(|uri, item| {
            if expected.contains_key(uri) {
                true
            } else {
                self.fixed.remove(&item.widget);
                false
            }
        });
        for (uri, entry) in expected {
            if let Some(item) = nodes.get_mut(&uri) {
                if preview::source_changed(&item.entry, &entry) {
                    item.thumbnail = Rc::default();
                    if !item.widget.has_css_class("cut-item") {
                        update_icon(&item.icon, &entry, item.icon.pixel_size());
                    }
                }
                item.label.set_label(&entry.name());
                super::views::mark_hidden(&item.widget, entry.is_hidden());
                item.entry = entry;
                continue;
            }
            let widget = gtk::Box::new(gtk::Orientation::Vertical, 2);
            widget.set_can_target(false);
            widget.add_css_class("canvas-item");
            super::views::mark_hidden(&widget, entry.is_hidden());
            let icon = gtk::Image::new();
            icon.set_halign(gtk::Align::Center);
            icon.set_can_target(false);
            update_icon(&icon, &entry, 44);
            let label = gtk::Label::builder()
                .label(entry.name())
                .ellipsize(gtk::pango::EllipsizeMode::End)
                .max_width_chars(10)
                .build();
            label.set_can_target(false);
            widget.append(&icon);
            widget.append(&label);
            self.fixed.put(&widget, 0.0, 0.0);
            nodes.insert(
                uri,
                CanvasItem {
                    entry,
                    widget,
                    icon,
                    label,
                    thumbnail: Rc::default(),
                },
            );
        }
    }

    fn draw_preview(&self, item: &CanvasItem, size: i32, resized: bool, window: &Weak<Window>) {
        if item.entry.is_folder()
            || item.widget.has_css_class("cut-item")
            || window
                .upgrade()
                .is_none_or(|state| state.uses_remote_storage(&item.entry.file))
        {
            return;
        }
        let mut thumbnail = item.thumbnail.borrow_mut();
        match &*thumbnail {
            Thumbnail::Ready(image) if resized || item.icon.paintable().is_none() => {
                preview::show(&item.icon, image, size);
            }
            Thumbnail::New if self.preview_jobs.get() < 3 => {
                if !preview::available(&item.entry) {
                    *thumbnail = Thumbnail::Unavailable;
                    return;
                }
                *thumbnail = Thumbnail::Loading;
                self.preview_jobs.set(self.preview_jobs.get() + 1);
                let entry = item.entry.clone();
                let thumbnail = Rc::downgrade(&item.thumbnail);
                let window = window.clone();
                glib::spawn_future_local(async move {
                    if thumbnail.strong_count() > 0 {
                        let activity = window.upgrade().map(|state| state.loading_thumbnail());
                        let image = preview::load(&entry, true).await;
                        drop(activity);
                        if let Some(thumbnail) = thumbnail.upgrade() {
                            thumbnail
                                .replace(image.map_or(Thumbnail::Unavailable, Thumbnail::Ready));
                        }
                    }
                    if let Some(state) = window.upgrade() {
                        let jobs = &state.canvas.preview_jobs;
                        jobs.set(jobs.get() - 1);
                        state.canvas.draw(&state.layout.borrow(), &state.weak);
                    }
                });
            }
            _ => {}
        }
    }

    pub(super) fn has_focus(&self) -> bool {
        self.backdrop.has_focus()
    }

    pub(super) fn focus(&self) {
        self.backdrop.grab_focus();
    }

    pub(super) fn select_all(&self) {
        self.selected
            .replace(self.nodes.borrow().keys().cloned().collect());
    }

    fn cancel_rubberband(&self) -> bool {
        if matches!(*self.gesture.borrow(), Some(Motion::Select)) {
            self.gesture.take();
            self.rubber_presence.show(&self.root, false);
            return true;
        }
        false
    }

    pub(super) fn clear_selection(&self) -> bool {
        let active = self.cancel_rubberband();
        if active || !self.selected.borrow().is_empty() {
            self.selected.borrow_mut().clear();
            return true;
        }
        false
    }

    pub(super) fn mark_cut(&self, clipboard: &super::clipboard::FileClipboard) {
        for (uri, item) in self.nodes.borrow().iter() {
            let cut = clipboard.is_cut(uri);
            if item.widget.has_css_class("cut-item") != cut {
                super::views::update_cut_icon(
                    &item.widget,
                    &item.icon,
                    &item.entry,
                    item.icon.pixel_size(),
                    cut,
                );
            }
        }
    }

    pub fn match_item(&self, layout: &Layout, screen: Point) -> Option<String> {
        let half = tile_size(layout.zoom).scale(0.5);
        self.nodes
            .borrow()
            .keys()
            .rev()
            .find(|uri| {
                layout.positions.get(*uri).is_some_and(|position| {
                    let offset = screen.minus(layout.screen(*position));
                    offset.x.abs() <= half.x && offset.y.abs() <= half.y
                })
            })
            .cloned()
    }

    pub(super) fn icon(&self, uri: &str) -> Option<gtk::Image> {
        self.nodes.borrow().get(uri).map(|item| item.icon.clone())
    }

    pub fn entry(&self, uri: &str) -> Option<Entry> {
        self.nodes.borrow().get(uri).map(|item| item.entry.clone())
    }

    pub fn draw(&self, layout: &Layout, window: &Weak<Window>) {
        let width = f64::from(self.root.width());
        let height = f64::from(self.root.height());
        self.notes.draw(layout, width, height);
        let selected = self.selected.borrow();
        let lifted = self.lifted.borrow();
        let Point {
            x: tile_width,
            y: tile_height,
        } = tile_size(layout.zoom);
        for (uri, item) in self.nodes.borrow().iter() {
            let widget = &item.widget;
            let Some(point) = layout.positions.get(uri) else {
                widget.set_visible(false);
                continue;
            };
            let p = layout.screen(*point);
            let visible = p.x >= -tile_width
                && p.x < width + tile_width
                && p.y >= -tile_height
                && p.y < height + tile_height;
            widget.set_visible(visible);
            if visible {
                let icon = &item.icon;
                let size = (44.0 * layout.zoom).max(9.0) as i32;
                item.label.set_visible(layout.zoom >= 0.52);
                let resized = icon.pixel_size() != size;
                if resized {
                    icon.set_pixel_size(size);
                }
                if layout.open {
                    self.draw_preview(item, size, resized, window);
                }
                widget.set_width_request(tile_width as i32);
                widget.set_height_request(tile_height as i32);
                let lift = if lifted.contains(uri) {
                    self.lift.get()
                } else {
                    0.0
                };
                let scale = Point::new(1.0 + 0.10 * lift, 1.0 + 0.14 * lift);
                motion::transform(
                    &self.fixed,
                    widget,
                    p.minus(Point::new(
                        tile_width * scale.x / 2.0,
                        tile_height * scale.y / 2.0 + 4.0 * lift,
                    )),
                    scale,
                );
                if lift > 0.05 {
                    widget.add_css_class("lifted");
                } else {
                    widget.remove_css_class("lifted");
                }
                if self.target.borrow().as_ref() == Some(uri) {
                    widget.add_css_class("canvas-target");
                } else {
                    widget.remove_css_class("canvas-target");
                }
                if selected.contains(uri) {
                    widget.add_css_class("selected");
                } else {
                    widget.remove_css_class("selected");
                }
            }
        }
        self.backdrop.queue_draw();
    }
}

impl Window {
    pub(super) fn setup_canvas(&self) {
        self.canvas.setup(self.weak.clone());
        let weak = self.weak.clone();
        self.canvas_button.connect_clicked(move |_| {
            if let Some(state) = weak.upgrade() {
                let open = !state.layout.borrow().open;
                state.set_canvas_open(open);
            }
        });
        let drop = gtk::DropTarget::new(glib::BoxedAnyObject::static_type(), gdk::DragAction::COPY);
        let weak = self.weak.clone();
        drop.connect_accept(move |_, drop| {
            weak.upgrade().is_some_and(|state| {
                local_drag(drop)
                    .is_some_and(|drag| drag.placement && drag.origin.ptr_eq(&state.weak))
            })
        });
        drop.set_preload(true);
        let weak = self.weak.clone();
        drop.connect_motion(move |drop, x, _| {
            let Some(state) = weak.upgrade() else {
                return gdk::DragAction::empty();
            };
            let folder = local_drag_payload(drop).is_some_and(|payload| payload.entry.is_folder());
            let open = state.layout.borrow().open;
            let edge = !open && folder && x <= 30.0;
            state.drop_presence.show(&state.body, edge);
            if edge || (open && x <= f64::from(state.canvas.root.width())) {
                gdk::DragAction::COPY
            } else {
                gdk::DragAction::empty()
            }
        });
        let weak = self.weak.clone();
        drop.connect_leave(move |_| {
            if let Some(state) = weak.upgrade() {
                state.drop_presence.show(&state.body, false);
            }
        });
        let weak = self.weak.clone();
        drop.connect_drop(move |_, value, x, y| {
            let (Some(state), Some(payload)) = (weak.upgrade(), drag_payload(value)) else {
                return false;
            };
            state.drop_presence.show(&state.body, false);
            let open = state.layout.borrow().open;
            if !open {
                if x > 30.0 || !payload.entry.is_folder() || payload.from_folder.is_some() {
                    return false;
                }
                state.set_canvas_open(true);
            } else if x > f64::from(state.canvas.root.width()) {
                return false;
            }
            state.drop_payload(&payload, Point::new(x, y))
        });
        self.body.add_controller(drop);
        self.panel
            .add_controller(self.file_drop_target(|state, _| Some((state.current(), None))));
        self.canvas
            .root
            .add_controller(self.file_drop_target(|state, screen| {
                let folder = state
                    .canvas_item_at(screen)
                    .and_then(|uri| state.canvas.entry(&uri))
                    .filter(Entry::is_folder);
                Some(match folder {
                    Some(entry) => (entry.file, None),
                    None => (state.current(), Some(state.layout.borrow().world(screen))),
                })
            }));
    }

    fn drop_payload(&self, payload: &Payload, screen: Point) -> bool {
        if self.in_archive() || self.archive_contains(&payload.entry.file) {
            return false;
        }
        if payload.from_folder.is_some() {
            if let Some(movement) = Move::into(&payload.entry.file, &self.current()) {
                let position = self.layout.borrow().world(screen);
                self.enqueue(Job::Move(vec![Change {
                    movement,
                    from_position: None,
                    to_position: Some(position),
                    visual: Some((payload.entry.clone(), Some(screen))),
                }]));
                return true;
            }
            return false;
        }
        if payload
            .entry
            .file
            .parent()
            .is_none_or(|parent| !parent.equal(&self.current()))
        {
            return false;
        }
        self.place_on_canvas(&payload.entry, screen);
        true
    }

    fn place_on_canvas(&self, entry: &Entry, screen: Point) {
        let uri = entry.uri().to_string();
        let mut layout = self.layout.borrow_mut();
        let world = layout.world(screen);
        layout.positions.insert(uri.clone(), world);
        drop(layout);
        self.update_files();
        self.transfer(
            entry,
            IconPose {
                center: screen,
                size: 42.0,
            },
            Landing::Canvas(uri, world),
        );
        self.schedule_save();
    }

    fn set_canvas_open(&self, open: bool) {
        if !open {
            self.close_bubble();
            self.stop_flight();
            self.interrupt_camera();
        }
        self.layout.borrow_mut().open = open;
        self.refresh_canvas_visibility(true);
        self.update_files();
        self.schedule_save();
    }

    pub(super) fn refresh_canvas_visibility(&self, animated: bool) {
        let open = self.layout.borrow().open;
        self.canvas_button.set_tooltip_text(Some(&if open {
            tr("Close canvas")
        } else {
            tr("Open canvas")
        }));
        if open {
            self.canvas_button.add_css_class("suggested-action");
        } else {
            self.canvas_button.remove_css_class("suggested-action");
        }
        self.drop_presence.show(&self.body, false);

        let was_animating = motion::cancel(&self.pane_motion);
        let was_visible = self.canvas.root.is_visible();
        if !was_animating && was_visible && !open && self.panes.is_mapped() {
            self.pane_width.set(self.panes.position());
        }
        let available = self.body.width();
        let expanded = if available > 0 {
            self.pane_width.get().clamp(0, (available - 228).max(0))
        } else {
            self.pane_width.get()
        };
        let panes = self.panes.clone();
        let canvas = self.canvas.root.clone();
        let settle = move || {
            canvas.set_visible(open);
            panes.set_shrink_start_child(false);
            panes.set_position(expanded);
        };
        if !animated || !motion::enabled(&self.body) {
            // A folder change between two expanded canvases should keep the user's sash.
            if !was_animating && was_visible && open && self.panes.is_mapped() {
                return;
            }
            settle();
            return;
        }
        let from = if was_visible {
            self.panes.position()
        } else {
            0
        };
        let to = if open { expanded } else { 0 };
        self.panes.set_shrink_start_child(true);
        self.panes.set_position(from);
        self.canvas.root.set_visible(true);
        let panes = self.panes.clone();
        self.pane_motion.replace(motion::play(
            &self.body,
            Feel::Layout,
            0.0,
            1.0,
            move |t| {
                panes.set_position(
                    (f64::from(from) + f64::from(to - from) * t)
                        .round()
                        .max(0.0) as i32,
                )
            },
            settle,
        ));
    }

    pub(super) fn interrupt_camera(&self) {
        if motion::cancel(&self.canvas.camera_motion) {
            self.canvas.camera_target.set(None);
            self.schedule_save();
        }
    }

    pub(super) fn move_camera(&self, camera: Point, zoom: f64) {
        motion::cancel(&self.canvas.camera_motion);
        let (from, from_zoom) = {
            let layout = self.layout.borrow();
            (layout.camera, layout.zoom)
        };
        self.canvas.camera_target.set(Some((camera, zoom)));
        let weak = self.weak.clone();
        let done = self.weak.clone();
        self.canvas.camera_motion.replace(motion::play(
            &self.canvas.root,
            Feel::Layout,
            0.0,
            1.0,
            move |t| {
                if let Some(state) = weak.upgrade() {
                    let mut layout = state.layout.borrow_mut();
                    layout.camera = motion::lerp(from, camera, t);
                    layout.zoom =
                        (from_zoom + (zoom - from_zoom) * t).max(from_zoom.min(zoom) * 0.5);
                    drop(layout);
                    state.draw_canvas();
                }
            },
            move || {
                if let Some(state) = done.upgrade() {
                    state.canvas.camera_target.set(None);
                    state.schedule_save();
                }
            },
        ));
    }

    pub(super) fn zoom_canvas(&self, anchor: Point, factor: f64) {
        let (camera, zoom) = self.canvas.camera_target.get().unwrap_or_else(|| {
            let layout = self.layout.borrow();
            (layout.camera, layout.zoom)
        });
        let mut target = Layout {
            camera,
            zoom,
            ..Layout::default()
        };
        target.zoom_at(anchor, zoom * factor);
        if target.zoom != zoom {
            self.move_camera(target.camera, target.zoom);
        }
    }

    fn set_lift(&self, group: Option<&[(String, Point)]>) {
        motion::cancel(&self.canvas.lift_motion);
        let to = if let Some(group) = group {
            self.canvas
                .lifted
                .replace(group.iter().map(|(uri, _)| uri.clone()).collect());
            1.0
        } else {
            0.0
        };
        let weak = self.weak.clone();
        let done = self.weak.clone();
        self.canvas.lift_motion.replace(motion::play(
            &self.canvas.root,
            Feel::Object,
            self.canvas.lift.get(),
            to,
            move |value| {
                if let Some(state) = weak.upgrade() {
                    state.canvas.lift.set(value);
                    state.draw_canvas();
                }
            },
            move || {
                if to == 0.0
                    && let Some(state) = done.upgrade()
                {
                    state.canvas.lifted.borrow_mut().clear();
                }
            },
        ));
    }

    pub(super) fn draw_canvas(&self) {
        self.canvas.draw(&self.layout.borrow(), &self.weak);
        self.position_bubble();
    }

    pub(super) fn fit_canvas(&self) {
        let layout = self.layout.borrow();
        let tile_radius = Point::new(TILE_WIDTH / 2.0, TILE_HEIGHT / 2.0);
        let mut points = layout
            .positions
            .values()
            .flat_map(|point| [point.minus(tile_radius), point.plus(tile_radius)])
            .chain(layout.notes.iter().flat_map(|note| {
                [
                    note.position,
                    note.position.plus(Point::new(NOTE_WIDTH, NOTE_HEIGHT)),
                ]
            }));
        let Some(first) = points.next() else {
            drop(layout);
            self.move_camera(Point::default(), 1.0);
            return;
        };
        let (low, high) = points.fold((first, first), |(low, high), p| {
            (
                Point::new(low.x.min(p.x), low.y.min(p.y)),
                Point::new(high.x.max(p.x), high.y.max(p.y)),
            )
        });
        let width = f64::from(self.canvas.root.width());
        let height = f64::from(self.canvas.root.height());
        let span = high.minus(low);
        let zoom = ((width - 32.0) / span.x)
            .min((height - 32.0) / span.y)
            .clamp(f64::MIN_POSITIVE, 1.5);
        let camera = Point::new(width / 2.0, height / 2.0).minus(high.plus(low).scale(zoom / 2.0));
        drop(layout);
        self.move_camera(camera, zoom);
    }

    fn canvas_item_at(&self, screen: Point) -> Option<String> {
        let layout = self.layout.borrow();
        if self.canvas.notes.hit(&layout, screen).is_some() {
            return None;
        }
        self.canvas.match_item(&layout, screen)
    }

    fn begin_canvas_drag(&self, start: Point, modifiers: gdk::ModifierType, pan: bool) {
        self.interrupt_camera();
        self.canvas.backdrop.grab_focus();
        self.canvas.drag_origin.set(start);
        self.canvas.stopped_click.set(false);
        if pan {
            self.canvas
                .gesture
                .replace(Some(Motion::Pan(self.layout.borrow().camera)));
            return;
        }
        let clicked = self.canvas_item_at(start);
        if clicked.is_some()
            && modifiers.contains(gdk::ModifierType::CONTROL_MASK)
            && !self.in_archive()
            && !self.in_trash()
        {
            self.canvas.gesture.take();
            return;
        }
        if let Some(flight) = self.canvas.flight.borrow().as_ref()
            && clicked
                .as_ref()
                .is_some_and(|uri| flight.original.iter().any(|(member, _)| member == uri))
        {
            self.canvas.stopped_click.set(true);
        }
        if self.canvas.stopped_click.get() {
            self.stop_flight();
        }
        self.canvas.samples.borrow_mut().clear();
        self.record_drag(Point::default());
        let layout = self.layout.borrow();
        let motion = if let Some(anchor) = clicked {
            let selection = self.canvas.selected.borrow();
            let original = if selection.contains(&anchor) {
                selection
                    .iter()
                    .filter_map(|uri| layout.positions.get(uri).map(|p| (uri.clone(), *p)))
                    .collect()
            } else {
                vec![(anchor.clone(), layout.positions[&anchor])]
            };
            Motion::Items { anchor, original }
        } else {
            Motion::Select
        };
        self.canvas.gesture.replace(Some(motion));
    }

    fn update_canvas_drag(&self, offset: Point) {
        self.canvas.stopped_click.set(false);
        if matches!(
            self.canvas.gesture.borrow().as_ref(),
            Some(Motion::Items { .. })
        ) {
            self.stop_flight();
        }
        self.record_drag(offset);
        let has_lift = !self.canvas.lifted.borrow().is_empty();
        if !has_lift
            && let Some(Motion::Items { original, .. }) = self.canvas.gesture.borrow().as_ref()
        {
            self.set_lift(Some(original));
        }
        let (returning, bookmarking) =
            if let Some(Motion::Items { anchor, .. }) = self.canvas.gesture.borrow().as_ref() {
                let end = self.canvas.drag_origin.get().plus(offset);
                let folder = self
                    .canvas
                    .entry(anchor)
                    .is_some_and(|entry| entry.is_folder());
                (
                    self.over_canvas_drop(&self.panel, end),
                    folder && self.over_canvas_drop(&self.bookmarks, end),
                )
            } else {
                (false, false)
            };
        self.set_return_highlight(returning);
        self.set_bookmark_highlight(bookmarking);
        let mut layout = self.layout.borrow_mut();
        match self.canvas.gesture.borrow().as_ref() {
            Some(Motion::Pan(camera)) => layout.camera = camera.plus(offset),
            Some(Motion::Items { anchor, original }) => {
                let delta = offset.scale(layout.zoom.recip());
                for (uri, p) in original {
                    layout.positions.insert(uri.clone(), p.plus(delta));
                }
                let velocity = self.throw_velocity();
                let path = physics::stopping_distance(
                    velocity.scale(layout.zoom.recip()),
                    physics::STOP_SPEED / layout.zoom,
                );
                let hit = (!returning && !bookmarking)
                    .then(|| {
                        self.hit(&layout, anchor, original, path)
                            .map(|(uri, _)| uri)
                    })
                    .flatten();
                self.canvas.target.replace(hit);
            }
            Some(Motion::Select) => {
                let start = self.canvas.drag_origin.get();
                let end = start.plus(offset);
                let low = Point::new(start.x.min(end.x), start.y.min(end.y));
                let high = Point::new(start.x.max(end.x), start.y.max(end.y));
                let size = high.minus(low);
                self.canvas
                    .rubber_layer
                    .move_(&self.canvas.rubber, low.x, low.y);
                self.canvas
                    .rubber
                    .set_size_request(size.x as i32, size.y as i32);
                self.canvas.rubber_presence.show(&self.canvas.root, true);
                let half = tile_size(layout.zoom).scale(0.5);
                self.canvas.selected.replace(
                    self.canvas
                        .nodes
                        .borrow()
                        .keys()
                        .filter(|uri| {
                            layout.positions.get(*uri).is_some_and(|position| {
                                let p = layout.screen(*position);
                                p.x + half.x > low.x
                                    && p.x - half.x < high.x
                                    && p.y + half.y > low.y
                                    && p.y - half.y < high.y
                            })
                        })
                        .cloned()
                        .collect(),
                );
            }
            None => {}
        }
        drop(layout);
        self.draw_canvas();
    }

    fn finish_canvas_drag(&self, start: Point, offset: Point) {
        self.canvas.rubber_presence.show(&self.canvas.root, false);
        self.set_lift(None);
        let gesture = self.canvas.gesture.take();
        self.canvas.target.take();
        self.set_return_highlight(false);
        self.set_bookmark_highlight(false);
        if offset.length() < 5.0 {
            return;
        }
        if let Some(Motion::Items { anchor, original }) = gesture {
            let end = start.plus(offset);
            if self.over_canvas_drop(&self.bookmarks, end)
                && let Some(entry) = self.canvas.entry(&anchor).filter(Entry::is_folder)
            {
                self.modify_bookmark(entry.file, false);
                let mut layout = self.layout.borrow_mut();
                for (uri, position) in original {
                    layout.positions.insert(uri, position);
                }
            } else if self.over_canvas_drop(&self.panel, end) {
                let items: Vec<_> = original
                    .iter()
                    .filter_map(|(uri, _)| {
                        let entry = self.canvas.entry(uri)?;
                        let world = *self.layout.borrow().positions.get(uri)?;
                        Some((entry, self.canvas_pose_at(world)))
                    })
                    .collect();
                let mut layout = self.layout.borrow_mut();
                for (uri, _) in original {
                    layout.positions.remove(&uri);
                    self.canvas.selected.borrow_mut().remove(&uri);
                }
                drop(layout);
                self.update_files();
                if let Some(view) = self
                    .file_views
                    .visible_child()
                    .and_downcast::<gtk::ScrolledWindow>()
                    .and_then(|scroller| scroller.child())
                {
                    view.grab_focus();
                }
                for (entry, from) in items {
                    self.transfer(&entry, from, Landing::List(entry.uri().to_string()));
                }
            } else {
                let layout = self.layout.borrow();
                let direct = self.hit(&layout, &anchor, &original, Point::default());
                let velocity = self.throw_velocity().scale(layout.zoom.recip());
                let fast = velocity.length() * layout.zoom >= physics::THROW_SPEED;
                drop(layout);
                if let Some((uri, _)) = direct {
                    if let Some(target) = self.canvas.entry(&uri) {
                        self.move_group(&original, &target);
                    }
                } else if fast {
                    self.start_flight(anchor, original, velocity);
                }
            }
        }
        self.draw_canvas();
        self.schedule_save();
    }

    fn over_canvas_drop(&self, target: &impl IsA<gtk::Widget>, point: Point) -> bool {
        self.canvas
            .root
            .compute_point(
                target,
                &gtk::graphene::Point::new(point.x as f32, point.y as f32),
            )
            .is_some_and(|point| {
                point.x() >= 0.0
                    && point.y() >= 0.0
                    && point.x() < target.width() as f32
                    && point.y() < target.height() as f32
            })
    }

    fn set_return_highlight(&self, shown: bool) {
        if shown {
            self.panel.add_css_class("return-drop");
        } else {
            self.panel.remove_css_class("return-drop");
        }
    }

    fn record_drag(&self, offset: Point) {
        let now = Instant::now();
        let mut samples = self.canvas.samples.borrow_mut();
        while samples
            .front()
            .is_some_and(|(time, _)| now.duration_since(*time).as_millis() > 105)
        {
            samples.pop_front();
        }
        samples.push_back((now, offset));
    }

    fn throw_velocity(&self) -> Point {
        let samples = self.canvas.samples.borrow();
        let (Some((start, first)), Some((end, last))) = (samples.front(), samples.back()) else {
            return Point::default();
        };
        let elapsed = end.duration_since(*start).as_secs_f64();
        if elapsed <= 0.004 || end.elapsed().as_millis() > 90 {
            return Point::default();
        }
        let delta = last.minus(*first);
        let velocity = delta.scale(elapsed.recip());
        if velocity.length() < physics::THROW_SPEED {
            Point::default()
        } else {
            velocity.scale((2800.0 / velocity.length()).min(1.0))
        }
    }

    fn hit(
        &self,
        layout: &Layout,
        anchor: &str,
        group: &[(String, Point)],
        delta: Point,
    ) -> Option<(String, f64)> {
        let center = layout.positions.get(anchor)?;
        let nodes = self.canvas.nodes.borrow();
        let members: HashSet<_> = group.iter().map(|(member, _)| member.as_str()).collect();
        let candidates = nodes.iter().filter_map(|(uri, item)| {
            if !item.entry.is_folder() || members.contains(uri.as_str()) {
                return None;
            }
            layout
                .positions
                .get(uri)
                .map(|point| (uri.as_str(), *point))
        });
        physics::first_contact(*center, delta, candidates)
            .map(|(uri, fraction)| (uri.to_string(), fraction))
    }

    pub(super) fn stop_flight(&self) {
        if let Some(tick) = self.canvas.flight_tick.take() {
            tick.remove();
        }
        if self.canvas.flight.take().is_some() {
            self.canvas.target.take();
            self.draw_canvas();
            self.schedule_save();
        }
    }

    fn start_flight(&self, anchor: String, original: Vec<(String, Point)>, velocity: Point) {
        let layout = self.layout.borrow();
        let path = physics::stopping_distance(velocity, physics::STOP_SPEED / layout.zoom);
        if !motion::enabled(&self.canvas.root) {
            let hit = self.hit(&layout, &anchor, &original, path);
            drop(layout);
            let mut layout = self.layout.borrow_mut();
            let travel = hit
                .as_ref()
                .map_or(path, |(_, contact)| path.scale(*contact));
            for (uri, _) in &original {
                if let Some(point) = layout.positions.get_mut(uri) {
                    *point = point.plus(travel);
                }
            }
            drop(layout);
            if let Some((uri, _)) = hit
                && let Some(target) = self.canvas.entry(&uri)
            {
                self.move_group(&original, &target);
            }
            return;
        }
        self.canvas.target.replace(
            self.hit(&layout, &anchor, &original, path)
                .map(|(uri, _)| uri),
        );
        drop(layout);
        self.canvas.flight.replace(Some(Flight {
            anchor,
            original,
            velocity,
            time: Instant::now(),
        }));
        let weak = self.weak.clone();
        let tick = self.canvas.root.add_tick_callback(move |_, _| {
            if let Some(state) = weak.upgrade() {
                state.step_flight()
            } else {
                glib::ControlFlow::Break
            }
        });
        self.canvas.flight_tick.replace(Some(tick));
    }

    fn step_flight(&self) -> glib::ControlFlow {
        let Some(mut flight) = self.canvas.flight.take() else {
            return glib::ControlFlow::Break;
        };
        let now = Instant::now();
        let elapsed = now.duration_since(flight.time).as_secs_f64().min(0.06);
        let mut layout = self.layout.borrow_mut();
        let cutoff = physics::STOP_SPEED / layout.zoom;
        let total = physics::stopping_distance(flight.velocity, cutoff);
        let (mut delta, velocity) = physics::coast(flight.velocity, elapsed);
        let terminal = delta.length() >= total.length();
        if terminal {
            delta = total;
        }
        let hit = self.hit(&layout, &flight.anchor, &flight.original, delta);
        if let Some((_, fraction)) = &hit {
            delta = delta.scale(*fraction);
        }
        for (uri, _) in &flight.original {
            if let Some(point) = layout.positions.get_mut(uri) {
                *point = point.plus(delta);
            }
        }
        if terminal || hit.is_some() {
            self.canvas.flight_tick.take();
            self.canvas.target.take();
            drop(layout);
            if let Some((uri, _)) = hit
                && let Some(target) = self.canvas.entry(&uri)
            {
                self.move_group(&flight.original, &target);
            }
            self.draw_canvas();
            self.schedule_save();
            glib::ControlFlow::Break
        } else {
            flight.velocity = velocity;
            flight.time = now;
            self.canvas.target.replace(
                self.hit(
                    &layout,
                    &flight.anchor,
                    &flight.original,
                    physics::stopping_distance(velocity, cutoff),
                )
                .map(|(uri, _)| uri),
            );
            drop(layout);
            self.canvas.flight.replace(Some(flight));
            self.draw_canvas();
            glib::ControlFlow::Continue
        }
    }

    fn move_group(&self, original: &[(String, Point)], target: &Entry) {
        let changes: Vec<_> = original
            .iter()
            .filter_map(|(uri, point)| {
                let entry = self.canvas.entry(uri)?;
                let movement = Move::into(&entry.file, &target.file)?;
                Some(Change {
                    movement,
                    from_position: Some(*point),
                    to_position: None,
                    visual: Some((entry, None)),
                })
            })
            .collect();
        if !changes.is_empty() {
            self.enqueue(Job::Move(changes));
        }
    }

    fn click_canvas(&self, screen: Point, count: i32, modifiers: gdk::ModifierType) {
        if self.canvas.stopped_click.replace(false) {
            return;
        }
        let layout = self.layout.borrow();
        if let Some(id) = self.canvas.notes.hit(&layout, screen) {
            drop(layout);
            if count == 2 {
                self.note_dialog(NoteRequest::Edit(id));
            }
            return;
        }
        let item = self.canvas.match_item(&layout, screen);
        drop(layout);
        if modifiers.contains(gdk::ModifierType::CONTROL_MASK) {
            if let Some(uri) = item {
                let mut selected = self.canvas.selected.borrow_mut();
                if !selected.remove(&uri) {
                    selected.insert(uri);
                }
            }
        } else {
            self.canvas.selected.borrow_mut().clear();
            if let Some(uri) = item {
                self.canvas.selected.borrow_mut().insert(uri.clone());
                if let Some(entry) = self.canvas.entry(&uri) {
                    if count == 2 {
                        self.close_bubble();
                        self.open_entry_from_double_click(&entry);
                    } else if entry.is_folder() {
                        self.open_bubble(&entry);
                    }
                }
            }
        }
        self.draw_canvas();
    }
}

#[derive(Clone)]
pub(super) struct LocalDrag {
    pub(super) origin: Weak<Window>,
    payload: Payload,
    placement: bool,
}

pub(super) fn local_drag(drop: &gdk::Drop) -> Option<LocalDrag> {
    let value = drop
        .drag()?
        .content()
        .value(glib::BoxedAnyObject::static_type())
        .ok()?;
    local_drag_from_value(&value)
}

fn local_drag_from_value(value: &glib::Value) -> Option<LocalDrag> {
    let object = value.get::<glib::BoxedAnyObject>().ok()?;
    let drag = object.try_borrow::<LocalDrag>().ok()?.clone();
    Some(drag)
}

pub(super) fn local_drag_payload(target: &gtk::DropTarget) -> Option<Payload> {
    Some(local_drag(&target.current_drop()?)?.payload)
}

pub(super) fn drag_payload(value: &glib::Value) -> Option<Payload> {
    Some(local_drag_from_value(value)?.payload)
}

pub(super) fn drag_source(
    widget: &impl IsA<gtk::Widget>,
    origin: Weak<Window>,
    placement: bool,
    prepare: impl Fn(&gtk::DragSource, Point) -> Option<(Payload, Vec<gio::File>)> + 'static,
) -> gtk::DragSource {
    let source = gtk::DragSource::new();
    source.set_actions(gdk::DragAction::COPY);
    let row = widget.upcast_ref::<gtk::Widget>();
    let weak = row.downgrade();
    source.connect_prepare(move |source, x, y| {
        let (payload, files) = prepare(source, Point::new(x, y))?;
        if let Some(row) = weak.upgrade() {
            let picture = super::rounded_icons::drag_icon(&row, &payload.entry.icon(), 42);
            source.set_icon(Some(&picture), 21, 21);
        }
        let local = LocalDrag {
            origin: origin.clone(),
            payload,
            placement,
        };
        Some(gdk::ContentProvider::new_union(&[
            gdk::ContentProvider::for_value(&glib::BoxedAnyObject::new(local).to_value()),
            super::file_drag::file_content(&files),
        ]))
    });
    let weak = row.downgrade();
    source.connect_drag_begin(move |_, _| {
        if let Some(row) = weak.upgrade() {
            row.add_css_class("native-drag");
        }
    });
    let weak = row.downgrade();
    source.connect_drag_end(move |_, _, _| {
        if let Some(row) = weak.upgrade() {
            row.remove_css_class("native-drag");
        }
    });
    source
}
