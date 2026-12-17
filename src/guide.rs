use crate::config::{Config, key};
use serde_json::{Value, json};

pub(crate) fn chord(value: &str) -> Option<String> {
    let (_, mods) = key(value).ok()?;
    let mut label = String::new();
    for (mask, glyph) in [(1 << 12, "⌃"), (1 << 11, "⌥"), (1 << 9, "⇧"), (1 << 8, "⌘")] {
        if mods & mask != 0 {
            label.push_str(glyph);
        }
    }
    let last = value.rsplit('+').next()?.trim().to_ascii_lowercase();
    label.push_str(match last.as_str() {
        "space" => "Space",
        "enter" => "↩",
        "escape" => "Esc",
        "tab" => "⇥",
        "backspace" => "⌫",
        "left" => "←",
        "right" => "→",
        "up" => "↑",
        "down" => "↓",
        other => return Some(label + &other.to_ascii_uppercase()),
    });
    Some(label)
}

pub fn content(config: &Config) -> Value {
    let prefix = config.shortcuts.get("prefix").and_then(|s| chord(s));
    let row = |description: &str, action: &str, menu: bool| {
        let direct = config.shortcuts.get(action).and_then(|s| chord(s));
        let sequence = prefix.as_ref().and_then(|first| {
            let next = config.prefix_keys.get(action).and_then(|s| chord(s))?;
            Some(format!("{first}  then  {next}"))
        });
        let binding = match (direct, sequence) {
            (Some(a), Some(b)) => format!("{a}   or   {b}"),
            (Some(a), None) | (None, Some(a)) => a,
            _ if menu => "Menu bar".into(),
            _ if prefix.is_none() => config
                .prefix_keys
                .get(action)
                .and_then(|s| chord(s))
                .map_or_else(
                    || "Not bound".into(),
                    |next| format!("In Shortcut Mode: {next}"),
                ),
            _ => "Not bound".into(),
        };
        json!([description, binding])
    };
    let directions = |verb: &str, label: &str| {
        ["left", "down", "up", "right"]
            .map(|dir| row(&format!("{label} {dir}"), &format!("{verb}_{dir}"), false))
    };
    let mut destinations = vec![row("Send to another display", "send_to_display", true)];
    let spaces_note = if config.experimental_space_send {
        for desktop in 1..=9 {
            destinations.push(row(
                &format!("Send to Desktop {desktop}"),
                &format!("send_to_space_{desktop}"),
                true,
            ));
        }
        "A display is a monitor. A desktop is a macOS Space. Desktop sends are experimental and require the destination to exist."
    } else {
        "A display is a monitor. A desktop is a macOS Space. Desktop sends are off; enable experimental_space_send in the config to try them."
    };
    json!([
        {"title":"Shortcut mode", "note":"For shortcuts marked ‘then’, release the first chord before pressing the second. In Shortcut Mode, a group letter opens its window picker; use a number to focus a window or Return for the last-used window.", "rows":[row("Enter Shortcut Mode", "prefix", true), row("Cancel Shortcut Mode", "cancel", false)]},
        {"title":"Layout preview", "note":"While a layout preview is visible, Shortcut Mode handles approval instead of opening the window picker.", "rows":[["Apply preview", format!("{}  then  Return", prefix.as_deref().unwrap_or("Enter Shortcut Mode"))], ["Cancel preview", format!("{}  then  Esc", prefix.as_deref().unwrap_or("Enter Shortcut Mode"))]]},
        {"title":"Focus & order", "note":"Focus selects another window. Swap trades two tiles, even across groups on this display. Send moves only one window into another group.", "rows":directions("focus","Focus").into_iter().chain(directions("move","Swap")).collect::<Vec<_>>()},
        {"title":"Groups & layout", "note":"Groups tile together. A floating window is left out of the layout.", "rows":[row("Retile visible groups", "retile", true), row("Toggle floating", "toggle_float", true), row("Cycle group layout", "cycle_layout", true), row("Toggle full-display stack", "toggle_stack", true), row("Name focused group", "", true), row("Move to new group", "new_group", true), row("Reset groups on this desktop", "reset_groups", true), row("Undo layout change", "undo_layout", true)]},
        {"title":"Send to a neighboring group", "rows":directions("send", "Send")},
        {"title":"Displays & desktops", "note":spaces_note, "rows": destinations},
        {"title":"Murmur", "rows":[row("Pause / resume", "toggle_pause", true), row("Open config", "", true)]}
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uses_loaded_keys_and_flag() {
        let mut config = Config::default();
        config
            .shortcuts
            .insert("prefix".into(), "control+shift+tab".into());
        config
            .prefix_keys
            .insert("send_to_space_1".into(), "command+x".into());
        assert!(!content(&config).to_string().contains("Desktop 1"));
        config.experimental_space_send = true;
        let binding = |config: &Config, section: &str, action: &str| {
            content(config)
                .as_array()
                .unwrap()
                .iter()
                .find(|group| group["title"] == section)
                .unwrap()["rows"]
                .as_array()
                .unwrap()
                .iter()
                .find(|row| row[0] == action)
                .unwrap()[1]
                .clone()
        };
        let desktop = |config: &Config| binding(config, "Displays & desktops", "Send to Desktop 1");
        assert_eq!(desktop(&config), "⌃⇧⇥  then  ⌘X");
        assert_eq!(
            binding(&config, "Layout preview", "Apply preview"),
            "⌃⇧⇥  then  Return"
        );
        config.prefix_keys.remove("send_to_space_1");
        assert_eq!(desktop(&config), "Menu bar");
    }
}
