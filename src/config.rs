use crate::layout::Layout;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::{self, Write},
    path::{Path, PathBuf},
};

pub const TOGGLE_PAUSE: u32 = 30;
pub const ACTIONS: &[(&str, u32)] = &[
    ("focus_left", 1),
    ("focus_down", 2),
    ("focus_up", 3),
    ("focus_right", 4),
    ("move_left", 5),
    ("move_down", 6),
    ("move_up", 7),
    ("move_right", 8),
    ("prefix", 9),
    ("retile", 10),
    ("toggle_float", 11),
    ("cycle_layout", 12),
    ("new_group", 13),
    ("send_to_display", 14),
    ("toggle_stack", 15),
    ("undo_layout", 35),
    ("reset_groups", 36),
    ("toggle_pause", TOGGLE_PAUSE),
];
pub const PREFIX: &[(&str, u32)] = &[
    ("send_left", 21),
    ("send_down", 22),
    ("send_up", 23),
    ("send_right", 24),
    ("toggle_float", 11),
    ("cycle_layout", 12),
    ("new_group", 13),
    ("send_to_display", 14),
    ("retile", 10),
    ("undo_layout", 35),
    ("reset_groups", 36),
    ("cancel", 29),
    ("send_to_space_1", 41),
    ("send_to_space_2", 42),
    ("send_to_space_3", 43),
    ("send_to_space_4", 44),
    ("send_to_space_5", 45),
    ("send_to_space_6", 46),
    ("send_to_space_7", 47),
    ("send_to_space_8", 48),
    ("send_to_space_9", 49),
];

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub gap: f64,
    pub outer_gap: f64,
    pub layout: Layout,
    pub group_layout: Layout,
    pub prefix_timeout_ms: u64,
    pub group_picker_timeout_ms: u64,
    pub drag_swap: bool,
    pub resize_tiles: bool,
    pub experimental_space_send: bool,
    pub display_targets: BTreeMap<String, String>,
    pub default_display_target: Option<String>,
    pub grid: BTreeMap<String, Vec<usize>>,
    pub shortcuts: BTreeMap<String, String>,
    pub prefix_keys: BTreeMap<String, String>,
    pub exclude: Vec<Rule>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Rule {
    pub bundle: Option<String>,
    pub title_contains: Option<String>,
}
impl Rule {
    pub fn matches(&self, bundle: &str, title: &str) -> bool {
        self.bundle
            .as_ref()
            .is_none_or(|b| b.eq_ignore_ascii_case(bundle))
            && self
                .title_contains
                .as_ref()
                .is_none_or(|t| title.to_lowercase().contains(&t.to_lowercase()))
    }
}
fn map(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
    pairs.iter().map(|&(k, v)| (k.into(), v.into())).collect()
}
impl Default for Config {
    fn default() -> Self {
        Self {
            gap: 8.,
            outer_gap: 8.,
            layout: Layout::Grid,
            group_layout: Layout::Horizontal,
            prefix_timeout_ms: 1800,
            group_picker_timeout_ms: 4500,
            drag_swap: true,
            resize_tiles: true,
            experimental_space_send: false,
            display_targets: BTreeMap::new(),
            default_display_target: None,
            grid: [
                ("1", vec![1]),
                ("2", vec![2]),
                ("3", vec![2, 1]),
                ("4", vec![2, 2]),
            ]
            .into_iter()
            .map(|(k, v)| (k.into(), v))
            .collect(),
            shortcuts: map(&[
                ("focus_left", "alt+h"),
                ("focus_down", "alt+j"),
                ("focus_up", "alt+k"),
                ("focus_right", "alt+l"),
                ("move_left", "alt+shift+h"),
                ("move_down", "alt+shift+j"),
                ("move_up", "alt+shift+k"),
                ("move_right", "alt+shift+l"),
                ("prefix", "alt+space"),
                ("toggle_pause", "alt+shift+space"),
                ("toggle_float", "alt+shift+f"),
                ("toggle_stack", "ctrl+,"),
                ("cycle_layout", "ctrl+."),
            ]),
            prefix_keys: map(&[
                ("send_left", "h"),
                ("send_down", "j"),
                ("send_up", "k"),
                ("send_right", "l"),
                ("cycle_layout", "g"),
                ("new_group", "n"),
                ("send_to_display", "m"),
                ("retile", "r"),
                ("undo_layout", "u"),
                ("cancel", "escape"),
                ("send_to_space_1", "1"),
                ("send_to_space_2", "2"),
                ("send_to_space_3", "3"),
                ("send_to_space_4", "4"),
                ("send_to_space_5", "5"),
                ("send_to_space_6", "6"),
                ("send_to_space_7", "7"),
                ("send_to_space_8", "8"),
                ("send_to_space_9", "9"),
            ]),
            exclude: vec![Rule {
                bundle: Some("com.apple.systempreferences".into()),
                title_contains: None,
            }],
        }
    }
}

