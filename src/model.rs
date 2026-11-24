use crate::{
    config::Config,
    layout::{self, Direction, Layout, Rect},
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

#[derive(Default)]
struct Membership {
    group: u64,
    assigned: bool,
    floating: bool,
    missed: u8,
}

#[derive(Default)]
pub struct Snapshot {
    pub screens: BTreeMap<u32, Rect>,
    pub screen_names: BTreeMap<u32, String>,
    pub windows: BTreeMap<u64, Window>,
    pub closed: BTreeSet<u64>,
}

#[derive(Default)]
pub struct Model {
    pub snap: Snapshot,
    members: BTreeMap<u64, Membership>,
    order: Vec<u64>,
    layouts: BTreeMap<u64, Layout>,
    before_stack: BTreeMap<u64, Layout>,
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
}

pub enum Effect {
    None,
    Focus(u64),
    MoveToDisplay { id: u64, display: u32, frame: Rect },
    Retile,
}
struct Plan {
    groups: BTreeMap<Group, Rect>,
    tiles: BTreeMap<u64, Rect>,
}

pub type Point = (f64, f64);
pub struct Drag {
    start: Point,
    slots: Vec<(u64, Group, Rect)>,
}
impl Drag {
    pub fn preview(&self, end: Point) -> Option<Rect> {
        if (end.0 - self.start.0).hypot(end.1 - self.start.1) < 18. {
            return None;
        }
        let &(from, group, source_rect) = self
            .slots
            .iter()
            .filter(|(_, _, r)| contains(*r, self.start) && self.start.1 - r.y <= 60.)
            .min_by(|a, b| (self.start.1 - a.2.y).total_cmp(&(self.start.1 - b.2.y)))?;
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

impl Model {
    pub fn begin_drag(&self, cfg: &Config, start: Point) -> Option<Drag> {
        let slots = self
            .topology(cfg)
            .into_iter()
            .map(|(id, group)| (id, group, self.snap.windows[&id].rect))
            .collect::<Vec<_>>();
        slots
            .iter()
            .any(|(_, group, r)| {
                contains(*r, start)
                    && start.1 - r.y <= 60.
                    && slots
                        .iter()
                        .filter(|(_, g, _)| g.display == group.display)
                        .count()
                        > 1
            })
            .then_some(Drag { start, slots })
    }

    pub fn swap_drop(&mut self, cfg: &Config, drag: Drag, end: Point) -> bool {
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
        let source = drag
            .slots
            .iter()
            .filter_map(|&(id, group, r)| {
                if !contains(r, drag.start) || drag.start.1 - r.y > 60. {
                    return None;
                }
                let w = current(id, group)?;
                let x = w.rect.x - r.x;
                let y = w.rect.y - r.y;
                let error = (x - dx).hypot(y - dy);
                // The Accessibility frame must have translated along the mouse drag,
                // not merely changed size or been repositioned by another layout.
                if x.hypot(y) < 16.
                    || x * dx + y * dy <= 0.
                    || error > dx.hypot(dy) * 0.65 + 14.
                    || (w.rect.w - r.w).abs() > 8.
                    || (w.rect.h - r.h).abs() > 8.
                {
                    return None;
                }
                Some((id, group, error, r))
            })
            .min_by(|a, b| a.2.total_cmp(&b.2));
        let Some((from, group, _, source_rect)) = source else {
            return false;
        };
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
        self.swap_slots(from, to);
        true
    }

    fn swap_slots(&mut self, from: u64, to: u64) {
        let a = self.order.iter().position(|id| *id == from).unwrap();
        let b = self.order.iter().position(|id| *id == to).unwrap();
        self.order.swap(a, b);
        let (from_group, to_group) = (self.members[&from].group, self.members[&to].group);
        self.members.get_mut(&from).unwrap().group = to_group;
        self.members.get_mut(&to).unwrap().group = from_group;
    }
    pub fn focus_after_close(&self, next: &Snapshot, cfg: &Config) -> Option<u64> {
        let closed = self.snap.windows.values().find(|w| {
            w.focused && w.visible && Self::managed(cfg, w) && next.closed.contains(&w.id)
        })?;
        let candidates = || {
            next.windows
                .values()
                .filter(|w| w.visible && Self::managed(cfg, w))
        };
        if candidates().any(|w| w.focused) {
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
        self.members.retain(|id, m| {
            m.missed = if snap.windows.contains_key(id) {
                0
            } else {
                m.missed.saturating_add(1)
            };
            m.missed < 12
        });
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
        self.snap = snap;
        self.snap.screens != before_screens || self.topology(cfg) != before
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
            for ((g, ids), area) in groups.into_iter().zip(cells) {
                let count = ids.len();
                let rects = layout::tiles(
                    area,
                    count,
                    self.layout(g, cfg),
                    cfg.grid.get(&count.to_string()).map(Vec::as_slice),
                    cfg.gap,
                );
                plan.groups.insert(g, area);
                plan.tiles.extend(ids.into_iter().zip(rects));
            }
        }
        plan
    }
    pub fn frames(&self, cfg: &Config) -> BTreeMap<u64, Rect> {
        self.plan(cfg).tiles
    }
    pub fn status(&self, cfg: &Config, titles: bool) -> Value {
        let groups = self.groups(cfg);
        let list = self.order.iter().filter_map(|id| {
            let w = self.snap.windows.get(id)?;
            if !w.visible || !Self::managed(cfg,w) { return None; }
            let mut v = json!({"id":id,"bundle": w.bundle,"focused":w.focused,"floating":self.members[id].floating,"group":self.group(w),"rect":w.rect});
            if titles { v["title"] = json!(w.title); }
            Some(v)
        }).collect::<Vec<_>>();
        let displays = self
            .snap
            .screens
            .iter()
            .map(|(&id, rect)| json!({"id":id,"name":self.snap.screen_names.get(&id),"rect":rect}))
            .collect::<Vec<_>>();
        json!({"paused":self.paused,"displays":displays,"windows":list,"groups":groups.into_iter().map(|(g,windows)|json!({"group":g,"layout":self.layout(g,cfg),"windows":windows})).collect::<Vec<_>>()})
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
    fn assign(&mut self, id: u64, group: u64) {
        let member = self.members.get_mut(&id).unwrap();
        member.group = group;
        member.floating = false;
        self.order.retain(|i| *i != id);
        self.order.push(id);
    }
    fn fresh_group(&mut self) -> u64 {
        self.next_group += 1;
        self.next_group
    }
    fn set_layout(&mut self, cfg: &Config, id: u64, layout: Layout) -> Result<Effect, String> {
        if self.members[&id].floating {
            return Err("tile the window before setting its group layout".into());
        }
        let group = self.group(&self.snap.windows[&id]);
        let previous = self.layout(group, cfg);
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
        }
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
    pub fn command(&mut self, cfg: &Config, command: Command) -> Result<Effect, String> {
        use Command::*;
        match command {
            SetPaused { paused } => {
                self.paused = paused;
                Ok(if paused { Effect::None } else { Effect::Retile })
            }
            Retile => Ok(Effect::Retile),
            SendToDisplay {
                window,
                display,
                target,
            } => self.move_to_display(cfg, window, display, target.as_deref()),
            FocusWindow { window } => Ok(Effect::Focus(self.target(cfg, Some(window))?.id)),
            FocusDirection { direction, window } => {
                let w = self.target(cfg, window)?;
                let group = self.group(w);
                if !self.members[&w.id].floating
                    && self.layout(group, cfg) == Layout::Stacked
                    && matches!(direction, Direction::Up | Direction::Down)
                    && let Some(windows) = self.groups(cfg).remove(&group)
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
                    .filter(|c| c.id != w.id && c.visible && Self::managed(cfg, c))
                    .map(|c| (c.id, c.rect));
                Ok(layout::neighbor(w.rect, candidates, direction)
                    .map_or(Effect::None, Effect::Focus))
            }
            MoveWindow { direction, window } => {
                let w = self.target(cfg, window)?;
                let id = w.id;
                if self.members[&id].floating {
                    return Err("tile the window before swapping it within a group".into());
                }
                let plan = self.plan(cfg);
                let from = plan.tiles.get(&id).copied().unwrap_or(w.rect);
                let candidates = plan.tiles.into_iter().filter(|(i, _)| {
                    *i != id && self.group(&self.snap.windows[i]) == self.group(w)
                });
                let Some(other) = layout::neighbor(from, candidates, direction) else {
                    return Ok(Effect::None);
                };
                let a = self.order.iter().position(|i| *i == id).unwrap();
                let b = self.order.iter().position(|i| *i == other).unwrap();
                self.order.swap(a, b);
                Ok(Effect::Retile)
            }
            SendToGroup { direction, window } => {
                let w = self.target(cfg, window)?;
                let id = w.id;
                let group = self.group(w);
                let plan = self.plan(cfg);
                let from = if self.members[&id].floating {
                    w.rect
                } else {
                    plan.groups.get(&group).copied().unwrap_or(w.rect)
                };
                let candidates = plan.groups.into_iter().filter(|(g, _)| {
                    (self.members[&id].floating || *g != group) && g.display == group.display
                });
                let Some(to) = layout::neighbor(from, candidates, direction) else {
                    return Ok(Effect::None);
                };
                self.assign(id, to.id);
                Ok(Effect::Retile)
            }
            SendToGroupId { group, window } => {
                let w = self.target(cfg, window)?;
                if w.screen != group.display || !self.groups(cfg).contains_key(&group) {
                    return Err("group is not visible on the target window’s display".into());
                }
                if self.group(w) == group && !self.members[&w.id].floating {
                    return Ok(Effect::None);
                }
                self.assign(w.id, group.id);
                Ok(Effect::Retile)
            }
            NewGroup { window } => {
                let w = self.target(cfg, window)?;
                let id = w.id;
                if !self.members[&id].floating && self.groups(cfg)[&self.group(w)].len() < 2 {
                    return Ok(Effect::None);
                }
                let group = self.fresh_group();
                self.assign(id, group);
                Ok(Effect::Retile)
            }
            ToggleFloat { window } => {
                let id = self.target(cfg, window)?.id;
                let member = self.members.get_mut(&id).unwrap();
                member.floating = !member.floating;
                if !member.floating
                    && !self
                        .groups(cfg)
                        .iter()
                        .any(|(_, ids)| ids.contains(&id) && ids.len() > 1)
                {
                    self.members.get_mut(&id).unwrap().group = 0;
                }
                Ok(Effect::Retile)
            }
            SetLayout { layout, window } => {
                self.set_layout(cfg, self.target(cfg, window)?.id, layout)
            }
            ToggleStack { window } => {
                let w = self.target(cfg, window)?;
                let group = self.group(w);
                let next = if self.layout(group, cfg) == Layout::Stacked {
                    self.before_stack
                        .get(&group.id)
                        .copied()
                        .unwrap_or(Layout::Grid)
                } else {
                    Layout::Stacked
                };
                self.set_layout(cfg, w.id, next)
            }
            CycleLayout { window } => {
                let w = self.target(cfg, window)?;
                let group = self.group(w);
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
                self.set_layout(cfg, w.id, next)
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
        model.command(&cfg, toggle()).unwrap();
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
        let first = model.begin_drag(&cfg, (40., 20.)).unwrap();
        assert_eq!(first.preview((50., 20.)), None);
        assert_eq!(first.preview((465., 20.)), Some(Rect { x: 420., ..r }));
        assert_eq!(first.preview((840., 20.)), None);
        let second = model.begin_drag(&cfg, (40., 20.)).unwrap();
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
