use crate::{config, model::PickerGroup};
use std::collections::BTreeSet;

pub const GROUP_KEY: u32 = 160;
pub const DIGIT: u32 = 190;
pub const RECENT: u32 = 199;
pub const CANCEL: u32 = 200;
pub const PREV: u32 = 201;
pub const NEXT: u32 = 202;
const PAGE_SIZE: usize = 9;

pub struct Entry {
    pub key: char,
    pub name: String,
    pub group: PickerGroup,
}

pub struct Picker {
    pub entries: Vec<Entry>,
    pub selected: Option<usize>,
    page: usize,
}

fn available(letter: char, reserved: &BTreeSet<u32>) -> bool {
    config::key(&letter.to_string()).is_ok_and(|(code, _)| !reserved.contains(&code))
}
impl Picker {
    pub fn new(groups: Vec<PickerGroup>, reserved: &BTreeSet<u32>) -> Self {
        // Reserve named shortcuts before assigning any temporary letters.
        let mut keys = BTreeSet::new();
        let tags = groups
            .iter()
            .map(|g| {
                g.label
                    .as_ref()
                    .map(|l| l.key)
                    .filter(|k| available(*k, reserved) && keys.insert(*k))
            })
            .collect::<Vec<_>>();
        let mut entries = Vec::new();
        for (i, (group, tag)) in groups.into_iter().zip(tags).enumerate() {
            let Some(key) =
                tag.or_else(|| ('a'..='z').find(|k| available(*k, reserved) && keys.insert(*k)))
            else {
                continue;
            };
            let name = group
                .label
                .as_ref()
                .map_or_else(|| format!("Group {}", i + 1), |l| l.name.clone());
            entries.push(Entry { key, name, group });
        }
        Self {
            entries,
            selected: None,
            page: 0,
        }
    }
    pub fn select(&mut self, index: usize) -> bool {
        if index >= self.entries.len() {
            return false;
        }
        self.selected = Some(index);
        self.page = 0;
        true
    }
    pub fn selected(&self) -> Option<&Entry> {
        self.selected.and_then(|i| self.entries.get(i))
    }
    pub fn page(&self) -> usize {
        self.page
    }
    pub fn page_count(entry: &Entry) -> usize {
        entry.group.windows.len().div_ceil(PAGE_SIZE)
    }
    pub fn advance(&mut self, next: bool) {
        let Some(entry) = self.selected() else { return };
        let pages = Self::page_count(entry).max(1);
        self.page = (self.page + if next { 1 } else { pages - 1 }) % pages;
    }
    pub fn window(&self, key: u32) -> Option<u64> {
        let group = &self.selected()?.group;
        if key == RECENT {
            group.recent.or_else(|| group.windows.first().map(|w| w.id))
        } else if (DIGIT..DIGIT + PAGE_SIZE as u32).contains(&key) {
            group
                .windows
                .get(self.page * PAGE_SIZE + (key - DIGIT) as usize)
                .map(|w| w.id)
        } else {
            None
        }
    }
    pub fn page_windows(
        entry: &Entry,
        page: usize,
    ) -> impl Iterator<Item = (usize, &crate::model::PickerWindow)> {
        entry
            .group
            .windows
            .iter()
            .skip(page * PAGE_SIZE)
            .take(PAGE_SIZE)
            .enumerate()
            .map(|(digit, w)| (digit + 1, w))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Group, GroupLabel, PickerWindow};
    fn group(id: u64, key: Option<char>) -> PickerGroup {
        PickerGroup {
            group: Group { display: 1, id },
            frame: Default::default(),
            label: key.map(|key| GroupLabel {
                name: "Terminals".into(),
                key,
            }),
            stacked: false,
            windows: (1..=11)
                .map(|n| PickerWindow {
                    id: n,
                    rect: Default::default(),
                    title: String::new(),
                })
                .collect(),
            recent: Some(7),
        }
    }
    #[test]
    fn picker_reserves_named_keys_and_routes_digits_by_page() {
        let mut p = Picker::new(
            vec![group(1, None), group(2, Some('a')), group(3, Some('t'))],
            &BTreeSet::new(),
        );
        assert_eq!(p.entries.iter().map(|g| g.key).collect::<String>(), "bat");
        assert!(p.select(2));
        assert_eq!(p.window(DIGIT + 1), Some(2));
        assert_eq!(p.window(RECENT), Some(7));
        p.advance(true);
        assert_eq!(p.window(DIGIT), Some(10));
        assert_eq!(p.window(DIGIT + 2), None);
        p.advance(false);
        assert_eq!(p.window(DIGIT), Some(1));
    }
}
