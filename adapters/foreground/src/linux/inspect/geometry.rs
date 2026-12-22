//! Match a window shown by the desktop with one described by its application.
use super::accessible::{Bounds, Point};

// Largest invisible shadow that an application draws around a window or a menu.
const SHADOW: i32 = 32;

// A menu item is about as wide as its menu.
pub(super) fn is_row((x, y, w, h): Bounds, menu: Bounds) -> bool {
    x >= 0
        && y >= 0
        && x.saturating_add(w) <= menu.2
        && y.saturating_add(h) <= menu.3
        && menu.2.saturating_sub(w) <= 2 * SHADOW
}

/// The offset of a window, if the one shown at `top` is the only one that it
/// can be. Two windows of the same size can be side by side.
pub(super) fn only_place(stack: &[Bounds], top: usize, frame: Bounds) -> Option<Point> {
    let mut places = stack.iter().filter_map(|&area| offset(area, frame));
    places.next()?;
    if places.next().is_some() {
        return None;
    }
    offset(stack[top], frame)
}

/// What to add to a point of the monitor to get a point of a window drawn as
/// `shown`. None if a window with this frame cannot be the one shown there.
pub(super) fn offset(shown: Bounds, frame: Bounds) -> Option<Point> {
    // GTK 4 leaves the shadow out of the frame, and it is almost symmetrical.
    let shadow = |shown: i32, frame: i32| {
        let both = shown.checked_sub(frame)?;
        (frame > 0 && (0..=2 * SHADOW).contains(&both)).then_some(both / 2)
    };
    let (left, top) = (shadow(shown.2, frame.2)?, shadow(shown.3, frame.3)?);
    Some((
        frame.0.saturating_sub(shown.0).saturating_sub(left),
        frame.1.saturating_sub(shown.1).saturating_sub(top),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    // Bounds measured on GNOME 50 for the shell and for the application.
    #[test]
    fn a_point_of_the_monitor_becomes_a_point_of_the_window() {
        let at = |(x, y): Point, shown, frame| {
            offset(shown, frame).map(|(left, top)| (x + left, y + top))
        };
        // GTK 3 counts its shadow in the frame.
        let gtk3 = ((344, 175, 752, 589), (0, 0, 752, 589));
        assert_eq!(at((720, 715), gtk3.0, gtk3.1), Some((376, 540)));
        // GTK 4 does not.
        let gtk4 = ((345, 191, 750, 550), (0, 0, 700, 500));
        assert_eq!(at((370, 216), gtk4.0, gtk4.1), Some((0, 0)));
        // An X11 application does not count its title bar.
        let x11 = ((345, 173, 750, 587), (0, -37, 700, 537));
        assert_eq!(at((370, 235), x11.0, x11.1), Some((0, 0)));
        // A maximized window starts below the panel.
        let maximized = ((0, 32, 1440, 868), (0, 0, 1440, 868));
        assert_eq!(at((720, 851), maximized.0, maximized.1), Some((720, 819)));
    }

    #[test]
    fn two_windows_of_the_same_size_are_not_told_apart() {
        let (frame, other) = ((0, 0, 452, 389), (0, 32, 1440, 868));
        let (first, second) = ((494, 272, 452, 389), (544, 322, 452, 389));
        let offset = Some((-494, -272));
        assert_eq!(only_place(&[first, other], 0, frame), offset);
        assert_eq!(only_place(&[first, second, other], 0, frame), None);
        assert_eq!(only_place(&[other, first], 0, frame), None);
    }

    #[test]
    fn a_menu_item_is_placed_only_inside_its_own_menu() {
        let menu = (34, 93, 302, 685);
        assert!(is_row((6, 151, 290, 29), menu));
        // A menu bar entry, an item of a wider menu and one that is gone.
        for area in [
            (40, 37, 42, 29),
            (6, 5, 320, 29),
            (6, 700, 290, 29),
            (6, 151, i32::MIN, 29),
            (i32::MIN, i32::MIN, i32::MIN, i32::MIN),
        ] {
            assert!(!is_row(area, menu), "{area:?}");
        }
    }

    #[test]
    fn a_window_of_another_size_is_another_window() {
        let menu = (695, 416, 130, 107);
        for frame in [
            (0, 0, 752, 589),
            (0, 0, 131, 107),
            (0, 0, 60, 40),
            (0, 0, 0, 0),
            (i32::MIN, i32::MIN, i32::MIN, i32::MIN),
        ] {
            assert_eq!(offset(menu, frame), None, "{frame:?}");
        }
    }
}
