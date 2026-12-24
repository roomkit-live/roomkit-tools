//! The way of the pointer along one stroke of a drawing. It never sends input.
use std::time::Instant;

/// A place on the main display, in logical points from the top left.
pub type Place = (f64, f64);

// A quick hand, slow enough for the user to follow and to stop.
const SPEED: f64 = 800.;
// The longest straight part of a curve.
const CHORD: f64 = 8.;

/// The line through the points of a stroke. A straight stroke has a corner at
/// each point. A curved one passes through the same points without a corner,
/// in short straight parts, and joins its ends smoothly if they are the same.
#[must_use]
pub fn line(points: &[(u32, u32)], curved: bool) -> Vec<Place> {
    let mut points: Vec<Place> = points
        .iter()
        .map(|&(x, y)| (f64::from(x), f64::from(y)))
        .collect();
    // Two equal points in a row have no direction between them.
    points.dedup();
    match points.as_slice() {
        [first, .., last] if curved && points.len() > 2 => {
            let closed = first == last && points.len() > 3;
            curve(&points, closed)
        }
        _ => points,
    }
}

// A centripetal Catmull-Rom spline. It makes no loop between uneven points.
fn curve(points: &[Place], closed: bool) -> Vec<Place> {
    let mut line = vec![points[0]];
    for (at, pair) in points.windows(2).enumerate() {
        let [start, end] = [pair[0], pair[1]];
        // Without a neighbour, the curve leaves an end as if it went straight.
        let mirror = |(ax, ay): Place, (bx, by): Place| (2. * ax - bx, 2. * ay - by);
        let before = match at.checked_sub(1) {
            Some(previous) => points[previous],
            None if closed => points[points.len() - 2],
            None => mirror(start, end),
        };
        let after = match points.get(at + 2) {
            Some(&next) => next,
            None if closed => points[1],
            None => mirror(end, start),
        };
        let steps = (distance(start, end) / CHORD).ceil().max(1.);
        let mut step = 1.;
        while step < steps {
            line.push(between([before, start, end, after], step / steps));
            step += 1.;
        }
        line.push(end);
    }
    line
}

// A point of the curve from `b` to `c`, at `t` from 0 to 1.
fn between([a, b, c, d]: [Place; 4], t: f64) -> Place {
    let knots = [(a, b), (b, c), (c, d)].map(|(p, q)| distance(p, q).sqrt());
    let axis = |a: f64, b: f64, c: f64, d: f64| {
        let [ab, bc, cd] = knots;
        let leaving = (c - b) + bc * ((b - a) / ab - (c - a) / (ab + bc));
        let arriving = (c - b) + bc * ((d - c) / cd - (d - b) / (bc + cd));
        let cubic = 2. * (b - c) + leaving + arriving;
        let square = -3. * (b - c) - 2. * leaving - arriving;
        ((cubic * t + square) * t + leaving) * t + b
    };
    (axis(a.0, b.0, c.0, d.0), axis(a.1, b.1, c.1, d.1))
}

fn distance(a: Place, b: Place) -> f64 {
    (a.0 - b.0).hypot(a.1 - b.1)
}

/// A pointer on its way along a stroke, at the speed of a hand.
#[derive(Debug)]
pub struct Stroke {
    line: Vec<Place>,
    next: usize,
    at: Place,
    // The last pixel of the display. A curve can pass it between two points.
    edge: Place,
    moved: Instant,
}

impl Stroke {
    /// The time starts now, so the button should go down first. None without
    /// a point. `size` is the display that the points were checked against.
    #[must_use]
    pub fn new(points: &[(u32, u32)], curved: bool, size: (u32, u32)) -> Option<Self> {
        let line = line(points, curved);
        let last = |side: u32| f64::from(side.saturating_sub(1));
        Some(Self {
            at: *line.first()?,
            line,
            next: 1,
            edge: (last(size.0), last(size.1)),
            moved: Instant::now(),
        })
    }

    /// Where the pointer goes next. None once it was at the last point. It
    /// stops at each corner, so that an application that skips some places
    /// still sees that one.
    pub fn advance(&mut self) -> Option<Place> {
        let elapsed = self.moved.elapsed().as_secs_f64();
        self.moved = Instant::now();
        self.step(elapsed * SPEED)
    }

