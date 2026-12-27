use super::{DragPositions, Feel, Layout, Point, Window, motion};
use crate::storage::Zone;
use adw::prelude::*;
use gettextrs::gettext as tr;
use gtk::{gdk, gio};

pub(super) fn snap(
    layout: &Layout,
    anchor: &str,
    group: &DragPositions,
    delta: Point,
) -> (Point, [Option<f64>; 2]) {
    let Some(origin) = group.get(anchor) else {
        return (delta, [None, None]);
    };
    let point = origin.plus(delta);
    let mut shift = [0., 0.];
    let mut lines = [None, None];
    let mut best = [6. / layout.zoom; 2];
    for (uri, pos) in &layout.positions {
        if group.contains_key(uri) {
            continue;
        }
        for (axis, (target, start)) in [(pos.x, point.x), (pos.y, point.y)].into_iter().enumerate()
        {
            let diff = target - start;
            if diff.abs() < best[axis] {
                best[axis] = diff.abs();
                shift[axis] = diff;
                lines[axis] = Some(target);
            }
        }
    }
    (delta.plus(Point::new(shift[0], shift[1])), lines)
}

fn rounded(cr: &cairo::Context, x: f64, y: f64, w: f64, h: f64, r: f64) {
    let r = r.min(w / 2.).min(h / 2.);
    for (i, (cx, cy)) in [
        (x + w - r, y + r),
        (x + w - r, y + h - r),
        (x + r, y + h - r),
        (x + r, y + r),
    ]
    .into_iter()
    .enumerate()
    {
        let end = i as f64 * std::f64::consts::FRAC_PI_2;
        cr.arc(cx, cy, r, end - std::f64::consts::FRAC_PI_2, end);
    }
    cr.close_path();
}

impl Window {
    pub(super) fn decorations(
        &self,
        cr: &cairo::Context,
        layout: &Layout,
        w: f64,
        h: f64,
        ink: gdk::RGBA,
    ) {
        let color =
            |a| cr.set_source_rgba(ink.red().into(), ink.green().into(), ink.blue().into(), a);
        for zone in &layout.zones {
            let p = layout.screen(zone.start);
            let size = zone.size.scale(layout.zoom);
            let (r, g, b) = [
                (0.94, 0.36, 0.42),
                (0.95, 0.67, 0.12),
                (0.21, 0.76, 0.52),
                (0.25, 0.58, 0.97),
                (0.65, 0.43, 0.92),
            ][zone.color as usize % 5];
            rounded(cr, p.x, p.y, size.x, size.y, 20.);
            cr.set_source_rgba(r, g, b, 0.14);
            let _ = cr.fill_preserve();
            cr.set_source_rgba(r, g, b, 0.65);
            cr.set_line_width(1.5);
            let _ = cr.stroke();
            let _ = cr.save();
            cr.rectangle(p.x, p.y, size.x, size.y);
            cr.clip();
            color(0.92);
            cr.set_font_size((14. * layout.zoom).clamp(9., 21.));
            cr.move_to(p.x + 14., p.y + 23.);
            let _ = cr.show_text(&zone.name);
            let _ = cr.restore();
        }
        color(0.55);
        cr.set_line_width(1.);
        let [x, y] = self.canvas.guides.get();
        if let Some(x) = x {
            let x = x * layout.zoom + layout.camera.x;
            cr.move_to(x, 0.);
            cr.line_to(x, h);
        }
        if let Some(y) = y {
            let y = y * layout.zoom + layout.camera.y;
            cr.move_to(0., y);
            cr.line_to(w, y);
        }
        let _ = cr.stroke();
        if !self.feature("minimap") || w < 300. || h < 240. || layout.positions.is_empty() {
            return;
        }
        let mut lo = Point::default();
        let mut hi = Point::new(w, h);
        for p in layout.positions.values() {
            let p = layout.screen(*p);
            lo.x = lo.x.min(p.x - 40.);
            lo.y = lo.y.min(p.y - 40.);
            hi.x = hi.x.max(p.x + 40.);
            hi.y = hi.y.max(p.y + 40.);
        }
        let span = hi.minus(lo);
        if span.x <= w && span.y <= h {
            return;
        }
        let scale = (128. / span.x).min(84. / span.y);
        let corner = Point::new(w - 160., h - 116.);
        rounded(cr, corner.x, corner.y, 146., 102., 15.);
        color(0.1);
        let _ = cr.fill();
        let origin = corner
            .plus(Point::new(73., 51.))
            .minus(hi.plus(lo).scale(scale / 2.));
        cr.rectangle(origin.x, origin.y, w * scale, h * scale);
        color(0.46);
        let _ = cr.stroke();
        color(0.8);
        for p in layout.positions.values() {
            let p = origin.plus(layout.screen(*p).scale(scale));
            cr.rectangle(p.x - 1.5, p.y - 1.5, 3., 3.);
        }
        let _ = cr.fill();
    }

