use crate::layout::Rect;
use std::collections::BTreeSet;

#[derive(Clone, Debug, PartialEq)]
pub struct TileSizing {
    pub windows: Vec<u64>,
    pub base: Vec<Rect>,
    pub adjusted: Vec<Rect>,
}

// Return the axis and side of the source tile if the pointer is between it
// and a neighboring tile. The exterior margin and four-way crossings aren't dividers.
pub fn gap_edge(
    rects: &[Rect],
    source: usize,
    (x, y): (f64, f64),
    gap: f64,
) -> Option<(bool, bool)> {
    let a = rects[source];
    for b in rects
        .iter()
        .enumerate()
        .filter_map(|(i, b)| (i != source).then_some(b))
    {
        for (horizontal, p, across, lo, hi, other_lo, other_hi, across_lo, across_hi) in [
            (
                true,
                x,
                y,
                a.x,
                a.x + a.w,
                b.x,
                b.x + b.w,
                a.y.max(b.y),
                (a.y + a.h).min(b.y + b.h),
            ),
            (
                false,
                y,
                x,
                a.y,
                a.y + a.h,
                b.y,
                b.y + b.h,
                a.x.max(b.x),
                (a.x + a.w).min(b.x + b.w),
            ),
        ] {
            if across < across_lo || across >= across_hi {
                continue;
            }
            if p >= hi && p < other_lo && other_lo - hi <= gap + 2. {
                return Some((horizontal, true));
            }
            if p >= other_hi && p < lo && lo - other_hi <= gap + 2. {
                return Some((horizontal, false));
            }
        }
    }
    None
}

// A divider can border one or several tiles (e.g. a full-width bottom row).
// Adjust all touching segments together, preserving the existing gap.
pub fn adjust_edge(
    rects: &mut [Rect],
    source: usize,
    horizontal: bool,
    trailing: bool,
    delta: f64,
    gap: f64,
) -> bool {
    let along = |r: Rect| {
        if horizontal {
            (r.x, r.x + r.w)
        } else {
            (r.y, r.y + r.h)
        }
    };
    let across = |r: Rect| {
        if horizontal {
            (r.y, r.y + r.h)
        } else {
            (r.x, r.x + r.w)
        }
    };
    let overlaps = |a: Rect, b: Rect| {
        let (a0, a1) = across(a);
        let (b0, b1) = across(b);
        a1.min(b1) - a0.max(b0) > 1.
    };
    let original = rects[source];
    let (start, end) = along(original);
    let edge = if trailing { end } else { start };
    let neighbor = rects
        .iter()
        .enumerate()
        .filter(|(i, r)| *i != source && overlaps(original, **r))
        .filter_map(|(_, r)| {
            let (a, b) = along(*r);
            let other = if trailing { a } else { b };
            let distance = if trailing { other - edge } else { edge - other };
            (-0.5..=gap + 2.)
                .contains(&distance)
                .then_some((distance, other))
        })
        .min_by(|a, b| a.0.total_cmp(&b.0));
    let Some((_, other)) = neighbor else {
        return false;
    };
    let (before_edge, after_edge) = if trailing {
        (edge, other)
    } else {
        (other, edge)
    };
    let mut before = BTreeSet::new();
    let mut after = BTreeSet::new();
    if trailing {
        before.insert(source);
    } else {
        after.insert(source);
    }
    loop {
        let count = before.len() + after.len();
        for (i, &r) in rects.iter().enumerate() {
            let (a, b) = along(r);
            if (b - before_edge).abs() <= 0.75 && after.iter().any(|&j| overlaps(r, rects[j])) {
                before.insert(i);
            }
            if (a - after_edge).abs() <= 0.75 && before.iter().any(|&j| overlaps(r, rects[j])) {
                after.insert(i);
            }
        }
        if count == before.len() + after.len() {
            break;
        }
    }
    if before.is_empty() || after.is_empty() || before.iter().any(|i| after.contains(i)) {
        return false;
    }
    let minimum = if horizontal { 160. } else { 100. };
    let room = |i: usize| {
        let (a, b) = along(rects[i]);
        (b - a - minimum).max(0.)
    };
    let shrink_before = before
        .iter()
        .map(|i| room(*i))
        .fold(f64::INFINITY, f64::min);
    let shrink_after = after.iter().map(|i| room(*i)).fold(f64::INFINITY, f64::min);
    let delta = delta.round().clamp(-shrink_before, shrink_after);
    if delta.abs() < 1. {
        return false;
    }
    for i in before {
        if horizontal {
            rects[i].w += delta;
        } else {
            rects[i].h += delta;
        }
    }
    for i in after {
        let r = &mut rects[i];
        if horizontal {
            r.x += delta;
            r.w -= delta;
        } else {
            r.y += delta;
            r.h -= delta;
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn horizontal_divider_only_moves_touching_tiles() {
        let r = Rect {
            x: 0.,
            y: 0.,
            w: 495.,
            h: 295.,
        };
        let mut frames = [
            r,
            Rect { x: 505., ..r },
            Rect {
                y: 305.,
                w: 1000.,
                ..r
            },
        ];
        assert!(adjust_edge(&mut frames, 0, true, true, 100., 10.));
        assert_eq!(frames[0].w, 595.);
        assert_eq!((frames[1].x, frames[1].w), (605., 395.));
        assert_eq!(frames[2].w, 1000.);
        assert!(adjust_edge(&mut frames, 2, false, false, -80., 10.));
        assert_eq!(
            (frames[0].h, frames[1].h, frames[2].y, frames[2].h),
            (215., 215., 225., 375.)
        );
    }
    #[test]
    fn gap_hit_requires_a_shared_segment() {
        let r = Rect {
            x: 0.,
            y: 0.,
            w: 240.,
            h: 200.,
        };
        let frames = [
            r,
            Rect { x: 248., ..r },
            Rect { y: 208., ..r },
            Rect {
                x: 248.,
                y: 208.,
                ..r
            },
        ];
        assert_eq!(gap_edge(&frames, 0, (244., 50.), 8.), Some((true, true)));
        assert_eq!(gap_edge(&frames, 2, (50., 204.), 8.), Some((false, false)));
        assert_eq!(gap_edge(&frames, 0, (244., 204.), 8.), None);
        assert_eq!(gap_edge(&frames, 0, (50., -4.), 8.), None);
    }
    #[test]
    fn outer_edge_and_invalid_sizes_do_not_overlap() {
        let r = Rect {
            x: 0.,
            y: 0.,
            w: 250.,
            h: 300.,
        };
        let mut frames = [r, Rect { x: 258., ..r }];
        assert!(!adjust_edge(&mut frames, 0, true, false, -50., 8.));
        assert!(adjust_edge(&mut frames, 0, true, true, 800., 8.));
        assert_eq!(frames[1].w, 160.);
        assert_eq!(frames[1].x - frames[0].w, 8.);
    }
}
