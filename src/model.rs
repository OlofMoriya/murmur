use crate::{
    config::Config,
    layout::{self, Direction, Layout, Rect},
    resize::{self, TileSizing},
    transactions::{Checkpoint, GroupChange, GroupMembership, GroupSizing, Mark, Slot, State},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug)]
pub struct Window {
    pub id: u64,
    pub screen: u32,
    pub rect: Rect,
    pub bundle: String,
    pub title: String,
    pub visible: bool,
    pub focused: bool,
    pub eligible: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Group {
    pub display: u32,
    pub id: u64,
}

#[derive(Clone, Default)]
struct Membership {
    group: u64,
    assigned: bool,
    floating: bool,
}

#[derive(Clone, Default)]
pub struct Snapshot {
    pub screens: BTreeMap<u32, Rect>,
    pub screen_names: BTreeMap<u32, String>,
    pub windows: BTreeMap<u64, Window>,
    pub closed: BTreeSet<u64>,
}

#[derive(Clone, Default)]
pub struct Model {
    pub snap: Snapshot,
    members: BTreeMap<u64, Membership>,
    order: Vec<u64>,
    layouts: BTreeMap<u64, Layout>,
    before_stack: BTreeMap<u64, Layout>,
    // Full-display stacking is a frame override, not a change to group membership.
    stacked_displays: BTreeSet<u32>,
    // Prevent undo from restoring a temporary stack after a macOS Space switch.
    space_epoch: u64,
    labels: BTreeMap<u64, GroupLabel>,
    recent: BTreeMap<Group, u64>,
    sizing: BTreeMap<Group, TileSizing>,
    group_sizing: GroupSizing,
    next_group: u64,
    pub paused: bool,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum Command {
    FocusDirection {
        direction: Direction,
        window: Option<u64>,
    },
    FocusWindow {
        window: u64,
    },
    MoveWindow {
        direction: Direction,
        window: Option<u64>,
    },
    ToggleFloat {
        window: Option<u64>,
    },
    SendToGroup {
        direction: Direction,
        window: Option<u64>,
    },
    SendToGroupId {
        group: Group,
        window: Option<u64>,
    },
    NewGroup {
        window: Option<u64>,
    },
    SendToDisplay {
        window: Option<u64>,
        display: Option<u32>,
        target: Option<String>,
    },
    NameGroup {
        name: String,
        key: Option<String>,
        group: Option<Group>,
        window: Option<u64>,
    },
    SendToSpace {
        desktop: u8,
        window: Option<u64>,
    },
    SetLayout {
        layout: Layout,
        window: Option<u64>,
    },
    CycleLayout {
        window: Option<u64>,
    },
    ToggleStack {
        window: Option<u64>,
    },
    SetPaused {
        paused: bool,
    },
    Retile,
    ResetGroups {
        display: Option<u32>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct GroupLabel {
    pub name: String,
    pub key: char,
}

pub struct PickerGroup {
    pub group: Group,
    pub frame: Rect,
    pub label: Option<GroupLabel>,
    pub stacked: bool,
    pub windows: Vec<PickerWindow>,
    pub recent: Option<u64>,
}
pub struct PickerWindow {
    pub id: u64,
    pub rect: Rect,
    pub title: String,
}

pub enum Effect {
    None,
    Focus(u64),
    FloatChanged {
        id: u64,
        floating: bool,
        previous_group: u64,
        refocus: bool,
    },
    MoveToDisplay {
        id: u64,
        display: u32,
        frame: Rect,
    },
    MoveToSpace {
        id: u64,
        desktop: u8,
        display: u32,
    },
    Retile,
    RetileDisplay(u32),
}
struct Plan {
    groups: BTreeMap<Group, Rect>,
    tiles: BTreeMap<u64, Rect>,
}

pub type Point = (f64, f64);
pub struct Drag {
    start: Point,
    source: (u64, Group, Rect),
    slots: Vec<(u64, Group, Rect)>,
    swap_allowed: bool,
    gap_edge: Option<(bool, bool)>,
    group_gap: bool,
}
impl Drag {
    pub fn group_gap(&self) -> bool {
        self.group_gap
    }
    pub fn matches_source(&self, model: &Model, cfg: &Config, id: u64) -> bool {
        id == self.source.0
            || (self.group_gap && model.topology(cfg).contains(&(id, self.source.1)))
    }
    pub fn group(&self, model: &Model) -> Group {
        model
            .snap
            .windows
            .get(&self.source.0)
            .map_or(self.source.1, |w| model.group(w))
    }
    pub fn preview(&self, end: Point) -> Option<Rect> {
        if !self.swap_allowed || (end.0 - self.start.0).hypot(end.1 - self.start.1) < 18. {
            return None;
        }
        let (from, group, source_rect) = self.source;
        self.slots
            .iter()
            .filter(|(id, g, r)| {
                *id != from && *r != source_rect && g.display == group.display && contains(*r, end)
            })
            .min_by(|a, b| distance_to_center(a.2, end).total_cmp(&distance_to_center(b.2, end)))
            .map(|(_, _, r)| *r)
    }
}
fn distance_to_center(r: Rect, p: Point) -> f64 {
    (r.x + r.w / 2. - p.0).hypot(r.y + r.h / 2. - p.1)
}
fn contains(r: Rect, (x, y): Point) -> bool {
    x >= r.x && x < r.x + r.w && y >= r.y && y < r.y + r.h
}

fn near_resize_edge(r: Rect, (x, y): Point) -> bool {
    const EDGE: f64 = 11.;
    x >= r.x - 5.
        && x <= r.x + r.w + 5.
        && y >= r.y - 5.
        && y <= r.y + r.h + 5.
        && ((x - r.x).abs() <= EDGE
            || (r.x + r.w - x).abs() <= EDGE
            || (y - r.y).abs() <= EDGE
            || (r.y + r.h - y).abs() <= EDGE)
}
fn interaction_start(cfg: &Config, r: Rect, p: Point) -> bool {
    (cfg.resize_tiles && near_resize_edge(r, p))
        || (cfg.drag_swap && contains(r, p) && p.1 - r.y <= 60.)
}

impl Model {
    pub fn is_floating(&self, id: u64) -> bool {
        self.members.get(&id).is_some_and(|member| member.floating)
    }
    pub fn might_drag_tile(&self, cfg: &Config, start: Point) -> bool {
        self.topology(cfg).iter().any(|(id, _)| {
            let rect = self.snap.windows[id].rect;
            interaction_start(cfg, rect, start)
                || (cfg.resize_tiles
                    && !contains(rect, start)
                    && contains(
                        Rect {
                            x: rect.x - cfg.gap - 2.,
                            y: rect.y - cfg.gap - 2.,
                            w: rect.w + 2. * cfg.gap + 4.,
                            h: rect.h + 2. * cfg.gap + 4.,
                        },
                        start,
                    ))
        })
    }
    pub fn gap_drag(&self, cfg: &Config, start: Point) -> Option<(Drag, Point)> {
        if !cfg.resize_tiles {
            return None;
        }
        let plan = self.plan(cfg);
        let mut closest = None;
        let mut distance = f64::INFINITY;
        for (group, ids) in self.groups(cfg) {
            if self.stacked_displays.contains(&group.display) {
                continue;
            }
            let group_rects: Vec<_> = plan
                .groups
                .iter()
                .filter(|(g, _)| g.display == group.display)
                .collect();
            let group_edge = group_rects
                .iter()
                .position(|(g, _)| **g == group)
                .and_then(|i| {
                    let rects: Vec<_> = group_rects.iter().map(|(_, r)| **r).collect();
                    resize::gap_edge(&rects, i, start, cfg.gap)
                });
            if group_edge.is_none() && self.layout(group, cfg) == Layout::Stacked {
                continue;
            }
            let Some(rects) = ids
                .iter()
                .map(|id| plan.tiles.get(id).copied())
                .collect::<Option<Vec<_>>>()
            else {
                continue;
            };
            for (i, id) in ids.into_iter().enumerate() {
                let Some(edge) = group_edge.or_else(|| resize::gap_edge(&rects, i, start, cfg.gap))
                else {
                    continue;
                };
                let r = self.snap.windows[&id].rect;
                if contains(r, start) || r.w < 2. || r.h < 2. {
                    continue;
                }
                let probe = (
                    start.0.clamp(r.x + 1., r.x + r.w - 1.),
                    start.1.clamp(r.y + 1., r.y + r.h - 1.),
                );
                let d = (start.0 - probe.0).hypot(start.1 - probe.1);
                if d < distance && d <= cfg.gap + 3. {
                    distance = d;
                    closest = Some((
                        Drag {
                            start,
                            source: (id, group, r),
                            slots: Vec::new(),
                            swap_allowed: false,
                            gap_edge: Some(edge),
                            group_gap: group_edge.is_some(),
                        },
                        probe,
                    ));
                }
            }
        }
        closest
    }
    pub fn begin_drag(&self, cfg: &Config, source: u64, start: Point) -> Option<Drag> {
        let slots = self
            .topology(cfg)
            .into_iter()
            .map(|(id, group)| (id, group, self.snap.windows[&id].rect))
            .collect::<Vec<_>>();
        // Do not infer a drag source from overlap: the window above this tile
        // could be a float, a dialog, or an excluded app.
        let source = *slots
            .iter()
            .find(|(id, _, r)| *id == source && interaction_start(cfg, *r, start))?;
        let resize = cfg.resize_tiles && near_resize_edge(source.2, start);
        let swap_allowed = cfg.drag_swap
            && !self.stacked_displays.contains(&source.1.display)
            && !resize
            && start.1 - source.2.y <= 60.
            && slots.iter().any(|(id, g, r)| {
                *id != source.0 && g.display == source.1.display && *r != source.2
            });
        (resize || swap_allowed).then_some(Drag {
            start,
            source,
            slots,
            swap_allowed,
            gap_edge: None,
            group_gap: false,
        })
    }

    // None is a move/click, Some(false) requests a snap back, and Some(true)
    // requests reflow with the divider adjusted.
    pub fn resize_drop(&mut self, cfg: &Config, drag: &Drag, end: Point) -> Option<bool> {
        if !cfg.resize_tiles {
            return None;
        }
        let (id, group, before) = drag.source;
        let w = self.snap.windows.get(&id)?;
        if !w.visible || !Self::managed(cfg, w) || self.is_floating(id) || self.group(w) != group {
            return None;
        }
        if drag.group_gap && !self.stacked_displays.contains(&group.display) {
            return self.resize_group_gap(cfg, drag, end).then_some(true);
        }
        let actual = w.rect;
        let changed_x = (actual.w - before.w).abs() > 4.;
        let changed_y = (actual.h - before.h).abs() > 4.;
        if drag.gap_edge.is_none() && !changed_x && !changed_y {
            return None;
        }
        if drag.gap_edge.is_none() && !near_resize_edge(before, drag.start) {
            return Some(false);
        }
        let layout = self.layout(group, cfg);
        if layout == Layout::Stacked || self.stacked_displays.contains(&group.display) {
            return Some(false);
        }
        let plan = self.plan(cfg);
        let Some(&area) = plan.groups.get(&group) else {
            return Some(false);
        };
        let windows = self.groups(cfg).remove(&group).unwrap_or_default();
        let Some(index) = windows.iter().position(|wid| *wid == id) else {
            return Some(false);
        };
        let mut adjusted = windows
            .iter()
            .filter_map(|id| plan.tiles.get(id).copied())
            .collect::<Vec<_>>();
        if adjusted.len() != windows.len() {
            return Some(false);
        }
        let mut applied = false;
        if let Some((horizontal, trailing)) = drag.gap_edge {
            let delta = if horizontal {
                end.0 - drag.start.0
            } else {
                end.1 - drag.start.1
            };
            if delta.abs() > 4.
                && resize::gap_edge(&adjusted, index, drag.start, cfg.gap) == drag.gap_edge
            {
                applied =
                    resize::adjust_edge(&mut adjusted, index, horizontal, trailing, delta, cfg.gap);
            }
        } else {
            for (horizontal, changed, lower, upper, start, low_delta, high_delta) in [
                (
                    true,
                    changed_x,
                    before.x,
                    before.x + before.w,
                    drag.start.0,
                    actual.x - before.x,
                    actual.x + actual.w - before.x - before.w,
                ),
                (
                    false,
                    changed_y,
                    before.y,
                    before.y + before.h,
                    drag.start.1,
                    actual.y - before.y,
                    actual.y + actual.h - before.y - before.h,
                ),
            ] {
                if !changed {
                    continue;
                }
                let trailing = (start - upper).abs() < (start - lower).abs();
                let delta = if trailing { high_delta } else { low_delta };
                if delta.abs() > 4. {
                    applied |= resize::adjust_edge(
                        &mut adjusted,
                        index,
                        horizontal,
                        trailing,
                        delta,
                        cfg.gap,
                    );
                }
            }
        }
        if applied {
            let base = layout::tiles(
                area,
                windows.len(),
                layout,
                cfg.grid.get(&windows.len().to_string()).map(Vec::as_slice),
                cfg.gap,
            );
            // Sizing is already scoped to the display, exact window order and base rects.
            // Promoting the default group would move it to a different slot on this display.
            self.sizing.insert(
                group,
                TileSizing {
                    windows,
                    base,
                    adjusted,
                },
            );
        }
        if drag.gap_edge.is_some() && !applied && !changed_x && !changed_y {
            None
        } else {
            Some(applied)
        }
    }

    fn resize_group_gap(&mut self, cfg: &Config, drag: &Drag, end: Point) -> bool {
        let group = drag.source.1;
        let Some((horizontal, trailing)) = drag.gap_edge else {
            return false;
        };
        let delta = if horizontal {
            end.0 - drag.start.0
        } else {
            end.1 - drag.start.1
        };
        if delta.abs() <= 4. {
            return false;
        }
        let groups: Vec<_> = self
            .groups(cfg)
            .into_iter()
            .filter(|(g, _)| g.display == group.display)
            .collect();
        let Some(index) = groups.iter().position(|(g, _)| *g == group) else {
            return false;
        };
        let Some(bounds) = self.snap.screens.get(&group.display) else {
            return false;
        };
        let base = layout::tiles(
            bounds.inset(cfg.outer_gap),
            groups.len(),
            cfg.group_layout,
            None,
            cfg.gap,
        );
        let mut adjusted = self
            .group_sizing
            .get(&groups)
            .filter(|(original, _)| *original == base)
            .map_or_else(|| base.clone(), |(_, adjusted)| adjusted.clone());
        if resize::gap_edge(&adjusted, index, drag.start, cfg.gap) != drag.gap_edge
            || !resize::adjust_edge(&mut adjusted, index, horizontal, trailing, delta, cfg.gap)
        {
            return false;
        }
        self.group_sizing.insert(groups, (base, adjusted));
        true
    }

    pub fn swap_drop(&mut self, cfg: &Config, drag: Drag, end: Point) -> bool {
        if !drag.swap_allowed || self.stacked_displays.contains(&drag.source.1.display) {
            return false;
        }
        let dx = end.0 - drag.start.0;
        let dy = end.1 - drag.start.1;
        if dx.hypot(dy) < 18. {
            return false;
        }
        let current = |id: u64, original: Group| {
            self.snap.windows.get(&id).filter(|w| {
                w.visible
                    && Self::managed(cfg, w)
                    && self.group(w) == original
                    && !self.members[&id].floating
            })
        };
        let (from, group, source_rect) = drag.source;
        let Some(w) = current(from, group) else {
            return false;
        };
        let x = w.rect.x - source_rect.x;
        let y = w.rect.y - source_rect.y;
        // The confirmed source must translate along the gesture, not resize.
        if x.hypot(y) < 16.
            || x * dx + y * dy <= 0.
            || (x - dx).hypot(y - dy) > dx.hypot(dy) * 0.65 + 14.
            || (w.rect.w - source_rect.w).abs() > 8.
            || (w.rect.h - source_rect.h).abs() > 8.
        {
            return false;
        }
        let target = drag
            .slots
            .iter()
            .filter(|&&(id, g, r)| {
                id != from
                    && r != source_rect
                    && g.display == group.display
                    && contains(r, end)
                    && current(id, g).is_some_and(|w| contains(w.rect, end))
            })
            .min_by(|a, b| distance_to_center(a.2, end).total_cmp(&distance_to_center(b.2, end)));
        let Some(&(to, _, _)) = target else {
            return false;
        };
        self.swap_slots(cfg, from, to);
        true
    }

    pub fn groups_overlap(&self, cfg: &Config, display: u32) -> bool {
        let tiles: Vec<_> = self
            .topology(cfg)
            .into_iter()
            .filter(|(_, group)| group.display == display)
            .collect();
        tiles.iter().enumerate().any(|(i, (id, group))| {
            let a = self.snap.windows[id].rect;
            tiles[i + 1..].iter().any(|(other, other_group)| {
                let b = self.snap.windows[other].rect;
                group != other_group
                    && (a.x + a.w).min(b.x + b.w) - a.x.max(b.x) > 4.
                    && (a.y + a.h).min(b.y + b.h) - a.y.max(b.y) > 4.
            })
        })
    }
    pub fn group_has_overlap(&self, cfg: &Config, group: Group) -> bool {
        let Some(ids) = self.groups(cfg).remove(&group) else {
            return false;
        };
        ids.iter().enumerate().any(|(i, id)| {
            let a = self.snap.windows[id].rect;
            ids[i + 1..].iter().any(|other| {
                let b = self.snap.windows[other].rect;
                (a.x + a.w).min(b.x + b.w) - a.x.max(b.x) > 4.
                    && (a.y + a.h).min(b.y + b.h) - a.y.max(b.y) > 4.
            })
        })
    }
    fn swap_slots(&mut self, cfg: &Config, from: u64, to: u64) {
        let display = self.snap.windows[&from].screen;
        let from_group = self.group(&self.snap.windows[&from]);
        let to_group = self.group(&self.snap.windows[&to]);
        let groups: GroupMembership = self
            .groups(cfg)
            .into_iter()
            .filter(|(group, _)| group.display == display)
            .collect();
        let replace = |ids: &mut Vec<u64>| {
            for id in ids {
                *id = match *id {
                    id if id == from => to,
                    id if id == to => from,
                    id => id,
                };
            }
        };
        // Sizes belong to the slots, not the windows currently occupying them.
        for (group, ids) in &groups {
            if (*group == from_group || *group == to_group)
                && let Some(sizing) = self.sizing.get_mut(group).filter(|s| s.windows == *ids)
            {
                replace(&mut sizing.windows);
            }
        }
        if let Some(sizing) = self.group_sizing.remove(&groups) {
            let mut swapped = groups;
            for (_, ids) in &mut swapped {
                replace(ids);
            }
            self.group_sizing.insert(swapped, sizing);
        }
        let a = self.order.iter().position(|id| *id == from).unwrap();
        let b = self.order.iter().position(|id| *id == to).unwrap();
        self.order.swap(a, b);
        let (from_group, to_group) = (self.members[&from].group, self.members[&to].group);
        self.members.get_mut(&from).unwrap().group = to_group;
        self.members.get_mut(&to).unwrap().group = from_group;
    }
    pub fn focus_after_close(&self, next: &Snapshot, cfg: &Config) -> Option<u64> {
        let closed = self.snap.windows.values().find(|w| {
            w.focused
                && w.visible
                && Self::managed(cfg, w)
                && !self.members[&w.id].floating
                && next.closed.contains(&w.id)
        })?;
        let candidates = || {
            next.windows.values().filter(|w| {
                w.visible
                    && Self::managed(cfg, w)
                    && !self.members.get(&w.id).is_some_and(|m| m.floating)
            })
        };
        if next.windows.values().any(|w| w.visible && w.focused) {
            // Do not steal focus from an app the user explicitly excluded.
            return None;
        }
        let group = self.group(closed);
        let center = |r: Rect| (r.x + r.w / 2., r.y + r.h / 2.);
        let (x, y) = center(closed.rect);
        candidates()
            .min_by(|a, b| {
                let rank = |w: &Window| {
                    let (wx, wy) = center(w.rect);
                    let same_group = w.screen == group.display
                        && self.members.get(&w.id).map_or(0, |m| m.group) == group.id;
                    (
                        !same_group,
                        w.screen != group.display,
                        (wx - x).hypot(wy - y),
                    )
                };
                let (ag, ad, ar) = rank(a);
                let (bg, bd, br) = rank(b);
                (ag, ad).cmp(&(bg, bd)).then_with(|| ar.total_cmp(&br))
            })
            .map(|w| w.id)
    }
    pub fn update(&mut self, snap: Snapshot, cfg: &Config) -> bool {
        let before = self.topology(cfg);
        let before_screens = std::mem::take(&mut self.snap.screens);
        // Apps can omit all AX windows on an inactive Space indefinitely.
        // Only a confirmed close or app exit invalidates a session identity.
        self.members.retain(|id, _| !snap.closed.contains(id));
        self.order.retain(|id| self.members.contains_key(id));
        for &id in snap.windows.keys() {
            if let std::collections::btree_map::Entry::Vacant(e) = self.members.entry(id) {
                e.insert(Membership::default());
                self.order.push(id);
            }
        }
        // Join a currently visible group on first visibility or when crossing displays.
        let crossed = snap
            .windows
            .values()
            .filter(|w| {
                w.visible
                    && self
                        .snap
                        .windows
                        .get(&w.id)
                        .is_some_and(|old| old.visible && old.screen != w.screen)
            })
            .map(|w| w.id)
            .collect::<BTreeSet<_>>();
        let mut preferred = BTreeMap::<u32, (bool, u64)>::new();
        for w in snap
            .windows
            .values()
            .filter(|w| w.visible && Self::managed(cfg, w))
        {
            let m = &self.members[&w.id];
            if !m.assigned || m.floating || crossed.contains(&w.id) {
                continue;
            }
            let focused = self.snap.windows.get(&w.id).is_some_and(|old| old.focused);
            let slot = preferred.entry(w.screen).or_insert((focused, m.group));
            if focused {
                *slot = (true, m.group);
            }
        }
        let mut arrivals = Vec::new();
        for w in snap
            .windows
            .values()
            .filter(|w| w.visible && Self::managed(cfg, w))
        {
            let m = self.members.get_mut(&w.id).unwrap();
            if !m.assigned || crossed.contains(&w.id) {
                if m.assigned {
                    arrivals.push(w.id);
                }
                m.group = preferred.get(&w.screen).map_or(0, |(_, group)| *group);
                m.assigned = true;
            }
        }
        for id in arrivals {
            self.order.retain(|existing| *existing != id);
            self.order.push(id);
        }
        let groups = self
            .members
            .values()
            .map(|m| m.group)
            .collect::<BTreeSet<_>>();
        self.layouts.retain(|id, _| groups.contains(id));
        self.before_stack.retain(|id, _| groups.contains(id));
        self.sizing.retain(|group, _| groups.contains(&group.id));
        self.group_sizing.retain(|groups, _| {
            groups
                .iter()
                .all(|(_, ids)| ids.iter().all(|id| self.members.contains_key(id)))
        });
        self.labels.retain(|id, _| groups.contains(id));
        self.recent.retain(|_, id| self.members.contains_key(id));
        self.stacked_displays
            .retain(|display| snap.screens.contains_key(display));
        self.snap = snap;
        if let Some(window) = self.snap.windows.values().find(|w| {
            w.visible && w.focused && Self::managed(cfg, w) && !self.members[&w.id].floating
        }) {
            self.recent.insert(self.group(window), window.id);
        }
        self.snap.screens != before_screens || self.topology(cfg) != before
    }
    pub fn space_changed(&mut self) {
        self.stacked_displays.clear();
        self.space_epoch += 1;
    }
    fn managed(cfg: &Config, w: &Window) -> bool {
        w.eligible && !cfg.exclude.iter().any(|r| r.matches(&w.bundle, &w.title))
    }
    fn group(&self, w: &Window) -> Group {
        Group {
            display: w.screen,
            id: self.members[&w.id].group,
        }
    }
    fn topology(&self, cfg: &Config) -> Vec<(u64, Group)> {
        self.order
            .iter()
            .filter_map(|id| {
                let w = self.snap.windows.get(id)?;
                (w.visible && Self::managed(cfg, w) && !self.members[id].floating)
                    .then(|| (*id, self.group(w)))
            })
            .collect()
    }
    fn groups(&self, cfg: &Config) -> BTreeMap<Group, Vec<u64>> {
        let mut groups = BTreeMap::<Group, Vec<u64>>::new();
        for (id, group) in self.topology(cfg) {
            groups.entry(group).or_default().push(id);
        }
        groups
    }
    fn layout(&self, group: Group, cfg: &Config) -> Layout {
        self.layouts.get(&group.id).copied().unwrap_or(cfg.layout)
    }
    fn plan(&self, cfg: &Config) -> Plan {
        let mut by_display = BTreeMap::<u32, Vec<(Group, Vec<u64>)>>::new();
        for (g, ids) in self.groups(cfg) {
            by_display.entry(g.display).or_default().push((g, ids));
        }
        let mut plan = Plan {
            groups: BTreeMap::new(),
            tiles: BTreeMap::new(),
        };
        for (display, groups) in by_display {
            let Some(bounds) = self.snap.screens.get(&display) else {
                continue;
            };
            let n = groups.len();
            let cells = layout::tiles(
                bounds.inset(cfg.outer_gap),
                n,
                cfg.group_layout,
                None,
                cfg.gap,
            );
            let cells = self
                .group_sizing
                .get(&groups)
                .filter(|(base, _)| *base == cells)
                .map_or(cells, |(_, adjusted)| adjusted.clone());
            for ((g, ids), area) in groups.into_iter().zip(cells) {
                let count = ids.len();
                let rects = layout::tiles(
                    area,
                    count,
                    self.layout(g, cfg),
                    cfg.grid.get(&count.to_string()).map(Vec::as_slice),
                    cfg.gap,
                );
                let rects = self
                    .sizing
                    .get(&g)
                    .filter(|s| s.windows == ids && s.base == rects)
                    .map_or(rects, |s| s.adjusted.clone());
                plan.groups.insert(g, area);
                plan.tiles.extend(ids.into_iter().zip(rects));
            }
        }
        plan
    }
    pub fn frames(&self, cfg: &Config) -> BTreeMap<u64, Rect> {
        let mut tiles = self.plan(cfg).tiles;
        for (id, frame) in &mut tiles {
            let display = self.snap.windows[id].screen;
            if self.stacked_displays.contains(&display) {
                *frame = self.snap.screens[&display].inset(cfg.outer_gap);
            }
        }
        tiles
    }
    pub fn status(&self, cfg: &Config, titles: bool) -> Value {
        let groups = self.groups(cfg);
        let list = self.order.iter().filter_map(|id| {
            let w = self.snap.windows.get(id)?;
            if !w.visible || !Self::managed(cfg,w) { return None; }
            let floating = self.members[id].floating;
            let mut v = json!({"id":id,"bundle": w.bundle,"focused":w.focused,"floating":floating,"group":(!floating).then(|| self.group(w)),"rect":w.rect});
            if titles { v["title"] = json!(w.title); }
            Some(v)
        }).collect::<Vec<_>>();
        let displays = self
            .snap
            .screens
            .iter()
            .map(|(&id, rect)| json!({"id":id,"name":self.snap.screen_names.get(&id),"rect":rect,"stacked":self.stacked_displays.contains(&id)}))
            .collect::<Vec<_>>();
        json!({"paused":self.paused,"displays":displays,"windows":list,"groups":groups.into_iter().map(|(g,windows)|json!({"group":g,"layout":self.layout(g,cfg),"label":self.labels.get(&g.id),"windows":windows})).collect::<Vec<_>>()})
    }
    fn target(&self, cfg: &Config, id: Option<u64>) -> Result<&Window, String> {
        id.and_then(|id| self.snap.windows.get(&id))
            .or_else(|| {
                if id.is_none() {
                    self.snap.windows.values().find(|w| w.focused)
                } else {
                    None
                }
            })
            .filter(|w| w.visible && Self::managed(cfg, w))
            .ok_or_else(|| "no visible managed window for that target".into())
    }
    fn move_to_display(
        &self,
        cfg: &Config,
        window: Option<u64>,
        display: Option<u32>,
        target: Option<&str>,
    ) -> Result<Effect, String> {
        let w = self.target(cfg, window)?;
        if display.is_some() && target.is_some() {
            return Err("choose either display ID or target name, not both".into());
        }
        let display = if let Some(display) = display {
            display
        } else if let Some(target) = target.or(cfg.default_display_target.as_deref()) {
            let name = cfg
                .display_targets
                .get(target)
                .map_or(target, String::as_str);
            let mut matches = self
                .snap
                .screen_names
                .iter()
                .filter(|(_, candidate)| candidate.eq_ignore_ascii_case(name))
                .map(|(&id, _)| id);
            let id = matches
                .next()
                .ok_or_else(|| format!("display {name:?} is not connected"))?;
            if matches.next().is_some() {
                return Err(format!(
                    "more than one display is named {name:?}; specify a display ID"
                ));
            }
            id
        } else {
            let mut displays = self.snap.screens.iter().collect::<Vec<_>>();
            if displays.len() < 2 {
                return Err("connect a second display first".into());
            }
            displays.sort_by(|a, b| {
                a.1.x
                    .total_cmp(&b.1.x)
                    .then_with(|| a.1.y.total_cmp(&b.1.y))
                    .then_with(|| a.0.cmp(b.0))
            });
            let index = displays
                .iter()
                .position(|(id, _)| **id == w.screen)
                .ok_or("window's display is not available")?;
            *displays[(index + 1) % displays.len()].0
        };
        let bounds = self
            .snap
            .screens
            .get(&display)
            .ok_or("target display is not connected")?
            .inset(cfg.outer_gap);
        if display == w.screen {
            return Ok(Effect::None);
        }
        let width = w.rect.w.min(bounds.w);
        let height = w.rect.h.min(bounds.h);
        let frame = Rect {
            x: bounds.x + (bounds.w - width) / 2.,
            y: bounds.y + (bounds.h - height) / 2.,
            w: width,
            h: height,
        };
        Ok(Effect::MoveToDisplay {
            id: w.id,
            display,
            frame,
        })
    }
    pub fn checkpoint(&self, cfg: &Config) -> Checkpoint {
        let mut check = Checkpoint {
            state: State {
                slots: BTreeMap::new(),
                order: Vec::new(),
                layouts: self.layouts.clone(),
                before_stack: self.before_stack.clone(),
                stacked_displays: self.stacked_displays.clone(),
                space_epoch: self.space_epoch,
                labels: self.labels.clone(),
                screens: self.snap.screens.clone(),
                sizing: self.sizing.clone(),
                group_sizing: self.group_sizing.clone(),
            },
            float_frames: BTreeMap::new(),
            next_group: self.next_group,
        };
        for id in &self.order {
            let Some(w) = self
                .snap
                .windows
                .get(id)
                .filter(|w| w.visible && Self::managed(cfg, w))
            else {
                continue;
            };
            let m = &self.members[id];
            check.state.order.push(*id);
            check.state.slots.insert(
                *id,
                Slot {
                    group: m.group,
                    display: w.screen,
                    floating: m.floating,
                    assigned: m.assigned,
                },
            );
            if m.floating {
                check.track_float(w);
            }
        }
        check
    }
    pub fn restore_checkpoint(
        &mut self,
        cfg: &Config,
        check: &Checkpoint,
    ) -> (usize, Vec<(u64, Rect)>) {
        let mut restored = BTreeSet::new();
        let mut groups = BTreeSet::new();
        let mut floats = Vec::new();
        for (&id, slot) in &check.state.slots {
            if !self
                .snap
                .windows
                .get(&id)
                .is_some_and(|w| w.visible && w.screen == slot.display && Self::managed(cfg, w))
            {
                continue;
            }
            let Some(member) = self.members.get_mut(&id) else {
                continue;
            };
            groups.extend([member.group, slot.group]);
            if slot.floating
                && !member.floating
                && let Some(rect) = check.float_frames.get(&id)
            {
                floats.push((id, *rect));
            }
            member.group = slot.group;
            member.floating = slot.floating;
            member.assigned = slot.assigned;
            restored.insert(id);
        }
        let mut order = check
            .state
            .order
            .iter()
            .copied()
            .filter(|id| restored.contains(id));
        for id in self.order.iter_mut().filter(|id| restored.contains(id)) {
            if let Some(wanted) = order.next() {
                *id = wanted;
            }
        }
        for id in groups {
            if let Some(value) = check.state.layouts.get(&id) {
                self.layouts.insert(id, *value);
            } else {
                self.layouts.remove(&id);
            }
            if let Some(value) = check.state.before_stack.get(&id) {
                self.before_stack.insert(id, *value);
            } else {
                self.before_stack.remove(&id);
            }
            if let Some(value) = check.state.labels.get(&id) {
                self.labels.insert(id, value.clone());
            } else {
                self.labels.remove(&id);
            }
        }
        let touched_displays = restored
            .iter()
            .map(|id| self.snap.windows[id].screen)
            .collect::<BTreeSet<_>>();
        if self.space_epoch == check.state.space_epoch {
            self.stacked_displays
                .retain(|display| !touched_displays.contains(display));
            self.stacked_displays.extend(
                check
                    .state
                    .stacked_displays
                    .intersection(&touched_displays)
                    .copied(),
            );
        }
        self.sizing
            .retain(|group, _| !touched_displays.contains(&group.display));
        self.sizing.extend(
            check
                .state
                .sizing
                .iter()
                .filter(|(group, _)| touched_displays.contains(&group.display))
                .map(|(group, sizing)| (*group, sizing.clone())),
        );
        let touches = |groups: &GroupMembership| {
            groups
                .iter()
                .all(|(_, ids)| ids.iter().all(|id| restored.contains(id)))
        };
        self.group_sizing.retain(|groups, _| !touches(groups));
        self.group_sizing.extend(
            check
                .state
                .group_sizing
                .iter()
                .filter(|(groups, _)| touches(groups))
                .map(|(groups, sizing)| (groups.clone(), sizing.clone())),
        );
        self.next_group = self.next_group.max(check.next_group);
        (check.state.slots.len() - restored.len(), floats)
    }
    pub fn draft_grouping(
        &self,
        cfg: &Config,
        changes: &[GroupChange],
    ) -> Result<(Checkpoint, Vec<Mark>, usize), String> {
        if !(1..=24).contains(&changes.len()) {
            return Err("provide 1–24 groups".into());
        }
        let mut draft = self.clone();
        let named: BTreeMap<_, _> = self
            .groups(cfg)
            .keys()
            .filter_map(|g| {
                self.labels
                    .get(&g.id)
                    .map(|label| ((g.display, label.name.to_lowercase()), g.id))
            })
            .collect();
        let mut windows = BTreeSet::new();
        let mut names = BTreeSet::new();
        for change in changes {
            let name = change.name.trim();
            if name.is_empty() || name.chars().count() > 36 || name.chars().any(char::is_control) {
                return Err("use group names of 1–36 printable characters".into());
            }
            let first = *change
                .windows
                .first()
                .ok_or("each group needs at least one window ID")?;
            let display = self.target(cfg, Some(first))?.screen;
            if !names.insert((display, name.to_lowercase())) {
                return Err(format!(
                    "group {name:?} was listed twice on the same display"
                ));
            }
            for &id in &change.windows {
                if !windows.insert(id) || windows.len() > 250 {
                    return Err("list each window once (up to 250 windows per plan)".into());
                }
                if self.target(cfg, Some(id))?.screen != display {
                    return Err(format!(
                        "group {name:?} spans displays; grouping does not move windows across monitors or desktops"
                    ));
                }
            }
            let existing = named.get(&(display, name.to_lowercase())).copied();
            let id = existing.unwrap_or_else(|| draft.fresh_group());
            for &window in &change.windows {
                draft.assign(window, id);
                draft.members.get_mut(&window).unwrap().floating = false;
            }
            let group = Group { display, id };
            draft.command(
                cfg,
                Command::NameGroup {
                    name: name.into(),
                    key: change.key.clone(),
                    group: Some(group),
                    window: None,
                },
            )?;
            if let Some(layout) = change.layout {
                draft.set_layout(cfg, first, layout)?;
            }
        }
        let marks = draft
            .picker_groups_impl(cfg, false)
            .into_iter()
            .enumerate()
            .map(|(i, g)| Mark {
                display: g.group.display,
                frame: g.frame,
                label: g
                    .label
                    .map_or_else(|| format!("Group {}", i + 1), |label| label.name),
                layout: draft.layout(g.group, cfg),
                windows: g.windows.len(),
            })
            .collect();
        Ok((draft.checkpoint(cfg), marks, windows.len()))
    }
    fn assign(&mut self, id: u64, group: u64) {
        let member = self.members.get_mut(&id).unwrap();
        member.group = group;
        self.order.retain(|i| *i != id);
        self.order.push(id);
    }
    fn fresh_group(&mut self) -> u64 {
        self.next_group += 1;
        self.next_group
    }
    pub fn picker_groups(&self, cfg: &Config) -> Vec<PickerGroup> {
        self.picker_groups_impl(cfg, true)
    }
    fn picker_groups_impl(&self, cfg: &Config, show_display_stacks: bool) -> Vec<PickerGroup> {
        let plan = self.plan(cfg);
        let mut groups = self.groups(cfg);
        if show_display_stacks {
            groups.retain(|g, _| !self.stacked_displays.contains(&g.display));
            for (id, group) in self.topology(cfg) {
                if self.stacked_displays.contains(&group.display) {
                    groups.entry(Group { id: 0, ..group }).or_default().push(id);
                }
            }
        }
        groups
            .into_iter()
            .filter_map(|(group, ids)| {
                let display_stack =
                    show_display_stacks && self.stacked_displays.contains(&group.display);
                let recent = if display_stack {
                    ids.iter().copied().find(|id| self.snap.windows[id].focused)
                } else {
                    self.recent
                        .get(&group)
                        .copied()
                        .filter(|id| ids.contains(id))
                };
                let frame = if display_stack {
                    self.snap.screens.get(&group.display)?.inset(cfg.outer_gap)
                } else {
                    *plan.groups.get(&group)?
                };
                let windows = ids
                    .into_iter()
                    .map(|id| {
                        let w = &self.snap.windows[&id];
                        let title = if w.title.is_empty() {
                            w.bundle.rsplit('.').next().unwrap_or(&w.bundle)
                        } else {
                            &w.title
                        };
                        PickerWindow {
                            id,
                            rect: w.rect,
                            title: title.chars().filter(|c| !c.is_control()).take(45).collect(),
                        }
                    })
                    .collect();
                Some(PickerGroup {
                    group,
                    frame,
                    label: self.labels.get(&group.id).cloned(),
                    stacked: display_stack || self.layout(group, cfg) == Layout::Stacked,
                    windows,
                    recent,
                })
            })
            .collect()
    }
    pub fn restore_float_state(&mut self, id: u64, floating: bool, group: u64) {
        if let Some(member) = self.members.get_mut(&id) {
            member.floating = floating;
            member.group = group;
        }
    }
    pub fn group_label(&self, group: Group) -> Option<&GroupLabel> {
        self.labels.get(&group.id)
    }
    pub fn focused_group(&self, cfg: &Config) -> Result<Group, String> {
        let w = self.target(cfg, None)?;
        if self.members[&w.id].floating {
            return Err("focus a tiled group member first".into());
        }
        Ok(self.group(w))
    }
    fn promote_group(&mut self, cfg: &Config, group: Group) -> u64 {
        // The default group is scoped by the visible display, not shared across Spaces.
        // Promote the current visible membership before giving it a persistent session override.
        let mut layout_key = group.id;
        if layout_key == 0 {
            let focused_group = self
                .snap
                .windows
                .values()
                .filter(|w| w.visible && Self::managed(cfg, w) && self.group(w) == group)
                .map(|w| w.id)
                .collect::<Vec<_>>();
            layout_key = self.fresh_group();
            for id in focused_group {
                self.members.get_mut(&id).unwrap().group = layout_key;
            }
            if let Some(id) = self.recent.remove(&group) {
                self.recent.insert(
                    Group {
                        id: layout_key,
                        ..group
                    },
                    id,
                );
            }
        }
        layout_key
    }
    fn set_layout(&mut self, cfg: &Config, id: u64, layout: Layout) -> Result<Effect, String> {
        if self.members[&id].floating {
            return Err("tile the window before setting its group layout".into());
        }
        let group = self.group(&self.snap.windows[&id]);
        let previous = self.layout(group, cfg);
        let layout_key = self.promote_group(cfg, group);
        if layout == Layout::Stacked {
            if previous != Layout::Stacked {
                self.before_stack.insert(layout_key, previous);
            }
        } else {
            self.before_stack.remove(&layout_key);
        }
        self.layouts.insert(layout_key, layout);
        Ok(Effect::Retile)
    }
    fn reset_groups(&mut self, cfg: &Config, display: Option<u32>) -> Result<Effect, String> {
        let display = display
            .or_else(|| {
                self.snap
                    .windows
                    .values()
                    .find(|w| w.visible && w.focused)
                    .map(|w| w.screen)
            })
            .or_else(|| {
                if self.snap.screens.len() == 1 {
                    self.snap.screens.keys().next().copied()
                } else {
                    None
                }
            })
            .ok_or("focus a window on the display to reset, or specify a display ID")?;
        if !self.snap.screens.contains_key(&display) {
            return Err("display is not connected".into());
        }
        let tiled: Vec<_> = self
            .topology(cfg)
            .into_iter()
            .filter(|(_, group)| group.display == display)
            .collect();
        let ids: Vec<_> = tiled.iter().map(|(id, _)| *id).collect();
        let default = Group { display, id: 0 };
        let mut changed = tiled.iter().any(|(_, group)| group.id != 0);
        if self
            .sizing
            .get(&default)
            .is_some_and(|s| s.windows.iter().all(|id| ids.contains(id)))
        {
            self.sizing.remove(&default);
            changed = true;
        }
        self.group_sizing.retain(|groups, _| {
            let reset = groups
                .iter()
                .all(|(g, ws)| g.display == display && ws.iter().all(|id| ids.contains(id)));
            changed |= reset;
            !reset
        });
        for (id, _) in tiled {
            self.assign(id, 0);
        }
        Ok(if changed {
            Effect::RetileDisplay(display)
        } else {
            Effect::None
        })
    }
    pub fn command(&mut self, cfg: &Config, command: Command) -> Result<Effect, String> {
        use Command::*;
        match command {
            SetPaused { paused } => {
                self.paused = paused;
                Ok(if paused { Effect::None } else { Effect::Retile })
            }
            Retile => Ok(Effect::Retile),
            ResetGroups { display } => self.reset_groups(cfg, display),
            NameGroup {
                name,
                key,
                group,
                window,
            } => {
                if group.is_some() && window.is_some() {
                    return Err("pick a group or a window, not both".into());
                }
                let group = match (group, window) {
                    (Some(group), _) => group,
                    (_, Some(id)) => {
                        let w = self.target(cfg, Some(id))?;
                        if self.members[&id].floating {
                            return Err("select a tiled group member".into());
                        }
                        self.group(w)
                    }
                    _ => self.focused_group(cfg)?,
                };
                if !self.groups(cfg).contains_key(&group) {
                    return Err("group is no longer visible".into());
                }
                let name = name.trim();
                if name.is_empty()
                    || name.chars().count() > 36
                    || name.chars().any(char::is_control)
                {
                    return Err("use a name of 1–36 printable characters".into());
                }
                let reserved = cfg
                    .bindings(true)?
                    .into_iter()
                    .filter(|(_, _, mods)| *mods == 0)
                    .map(|(_, key, _)| key)
                    .collect::<BTreeSet<_>>();
                let available = |letter: char| {
                    letter.is_ascii_lowercase()
                        && !self
                            .labels
                            .iter()
                            .any(|(id, tag)| *id != group.id && tag.key == letter)
                        && crate::config::key(&letter.to_string())
                            .is_ok_and(|(code, _)| !reserved.contains(&code))
                };
                let key = if let Some(key) =
                    key.as_deref().map(str::trim).filter(|key| !key.is_empty())
                {
                    let mut chars = key.chars();
                    let letter = chars.next().unwrap_or_default().to_ascii_lowercase();
                    if chars.next().is_some() || !available(letter) {
                        return Err("choose an unused letter that isn't a prefix shortcut".into());
                    }
                    letter
                } else {
                    self.labels
                        .get(&group.id)
                        .map(|label| label.key)
                        .filter(|key| available(*key))
                        .or_else(|| {
                            name.chars()
                                .map(|c| c.to_ascii_lowercase())
                                .chain('a'..='z')
                                .find(|c| available(*c))
                        })
                        .ok_or("no free picker letters")?
                };
                let id = self.promote_group(cfg, group);
                self.labels.insert(
                    id,
                    GroupLabel {
                        name: name.into(),
                        key,
                    },
                );
                Ok(Effect::None)
            }
            SendToDisplay {
                window,
                display,
                target,
            } => self.move_to_display(cfg, window, display, target.as_deref()),
            SendToSpace { desktop, window } => {
                if !cfg.experimental_space_send {
                    return Err("Enable experimental_space_send in the config first".into());
                }
                if !(1..=9).contains(&desktop) {
                    return Err("desktop must be 1–9".into());
                }
                let w = self.target(cfg, window)?;
                Ok(Effect::MoveToSpace {
                    id: w.id,
                    desktop,
                    display: w.screen,
                })
            }
            FocusWindow { window } => Ok(Effect::Focus(self.target(cfg, Some(window))?.id)),
            FocusDirection { direction, window } => {
                let w = self.target(cfg, window)?;
                let group = self.group(w);
                let display_stack = self.stacked_displays.contains(&w.screen);
                if matches!(direction, Direction::Up | Direction::Down)
                    && (display_stack || self.layout(group, cfg) == Layout::Stacked)
                    && let windows = self
                        .topology(cfg)
                        .into_iter()
                        .filter(|(_, g)| *g == group || (display_stack && g.display == w.screen))
                        .map(|(id, _)| id)
                        .collect::<Vec<_>>()
                    && windows.len() > 1
                    && let Some(index) = windows.iter().position(|id| *id == w.id)
                {
                    let offset = if matches!(direction, Direction::Up) {
                        windows.len() - 1
                    } else {
                        1
                    };
                    return Ok(Effect::Focus(windows[(index + offset) % windows.len()]));
                }
                let candidates = self
                    .snap
                    .windows
                    .values()
                    .filter(|c| {
                        c.id != w.id
                            && c.visible
                            && Self::managed(cfg, c)
                            && !self.members[&c.id].floating
                    })
                    .map(|c| (c.id, c.rect));
                Ok(layout::neighbor(w.rect, candidates, direction)
                    .map_or(Effect::None, Effect::Focus))
            }
            MoveWindow { direction, window } => {
                let w = self.target(cfg, window)?;
                let id = w.id;
                if self.members[&id].floating {
                    return Err("tile the window before swapping it".into());
                }
                if self.stacked_displays.contains(&w.screen) {
                    return Ok(Effect::None);
                }
                let plan = self.plan(cfg);
                let from = plan.tiles.get(&id).copied().unwrap_or(w.rect);
                let candidates = plan
                    .tiles
                    .into_iter()
                    .filter(|(i, _)| *i != id && self.snap.windows[i].screen == w.screen);
                let Some(other) = layout::neighbor(from, candidates, direction) else {
                    return Ok(Effect::None);
                };
                self.swap_slots(cfg, id, other);
                Ok(Effect::Retile)
            }
            SendToGroup { direction, window } => {
                let w = self.target(cfg, window)?;
                let id = w.id;
                if self.members[&id].floating {
                    return Err("tile the floating window before moving it to a group".into());
                }
                let group = self.group(w);
                let plan = self.plan(cfg);
                let from = plan.groups.get(&group).copied().unwrap_or(w.rect);
                let candidates = plan
                    .groups
                    .into_iter()
                    .filter(|(g, _)| *g != group && g.display == group.display);
                let Some(to) = layout::neighbor(from, candidates, direction) else {
                    return Ok(Effect::None);
                };
                self.assign(id, to.id);
                Ok(Effect::Retile)
            }
            SendToGroupId { group, window } => {
                let w = self.target(cfg, window)?;
                if self.members[&w.id].floating {
                    return Err("tile the floating window before moving it to a group".into());
                }
                if w.screen != group.display || !self.groups(cfg).contains_key(&group) {
                    return Err("group is not visible on the target window’s display".into());
                }
                if self.group(w) == group {
                    return Ok(Effect::None);
                }
                self.assign(w.id, group.id);
                Ok(Effect::Retile)
            }
            NewGroup { window } => {
                let w = self.target(cfg, window)?;
                let id = w.id;
                if self.members[&id].floating {
                    return Err("tile the floating window before creating a group".into());
                }
                if self.groups(cfg)[&self.group(w)].len() < 2 {
                    return Ok(Effect::None);
                }
                let group = self.fresh_group();
                self.assign(id, group);
                Ok(Effect::Retile)
            }
            ToggleFloat { window } => {
                let w = self.target(cfg, window)?;
                let (id, refocus) = (w.id, w.focused);
                let member = self.members.get_mut(&id).unwrap();
                let previous_group = member.group;
                let floating = !member.floating;
                member.floating = floating;
                if !floating
                    && !self
                        .groups(cfg)
                        .values()
                        .any(|ids| ids.contains(&id) && ids.len() > 1)
                {
                    self.members.get_mut(&id).unwrap().group = 0;
                }
                Ok(Effect::FloatChanged {
                    id,
                    floating,
                    previous_group,
                    refocus,
                })
            }
            SetLayout { layout, window } => {
                self.set_layout(cfg, self.target(cfg, window)?.id, layout)
            }
            ToggleStack { window } => {
                let w = self.target(cfg, window)?;
                let display = w.screen;
                if !self.stacked_displays.remove(&display) {
                    if !self.topology(cfg).iter().any(|(_, g)| g.display == display) {
                        return Err("no tiled windows on this display".into());
                    }
                    self.stacked_displays.insert(display);
                }
                Ok(Effect::RetileDisplay(display))
            }
            CycleLayout { window } => {
                let w = self.target(cfg, window)?;
                let id = w.id;
                let group = self.group(w);
                if self.stacked_displays.remove(&group.display) {
                    return Ok(Effect::RetileDisplay(group.display));
                }
                let next = match self.layout(group, cfg) {
                    Layout::Grid => Layout::Horizontal,
                    Layout::Horizontal => Layout::Vertical,
                    Layout::Vertical => Layout::Mixed,
                    Layout::Mixed => Layout::Grid,
                    Layout::Stacked => self
                        .before_stack
                        .get(&group.id)
                        .copied()
                        .unwrap_or(Layout::Grid),
                };
                self.set_layout(cfg, id, next)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn close_focus_uses_visible_eligible_windows_without_stealing_existing_focus() {
        let mut model = Model::default();
        let cfg = Config::default();
        let window = |id, screen, bundle: &str, focused| Window {
            id,
            screen,
            rect: Rect::default(),
            bundle: bundle.into(),
            title: String::new(),
            eligible: true,
            visible: true,
            focused,
        };
        let closing = window(1, 1, "test.app", true);
        let mut next = Snapshot {
            windows: [
                (2, window(2, 2, "test.app", false)),
                (3, window(3, 1, "test.app", false)),
                (4, window(4, 1, "com.apple.systempreferences", false)),
            ]
            .into(),
            ..Snapshot::default()
        };
        model.update(
            Snapshot {
                windows: [(1, closing)].into(),
                ..Snapshot::default()
            },
            &cfg,
        );
        assert_eq!(model.focus_after_close(&next, &cfg), None);
        next.closed.insert(1);
        assert_eq!(model.focus_after_close(&next, &cfg), Some(3));
        next.windows.get_mut(&2).unwrap().focused = true;
        assert_eq!(model.focus_after_close(&next, &cfg), None);
    }
    #[test]
    fn display_target_and_stacked_focus() {
        let mut model = Model::default();
        let cfg =
            crate::config::parse("layout = 'stacked'\n[display_targets]\ndesk = 'External'\n")
                .unwrap();
        let frame = Rect {
            x: 0.,
            y: 30.,
            w: 600.,
            h: 400.,
        };
        let window = |id| Window {
            id,
            screen: 1,
            rect: frame,
            bundle: "test.app".into(),
            title: String::new(),
            eligible: true,
            visible: true,
            focused: id == 1,
        };
        model.update(
            Snapshot {
                screens: [(1, frame), (2, Rect { x: -700., ..frame })].into(),
                screen_names: [(1, "Built-in".into()), (2, "External".into())].into(),
                windows: [(1, window(1)), (2, window(2))].into(),
                ..Snapshot::default()
            },
            &cfg,
        );
        let tiles = model.frames(&cfg);
        assert_eq!(tiles[&1], tiles[&2]);
        let name_group = |key: &str| Command::NameGroup {
            name: "Terminals".into(),
            key: Some(key.into()),
            group: None,
            window: Some(1),
        };
        assert!(model.command(&cfg, name_group("g")).is_err());
        model.command(&cfg, name_group("t")).unwrap();
        let groups = model.picker_groups(&cfg);
        assert_eq!(groups[0].label.as_ref().unwrap().key, 't');
        assert_eq!(groups[0].recent, Some(1));
        assert_eq!(model.frames(&cfg), tiles);
        let send_to_desktop = |desktop| Command::SendToSpace {
            desktop,
            window: Some(1),
        };
        assert!(model.command(&cfg, send_to_desktop(3)).is_err());
        let mut beta = cfg.clone();
        beta.experimental_space_send = true;
        assert!(model.command(&beta, send_to_desktop(10)).is_err());
        assert!(matches!(
            model.command(&beta, send_to_desktop(3)).unwrap(),
            Effect::MoveToSpace {
                id: 1,
                desktop: 3,
                display: 1
            }
        ));
        assert!(matches!(
            model
                .command(
                    &cfg,
                    Command::FocusDirection {
                        direction: Direction::Down,
                        window: None
                    }
                )
                .unwrap(),
            Effect::Focus(2)
        ));
        let set = |layout| Command::SetLayout {
            layout,
            window: None,
        };
        let cycle = || Command::CycleLayout { window: None };
        let toggle = || Command::ToggleStack { window: None };
        let layout = |model: &Model| model.layout(model.group(&model.snap.windows[&1]), &cfg);
        model.command(&cfg, set(Layout::Vertical)).unwrap();
        model.command(&cfg, set(Layout::Stacked)).unwrap();
        assert_eq!(layout(&model), Layout::Stacked);
        model.command(&cfg, cycle()).unwrap();
        assert_eq!(layout(&model), Layout::Vertical);
        model.command(&cfg, cycle()).unwrap();
        assert_eq!(layout(&model), Layout::Mixed);
        model.command(&cfg, cycle()).unwrap();
        assert_eq!(layout(&model), Layout::Grid);
        model.command(&cfg, toggle()).unwrap();
        model.command(&cfg, toggle()).unwrap();
        assert_eq!(layout(&model), Layout::Grid);
        let sent = model
            .command(
                &cfg,
                Command::SendToDisplay {
                    window: None,
                    display: None,
                    target: Some("desk".into()),
                },
            )
            .unwrap();
        assert!(
            matches!(sent,Effect::MoveToDisplay { id:1,display:2, frame } if frame.x < 0. && frame.x + frame.w < 0.)
        );
        assert!(
            model
                .command(
                    &cfg,
                    Command::SendToDisplay {
                        window: None,
                        display: Some(99),
                        target: None
                    }
                )
                .is_err()
        );
    }
    #[test]
    fn display_stack_crosses_groups_without_changing_their_layouts() {
        let mut model = Model::default();
        let cfg = Config::default();
        let bounds = Rect {
            x: 0.,
            y: 30.,
            w: 900.,
            h: 600.,
        };
        let external = Rect { x: 900., ..bounds };
        let window = |id| Window {
            id,
            screen: if id == 4 { 2 } else { 1 },
            rect: bounds,
            bundle: if id == 6 {
                "com.apple.systempreferences"
            } else {
                "test.app"
            }
            .into(),
            title: String::new(),
            eligible: true,
            visible: id != 5,
            focused: id == 1,
        };
        model.update(
            Snapshot {
                screens: [(1, bounds), (2, external)].into(),
                windows: (1..=7).map(|id| (id, window(id))).collect(),
                ..Snapshot::default()
            },
            &cfg,
        );
        model.assign(2, 1);
        model.next_group = 1;
        model
            .command(&cfg, Command::ToggleFloat { window: Some(3) })
            .unwrap();
        let toggle = || Command::ToggleStack { window: None };
        let split = model.frames(&cfg);
        let before = model.checkpoint(&cfg);
        assert_ne!(split[&1], split[&2]);
        assert!(matches!(
            model.command(&cfg, toggle()).unwrap(),
            Effect::RetileDisplay(1)
        ));
        let stacked = model.frames(&cfg);
        for id in [1, 2, 7] {
            assert_eq!(stacked[&id], bounds.inset(cfg.outer_gap));
        }
        for id in [3, 5, 6] {
            assert!(!stacked.contains_key(&id));
        }
        assert_eq!(stacked[&4], split[&4]);
        // Window 2 was assigned last, after window 7, even though it has a lower ID.
        for (direction, id) in [(Direction::Up, 2), (Direction::Down, 7)] {
            let effect = model
                .command(
                    &cfg,
                    Command::FocusDirection {
                        direction,
                        window: None,
                    },
                )
                .unwrap();
            assert!(matches!(effect, Effect::Focus(actual) if actual == id));
        }
        let picker = model.picker_groups(&cfg);
        assert_eq!(picker.len(), 2);
        assert!(picker[0].stacked);
        assert_eq!(
            picker[0].windows.iter().map(|w| w.id).collect::<Vec<_>>(),
            [1, 7, 2]
        );
        let overlay = model.checkpoint(&cfg);
        model.command(&cfg, toggle()).unwrap();
        assert_eq!(model.frames(&cfg), split);
        assert_eq!(model.checkpoint(&cfg).state, before.state);
        model.restore_checkpoint(&cfg, &overlay);
        assert_eq!(model.frames(&cfg), stacked);
        model
            .command(&cfg, Command::CycleLayout { window: None })
            .unwrap();
        assert_eq!(model.frames(&cfg), split);
        model.restore_checkpoint(&cfg, &overlay);
        model.space_changed();
        model.restore_checkpoint(&cfg, &overlay);
        assert_eq!(model.frames(&cfg), split);
    }
    #[test]
    fn inactive_desktop_preserves_stack_membership_order_and_name() {
        let cfg = Config::default();
        let mut model = Model::default();
        let r = Rect {
            x: 0.,
            y: 0.,
            w: 1200.,
            h: 800.,
        };
        let snap = |list: &[u64]| Snapshot {
            screens: [(2, r)].into(),
            windows: list
                .iter()
                .copied()
                .map(|id| {
                    (
                        id,
                        Window {
                            id,
                            screen: 2,
                            rect: r,
                            bundle: "test.app".into(),
                            title: String::new(),
                            visible: true,
                            focused: id == list[0],
                            eligible: true,
                        },
                    )
                })
                .collect(),
            ..Snapshot::default()
        };
        model.update(snap(&[1, 2]), &cfg);
        model
            .command(
                &cfg,
                Command::SetLayout {
                    layout: Layout::Stacked,
                    window: Some(1),
                },
            )
            .unwrap();
        model
            .command(
                &cfg,
                Command::NameGroup {
                    name: "Work".into(),
                    key: Some("w".into()),
                    group: None,
                    window: Some(1),
                },
            )
            .unwrap();
        let id = model.group(&model.snap.windows[&1]);
        for _ in 0..40 {
            model.update(snap(&[3, 4]), &cfg);
        }
        model
            .command(
                &cfg,
                Command::SetLayout {
                    layout: Layout::Vertical,
                    window: Some(3),
                },
            )
            .unwrap();
        model.update(snap(&[2, 1]), &cfg);
        let groups = model.picker_groups(&cfg);
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].group, id);
        assert!(groups[0].stacked);
        assert_eq!(groups[0].label.as_ref().unwrap().name, "Work");
        assert_eq!(
            groups[0].windows.iter().map(|w| w.id).collect::<Vec<_>>(),
            vec![1, 2]
        );
        let mut close = snap(&[3, 4]);
        close.closed.extend([1, 2]);
        model.update(close, &cfg);
        assert!(!model.labels.contains_key(&id.id));
        assert!(!model.layouts.contains_key(&id.id));
        assert!(!model.members.contains_key(&1));
    }
    #[test]
    fn manual_resize_reflows_a_divider_and_can_be_undone() {
        let mut model = Model::default();
        let cfg = Config::default();
        let r = Rect {
            x: 0.,
            y: 0.,
            w: 900.,
            h: 600.,
        };
        model.update(
            Snapshot {
                screens: [(1, r)].into(),
                windows: (1..=2)
                    .map(|id| {
                        (
                            id,
                            Window {
                                id,
                                screen: 1,
                                rect: r,
                                bundle: "test.app".into(),
                                title: String::new(),
                                visible: true,
                                focused: id == 1,
                                eligible: true,
                            },
                        )
                    })
                    .collect(),
                ..Snapshot::default()
            },
            &cfg,
        );
        let baseline = model.frames(&cfg);
        for (&id, &r) in &baseline {
            model.snap.windows.get_mut(&id).unwrap().rect = r;
        }
        let before = model.checkpoint(&cfg);
        let left = baseline[&1];
        let drag = model
            .begin_drag(&cfg, 1, (left.x + left.w - 2., left.y + 100.))
            .unwrap();
        assert!(
            drag.preview((left.x + left.w + 100., left.y + 100.))
                .is_none()
        );
        model.snap.windows.get_mut(&1).unwrap().rect.w += 90.;
        assert_eq!(
            model.resize_drop(&cfg, &drag, (left.x + left.w + 88., left.y + 100.)),
            Some(true)
        );
        let after = model.frames(&cfg);
        assert_eq!(after[&1].w, left.w + 90.);
        assert_eq!(after[&2].x, baseline[&2].x + 90.);
        assert_eq!(after[&2].x + after[&2].w, baseline[&2].x + baseline[&2].w);
        model.restore_checkpoint(&cfg, &before);
        assert_eq!(model.frames(&cfg), baseline);
    }
    #[test]
    fn dragging_empty_gap_resizes_without_native_frame_changes_or_group_reordering() {
        let cfg = Config {
            gap: 20.,
            ..Config::default()
        };
        let mut model = Model::default();
        let r = Rect {
            x: 0.,
            y: 0.,
            w: 1600.,
            h: 800.,
        };
        model.update(
            Snapshot {
                screens: [(1, r)].into(),
                windows: (1..=3)
                    .map(|id| {
                        (
                            id,
                            Window {
                                id,
                                screen: 1,
                                rect: r,
                                bundle: "test.app".into(),
                                title: String::new(),
                                visible: true,
                                focused: id == 1,
                                eligible: true,
                            },
                        )
                    })
                    .collect(),
                ..Snapshot::default()
            },
            &cfg,
        );
        model
            .command(&cfg, Command::NewGroup { window: Some(3) })
            .unwrap();
        let baseline = model.frames(&cfg);
        for (&id, &r) in &baseline {
            model.snap.windows.get_mut(&id).unwrap().rect = r;
        }
        let left = baseline[&1];
        let start = (left.x + left.w + cfg.gap / 2., left.y + 100.);
        assert!(model.might_drag_tile(&cfg, start));
        assert!(model.gap_drag(&cfg, (left.x - 2., start.1)).is_none());
        let (drag, probe) = model.gap_drag(&cfg, start).unwrap();
        assert!(contains(baseline[&drag.source.0], probe));
        let before = model.checkpoint(&cfg);
        assert_eq!(
            model.resize_drop(&cfg, &drag, (start.0, start.1 + 70.)),
            None
        );
        assert_eq!(
            model.resize_drop(&cfg, &drag, (start.0 + 75., start.1)),
            Some(true)
        );
        let after = model.frames(&cfg);
        assert_eq!(after[&1].w, left.w + 75.);
        assert_eq!(after[&2].x, baseline[&2].x + 75.);
        assert_eq!(after[&2].x - after[&1].x - after[&1].w, cfg.gap);
        assert_eq!(after[&3], baseline[&3]);
        model.restore_checkpoint(&cfg, &before);
        assert_eq!(model.frames(&cfg), baseline);
    }
    #[test]
    fn group_gap_resize_and_reset_are_undoable_and_local_to_the_display() {
        let cfg = Config::default();
        let mut model = Model::default();
        let r = Rect {
            x: 0.,
            y: 0.,
            w: 1200.,
            h: 800.,
        };
        model.update(
            Snapshot {
                screens: [(1, r), (2, Rect { x: r.w, ..r })].into(),
                windows: (1..=6)
                    .map(|id| {
                        (
                            id,
                            Window {
                                id,
                                screen: if id == 5 { 2 } else { 1 },
                                rect: r,
                                bundle: "test.app".into(),
                                title: String::new(),
                                visible: id != 6,
                                focused: id == 1,
                                eligible: true,
                            },
                        )
                    })
                    .collect(),
                ..Snapshot::default()
            },
            &cfg,
        );
        model.assign(5, 5);
        model.assign(6, 6);
        model
            .command(&cfg, Command::NewGroup { window: Some(3) })
            .unwrap();
        model
            .command(
                &cfg,
                Command::SetLayout {
                    layout: Layout::Stacked,
                    window: Some(1),
                },
            )
            .unwrap();
        model
            .command(&cfg, Command::ToggleFloat { window: Some(4) })
            .unwrap();
        let baseline = model.frames(&cfg);
        for (&id, &rect) in &baseline {
            model.snap.windows.get_mut(&id).unwrap().rect = rect;
        }
        let before_resize = model.checkpoint(&cfg);
        let right = baseline[&1];
        let start = (right.x - cfg.gap / 2., right.y + 100.);
        let (drag, _) = model.gap_drag(&cfg, start).unwrap();
        assert!(drag.group_gap());
        assert_eq!(
            model.resize_drop(&cfg, &drag, (start.0 + 80., start.1)),
            Some(true)
        );
        let resized = model.frames(&cfg);
        assert_eq!(resized[&1].w, right.w - 80.);
        assert_eq!(resized[&2], resized[&1]);
        assert_eq!(resized[&3].w, baseline[&3].w + 80.);
        assert_eq!(resized[&5], baseline[&5]);
        let before_swap = model.checkpoint(&cfg);
        assert!(matches!(
            model
                .command(
                    &cfg,
                    Command::MoveWindow {
                        direction: Direction::Left,
                        window: Some(1)
                    }
                )
                .unwrap(),
            Effect::Retile
        ));
        let swapped = model.frames(&cfg);
        assert_eq!(swapped[&1], resized[&3]);
        assert_eq!(swapped[&3], resized[&1]);
        assert_eq!(swapped[&2], resized[&2]);
        assert_eq!(swapped[&5], resized[&5]);
        assert_eq!(
            model.group(&model.snap.windows[&3]),
            model.group(&model.snap.windows[&2])
        );
        assert!(matches!(
            model
                .command(
                    &cfg,
                    Command::MoveWindow {
                        direction: Direction::Right,
                        window: Some(3)
                    }
                )
                .unwrap(),
            Effect::None
        ));
        model.restore_checkpoint(&cfg, &before_swap);
        assert_eq!(model.frames(&cfg), resized);
        let before_reset = model.checkpoint(&cfg);
        assert!(matches!(
            model
                .command(&cfg, Command::ResetGroups { display: None })
                .unwrap(),
            Effect::RetileDisplay(1)
        ));
        let default = Group { display: 1, id: 0 };
        assert_eq!(model.groups(&cfg)[&default], [1, 2, 3]);
        assert_eq!(model.layout(default, &cfg), cfg.layout);
        assert!(model.is_floating(4));
        assert_eq!(model.members[&5].group, 5);
        assert_eq!(model.members[&6].group, 6);
        assert!(matches!(
            model
                .command(&cfg, Command::ResetGroups { display: None })
                .unwrap(),
            Effect::None
        ));
        model.restore_checkpoint(&cfg, &before_reset);
        assert_eq!(model.frames(&cfg), resized);
        model.restore_checkpoint(&cfg, &before_resize);
        assert_eq!(model.frames(&cfg), baseline);
    }

    #[test]
    fn grouping_draft_is_read_only_and_undo_restores_floating_state() {
        let cfg = Config::default();
        let mut model = Model::default();
        let r = Rect {
            x: 0.,
            y: 0.,
            w: 900.,
            h: 600.,
        };
        model.update(
            Snapshot {
                screens: [(1, r)].into(),
                windows: (1..=3)
                    .map(|id| {
                        (
                            id,
                            Window {
                                id,
                                screen: 1,
                                rect: r,
                                bundle: "test.app".into(),
                                title: String::new(),
                                visible: true,
                                focused: id == 1,
                                eligible: true,
                            },
                        )
                    })
                    .collect(),
                ..Snapshot::default()
            },
            &cfg,
        );
        model
            .command(&cfg, Command::ToggleFloat { window: Some(3) })
            .unwrap();
        let start = model.checkpoint(&cfg);
        let change = |ids| GroupChange {
            name: "Terminals".into(),
            windows: ids,
            layout: Some(Layout::Stacked),
            key: Some("t".into()),
        };
        assert!(model.draft_grouping(&cfg, &[change(vec![1, 1])]).is_err());
        let (proposed, marks, assigned) =
            model.draft_grouping(&cfg, &[change(vec![1, 3])]).unwrap();
        assert_eq!(model.checkpoint(&cfg).state, start.state);
        assert_eq!(assigned, 2);
        assert!(marks.iter().any(|mark| mark.label == "Terminals"
            && mark.windows == 2
            && mark.layout == Layout::Stacked));
        assert_eq!(model.restore_checkpoint(&cfg, &proposed), (0, vec![]));
        assert_eq!(model.frames(&cfg)[&1], model.frames(&cfg)[&3]);
        assert!(!model.is_floating(3));
        assert_eq!(model.restore_checkpoint(&cfg, &start), (0, vec![(3, r)]));
        assert_eq!(model.checkpoint(&cfg).state, start.state);
        model.snap.windows.remove(&3);
        assert_eq!(model.restore_checkpoint(&cfg, &start), (1, vec![]));
    }
    #[test]
    fn floating_window_cannot_start_an_overlap_swap_or_change_the_grid() {
        let mut model = Model::default();
        let cfg = Config::default();
        let r = Rect {
            x: 0.,
            y: 0.,
            w: 400.,
            h: 300.,
        };
        let snap = |float_rect| {
            let w = |id, rect| Window {
                id,
                screen: 1,
                rect,
                bundle: "test.app".into(),
                title: String::new(),
                visible: true,
                eligible: true,
                focused: id == 1,
            };
            Snapshot {
                screens: [(1, Rect { w: 850., ..r })].into(),
                windows: [
                    (1, w(1, r)),
                    (2, w(2, Rect { x: 420., ..r })),
                    (3, w(3, float_rect)),
                ]
                .into(),
                ..Snapshot::default()
            }
        };
        model.update(snap(r), &cfg);
        model
            .command(&cfg, Command::ToggleFloat { window: Some(3) })
            .unwrap();
        let tiled = model.frames(&cfg);
        assert_eq!(tiled.len(), 2);
        assert!(model.might_drag_tile(&cfg, (40., 20.)));
        assert!(model.begin_drag(&cfg, 3, (40., 20.)).is_none());
        assert!(model.begin_drag(&cfg, 1, (40., 20.)).is_some());
        assert!(!model.update(snap(Rect { x: 160., ..r }), &cfg));
        assert_eq!(model.frames(&cfg), tiled);
        assert!(matches!(
            model
                .command(
                    &cfg,
                    Command::FocusDirection {
                        direction: Direction::Right,
                        window: Some(1)
                    }
                )
                .unwrap(),
            Effect::Focus(2)
        ));
        assert!(
            model
                .command(&cfg, Command::NewGroup { window: Some(3) })
                .is_err()
        );
        let status = model.status(&cfg, false);
        let floated = status["windows"]
            .as_array()
            .unwrap()
            .iter()
            .find(|w| w["id"] == 3)
            .unwrap();
        assert!(floated["group"].is_null());
        model.snap.windows.get_mut(&1).unwrap().focused = false;
        model.snap.windows.get_mut(&3).unwrap().focused = true;
        let effect = model
            .command(&cfg, Command::ToggleFloat { window: None })
            .unwrap();
        let Effect::FloatChanged {
            id: 3,
            floating: false,
            refocus: true,
            previous_group,
        } = effect
        else {
            panic!("expected focused float to rejoin");
        };
        assert_eq!(model.frames(&cfg).len(), 3);
        model.restore_float_state(3, true, previous_group);
        assert_eq!(model.frames(&cfg), tiled);
    }
    #[test]
    fn drag_drop_exchanges_slots_and_rejects_resize() {
        let mut model = Model::default();
        let cfg = Config::default();
        let r = Rect {
            x: 0.,
            y: 0.,
            w: 400.,
            h: 300.,
        };
        let window = |id, rect| Window {
            id,
            screen: 1,
            rect,
            bundle: "test.app".into(),
            title: String::new(),
            eligible: true,
            visible: true,
            focused: id == 1,
        };
        model.update(
            Snapshot {
                screens: [(
                    1,
                    Rect {
                        w: 850.,
                        h: 300.,
                        ..r
                    },
                )]
                .into(),
                windows: [(1, window(1, r)), (2, window(2, Rect { x: 420., ..r }))].into(),
                ..Snapshot::default()
            },
            &cfg,
        );
        model
            .command(&cfg, Command::NewGroup { window: Some(2) })
            .unwrap();
        let original = model.frames(&cfg);
        let first = model.begin_drag(&cfg, 1, (40., 20.)).unwrap();
        assert_eq!(first.preview((50., 20.)), None);
        assert_eq!(first.preview((465., 20.)), Some(Rect { x: 420., ..r }));
        assert_eq!(first.preview((840., 20.)), None);
        let second = model.begin_drag(&cfg, 1, (40., 20.)).unwrap();
        model.snap.windows.get_mut(&1).unwrap().rect = Rect {
            x: 425.,
            w: 500.,
            ..r
        };
        assert!(!model.swap_drop(&cfg, first, (465., 20.)));
        model.snap.windows.get_mut(&1).unwrap().rect = Rect { x: 425., ..r };
        assert!(model.swap_drop(&cfg, second, (465., 20.)));
        assert_eq!(model.frames(&cfg)[&1], original[&2]);
        assert_eq!(model.frames(&cfg)[&2], original[&1]);
    }
    #[test]
    fn expanding_swap_float_and_send() {
        let mut model = Model::default();
        let cfg = Config::default();
        let snap = |n| Snapshot {
            screens: [(
                1,
                Rect {
                    x: 0.,
                    y: 0.,
                    w: 1200.,
                    h: 800.,
                },
            )]
            .into(),
            windows: (1..=n)
                .map(|id| {
                    (
                        id,
                        Window {
                            id,
                            screen: 1,
                            rect: Rect::default(),
                            bundle: "test.app".into(),
                            title: String::new(),
                            eligible: true,
                            visible: true,
                            focused: id == 1,
                        },
                    )
                })
                .collect(),
            ..Snapshot::default()
        };
        assert!(model.update(snap(3), &cfg));
        assert!(model.update(snap(4), &cfg));
        assert!(!model.update(snap(4), &cfg));
        let frames = model.frames(&cfg);
        assert!(frames[&4].x > frames[&1].x && frames[&4].y > frames[&1].y);
        assert!(matches!(
            model
                .command(
                    &cfg,
                    Command::MoveWindow {
                        direction: Direction::Right,
                        window: None
                    }
                )
                .unwrap(),
            Effect::Retile
        ));
        assert_eq!(model.frames(&cfg)[&1], frames[&2]);
        model
            .command(&cfg, Command::NewGroup { window: Some(4) })
            .unwrap();
        assert_eq!(model.groups(&cfg).len(), 2);
        model
            .command(&cfg, Command::ToggleFloat { window: Some(3) })
            .unwrap();
        assert_eq!(model.frames(&cfg).len(), 3);
        model
            .command(&cfg, Command::ToggleFloat { window: Some(3) })
            .unwrap();
        assert_eq!(model.frames(&cfg).len(), 4);
        model
            .command(
                &cfg,
                Command::SendToGroup {
                    direction: Direction::Left,
                    window: Some(4),
                },
            )
            .unwrap();
        assert_eq!(model.groups(&cfg).len(), 1);
    }
}