    pub(in crate::ui) fn edit_zone(&self, start: Point, size: Point, index: Option<usize>) {
        let Some(parent) = self.window.upgrade() else {
            return;
        };
        let dialog = adw::Dialog::builder()
            .title(tr("Color zone"))
            .content_width(390)
            .build();
        let body = gtk::Box::new(gtk::Orientation::Vertical, 10);
        let bar = adw::HeaderBar::new();
        body.append(&bar);
        let fields = crate::ui::tools::list();
        fields.set_margin_start(16);
        fields.set_margin_end(16);
        fields.set_margin_bottom(16);
        let name = adw::EntryRow::builder().title(tr("Zone name")).build();
        let colors = crate::ui::organize::colors();
        let labels: Vec<_> = colors.iter().map(String::as_str).collect();
        let color = adw::ComboRow::builder()
            .title(tr("Color"))
            .model(&gtk::StringList::new(&labels))
            .build();
        if let Some(i) = index
            && let Some(zone) = self.layout.borrow().zones.get(i)
        {
            name.set_text(&zone.name);
            color.set_selected(zone.color.into());
        }
        fields.append(&name);
        fields.append(&color);
        body.append(&fields);
        let save = gtk::Button::with_label(&tr("Save"));
        save.add_css_class("suggested-action");
        bar.pack_end(&save);
        let popup = dialog.downgrade();
        let weak = self.weak.clone();
        let folder = self.current();
        save.connect_clicked(move |_| {
            if let Some(state) = weak.upgrade()
                && state.current().equal(&folder)
            {
                let zone = Zone {
                    start,
                    size,
                    name: name.text().to_string(),
                    color: color.selected() as u8,
                };
                let mut layout = state.layout.borrow_mut();
                if let Some(existing) = index.and_then(|i| layout.zones.get_mut(i)) {
                    *existing = zone;
                } else {
                    layout.zones.push(zone);
                }
                drop(layout);
                state.draw_canvas();
                state.schedule_save();
            }
            if let Some(dialog) = popup.upgrade() {
                dialog.close();
            }
        });
        dialog.set_child(Some(&body));
        dialog.present(Some(&parent));
    }

    pub(in crate::ui) fn pin(&self, files: &[gio::File], pin: bool) {
        let mut layout = self.layout.borrow_mut();
        for f in files {
            if pin {
                layout.pins.insert(f.uri().to_string());
            } else {
                layout.pins.remove(f.uri().as_str());
            }
        }
        drop(layout);
        self.draw_canvas();
        self.schedule_save();
    }

    pub(in crate::ui) fn stack_files(&self, files: &[gio::File]) {
        let mut layout = self.layout.borrow_mut();
        let mut group: Vec<_> = files
            .iter()
            .map(|f| f.uri().to_string())
            .filter(|uri| layout.positions.contains_key(uri) && !layout.pins.contains(uri))
            .collect();
        group.sort();
        if group.len() < 2 {
            return;
        }
        layout
            .stacks
            .retain(|stack| !stack.iter().any(|uri| group.contains(uri)));
        let center = layout.positions[&group[0]];
        let mut targets = DragPositions::new();
        for (i, uri) in group.iter().enumerate() {
            let offset = (i.min(4) as f64) * 4.;
            targets.insert(uri.clone(), center.plus(Point::new(offset, -offset)));
        }
        layout.stacks.push(group);
        drop(layout);
        self.animate_tiles(targets);
    }

    pub(in crate::ui) fn expand_stack(&self, uri: &str) -> bool {
        let mut layout = self.layout.borrow_mut();
        let Some(i) = layout
            .stacks
            .iter()
            .position(|g| g.iter().any(|s| s == uri))
        else {
            return false;
        };
        let Some(&center) = layout.positions.get(uri) else {
            return false;
        };
        let group = layout.stacks.remove(i);
        let count = group.len() as f64;
        let radius = (count * 108. / std::f64::consts::TAU).max(112.);
        let mut targets = DragPositions::new();
        for (i, key) in group.into_iter().enumerate() {
            if !layout.positions.contains_key(&key) {
                continue;
            }
            let a = i as f64 * std::f64::consts::TAU / count;
            targets.insert(key, center.plus(Point::new(a.cos(), a.sin()).scale(radius)));
        }
        drop(layout);
        self.animate_tiles(targets);
        true
    }

    fn animate_tiles(&self, targets: DragPositions) {
        motion::cancel(&self.canvas.stack_motion);
        let mut layout = self.layout.borrow_mut();
        let offsets: DragPositions = targets
            .into_iter()
            .filter_map(|(uri, target)| {
                let old = layout.positions.insert(uri.clone(), target)?;
                Some((uri, old.minus(target)))
            })
            .collect();
        drop(layout);
        self.schedule_save();
        let weak = self.weak.clone();
        let done = weak.clone();
        self.canvas.offsets.replace(offsets);
        self.canvas.stack_motion.replace(motion::play(
            &self.canvas.root,
            Feel::Object,
            0.,
            1.,
            move |t| {
                if let Some(state) = weak.upgrade() {
                    state.canvas.offset_scale.set(1. - t);
                    state.draw_canvas();
                }
            },
            move || {
                if let Some(state) = done.upgrade() {
                    state.canvas.offsets.borrow_mut().clear();
                    state.draw_canvas();
                }
            },
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn snap_excludes_dragged_items_and_respects_zoom() {
        let mut layout = Layout {
            zoom: 2.,
            ..Default::default()
        };
        let group = DragPositions::from([("a".into(), Point::default())]);
        layout.positions.extend(group.clone());
        layout.positions.insert("b".into(), Point::new(12., 30.));
        assert_eq!(
            snap(&layout, "a", &group, Point::new(10., 1.)).0,
            Point::new(12., 1.)
        );
        assert_eq!(
            snap(&layout, "a", &group, Point::new(8., 1.)).1,
            [None, None]
        );
    }
}
