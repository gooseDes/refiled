use super::{Window, hero::IconPose, motion};
use crate::storage::Point;
use adw::prelude::*;
use gtk::{gdk, glib, graphene, gsk};
use std::{
    cell::{Cell, RefCell},
    collections::{HashMap, HashSet},
    rc::Rc,
};

const SWITCH_SECONDS: f64 = 0.22;
const OPEN_SECONDS: f64 = 0.24;
const REFLOW_SECONDS: f64 = 0.17;
const MAX_DELAY: f64 = 0.038;
const MAX_SPRITE_ITEMS: usize = 48;

mod surface {
    use gtk::{glib, graphene, gsk, prelude::*, subclass::prelude::*};
    use std::cell::RefCell;

    pub(super) struct Sprite {
        pub node: gsk::RenderNode,
        pub x: f32,
        pub y: f32,
        pub scale: f32,
        pub opacity: f64,
    }

    #[derive(Default)]
    pub struct Surface {
        pub(super) frame: RefCell<Vec<Sprite>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Surface {
        const NAME: &'static str = "RefiledFlightSurface";
        type Type = super::FlightSurface;
        type ParentType = gtk::Widget;
    }

    impl ObjectImpl for Surface {}

    impl WidgetImpl for Surface {
        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            for sprite in &*self.frame.borrow() {
                snapshot.save();
                snapshot.translate(&graphene::Point::new(sprite.x, sprite.y));
                snapshot.scale(sprite.scale, sprite.scale);
                if sprite.opacity < 1.0 {
                    snapshot.push_opacity(sprite.opacity);
                }
                snapshot.append_node(&sprite.node);
                if sprite.opacity < 1.0 {
                    snapshot.pop();
                }
                snapshot.restore();
            }
        }
    }
}

