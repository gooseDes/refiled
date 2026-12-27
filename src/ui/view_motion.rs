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

mod surface {
    use super::Frame;
    use gtk::{glib, subclass::prelude::*};
    use std::cell::RefCell;

    #[derive(Default)]
    pub struct Surface {
        pub(super) frame: RefCell<Option<Frame>>,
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
            if let Some(frame) = self.frame.borrow().as_ref() {
                frame.snapshot(snapshot);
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

    fn set_frame(&self, frame: Option<Frame>) {
        use gtk::subclass::prelude::ObjectSubclassIsExt;
        self.imp().frame.replace(frame);
        self.queue_draw();
    }
}

#[derive(Clone, Copy)]
struct Placement {
    icon: IconPose,
    label: Point,
}

impl Placement {
    fn label_offset(self) -> Point {
        self.label.minus(self.icon.center)
    }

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
    Reflow {
        targets: Vec<(String, VisibleCell, Placement)>,
        previous_cells: Vec<MovingCell>,
    },
    Refresh {
        origins: HashMap<String, Placement>,
        before: HashSet<glib::GString>,
    },
}

struct MovingCell {
    uri: String,
    icon: gtk::Image,
    label: Option<gtk::Label>,
    detail: Option<gtk::Widget>,
    icon_node: gsk::RenderNode,
    icon_half_size: Point,
    label_size: (i32, i32),
    grouped: bool,
    label_node: Option<gsk::RenderNode>,
    path: FlightPath,
    delay: f64,
    fade_in: bool,
    landed: Cell<bool>,
}

struct Frame {
    cells: Rc<RefCell<Vec<MovingCell>>>,
    elapsed: f64,
    duration: f64,
    opening: bool,
}

struct Stage {
    layer: gtk::Fixed,
    surface: FlightSurface,
    viewport: gtk::Widget,
    previous: RefCell<Option<gtk::Picture>>,
    cells: Rc<RefCell<Vec<MovingCell>>>,
    elapsed: Cell<f64>,
    duration: f64,
    opening: bool,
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

    fn prepare(&self, window: &Window, scene: Scene) {
        let mut cells = self.cells.borrow_mut();
        match scene {
            Scene::Reflow {
                targets,
                previous_cells,
            } => {
                let mut reusable = HashMap::new();
                let mut previous: HashMap<_, _> = previous_cells
                    .into_iter()
                    .map(|cell| (cell.uri.clone(), cell))
                    .collect();
                for (uri, target, from) in &targets {
                    let Some(mut cell) = previous.remove(uri) else {
                        continue;
                    };
                    let path = FlightPath::new(*from, target.placement, false);
                    if cell.can_retarget(target, &path) {
                        cell.path = path;
                        cell.delay = 0.0;
                        cell.fade_in = false;
                        reusable.insert(uri, cell);
                    } else {
                        cell.reveal();
                    }
                }
                for cell in previous.into_values() {
                    cell.reveal();
                }
                for (uri, target, from) in &targets {
                    cells.extend(reusable.remove(uri).or_else(|| {
                        MovingCell::capture(uri.clone(), target, *from, 0.0, false, false)
                    }));
                }
            }
            scene => {
                let mut visible: Vec<_> = window.visible_cells().into_iter().collect();
                visible.sort_unstable_by_key(|(_, cell)| cell.position);
                for (uri, target) in visible {
                    let to = target.placement;
                    let (from, delay, fade_in) = match &scene {
                        Scene::Switch(origins) => match origins.get(&uri) {
                            Some(source) if to.moved_from(*source) => (*source, 0.0, false),
                            _ => continue,
                        },
                        Scene::Refresh { origins, before } => {
                            if let Some(source) =
                                origins.get(&uri).filter(|source| to.moved_from(**source))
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
                        Scene::Reflow { .. } => unreachable!(),
                    };
                    cells.extend(MovingCell::capture(
                        uri,
                        &target,
                        from,
                        delay,
                        fade_in,
                        self.opening,
                    ));
                }
            }
        }
        self.viewport.set_opacity(1.0);
        self.remove_previous();
    }

    fn draw(&self, elapsed: f64) {
        self.elapsed.set(elapsed);
        if elapsed >= self.duration {
            for cell in &*self.cells.borrow() {
                if elapsed >= self.duration + cell.delay {
                    cell.reveal();
                }
            }
        }
        self.surface.set_frame(Some(Frame {
            cells: self.cells.clone(),
            elapsed,
            duration: self.duration,
            opening: self.opening,
        }));
    }

    fn finish(&self) {
        self.viewport.set_opacity(1.0);
        self.remove_previous();
        for cell in self.cells.take() {
            cell.reveal();
        }
        self.surface.set_frame(None);
    }
}

impl MovingCell {
    fn capture(
        uri: String,
        target: &VisibleCell,
        from: Placement,
        delay: f64,
        fade_in: bool,
        opening: bool,
    ) -> Option<Self> {
        let path = FlightPath::new(from, target.placement, opening);
        // An icon and its label can share a render node when both only translate.
        let grouped = !opening && path.is_translation();
        let icon_node = if grouped {
            snapshot_cell_parts(&target.row, &target.icon, Some(&target.label))?
        } else {
            snapshot_cell_parts(&target.row, &target.icon, None)?
        };
        let label_node = if grouped {
            None
        } else {
            snapshot_cell_parts(&target.row, &target.label, None)
        };
        let icon_half_size = icon_half_size(&target.icon);
        let label_size = (target.label.width(), target.label.height());
        let detail = target.label.next_sibling();
        target.icon.set_opacity(0.0);
        let label = (grouped || label_node.is_some()).then(|| target.label.clone());
        if let Some(label) = &label {
            label.set_opacity(0.0);
        }
        if let Some(detail) = &detail {
            detail.set_opacity(0.0);
        }
        Some(Self {
            uri,
            icon: target.icon.clone(),
            label,
            detail,
            icon_node,
            icon_half_size,
            label_size,
            grouped,
            label_node,
            path,
            delay,
            fade_in,
            landed: Cell::new(false),
        })
    }

