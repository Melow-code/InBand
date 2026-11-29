//! Where the window goes, and how large it is, on a screen.

/// The size of the window, in logical pixels, at the zoom 1.
pub const WIDTH: f64 = 860.0;
pub const HEIGHT: f64 = 540.0;
/// The room around the window, in logical pixels.
const MARGIN: f64 = 16.0;
/// Below, the words cannot be read: the window then goes out of a screen that is too small.
const SMALLEST: f64 = 0.4;

/// A part of the desktop, in physical pixels: the work area of a screen, without the taskbar, or the
/// window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Area {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

impl Area {
    #[must_use]
    pub fn contains(&self, other: &Self) -> bool {
        let end = |start: i32, size: u32| i64::from(start) + i64::from(size);
        self.x <= other.x
            && self.y <= other.y
            && end(other.x, other.width) <= end(self.x, self.width)
            && end(other.y, other.height) <= end(self.y, self.height)
    }
}

/// How much the window shrinks so that it fits in the work area at this scale, with its margin. It
/// never grows.
#[must_use]
pub fn zoom(work: Area, scale: f64) -> f64 {
    let fits = |room: u32, size: f64| (f64::from(room) / scale - 2.0 * MARGIN) / size;
    fits(work.width, WIDTH)
        .min(fits(work.height, HEIGHT))
        .clamp(SMALLEST, 1.0)
}

/// The window in the middle of the work area.
#[must_use]
pub fn centered(work: Area, scale: f64) -> Area {
    let zoom = zoom(work, scale);
    let (width, height) = (pixels(WIDTH * zoom * scale), pixels(HEIGHT * zoom * scale));
    let middle = |start: i32, room: u32, size: u32| {
        let free = i64::from(room) - i64::from(size);
        i32::try_from(i64::from(start) + free / 2).unwrap_or(start)
    };
    Area {
        x: middle(work.x, work.width, width),
        y: middle(work.y, work.height, height),
        width,
        height,
    }
}

/// The physical pixels of a length. It is small and not negative.
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "the length is clamped to the range"
)]
fn pixels(length: f64) -> u32 {
    length.round().clamp(0.0, f64::from(u32::MAX)) as u32
}

#[cfg(test)]
mod tests {
    use super::*;

    fn work(width: u32, height: u32) -> Area {
        Area {
            x: 0,
            y: 0,
            width,
            height,
        }
    }

    #[test]
    fn the_window_keeps_its_size_where_it_fits() {
        for (area, scale) in [
            (work(1920, 1032), 1.0),
            (work(1920, 1032), 1.5),
            (work(2560, 1380), 2.0),
            (work(892, 572), 1.0),
        ] {
            assert!((zoom(area, scale) - 1.0).abs() < 1e-9, "{area:?} {scale}");
        }
    }

    /// 1080 lines at 200 %, with a taskbar of 48: the buttons were under it.
    #[test]
    fn the_window_shrinks_to_the_work_area() {
        for (area, scale) in [
            (work(1920, 1032), 2.0),
            (work(1920, 1008), 2.25),
            (work(1366, 720), 1.5),
            (work(1280, 680), 2.0),
            // Too small at the scale 1 too.
            (work(800, 560), 1.0),
            (work(640, 440), 1.0),
        ] {
            let zoom = zoom(area, scale);
            assert!(zoom < 1.0, "{area:?} {scale}");
            let window = centered(area, scale);
            assert!(area.contains(&window), "{area:?} {scale}: {window:?}");
            // The margin, to a pixel.
            let room = (area.height - window.height).min(area.width - window.width);
            assert!(f64::from(room) >= 2.0 * MARGIN * scale - 2.0, "{window:?}");
        }
    }

    /// A screen left of the first one, with its taskbar at the top.
    #[test]
    fn the_window_is_in_the_middle_of_its_own_screen() {
        let area = Area {
            x: -1920,
            y: 48,
            width: 1920,
            height: 1032,
        };
        let window = centered(area, 1.25);
        assert_eq!((window.width, window.height), (1075, 675));
        assert_eq!((window.x, window.y), (-1920 + 422, 48 + 178));
        assert!(area.contains(&window));
        assert!(!work(1920, 1080).contains(&window));
    }

    #[test]
    fn nothing_is_too_small_to_calculate() {
        for area in [work(0, 0), work(100, 80)] {
            assert!((zoom(area, 3.0) - SMALLEST).abs() < 1e-9);
            assert!(centered(area, 3.0).width > 0);
        }
    }
}