glib::wrapper! {
    pub struct FlightSurface(ObjectSubclass<surface::Surface>)
        @extends gtk::Widget, @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl FlightSurface {
    pub(super) fn attach(body: &gtk::Overlay) -> Self {
        let surface: Self = glib::Object::builder().build();
        surface.set_can_target(false);
        body.add_overlay(&surface);
        body.set_clip_overlay(&surface, true);
        surface
    }

    fn paint(&self, fill: impl FnOnce(&mut Vec<surface::Sprite>)) {
        use gtk::subclass::prelude::ObjectSubclassIsExt;
        let mut sprites = self.imp().frame.borrow_mut();
        sprites.clear();
        fill(&mut sprites);
        drop(sprites);
        self.queue_draw();
    }
}

#[derive(Clone, Copy)]
struct Placement {
    icon: IconPose,
    label: Point,
}

impl Placement {
    fn moved_from(self, previous: Self) -> bool {
        self.icon.center.minus(previous.icon.center).length() > 1.0
            || self.label.minus(previous.label).length() > 1.0
            || (self.icon.size - previous.icon.size).abs() > 1.0
    }
}

struct VisibleCell {
    position: u32,
    placement: Placement,
    icon: gtk::Image,
    label: gtk::Label,
    row: gtk::Widget,
}

pub(super) struct GridLayout {
    width: i32,
    left: f32,
    scroll: f64,
    icon_size: i32,
    items: u32,
    placements: HashMap<String, (u32, Placement)>,
}

enum Scene {
    Folder(Point),
    Switch(HashMap<String, Placement>),
    Reflow(HashMap<String, Placement>),
    Refresh {
        origins: HashMap<String, Placement>,
        before: HashSet<glib::GString>,
    },
}

struct MovingCell {
    uri: String,
    current: Cell<Placement>,
    icon: gtk::Image,
    label: Option<gtk::Label>,
    detail: Option<gtk::Widget>,
    icon_node: gsk::RenderNode,
    icon_half_size: Point,
    label_node: Option<gsk::RenderNode>,
    from: Placement,
    to: Placement,
    delay: f64,
    fade_in: bool,
    landed: Cell<bool>,
}

struct Stage {
    layer: gtk::Fixed,
    surface: FlightSurface,
    viewport: gtk::Widget,
    previous: RefCell<Option<gtk::Picture>>,
    cells: RefCell<Vec<MovingCell>>,
}

pub(super) struct Transition {
    stage: Rc<Stage>,
    tick: Option<gtk::TickCallbackId>,
}

impl Stage {
    fn remove_previous(&self) {
        if let Some(previous) = self.previous.take() {
            self.layer.remove(&previous);
        }
    }

    fn prepare(&self, window: &Window, scene: &Scene) {
        let mut cells = self.cells.borrow_mut();
        let mut visible: Vec<_> = window.visible_cells().into_iter().collect();
        visible.sort_by_key(|(_, cell)| cell.position);
        for (uri, target) in visible {
            if cells.len() >= MAX_SPRITE_ITEMS {
                break;
            }
            let to = target.placement;
            let (from, delay, fade_in) = match scene {
                Scene::Switch(origins) | Scene::Reflow(origins) => match origins.get(&uri) {
                    Some(source) if to.moved_from(*source) => (*source, 0.0, false),
                    _ => continue,
                },
                Scene::Refresh { origins, before } => {
                    if let Some(source) = origins.get(&uri).filter(|source| to.moved_from(**source))
                    {
                        (*source, 0.0, false)
                    } else if !before.contains(uri.as_str()) {
                        let offset = Point::new(0.0, 15.0);
                        (
                            Placement {
                                icon: IconPose {
                                    center: to.icon.center.plus(offset),
                                    size: to.icon.size * 0.85,
                                },
                                label: to.label.plus(offset),
                            },
                            0.0,
                            true,
                        )
                    } else {
                        continue;
                    }
                }
                Scene::Folder(origin) => {
                    let delay = to.icon.center.minus(*origin).length() / 15_000.0;
                    (
                        Placement {
                            icon: IconPose {
                                center: *origin,
                                size: 10.0,
                            },
                            label: origin.plus(Point::new(0.0, 8.0)),
                        },
                        delay.min(MAX_DELAY),
                        false,
                    )
                }
            };
            let Some(icon_node) = snapshot_cell_part(&target.row, &target.icon) else {
                continue;
            };
            let label_node = snapshot_cell_part(&target.row, &target.label);
            let icon_half_size = Point::new(
                f64::from(target.icon.width()) * 0.5,
                f64::from(target.icon.height()) * 0.5,
            );
            let detail = target.label.next_sibling();
            target.icon.set_opacity(0.0);
            if label_node.is_some() {
                target.label.set_opacity(0.0);
            }
            if let Some(detail) = &detail {
                detail.set_opacity(0.0);
            }
            cells.push(MovingCell {
                uri,
                current: Cell::new(from),
                icon: target.icon,
                label: label_node.as_ref().map(|_| target.label),
                detail,
                icon_node,
                icon_half_size,
                label_node,
                from,
                to,
                delay,
                fade_in,
                landed: Cell::new(false),
            });
        }
        self.viewport.set_opacity(1.0);
        self.remove_previous();
    }

    fn draw(&self, elapsed: f64, duration: f64, opening: bool) {
        let cells = self.cells.borrow();
        self.surface.paint(|sprites| {
            for cell in &*cells {
                if cell.landed.get() {
                    continue;
                }
                let t = ((elapsed - cell.delay) / duration).clamp(0.0, 1.0);
                let placement = flight_pose(cell.from, cell.to, t, opening);
                cell.current.set(placement);
                if t >= 1.0 {
                    cell.reveal();
                    continue;
                }
                let scale = placement.icon.size / cell.to.icon.size;
                let top_left = placement
                    .icon
                    .center
                    .minus(cell.icon_half_size.scale(scale));
                let reveal = if cell.fade_in {
                    (t * 2.5).min(1.0)
                } else if opening {
                    (0.38 + t * 4.0).min(1.0)
                } else {
                    1.0
                };
                sprites.push(surface::Sprite {
                    node: cell.icon_node.clone(),
                    x: top_left.x as f32,
                    y: top_left.y as f32,
                    scale: scale as f32,
                    opacity: reveal,
                });
                if let Some(node) = &cell.label_node {
                    sprites.push(surface::Sprite {
                        node: node.clone(),
                        x: placement.label.x as f32,
                        y: placement.label.y as f32,
                        scale: 1.0,
                        opacity: if opening { (t * 2.6).min(1.0) } else { reveal },
                    });
                }
            }
        });
    }

    fn finish(&self) {
        self.viewport.set_opacity(1.0);
        self.remove_previous();
        for cell in self.cells.take() {
            cell.reveal();
        }
        self.surface.paint(|_| {});
    }
}

impl MovingCell {
    fn reveal(&self) {
        if self.landed.replace(true) {
            return;
        }
        self.icon.set_opacity(1.0);
        if let Some(label) = &self.label {
            label.set_opacity(1.0);
        }
        if let Some(detail) = &self.detail {
            detail.set_opacity(1.0);
        }
    }
}

fn snapshot_cell_part(
    parent: &gtk::Widget,
    part: &impl IsA<gtk::Widget>,
) -> Option<gsk::RenderNode> {
    let origin = part.compute_point(parent, &graphene::Point::zero())?;
    let snapshot = gtk::Snapshot::new();
    snapshot.translate(&graphene::Point::new(-origin.x(), -origin.y()));
    parent.snapshot_child(part, &snapshot);
    snapshot.to_node()
}

fn flight_pose(from: Placement, to: Placement, t: f64, opening: bool) -> Placement {
    if t >= 1.0 {
        return to;
    }
    let delta = to.icon.center.minus(from.icon.center);
    let distance = delta.length();
    let direction = delta.scale(distance.max(1.0).recip());
    let normal = if opening {
        Point::new(direction.y * 0.6, -0.8)
    } else {
        let normal = Point::new(direction.y, -direction.x);
        let flip = if direction.x.abs() < 0.28 {
            normal.x < 0.0
        } else {
            normal.y > 0.0
        };
        if flip { normal.scale(-1.0) } else { normal }
    };
    // The arc shares the ease-out of the path and reaches zero velocity at the cell.
    let eased = 1.0 - (1.0 - t).powi(3);
    let bow = normal.scale(4.0 * eased * (1.0 - eased) * (distance * 0.16).min(47.0));
    Placement {
        icon: IconPose {
            center: motion::lerp(from.icon.center, to.icon.center, eased).plus(bow),
            size: from.icon.size + (to.icon.size - from.icon.size) * eased,
        },
        label: motion::lerp(from.label, to.label, eased).plus(bow),
    }
}

impl Window {
    fn file_viewport(&self) -> Option<(gtk::Widget, graphene::Rect)> {
        let viewport = self.file_views.visible_child()?;
        let rect = viewport.compute_bounds(&self.body)?;
        (viewport.is_mapped() && rect.width() > 0.0 && rect.height() > 0.0)
            .then_some((viewport, rect))
    }

    fn visible_cells(&self) -> HashMap<String, VisibleCell> {
        let Some((_, viewport)) = self.file_viewport() else {
            return HashMap::new();
        };
        let icons = if self.file_views.visible_child_name().as_deref() == Some("grid") {
            &self.grid_icons
        } else {
            &self.list_icons
        };
        icons
            .borrow()
            .iter()
            .filter_map(|(uri, bound)| {
                let icon = bound.image.upgrade()?;
                let position = bound.item.upgrade()?.position();
                let pose = self.icon_pose(&icon)?;
                if !viewport.contains_point(&graphene::Point::new(
                    pose.center.x as f32,
                    pose.center.y as f32,
                )) {
                    return None;
                }
                let label = icon.next_sibling().and_downcast::<gtk::Label>()?;
                let row = icon.parent()?;
                let bounds = label.compute_bounds(&self.body)?;
                Some((
                    uri.clone(),
                    VisibleCell {
                        position,
                        placement: Placement {
                            icon: pose,
                            label: Point::new(bounds.x().into(), bounds.y().into()),
                        },
                        icon,
                        label,
                        row,
                    },
                ))
            })
            .collect()
    }

    pub(super) fn stop_file_motion(&self) {
        if let Some(transition) = self.view_motion.take() {
            if let Some(tick) = transition.tick {
                tick.remove();
            }
            transition.stage.finish();
            self.resume_file_listing();
        }
    }

    fn resume_file_listing(&self) {
        if !self.reload_pending.get() {
            return;
        }
        let weak = self.weak.clone();
        glib::idle_add_local_once(move || {
            if let Some(state) = weak.upgrade()
                && state.view_motion.borrow().is_none()
                && state.reload_pending.replace(false)
            {
                state.load(false);
            }
        });
    }

    pub(super) fn folder_launch_origin(&self, uri: &str) -> Option<Point> {
        if !motion::enabled(&self.body) {
            return None;
        }
        let canvas_origin = self
            .layout
            .borrow()
            .open
            .then(|| self.canvas_pose(uri))
            .flatten();
        canvas_origin
            .or_else(|| {
                self.visible_cells()
                    .get(uri)
                    .map(|cell| cell.placement.icon)
            })
            .map(|pose| pose.center)
    }

    pub(super) fn watch_grid_layout(&self, grid: &gtk::GridView) {
        let connection = Rc::new(RefCell::new(
            None::<(gdk::FrameClock, glib::SignalHandlerId)>,
        ));
        let clock_connection = connection.clone();
        let weak = self.weak.clone();
        grid.connect_map(move |grid| {
            let Some(clock) = grid.frame_clock() else {
                return;
            };
            let grid = grid.downgrade();
            let weak = weak.clone();
            // GTK allocates its children in the layout phase before this after-handler.
            let handler = clock.connect_local("layout", true, move |_| {
                if let (Some(state), Some(grid)) = (weak.upgrade(), grid.upgrade()) {
                    state.grid_layout_changed(&grid);
                }
                None
            });
            clock_connection.replace(Some((clock, handler)));
        });
        let weak = self.weak.clone();
        grid.connect_unmap(move |_| {
            if let Some((clock, handler)) = connection.take() {
                clock.disconnect(handler);
            }
            if let Some(state) = weak.upgrade() {
                state.grid_layout.take();
            }
        });
    }

    fn grid_layout_changed(&self, grid: &gtk::GridView) {
        let Some((viewport, bounds)) = self.file_viewport() else {
            return;
        };
        if self.file_views.visible_child_name().as_deref() != Some("grid")
            || self.panel.visible_child_name().as_deref() != Some("files")
        {
            return;
        }
        let width = grid.width();
        if width <= 0 {
            return;
        }
        let scroll = viewport
            .downcast_ref::<gtk::ScrolledWindow>()
            .map_or(0.0, |window| window.vadjustment().value());
        let icon_size = self.file_icon_size(true);
        let items = self.store.n_items();
        if let Some(previous) = self.grid_layout.borrow_mut().as_mut()
            && previous.width == width
            && (previous.left - bounds.x()).abs() < 0.5
            && previous.icon_size == icon_size
            && previous.items == items
        {
            if (previous.scroll - scroll).abs() >= 0.5 {
                // Scrolling does not move items to new grid positions. Rebuild the
                // baseline once layout settles instead of collecting bounds each frame.
                previous.scroll = scroll;
                previous.placements.clear();
                return;
            }
            if !previous.placements.is_empty() {
                return;
            }
        }
        let placements = self
            .visible_cells()
            .into_iter()
            .map(|(uri, cell)| (uri, (cell.position, cell.placement)))
            .collect();
        let current = GridLayout {
            width,
            left: bounds.x(),
            scroll,
            icon_size,
            items,
            placements,
        };
        let previous = self.grid_layout.replace(Some(current));
        let Some(previous) = previous else {
            return;
        };
        if viewport.opacity() == 0.0 || !motion::enabled(&self.body) {
            return;
        }
        let mut origins = {
            let layouts = self.grid_layout.borrow();
            let current = layouts.as_ref().unwrap();
            let resized =
                previous.width != current.width || (previous.left - current.left).abs() >= 0.5;
            let scrolled = (previous.scroll - current.scroll).abs() >= 0.5;
            if scrolled
                && !resized
                && !previous.placements.iter().any(|(uri, (old_index, _))| {
                    current
                        .placements
                        .get(uri)
                        .is_some_and(|(new_index, _)| old_index != new_index)
                })
            {
                return;
            }
            previous
                .placements
                .into_iter()
                .filter_map(|(uri, (_, from))| {
                    let (_, to) = current.placements.get(&uri)?;
                    to.moved_from(from).then_some((uri, from))
                })
                .collect::<HashMap<_, _>>()
        };
        if !origins.is_empty() {
            self.use_in_flight_positions(&mut origins);
            self.stop_file_motion();
            self.start_file_motion(Scene::Reflow(origins), None);
        }
    }

    fn use_in_flight_positions(&self, origins: &mut HashMap<String, Placement>) {
        if let Some(transition) = self.view_motion.borrow().as_ref() {
            for cell in transition.stage.cells.borrow().iter() {
                if let Some(origin) = origins.get_mut(&cell.uri) {
                    *origin = cell.current.get();
                }
            }
        }
    }

    pub(super) fn show_loaded_files(&self, origin: Option<Point>) {
        let animate =
            origin.filter(|_| motion::enabled(&self.body) && self.search.scope.get().is_none());
        if animate.is_some() {
            self.panel
                .set_transition_type(gtk::StackTransitionType::None);
        }
        self.update_files();
        if let Some(origin) = animate {
            self.panel
                .set_transition_type(gtk::StackTransitionType::Crossfade);
            if self.panel.visible_child_name().as_deref() == Some("files") {
                self.start_file_motion(Scene::Folder(origin), None);
            }
        }
    }

    pub(super) fn show_refreshed_files(&self, previous: &[crate::files::Entry]) {
        let selected: HashSet<_> = self
            .selected_files(false)
            .into_iter()
            .map(|file| file.uri())
            .collect();
        let current = self.entries.borrow();
        let changed = current.len() != previous.len()
            || current
                .iter()
                .zip(previous)
                .any(|(new, old)| !new.file.equal(&old.file));
        if !changed
            && self.panel.visible_child_name().as_deref() != Some("error")
            && current
                .iter()
                .zip(previous)
                .all(|(new, old)| super::file_model::same_metadata(old, new))
        {
            return;
        }
        let animate = changed && motion::enabled(&self.body) && self.search.scope.get().is_none();
        let before = if animate {
            previous.iter().map(crate::files::Entry::uri).collect()
        } else {
            HashSet::new()
        };
        let current_count = current.len();
        let removing = current_count < previous.len();
        let visible = if animate || removing {
            self.visible_cells()
        } else {
            HashMap::new()
        };
        let focus_neighbor = removing
            .then(|| self.focus_after_removal(&visible, &current))
            .flatten();
        drop(current);
        let origins: HashMap<_, _> = visible
            .into_iter()
            .map(|(uri, cell)| (uri, cell.placement))
            .collect();
        let animate = animate && (!origins.is_empty() || current_count > 0);
        let previous_picture = if animate {
            self.freeze_viewport()
        } else {
            None
        };
        if animate {
            self.grid_layout.take();
            self.panel
                .set_transition_type(gtk::StackTransitionType::None);
        }
        if let Some((Some(row), _)) = &focus_neighbor {
            // GTK can scroll to the first row when the focused widget disappears.
            row.grab_focus();
        }
        self.update_files();
        self.restore_file_selection(&selected);
        if let Some((None, position)) = focus_neighbor
            && self.store.n_items() != 0
        {
            self.scroll_file_view(
                position.min(self.store.n_items() - 1),
                gtk::ListScrollFlags::FOCUS,
            );
        }
        if animate {
            self.panel
                .set_transition_type(gtk::StackTransitionType::Crossfade);
            if self.panel.visible_child_name().as_deref() == Some("files") {
                self.start_file_motion(Scene::Refresh { origins, before }, previous_picture);
            } else if let Some(picture) = previous_picture {
                self.hero_layer.remove(&picture);
            }
        }
    }

    fn focus_after_removal(
        &self,
        visible: &HashMap<String, VisibleCell>,
        entries: &[crate::files::Entry],
    ) -> Option<(Option<gtk::Widget>, u32)> {
        let focus = RootExt::focus(&self.window.upgrade()?)?;
        let (uri, focused) = visible.iter().find(|(_, cell)| {
            cell.row
                .parent()
                .is_some_and(|row| row == focus || focus.is_ancestor(&row))
        })?;
        let remaining: HashSet<_> = entries.iter().map(crate::files::Entry::uri).collect();
        if remaining.contains(uri.as_str()) {
            return None;
        }
        let neighbor = visible
            .iter()
            .filter(|(uri, _)| remaining.contains(uri.as_str()))
            .min_by_key(|(_, cell)| {
                (
                    cell.position.abs_diff(focused.position),
                    cell.position < focused.position,
                )
            })
            .and_then(|(_, cell)| cell.row.parent());
        let position = if neighbor.is_none() {
            // If the whole viewport was deleted, focus the next surviving row,
            // or the last one when the deleted range was at the end.
            (0..focused.position)
                .filter(|&index| {
                    self.store
                        .entry(index)
                        .is_some_and(|entry| remaining.contains(&entry.uri()))
                })
                .count() as u32
        } else {
            focused.position
        };
        Some((neighbor, position))
    }

    pub(super) fn restore_file_selection(&self, selected: &HashSet<glib::GString>) {
        if !selected.is_empty() {
            let selection = gtk::Bitset::new_empty();
            for index in 0..self.store.n_items() {
                if self
                    .store
                    .entry(index)
                    .is_some_and(|e| selected.contains(&e.uri()))
                {
                    selection.add(index);
                }
            }
            self.selection
                .set_selection(&selection, &gtk::Bitset::new_range(0, self.store.n_items()));
        }
    }

    pub(super) fn switch_file_view(&self, grid: bool) {
        let name = if grid { "grid" } else { "list" };
        if !motion::enabled(&self.body)
            || self.panel.visible_child_name().as_deref() != Some("files")
        {
            self.stop_file_motion();
            self.activate_file_view(name);
            return;
        }
        let cells = self.visible_cells();
        let anchor = cells.values().map(|cell| cell.position).min();
        let mut origins: HashMap<_, _> = cells
            .into_iter()
            .map(|(uri, cell)| (uri, cell.placement))
            .collect();
        self.use_in_flight_positions(&mut origins);
        let previous = if origins.is_empty() {
            None
        } else {
            self.freeze_viewport()
        };
        self.stop_file_motion();
        self.activate_file_view(name);
        if let Some(position) = anchor {
            self.scroll_file_view(position, gtk::ListScrollFlags::empty());
        }
        if !origins.is_empty() {
            self.start_file_motion(Scene::Switch(origins), previous);
        }
    }

    fn scroll_file_view(&self, position: u32, flags: gtk::ListScrollFlags) {
        let Some(view) = self
            .file_views
            .visible_child()
            .and_downcast::<gtk::ScrolledWindow>()
            .and_then(|scroller| scroller.child())
        else {
            return;
        };
        if let Some(grid) = view.downcast_ref::<gtk::GridView>() {
            grid.scroll_to(position, flags, None);
        } else if let Some(list) = view.downcast_ref::<gtk::ListView>() {
            list.scroll_to(position, flags, None);
        }
    }

    fn activate_file_view(&self, name: &str) {
        let previous = self.file_views.visible_child();
        self.file_views.set_visible_child_name(name);
        let set_model = |scroller: gtk::Widget, model: Option<&gtk::MultiSelection>| {
            if let Some(view) = scroller
                .downcast::<gtk::ScrolledWindow>()
                .ok()
                .and_then(|view| view.child())
            {
                if let Some(grid) = view.downcast_ref::<gtk::GridView>() {
                    grid.set_model(model);
                } else if let Some(list) = view.downcast_ref::<gtk::ListView>() {
                    list.set_model(model);
                }
            }
        };
        if let Some(current) = self.file_views.visible_child() {
            if let Some(previous) = previous.filter(|previous| *previous != current) {
                set_model(previous, None);
            }
            set_model(current, Some(&self.selection));
        }
    }

    fn freeze_viewport(&self) -> Option<gtk::Picture> {
        let (viewport, rect) = self.file_viewport()?;
        let snapshot = gtk::Snapshot::new();
        if self.view_motion.borrow().is_some() {
            snapshot.push_clip(&graphene::Rect::new(0.0, 0.0, rect.width(), rect.height()));
            snapshot.translate(&graphene::Point::new(-rect.x(), -rect.y()));
            gtk::WidgetPaintable::new(Some(&self.body)).snapshot(
                &snapshot,
                f64::from(self.body.width()),
                f64::from(self.body.height()),
            );
            snapshot.pop();
        } else {
            gtk::WidgetPaintable::new(Some(&viewport)).snapshot(
                &snapshot,
                f64::from(rect.width()),
                f64::from(rect.height()),
            );
        }
        let picture = gtk::Picture::for_paintable(
            &snapshot.to_paintable(Some(&graphene::Size::new(rect.width(), rect.height())))?,
        );
        picture.set_can_target(false);
        picture.set_size_request(rect.width().round() as i32, rect.height().round() as i32);
        self.hero_layer
            .put(&picture, rect.x().into(), rect.y().into());
        Some(picture)
    }

    fn start_file_motion(&self, scene: Scene, previous: Option<gtk::Picture>) {
        let Some(viewport) = self.file_views.visible_child() else {
            if let Some(previous) = previous {
                self.hero_layer.remove(&previous);
            }
            return;
        };
        let opening = matches!(scene, Scene::Folder(_));
        let reflow = matches!(scene, Scene::Reflow(_));
        let duration = match scene {
            Scene::Folder(_) => OPEN_SECONDS,
            Scene::Switch(_) => SWITCH_SECONDS,
            Scene::Reflow(_) | Scene::Refresh { .. } => REFLOW_SECONDS,
        };
        let total = duration + if opening { MAX_DELAY } else { 0.0 };
        if !reflow {
            viewport.set_opacity(0.0);
        }
        let stage = Rc::new(Stage {
            layer: self.hero_layer.clone(),
            surface: self.flight_surface.clone(),
            viewport,
            previous: RefCell::new(previous),
            cells: RefCell::new(Vec::new()),
        });
        let initial_time = if reflow {
            stage.prepare(self, &scene);
            stage.draw(0.0, duration, false);
            self.body.frame_clock().map(|clock| clock.frame_time())
        } else {
            None
        };
        let weak = self.weak.clone();
        let painting = stage.clone();
        let awaiting_layout = Cell::new(!reflow);
        let started = Cell::new(initial_time);
        let tick = self.body.add_tick_callback(move |_, clock| {
            let Some(state) = weak.upgrade() else {
                return glib::ControlFlow::Break;
            };
            if awaiting_layout.replace(false) {
                return glib::ControlFlow::Continue;
            }
            let now = clock.frame_time();
            let start = if let Some(start) = started.get() {
                start
            } else {
                painting.prepare(&state, &scene);
                started.set(Some(now));
                now
            };
            let elapsed = (now - start) as f64 / 1_000_000.0;
            painting.draw(elapsed, duration, opening);
            if elapsed >= total
                || painting.cells.borrow().is_empty()
                || !motion::enabled(&state.body)
            {
                state.view_motion.take();
                painting.finish();
                state.resume_file_listing();
                glib::ControlFlow::Break
            } else {
                glib::ControlFlow::Continue
            }
        });
        self.view_motion.replace(Some(Transition {
            stage,
            tick: Some(tick),
        }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hero_arc_reaches_the_exact_destination_without_a_last_frame_jump() {
        let from = Placement {
            icon: IconPose {
                center: Point::new(20.0, 150.0),
                size: 24.0,
            },
            label: Point::new(40.0, 150.0),
        };
        let to = Placement {
            icon: IconPose {
                center: Point::new(625.0, 150.0),
                size: 48.0,
            },
            label: Point::new(600.0, 180.0),
        };
        for (opening, duration) in [(false, SWITCH_SECONDS), (true, OPEN_SECONDS)] {
            assert_eq!(
                flight_pose(from, to, 0.0, opening).icon.center,
                from.icon.center
            );
            assert!(flight_pose(from, to, 0.28, opening).icon.center.y < 135.0);
            let before = flight_pose(from, to, 1.0 - 1.0 / (60.0 * duration), opening);
            assert!(before.icon.center.minus(to.icon.center).length() < 0.3);
            assert!(before.label.minus(to.label).length() < 0.3);
            let settled = flight_pose(from, to, 1.0, opening);
            assert_eq!(settled.icon.center, to.icon.center);
            assert_eq!(settled.label, to.label);
            assert_eq!(settled.icon.size, to.icon.size);
        }
    }
}