pub fn parse(s: &str) -> Result<Config, String> {
    let c: Config = toml::from_str(s).map_err(|e| e.to_string())?;
    c.validate()?;
    Ok(c)
}
pub fn patch_gaps(text: &str, gap: Option<f64>, outer_gap: Option<f64>) -> Result<String, String> {
    if gap.is_none() && outer_gap.is_none() {
        return Err("set gap, outer_gap, or both".into());
    }
    let mut document = text
        .parse::<toml_edit::DocumentMut>()
        .map_err(|e| e.to_string())?;
    for (key, number) in [("gap", gap), ("outer_gap", outer_gap)] {
        if let Some(number) = number {
            let mut value = toml_edit::Value::from(number);
            if let Some(old) = document.get(key).and_then(toml_edit::Item::as_value) {
                *value.decor_mut() = old.decor().clone();
            }
            document[key] = toml_edit::Item::Value(value);
        }
    }
    let next = document.to_string();
    parse(&next)?;
    Ok(next)
}
impl Config {
    pub fn validate(&self) -> Result<(), String> {
        if self.group_layout == Layout::Stacked {
            return Err(
                "stacked is a layout for windows inside a group, not for group_layout".into(),
            );
        }
        if ![self.gap, self.outer_gap]
            .into_iter()
            .all(|g| (0. ..=100.).contains(&g))
        {
            return Err("gaps must be between 0 and 100".into());
        }
        if !(500..=15000).contains(&self.group_picker_timeout_ms) {
            return Err("group_picker_timeout_ms must be 500–15000".into());
        }
        if !(150..=5000).contains(&self.prefix_timeout_ms) {
            return Err("prefix_timeout_ms must be 150–5000".into());
        }
        for (key, rows) in &self.grid {
            let n = key
                .parse::<usize>()
                .ok()
                .filter(|n| (1..=256).contains(n) && n.to_string() == *key);
            if n.is_none()
                || rows.is_empty()
                || rows.iter().any(|i| !(1..=256).contains(i))
                || Some(rows.iter().sum::<usize>()) != n
            {
                return Err(format!(
                    "grid.{key}: row lengths must be positive and add up to the window count (1–256)"
                ));
            }
        }
        if self.exclude.iter().any(|r| {
            (r.bundle.is_none() && r.title_contains.is_none())
                || [&r.bundle, &r.title_contains]
                    .into_iter()
                    .flatten()
                    .any(|s| s.trim().is_empty())
        }) {
            return Err("each exclusion must have a nonempty bundle or title_contains".into());
        }
        if self
            .default_display_target
            .as_ref()
            .is_some_and(|s| s.trim().is_empty())
            || self
                .display_targets
                .iter()
                .any(|(alias, name)| alias.trim().is_empty() || name.trim().is_empty())
        {
            return Err("display names and aliases must be nonempty".into());
        }
        self.bindings(false)?;
        self.bindings(true)?;
        Ok(())
    }
    pub fn bindings(&self, prefix: bool) -> Result<Vec<(u32, u32, u32)>, String> {
        let (list, bindings) = if prefix {
            (PREFIX, &self.prefix_keys)
        } else {
            (ACTIONS, &self.shortcuts)
        };
        let mut seen = BTreeSet::new();
        bindings
            .iter()
            .filter_map(|(name, value)| {
                let id = match list.iter().find(|(action, _)| *action == name) {
                    Some((_, id)) => *id,
                    None => return Some(Err(format!("unknown shortcut action {name}"))),
                };
                if value.is_empty() {
                    return None;
                }
                Some(key(value).and_then(|(code, mods)| {
                    if !prefix && mods == 0 {
                        return Err("global shortcuts require a modifier".into());
                    }
                    if !seen.insert((code, mods)) {
                        return Err(format!("duplicate shortcut {value}"));
                    }
                    Ok((id, code, mods))
                }))
            })
            .collect()
    }
}

