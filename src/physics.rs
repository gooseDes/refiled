use crate::storage::Point;

const FRICTION: f64 = 5.1;
pub const STOP_SPEED: f64 = 20.0;
pub const THROW_SPEED: f64 = 165.0;
pub const ATTRACTION: f64 = 46.0;

impl Point {
    pub fn length(self) -> f64 {
        self.x.hypot(self.y)
    }
}

pub fn coast(velocity: Point, elapsed: f64) -> (Point, Point) {
    let decay = (-FRICTION * elapsed).exp();
    (
        velocity.scale((1.0 - decay) / FRICTION),
        velocity.scale(decay),
    )
}

pub fn stopping_distance(velocity: Point, cutoff: f64) -> Point {
    let speed = velocity.length();
    if speed <= cutoff {
        return Point::default();
    }
    velocity.scale((1.0 - cutoff / speed) / FRICTION)
}

pub fn first_contact<'a>(
    start: Point,
    displacement: Point,
    candidates: impl IntoIterator<Item = (&'a str, Point)>,
) -> Option<(&'a str, f64)> {
    candidates
        .into_iter()
        .filter_map(|(uri, center)| {
            let mut interval = (0.0_f64, 1.0_f64);
            for (offset, delta) in [
                (start.x - center.x, displacement.x),
                (start.y - center.y, displacement.y),
            ] {
                if delta.abs() < f64::EPSILON {
                    if offset.abs() > ATTRACTION {
                        return None;
                    }
                } else {
                    let a = (-ATTRACTION - offset) / delta;
                    let b = (ATTRACTION - offset) / delta;
                    interval.0 = interval.0.max(a.min(b));
                    interval.1 = interval.1.min(a.max(b));
                    if interval.0 > interval.1 {
                        return None;
                    }
                }
            }
            Some((uri, interval.0, start.minus(center).length()))
        })
        .min_by(|a, b| {
            a.1.total_cmp(&b.1)
                .then(a.2.total_cmp(&b.2))
                .then(a.0.cmp(b.0))
        })
        .map(|(uri, fraction, _)| (uri, fraction))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selects_first_folder_and_accepts_a_near_miss() {
        let start = Point::new(0.0, 0.0);
        let candidates = [
            ("later", Point::new(270.0, 0.0)),
            ("near miss", Point::new(170.0, 47.0)),
            ("first", Point::new(180.0, 45.0)),
        ];
        assert_eq!(
            first_contact(start, Point::new(400.0, 0.0), candidates),
            Some(("first", 134.0 / 400.0))
        );
        assert_eq!(
            first_contact(start, Point::new(-400.0, 0.0), candidates),
            None
        );
    }

    #[test]
    fn coast_is_frame_rate_independent() {
        let velocity = Point::new(620.0, -220.0);
        let (whole, whole_velocity) = coast(velocity, 0.2);
        let (first, next) = coast(velocity, 0.1);
        let (second, final_velocity) = coast(next, 0.1);
        assert!(whole.minus(first.plus(second)).length() < 1e-9);
        assert!(whole_velocity.minus(final_velocity).length() < 1e-9);
        assert!(stopping_distance(velocity, STOP_SPEED).length() > whole.length());
    }
}
