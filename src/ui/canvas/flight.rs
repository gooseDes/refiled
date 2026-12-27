use super::{Change, DragPositions, Entry, Job, Layout, Move, Point, Window, motion, physics};
use gtk::{glib, prelude::*};
use std::time::Instant;

pub(super) struct Flight {
    anchor: String,
    pub(super) original: DragPositions,
    velocity: Point,
    time: Instant,
}

// Animated and instantaneous throws stop at the same first contact.
fn advance_group(
    layout: &mut Layout,
    group: &DragPositions,
    delta: Point,
    hit: Option<(String, f64)>,
) -> Option<String> {
    let travel = hit
        .as_ref()
        .map_or(delta, |(_, fraction)| delta.scale(*fraction));
    for uri in group.keys() {
        if let Some(point) = layout.positions.get_mut(uri) {
            *point = point.plus(travel);
        }
    }
    hit.map(|(uri, _)| uri)
}

impl Window {
    pub(super) fn record_drag(&self, offset: Point) {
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

    pub(super) fn throw_velocity(&self) -> Point {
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

    pub(super) fn hit(
        &self,
        layout: &Layout,
        anchor: &str,
        group: &DragPositions,
        delta: Point,
    ) -> Option<(String, f64)> {
        let center = layout.positions.get(anchor)?;
        let nodes = self.canvas.nodes.borrow();
        let candidates = nodes.iter().filter_map(|(uri, item)| {
            if !item.entry.is_folder() || group.contains_key(uri) {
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

    pub(in crate::ui) fn stop_flight(&self) {
        if let Some(tick) = self.canvas.flight_tick.take() {
            tick.remove();
        }
        if self.canvas.flight.take().is_some() {
            self.canvas.target.take();
            self.draw_canvas();
            self.schedule_save();
        }
    }

    pub(super) fn start_flight(&self, anchor: String, original: DragPositions, velocity: Point) {
        let mut layout = self.layout.borrow_mut();
        let path = physics::stopping_distance(velocity, physics::STOP_SPEED / layout.zoom);
        let hit = self.hit(&layout, &anchor, &original, path);
        if !motion::enabled(&self.canvas.root) {
            let target = advance_group(&mut layout, &original, path, hit);
            drop(layout);
            if let Some(target) = target.and_then(|uri| self.canvas.entry(&uri)) {
                self.move_group(&original, &target);
            }
            return;
        }
        drop(layout);
        self.canvas.target.replace(hit.map(|(uri, _)| uri));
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
        let target = advance_group(&mut layout, &flight.original, delta, hit);
        if terminal || target.is_some() {
            self.canvas.flight_tick.take();
            self.canvas.target.take();
            drop(layout);
            if let Some(target) = target.and_then(|uri| self.canvas.entry(&uri)) {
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

    pub(super) fn move_group(&self, original: &DragPositions, target: &Entry) {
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
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn throw_stops_the_entire_group_at_first_contact() {
        let group = DragPositions::from([
            ("a".into(), Point::default()),
            ("b".into(), Point::new(5., 10.)),
        ]);
        let mut layout = Layout::default();
        layout.positions.extend(group.clone());
        layout
            .positions
            .insert("folder".into(), Point::new(50., 0.));
        let delta = Point::new(8., -4.);
        assert!(advance_group(&mut layout, &group, delta, None).is_none());
        let target = advance_group(&mut layout, &group, delta, Some(("folder".into(), 0.25)));
        assert_eq!(target.as_deref(), Some("folder"));
        for (uri, x, y) in [("a", 10., -5.), ("b", 15., 5.), ("folder", 50., 0.)] {
            let point = layout.positions[uri];
            assert_eq!((point.x, point.y), (x, y));
        }
    }
}