pub fn key(s: &str) -> Result<(u32, u32), String> {
    // Carbon virtual keycodes, using the physical ANSI positions for letters and digits.
    const KEYS: &[(&str, u32)] = &[
        ("a", 0),
        ("s", 1),
        ("d", 2),
        ("f", 3),
        ("h", 4),
        ("g", 5),
        ("z", 6),
        ("x", 7),
        ("c", 8),
        ("v", 9),
        ("b", 11),
        ("q", 12),
        ("w", 13),
        ("e", 14),
        ("r", 15),
        ("y", 16),
        ("t", 17),
        ("1", 18),
        ("2", 19),
        ("3", 20),
        ("4", 21),
        ("6", 22),
        ("5", 23),
        ("9", 25),
        ("7", 26),
        ("8", 28),
        ("0", 29),
        ("o", 31),
        ("u", 32),
        ("i", 34),
        ("p", 35),
        ("enter", 36),
        ("l", 37),
        ("j", 38),
        ("k", 40),
        ("n", 45),
        ("m", 46),
        ("tab", 48),
        ("space", 49),
        ("escape", 53),
        ("left", 123),
        ("right", 124),
        ("down", 125),
        ("up", 126),
        ("-", 27),
        ("=", 24),
        ("[", 33),
        ("]", 30),
        (";", 41),
        ("'", 39),
        (",", 43),
        (".", 47),
        ("/", 44),
        ("`", 50),
        ("backspace", 51),
    ];
    let value = s.to_ascii_lowercase();
    let mut parts = value.split('+').map(str::trim).collect::<Vec<_>>();
    let last = parts.pop().unwrap_or_default();
    let err = || format!("invalid shortcut {s:?}");
    let mut mods = 0;
    for part in parts {
        let bit = match part {
            "cmd" | "command" => 1 << 8,
            "shift" => 1 << 9,
            "alt" | "option" => 1 << 11,
            "ctrl" | "control" => 1 << 12,
            _ => return Err(err()),
        };
        if mods & bit != 0 {
            return Err(err());
        }
        mods |= bit;
    }
    KEYS.iter()
        .find(|(label, _)| *label == last)
        .map(|(_, code)| (*code, mods))
        .ok_or_else(err)
}

fn configured_path() -> Option<PathBuf> {
    std::env::var_os("MURMUR_CONFIG")
        .or_else(|| std::env::var_os("PANEGRID_CONFIG"))
        .map(PathBuf::from)
}
fn config_home() -> PathBuf {
    std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(std::env::var_os("HOME").expect("HOME is required")).join(".config")
        })
}
pub fn config_path() -> PathBuf {
    configured_path().unwrap_or_else(|| config_home().join("murmur/config.toml"))
}
pub fn legacy_config_path() -> Option<PathBuf> {
    if configured_path().is_some() {
        return None;
    }
    let path = config_home().join("panegrid/config.toml");
    path.exists().then_some(path)
}

pub fn atomic_write(path: &Path, content: &str) -> io::Result<()> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    std::fs::create_dir_all(parent)?;
    let mut f = tempfile::NamedTempFile::new_in(parent)?;
    f.write_all(content.as_bytes())?;
    f.as_file().sync_all()?;
    f.persist(path).map_err(|e| e.error)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn defaults_round_trip() {
        assert!(parse(&toml::to_string_pretty(&Config::default()).unwrap()).is_ok());
    }
    #[test]
    fn gaps_update_preserves_other_config_and_comments() {
        let text = "# margin\ngap = 8.0 # inner\n[shortcuts]\nprefix = 'alt+space'\n";
        let next = patch_gaps(text, Some(3.), Some(0.)).unwrap();
        assert!(
            next.contains("# margin")
                && next.contains("# inner")
                && next.contains("prefix = 'alt+space'")
        );
        let parsed = parse(&next).unwrap();
        assert_eq!((parsed.gap, parsed.outer_gap), (3., 0.));
        assert!(patch_gaps(text, Some(-1.), None).is_err());
        assert!(patch_gaps(text, None, None).is_err());
    }
    #[test]
    fn rejects_invalid() {
        for v in [
            "[grid]\n4=[4,1]",
            "[shortcuts]\nfocus_left='h'",
            "[[exclude]]",
            "gap=nan",
            "[prefix_keys]\nnew_group='f'\ntoggle_float='f'",
        ] {
            assert!(parse(v).is_err(), "{v}");
        }
    }
}