    fn can_retarget(&self, target: &VisibleCell, path: &FlightPath) -> bool {
        // During resize the allocation may move while the captured contents stay identical.
        self.grouped
            && !self.landed.get()
            && self.icon == target.icon
            && target.icon.opacity() == 0.0
            && self.label.as_ref() == Some(&target.label)
            && target.label.opacity() == 0.0
            && self.icon_half_size == icon_half_size(&target.icon)
            && self.label_size == (target.label.width(), target.label.height())
            && self.path.to.icon.size == path.to.icon.size
            && self.path.to.label_offset() == path.to.label_offset()
            && path.is_translation()
    }

    fn progress(&self, elapsed: f64, duration: f64) -> f64 {
        ((elapsed - self.delay) / duration).clamp(0.0, 1.0)
    }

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

fn icon_half_size(icon: &gtk::Image) -> Point {
    Point::new(
        f64::from(icon.width()) * 0.5,
        f64::from(icon.height()) * 0.5,
    )
}

impl Frame {
    fn snapshot(&self, snapshot: &gtk::Snapshot) {
        for cell in &*self.cells.borrow() {
            if cell.landed.get() {
                continue;
            }
            let t = cell.progress(self.elapsed, self.duration);
            let placement = cell.path.pose(t);
            let scale = placement.icon.size / cell.path.to.icon.size;
            let top_left = placement
                .icon
                .center
                .minus(cell.icon_half_size.scale(scale));
            let opacity = if cell.fade_in {
                (t * 2.5).min(1.0)
            } else if self.opening {
                (0.38 + t * 4.0).min(1.0)
            } else {
                1.0
            };
            append_sprite(snapshot, &cell.icon_node, top_left, scale, opacity);
            if let Some(node) = &cell.label_node {
                let opacity = if self.opening {
                    (t * 2.6).min(1.0)
                } else {
                    opacity
                };
                append_sprite(snapshot, node, placement.label, 1.0, opacity);
            }
        }
    }
}

fn append_sprite(
    snapshot: &gtk::Snapshot,
    node: &gsk::RenderNode,
    position: Point,
    scale: f64,
    opacity: f64,
) {
    if opacity <= 0.0 {
        return;
    }
    snapshot.save();
    snapshot.translate(&graphene::Point::new(position.x as f32, position.y as f32));
    if scale != 1.0 {
        snapshot.scale(scale as f32, scale as f32);
    }
    if opacity < 1.0 {
        snapshot.push_opacity(opacity);
    }
    snapshot.append_node(node);
    if opacity < 1.0 {
        snapshot.pop();
    }
    snapshot.restore();
}

fn snapshot_cell_parts(
    parent: &gtk::Widget,
    part: &impl IsA<gtk::Widget>,
    label: Option<&gtk::Label>,
) -> Option<gsk::RenderNode> {
    let origin = part.compute_point(parent, &graphene::Point::zero())?;
    let snapshot = gtk::Snapshot::new();
    snapshot.translate(&graphene::Point::new(-origin.x(), -origin.y()));
    parent.snapshot_child(part, &snapshot);
    if let Some(label) = label {
        parent.snapshot_child(label, &snapshot);
    }
    snapshot.to_node()
}

struct FlightPath {
    from: Placement,
    to: Placement,
    arc: Point,
}

impl FlightPath {
    fn new(from: Placement, to: Placement, opening: bool) -> Self {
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
        Self {
            from,
            to,
            arc: normal.scale(4.0 * (distance * 0.16).min(47.0)),
        }
    }

