use serde::{Deserialize, Serialize};

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Layout {
    #[default]
    Grid,
    Horizontal,
    Vertical,
    Mixed,
    Stacked,
}

#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Direction {
    Left,
    Down,
    Up,
    Right,
}

impl Rect {
    fn center(self) -> (f64, f64) {
        (self.x + self.w / 2., self.y + self.h / 2.)
    }
    pub fn inset(self, n: f64) -> Self {
        let n = n.min(self.w.min(self.h) / 4.).max(0.);
        Self {
            x: self.x + n,
            y: self.y + n,
            w: self.w - 2. * n,
            h: self.h - 2. * n,
        }
    }
}

pub fn partition(r: Rect, count: usize, horizontal: bool, gap: f64) -> Vec<Rect> {
    if count == 0 {
        return vec![];
    }
    let length = if horizontal { r.w } else { r.h };
    let gap = gap.min(length / (count as f64 * 2.));
    let step = (length + gap) / count as f64;
    (0..count)
        .map(|i| {
            let start = (i as f64 * step).round();
            let end = (((i + 1) as f64 * step) - gap).round();
            if horizontal {
                Rect {
                    x: r.x + start,
                    w: (end - start).max(1.),
                    ..r
                }
            } else {
                Rect {
                    y: r.y + start,
                    h: (end - start).max(1.),
                    ..r
                }
            }
        })
        .collect()
}

pub fn tiles(r: Rect, n: usize, layout: Layout, template: Option<&[usize]>, gap: f64) -> Vec<Rect> {
    if n == 0 {
        return vec![];
    }
    match layout {
        Layout::Stacked => vec![r; n],
        Layout::Horizontal => partition(r, n, true, gap),
        Layout::Vertical => partition(r, n, false, gap),
        Layout::Mixed if n >= 3 => {
            let cols = partition(r, 2, true, gap);
            let left = n.div_ceil(2);
            partition(cols[0], left, false, gap)
                .into_iter()
                .chain(partition(cols[1], n - left, true, gap))
                .collect()
        }
        Layout::Mixed | Layout::Grid => {
            let fallback;
            let rows = if let Some(rows) = template.filter(|_| layout == Layout::Grid) {
                rows
            } else {
                let cols = (n as f64).sqrt().ceil() as usize;
                let rows = n.div_ceil(cols);
                fallback = (0..rows)
                    .map(|i| n / rows + usize::from(i < n % rows))
                    .collect::<Vec<_>>();
                &fallback
            };
            partition(r, rows.len(), false, gap)
                .into_iter()
                .zip(rows)
                .flat_map(|(r, &width)| partition(r, width, true, gap))
                .collect()
        }
    }
}

pub fn neighbor<T: Copy>(
    from: Rect,
    options: impl IntoIterator<Item = (T, Rect)>,
    dir: Direction,
) -> Option<T> {
    let (x, y) = from.center();
    options
        .into_iter()
        .filter_map(|(key, rect)| {
            let (a, b) = rect.center();
            let (major, minor) = match dir {
                Direction::Left => (x - a, y - b),
                Direction::Right => (a - x, y - b),
                Direction::Up => (y - b, x - a),
                Direction::Down => (b - y, x - a),
            };
            (major > 1.).then_some((key, major.hypot(2.5 * minor)))
        })
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(key, _)| key)
}

#[cfg(test)]
mod tests {
    use super::*;
    const R: Rect = Rect {
        x: -100.,
        y: 20.,
        w: 1000.,
        h: 600.,
    };
    #[test]
    fn four_tiles_two_by_two() {
        let t = tiles(R, 4, Layout::Grid, Some(&[2, 2]), 10.);
        assert_eq!(
            t[0],
            Rect {
                x: -100.,
                y: 20.,
                w: 495.,
                h: 295.
            }
        );
        assert_eq!(
            t[3],
            Rect {
                x: 405.,
                y: 325.,
                w: 495.,
                h: 295.
            }
        );
        assert_eq!(
            neighbor(t[0], t.iter().copied().enumerate(), Direction::Right),
            Some(1)
        );
        assert_eq!(
            neighbor(t[0], t.iter().copied().enumerate(), Direction::Down),
            Some(2)
        );
        assert_eq!(
            neighbor(t[0], t.iter().copied().enumerate(), Direction::Left),
            None
        );
    }
    #[test]
    fn all_layouts_preserve_count_and_bounds() {
        for layout in [
            Layout::Grid,
            Layout::Horizontal,
            Layout::Vertical,
            Layout::Mixed,
        ] {
            for n in 0..20 {
                let t = tiles(R, n, layout, None, 9.);
                assert_eq!(t.len(), n);
                assert!(t.iter().all(|r| r.x >= R.x
                    && r.y >= R.y
                    && r.x + r.w <= R.x + R.w
                    && r.y + r.h <= R.y + R.h));
            }
        }
    }
}
