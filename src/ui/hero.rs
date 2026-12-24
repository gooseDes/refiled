use super::{
    Window,
    motion::{self, Feel},
    views::update_icon,
};
use crate::{files::Entry, storage::Point};
use gtk::prelude::*;
use std::cell::RefCell;

#[derive(Clone, Copy)]
pub(super) struct IconPose {
    pub center: Point,
    pub size: f64,
}

pub(super) enum Landing {
    Canvas(String, Point),
    List(String),
    Folder(String),
}

impl Window {
    pub(super) fn icon_pose(&self, icon: &gtk::Image) -> Option<IconPose> {
        if !icon.is_mapped() {
            return None;
        }
        let rect = icon.compute_bounds(&self.body)?;
        let size =
            f64::from(rect.width().min(rect.height())).min(f64::from(icon.pixel_size().max(12)));
        (size > 0.0).then_some(IconPose {
            center: Point::new(
                f64::from(rect.x() + rect.width() * 0.5),
                f64::from(rect.y() + rect.height() * 0.5),
            ),
            size,
        })
    }

    pub(super) fn canvas_pose(&self, uri: &str) -> Option<IconPose> {
        self.canvas
            .icon(uri)
            .as_ref()
            .and_then(|icon| self.icon_pose(icon))
    }

    pub(super) fn canvas_pose_at(&self, world: Point) -> IconPose {
        let layout = self.layout.borrow();
        let p = layout.screen(world);
        IconPose {
            center: p.plus(Point::new(0.0, -10.0 * layout.zoom)),
            size: (44.0 * layout.zoom).max(9.0),
        }
    }

    pub(super) fn list_icon(&self, uri: &str) -> Option<gtk::Image> {
        let icons = if self.file_views.visible_child_name().as_deref() == Some("grid") {
            &self.grid_icons
        } else {
            &self.list_icons
        };
        icons
            .borrow()
            .get(uri)?
            .image
            .upgrade()
            .filter(gtk::Image::is_mapped)
    }

    pub(super) fn transfer(&self, entry: &Entry, start: IconPose, landing: Landing) {
        if !motion::enabled(&self.body) {
            return;
        }
        let icon = gtk::Image::new();
        icon.set_can_target(false);
        update_icon(&icon, entry, 48);
        self.hero_layer.put(&icon, 0.0, 0.0);
        let weak = self.weak.clone();
        let sprite = icon.clone();
        let row = self.hero_layer.clone();
        let done_layer = row.clone();
        let masked = std::rc::Rc::new(RefCell::new(None::<gtk::Image>));
        let finish_mask = masked.clone();
        let folder = self.current();
        motion::play(
            &self.body,
            Feel::Object,
            0.0,
            1.0,
            move |value| {
                let Some(state) = weak.upgrade() else {
                    return;
                };
                if !state.current().equal(&folder) {
                    sprite.set_opacity(0.0);
                    return;
                }
                let (link, target, absorb) = match &landing {
                    Landing::Canvas(uri, position) => {
                        let linked = state.canvas.icon(uri);
                        let pose = linked
                            .as_ref()
                            .and_then(|icon| state.icon_pose(icon))
                            .unwrap_or_else(|| state.canvas_pose_at(*position));
                        (linked, pose, false)
                    }
                    Landing::List(uri) => {
                        let linked = state.list_icon(uri);
                        let pose = linked.as_ref().and_then(|icon| state.icon_pose(icon));
                        // Rows beyond the visible portion of a virtual list have no icon allocation.
                        let fallback = IconPose {
                            center: Point::new(
                                f64::from(state.canvas.root.width()) + 28.0,
                                start
                                    .center
                                    .y
                                    .clamp(12.0, f64::from(state.body.height()).max(24.0) - 12.0),
                            ),
                            size: 18.0,
                        };
                        let absorb = pose.is_none();
                        (linked, pose.unwrap_or(fallback), absorb)
                    }
                    Landing::Folder(uri) => {
                        let mut pose = state.canvas_pose(uri).unwrap_or(start);
                        pose.size = 11.0;
                        (None, pose, true)
                    }
                };
                let mut previous = masked.borrow_mut();
                if *previous != link {
                    if let Some(old) = previous.take() {
                        old.set_opacity(1.0);
                    }
                    *previous = link;
                }
                let mix = ((value - 0.73) / 0.27).clamp(0.0, 1.0);
                if let Some(real) = previous.as_ref() {
                    real.set_opacity(mix);
                }
                sprite.set_opacity(if absorb {
                    (1.0 - value.clamp(0.0, 1.0)).sqrt()
                } else {
                    1.0 - mix
                });
                let center = motion::lerp(start.center, target.center, value);
                let size = (start.size + (target.size - start.size) * value).max(7.0);
                let stretch = (std::f64::consts::PI * value.clamp(0.0, 1.0)).sin() * 0.08;
                let extent = Point::new(size * (1.0 + stretch), size * (1.0 - stretch));
                motion::transform(
                    &row,
                    &sprite,
                    center.minus(extent.scale(0.5)),
                    extent.scale(1.0 / 48.0),
                );
            },
            move || {
                if let Some(real) = finish_mask.take() {
                    real.set_opacity(1.0);
                }
                done_layer.remove(&icon);
            },
        );
    }
}