    fn is_translation(&self) -> bool {
        self.from.icon.size == self.to.icon.size
            && self
                .from
                .label_offset()
                .minus(self.to.label_offset())
                .length()
                < 0.01
    }

    fn pose(&self, t: f64) -> Placement {
        if t >= 1.0 {
            return self.to;
        }
        // The arc shares the ease-out of the path and reaches zero velocity at the cell.
        let eased = 1.0 - (1.0 - t).powi(3);
        let bow = self.arc.scale(eased * (1.0 - eased));
        Placement {
            icon: IconPose {
                center: motion::lerp(self.from.icon.center, self.to.icon.center, eased).plus(bow),
                size: self.from.icon.size + (self.to.icon.size - self.from.icon.size) * eased,
            },
            label: motion::lerp(self.from.label, self.to.label, eased).plus(bow),
        }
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
        let visible = self.visible_cells();
        let current = GridLayout {
            width,
            left: bounds.x(),
            scroll,
            icon_size,
            items,
            placements: visible
                .iter()
                .map(|(uri, cell)| (uri.clone(), (cell.position, cell.placement)))
                .collect(),
        };
        let Some(previous) = self.grid_layout.replace(Some(current)) else {
            return;
        };
        if viewport.opacity() == 0.0 || !motion::enabled(&self.body) {
            return;
        }
        let resized = previous.width != width || (previous.left - bounds.x()).abs() >= 0.5;
        let scrolled = (previous.scroll - scroll).abs() >= 0.5;
        if scrolled
            && !resized
            && !visible.iter().any(|(uri, cell)| {
                previous
                    .placements
                    .get(uri)
                    .is_some_and(|(index, _)| *index != cell.position)
            })
        {
            return;
        }
        if !visible.iter().any(|(uri, cell)| {
            previous
                .placements
                .get(uri)
                .is_some_and(|(_, old)| cell.placement.moved_from(*old))
        }) {
            return;
        }
        let in_flight = self.in_flight_positions();
        let mut targets: Vec<_> = visible
            .into_iter()
            .filter_map(|(uri, cell)| {
                let (_, old) = previous.placements.get(&uri)?;
                let from = in_flight.get(uri.as_str()).copied().unwrap_or(*old);
                cell.placement.moved_from(from).then_some((uri, cell, from))
            })
            .collect();
        if !targets.is_empty() {
            targets.sort_unstable_by_key(|(_, cell, _)| cell.position);
            let previous_cells = self
                .view_motion
                .borrow()
                .as_ref()
                .map(|transition| transition.stage.cells.take())
                .unwrap_or_default();
            self.stop_file_motion();
            self.start_file_motion(
                Scene::Reflow {
                    targets,
                    previous_cells,
                },
                None,
            );
        }
    }

    fn in_flight_positions(&self) -> HashMap<String, Placement> {
        let transition = self.view_motion.borrow();
        let Some(transition) = transition.as_ref() else {
            return HashMap::new();
        };
        let stage = &transition.stage;
        stage
            .cells
            .borrow()
            .iter()
            .filter(|cell| !cell.landed.get())
            .map(|cell| {
                let t = cell.progress(stage.elapsed.get(), stage.duration);
                (cell.uri.clone(), cell.path.pose(t))
            })
            .collect()
    }

