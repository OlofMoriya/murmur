use crate::{
    layout::{Layout, Rect},
    model::{Group, GroupLabel, Window},
    resize::TileSizing,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GroupChange {
    pub name: String,
    pub windows: Vec<u64>,
    pub layout: Option<Layout>,
    pub key: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Slot {
    pub group: u64,
    pub display: u32,
    pub floating: bool,
    pub assigned: bool,
}

pub type GroupMembership = Vec<(Group, Vec<u64>)>;
pub type GroupSizing = BTreeMap<GroupMembership, (Vec<Rect>, Vec<Rect>)>;

#[derive(Clone, Debug, PartialEq)]
pub struct State {
    pub slots: BTreeMap<u64, Slot>,
    pub order: Vec<u64>,
    pub layouts: BTreeMap<u64, Layout>,
    pub before_stack: BTreeMap<u64, Layout>,
    pub stacked_displays: BTreeSet<u32>,
    pub space_epoch: u64,
    pub labels: BTreeMap<u64, GroupLabel>,
    pub screens: BTreeMap<u32, Rect>,
    pub sizing: BTreeMap<Group, TileSizing>,
    pub group_sizing: GroupSizing,
}

pub struct Checkpoint {
    pub state: State,
    pub float_frames: BTreeMap<u64, Rect>,
    pub next_group: u64,
}
impl Checkpoint {
    pub fn track_float(&mut self, window: &Window) {
        self.float_frames.insert(window.id, window.rect);
    }
}

#[derive(Clone, Serialize)]
pub struct Mark {
    pub display: u32,
    pub frame: Rect,
    pub label: String,
    pub layout: Layout,
    pub windows: usize,
}

pub struct Preview {
    pub id: u64,
    pub current: State,
    pub planned: Checkpoint,
    pub config_version: u64,
    pub marks: Vec<Mark>,
    pub summary: String,
    pub assigned: usize,
}

pub struct Undo {
    pub id: u64,
    pub label: &'static str,
    pub before: Checkpoint,
}