    fn step(&mut self, reach: f64) -> Option<Place> {
        let &corner = self.line.get(self.next)?;
        let left = distance(self.at, corner);
        if left <= reach {
            self.at = corner;
            self.next += 1;
        } else {
            let part = reach / left;
            self.at.0 += (corner.0 - self.at.0) * part;
            self.at.1 += (corner.1 - self.at.1) * part;
        }
        Some((
            self.at.0.clamp(0., self.edge.0),
            self.at.1.clamp(0., self.edge.1),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DISPLAY: (u32, u32) = (1000, 800);

    fn walk(points: &[(u32, u32)], curved: bool, reach: f64) -> Vec<Place> {
        let mut stroke = Stroke::new(points, curved, DISPLAY).unwrap();
        std::iter::from_fn(|| stroke.step(reach)).collect()
    }

    #[test]
    fn a_straight_stroke_stops_at_every_corner() {
        let corners = [(100, 100), (150, 100), (150, 130)];
        let places = walk(&corners, false, 20.);
        assert_eq!(
            places,
            [
                (120., 100.),
                (140., 100.),
                (150., 100.),
                (150., 120.),
                (150., 130.)
            ]
        );
        // However late the host is, it never cuts a corner.
        assert_eq!(walk(&corners, false, 1e9), [(150., 100.), (150., 130.)]);
    }

    #[test]
    fn a_curved_stroke_passes_through_its_points_without_a_corner() {
        // Eight points of a circle, and the first one again to close it.
        let on_circle = |turn: u32| {
            let angle = f64::from(turn) * std::f64::consts::FRAC_PI_4;
            let at = |v: f64| (400. + 200. * v).round() as u32;
            (at(angle.cos()), at(angle.sin()))
        };
        let points: Vec<_> = (0..=8).map(on_circle).collect();
        let round = line(&points, true);
        for &(x, y) in &points {
            assert!(round.contains(&(f64::from(x), f64::from(y))));
        }
        let center = (400., 400.);
        for pair in round.windows(2) {
            assert!(distance(pair[0], pair[1]) <= 1.2 * CHORD);
            assert!((distance(pair[0], center) - 200.).abs() < 3., "{pair:?}");
        }
        // Straight lines between the same points stay well inside the circle.
        let flat = line(&points, false);
        let middle = ((flat[0].0 + flat[1].0) / 2., (flat[0].1 + flat[1].1) / 2.);
        assert!(distance(middle, center) < 187.);
    }

    #[test]
    fn a_stroke_can_be_a_dot_a_line_or_nothing() {
        assert!(Stroke::new(&[], true, DISPLAY).is_none());
        for dot in [&[(5, 6)][..], &[(5, 6), (5, 6)]] {
            assert_eq!(line(dot, true), [(5., 6.)]);
            assert!(walk(dot, true, 10.).is_empty());
        }
        assert_eq!(line(&[(0, 0), (9, 9)], true), [(0., 0.), (9., 9.)]);
        // Repeated points and a way back have no direction to divide by.
        let odd = [(10, 10), (10, 10), (40, 10), (10, 10), (10, 10), (40, 10)];
        assert!(
            line(&odd, true)
                .iter()
                .all(|p| p.0.is_finite() && p.1.is_finite())
        );
    }

    #[test]
    fn a_curve_stays_on_the_display() {
        let along_the_edge = [(300, 60), (330, 0), (400, 0), (430, 60)];
        let above = |(_, y): &Place| *y < 0.;
        assert!(line(&along_the_edge, true).iter().any(above));
        assert!(!walk(&along_the_edge, true, 5.).iter().any(above));
    }

    #[test]
    fn the_pointer_moves_at_the_speed_of_a_hand() {
        let mut stroke = Stroke::new(&[(0, 0), (900, 0)], false, DISPLAY).unwrap();
        stroke.moved -= std::time::Duration::from_millis(100);
        let (x, _) = stroke.advance().unwrap();
        assert!((80. ..200.).contains(&x), "{x}");
    }
}
