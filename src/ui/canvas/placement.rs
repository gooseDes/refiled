use super::{Layout, NOTE_HEIGHT, NOTE_WIDTH, Point, TILE_HEIGHT, TILE_WIDTH, Window};
use gtk::{gio, prelude::*};
use std::collections::HashSet;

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

impl Window {
    pub(in crate::ui) fn place_files_near(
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::Note;
    use std::collections::BTreeMap;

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