    fn use_in_flight_positions(&self, origins: &mut HashMap<String, Placement>) {
        for (uri, position) in self.in_flight_positions() {
            if let Some(origin) = origins.get_mut(&uri) {
                *origin = position;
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
        let mut origins: HashMap<_, _> = visible
            .into_iter()
            .map(|(uri, cell)| (uri, cell.placement))
            .collect();
        let animate = animate && (!origins.is_empty() || current_count > 0);
        let previous_picture = if animate {
            self.use_in_flight_positions(&mut origins);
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

    pub(super) fn activate_file_view(&self, name: &str) {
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
        let reflow = matches!(scene, Scene::Reflow { .. });
        let duration = match scene {
            Scene::Folder(_) => OPEN_SECONDS,
            Scene::Switch(_) => SWITCH_SECONDS,
            Scene::Reflow { .. } | Scene::Refresh { .. } => REFLOW_SECONDS,
        };
        let total = duration + if opening { MAX_DELAY } else { 0.0 };
        let stage = Rc::new(Stage {
            layer: self.hero_layer.clone(),
            surface: self.flight_surface.clone(),
            viewport,
            previous: RefCell::new(previous),
            cells: Rc::default(),
            elapsed: Cell::new(0.0),
            duration,
            opening,
        });
        let (initial_time, pending) = if reflow {
            stage.prepare(self, scene);
            if stage.cells.borrow().is_empty() {
                return;
            }
            stage.draw(0.0);
            (
                self.body.frame_clock().map(|clock| clock.frame_time()),
                None,
            )
        } else {
            stage.viewport.set_opacity(0.0);
            (None, Some(scene))
        };
        let weak = self.weak.clone();
        let painting = stage.clone();
        let awaiting_layout = Cell::new(!reflow);
        let started = Cell::new(initial_time);
        let pending = Cell::new(pending);
        let tick = self.body.add_tick_callback(move |_, clock| {
            let Some(state) = weak.upgrade() else {
                return glib::ControlFlow::Break;
            };
            if awaiting_layout.replace(false) {
                return glib::ControlFlow::Continue;
            }
            let now = clock.frame_time();
            if let Some(scene) = pending.take() {
                painting.prepare(&state, scene);
            }
            let start = started.get().unwrap_or_else(|| {
                started.set(Some(now));
                now
            });
            let elapsed = (now - start) as f64 / 1_000_000.0;
            if elapsed >= total
                || painting.cells.borrow().is_empty()
                || !motion::enabled(&state.body)
            {
                state.view_motion.take();
                painting.finish();
                state.resume_file_listing();
                glib::ControlFlow::Break
            } else {
                painting.draw(elapsed);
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
    fn a_translated_cell_preserves_the_icon_to_label_offset() {
        let from = Placement {
            icon: IconPose {
                center: Point::new(210.0, 80.0),
                size: 48.0,
            },
            label: Point::new(190.0, 112.0),
        };
        let to = Placement {
            icon: IconPose {
                center: Point::new(80.0, 250.0),
                size: 48.0,
            },
            label: Point::new(60.0, 282.0),
        };
        let path = FlightPath::new(from, to, false);
        assert!(path.is_translation());
        assert!(
            path.pose(0.3)
                .label_offset()
                .minus(to.label_offset())
                .length()
                < 0.01
        );
        let shifted_label = Placement {
            label: to.label.plus(Point::new(3.0, 0.0)),
            ..to
        };
        assert!(!FlightPath::new(from, shifted_label, false).is_translation());
    }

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
            let path = FlightPath::new(from, to, opening);
            assert_eq!(path.pose(0.0).icon.center, from.icon.center);
            assert!(path.pose(0.28).icon.center.y < 135.0);
            let before = path.pose(1.0 - 1.0 / (60.0 * duration));
            assert!(before.icon.center.minus(to.icon.center).length() < 0.3);
            assert!(before.label.minus(to.label).length() < 0.3);
            let settled = path.pose(1.0);
            assert_eq!(settled.icon.center, to.icon.center);
            assert_eq!(settled.label, to.label);
            assert_eq!(settled.icon.size, to.icon.size);
        }
    }
}
