<img src="assets/murmur.svg" width="96" height="96" alt="Murmur icon">

# Murmur

A Rust window manager for macOS. New windows join an expanding grid; the fourth makes a 2×2 split by default. There’s no replacement for macOS desktops. The app lives in the menu bar and includes a local MCP server.

## Try Murmur

On the build Mac, start the locally built bundle:

```sh
open "$PWD/dist/Murmur.app"
```

If Murmur doesn’t have Accessibility permission, it shows a prompt with **Open Settings**. If you dismiss it, **Accessibility Settings** in the menu bar opens the same pane. Allow the exact app you launched under **System Settings → Privacy & Security → Accessibility**. If it doesn’t appear automatically, add it with `+`. As soon as access is granted it will tile eligible windows already on screen. Try it on a fresh Space with four ordinary Finder or TextEdit windows. Press `Option+Shift+Space` or choose **Pause / Resume Murmur** from the menu bar to suspend window actions without moving the windows back. Press it again to resume and retile. Quitting does not restore old window frames.

### Homebrew

The development cask is in the local tap `olofmoriya/murmur-local`. From this checkout, `scripts/install-local.sh` builds the app, generates a checksummed cask, and installs it in `/Applications`. The cask also links `murmur` into the Homebrew bin directory. Do not launch both copies of the app. The cask bundle is ad-hoc signed; if macOS blocks that copy, use the locally built bundle above. No global security setting needs to change.

## Shortcuts

The menu-bar icon shows **starlings** while active, a **pause symbol** while paused, and a **warning triangle** when Murmur needs Accessibility access. A **keyboard icon** means the shortcut prefix is waiting for a key.

Open **Guide & Shortcuts…** from the menu bar for a quick guide and the shortcuts from your loaded config. The guide updates when Murmur reloads a valid config.

### Visual group picker

Press **Option+Space** to outline the visible groups and see keyboard badges. Type a group letter and then a window number, such as **`t` → `2`**. An unnamed group gets a temporary letter. Stacked groups show a numbered list; for groups with more than nine windows, press `[` or `]` after selecting the group to page through them. Press **Return** after the group letter to focus its last-used window (or its first window if no focus history is available). Press **Esc** to cancel.

Use **Name Focused Group…** in the menu to set a session name and a preferred letter. For example, name a group **Terminals** with key `t`. This does not sort or move windows. Labels, layouts, and group membership are preserved when you switch Spaces during the same Murmur session. They are not saved across app restarts. Automatic sorting by app is not part of this feature. Number keys pressed before a group letter still go to the existing experimental desktop-send bindings, if enabled.

| Shortcut | Action |
| --- | --- |
| `Option+h/j/k/l` | Focus left/down/up/right |
| `Option+Shift+h/j/k/l` | Swap with the tile in that direction within the group |
| `Option+Shift+Space` | Pause or resume Murmur (`toggle_pause` in `[shortcuts]`) |
| `Option+Space`, then `h/j/k/l` | Send to the neighboring group on this display |
| `Option+Shift+F` | Toggle floating; press again to return the focused window to tiling |
| `Control+.` or `Option+Space`, then `g` | Cycle grid → horizontal → vertical → mixed; if stacked, restore the previous layout |
| `Control+,` | Toggle stacking for the focused group |
| `Option+J/K` in a stacked group | Bring the next/previous window to the front |
| `Option+Space`, then `m` | Send the window to the configured display or the next display |
| `Option+Space`, then `1`–`9` | Send the focused window to a numbered desktop on the main display (experimental; opt in below) |
| `Option+Space`, then `n` | Move the focused window to a new group |
| `Option+Space`, then `r` | Retile visible groups |
| `Esc` | Cancel shortcut mode or the picker. The picker expires after 4.5 seconds by default. |

If `Option+Space` doesn’t switch to the keyboard icon, try **Enter Shortcut Mode** in the menu. If that works, another app may be intercepting `Option+Space`; try changing `prefix` in `[shortcuts]` (for example, `prefix = "alt+;"`). `murmur status` shows `prefix_active`, `last_shortcut`, and registration or action errors. If macOS blocks the follow-up keys, check Accessibility and Input Monitoring. Direct shortcuts such as `Option+Shift+F` don’t use the prefix.

Drag a tiled window by its title bar and drop the pointer inside another tiled window on the same display to swap their slots, including across groups. A white border marks the target window while you drag. Floating, excluded, and resized windows don’t trigger a swap. Murmur verifies which window you grabbed, so dragging a float over a tile does not highlight or swap that tile. Set `drag_swap = false` to disable this.

Drag the gap between tiles in the same group, or resize a tiled window at a shared edge, and release to resize the adjacent tiles. Unsupported edges and stacked windows snap back to their tiled sizes. Floating windows resize normally. A successful resize can be undone, and custom sizes apply while the same group order and base layout are in use. Set `resize_tiles = false` to disable automatic resize reflow.

Groups split the display side by side by default, so up/down group moves only have a destination if you configure a vertical or grid group arrangement. In a stacked group, each member uses the full group rectangle; focusing a member raises it above the others. A new window joins the previously focused visible tiled group when possible. Switching layouts keeps window order. Floating windows can be clicked or focused explicitly through MCP, but have no active group, take no tile, and are skipped by the picker and directional focus. They remain floating until you toggle them back; they normally return to their previous group. If macOS refuses to place the window, it stays floating and `murmur status` reports the failure in `last_float_toggle`. Excluded windows are never moved or returned by the managed-window listing. System Settings is excluded by default. When you close a focused managed window, Murmur keeps macOS’s next focus if it’s a managed window; otherwise it tries the nearest visible managed window, preferring the same group and display.

## Config

Open **Open Config** from the menu, or run `murmur config path`. The default is `~/.config/murmur/config.toml` (overridable with `MURMUR_CONFIG` or `XDG_CONFIG_HOME` in the app environment). On first launch, Murmur copies your existing Panegrid config if the new file doesn’t exist. `murmur config defaults` prints the defaults and `murmur config validate FILE` checks an edited file. Defaults include a single column-width tile at count one, two side-by-side tiles at two, `[2, 1]` at three, and `[2, 2]` at four. Other counts use a roughly square fallback grid.

```toml
gap = 8.0
outer_gap = 8.0
layout = "grid"         # Within each group: grid, horizontal, vertical, mixed, stacked
group_layout = "horizontal" # How groups divide a display
prefix_timeout_ms = 1800
group_picker_timeout_ms = 4500
drag_swap = true
resize_tiles = true

[grid]
"1" = [1]
"2" = [2]
"3" = [2, 1]
"4" = [2, 2]
"5" = [3, 2]

[[exclude]]
bundle = "com.apple.systempreferences"

[[exclude]]
bundle = "com.apple.Terminal"
title_contains = "Scratch"
```

Edit `[shortcuts]` and `[prefix_keys]` in the generated config to rebind keys. They replace their corresponding default table when present; set a binding to `""` to disable it. Global shortcuts need a modifier; letter keys use physical ANSI positions. If another app or macOS owns a shortcut, the menu and `status` report the conflict. Rules with both `bundle` and `title_contains` require both to match, case-insensitively.

Edits and atomic file replacements are picked up within about half a second. Invalid edits leave the last good settings active. Layout edits don’t shuffle existing windows until the next automatic reflow or explicit **Retile**. Session state (groups, floats, position order) is not persisted across app restarts.

## MCP and CLI

Start the GUI first. Typical MCP client configuration:

```json
{
  "mcpServers": {
    "murmur": {
      "command": "/opt/homebrew/bin/murmur",
      "args": ["mcp"]
    }
  }
}
```

Use the absolute path to `dist/Murmur.app/Contents/MacOS/murmur` if running the local bundle and the Homebrew binary is unavailable. The MCP process uses stdio and a user-private Unix socket. It doesn’t need Accessibility permission itself. Only connect clients you trust: a client can move your windows and rewrite Murmur’s config. Titles are omitted unless you explicitly request `status(include_titles: true)`.

- `status` gives live window and group IDs. Most commands take a `window` ID; omit it to target the focused window.
- Control tools: `focus_direction`, `focus_window`, `move_window`, `toggle_float`, `send_to_group`, `send_to_group_id`, `send_to_display`, `send_to_space`, `new_group`, `name_group`, `set_layout`, `cycle_layout`, `toggle_stack`, `set_paused`, `retile`.
- `set_gaps` updates one or both gaps without replacing the rest of the config. Example: `{"gap": 12, "outer_gap": 6, "retile": true}`. Values are in points; `retile` defaults to `false`.
- `preview_grouping` takes a batch such as `{"groups":[{"name":"Terminals","windows":[12,17],"layout":"grid","key":"t"}]}`. Get current window IDs from `status`. Murmur shows proposed group outlines and a floating **Apply / Cancel** card without moving windows. Each proposed group must stay on one display. Unlisted windows keep their membership, but their tiles can reflow.
- Apply from the card or call `apply_grouping` with the returned `plan_id` after user approval. Murmur rejects stale plans. `cancel_grouping` dismisses a preview without changing the layout.
- After applying, click **Undo**, choose **Undo Layout Change** from the menu, run `murmur undo`, or call `undo_layout`. Undo also covers layout changes from normal shortcut commands. It restores session grouping, order, layout, and floating state for eligible windows that are still visible on their original displays. Moves between displays, configuration changes, and native desktop transfers are not undone. Default configs bind `Option+Space` then `u`; add `undo_layout = "u"` under `[prefix_keys]` if using an existing custom table.
- `config_read` returns TOML. `config_write` validates and atomically replaces it. Pass the previous text as `expected_toml` to guard against intervening edits; run `retile` if the new layout should apply immediately.

```sh
murmur status --titles
murmur command '{"action":"set_layout","layout":"vertical"}'
murmur command '{"action":"toggle_float","window":42}'
murmur retile
murmur grouping preview '{"groups":[{"name":"Terminals","windows":[12,17],"layout":"grid","key":"t"}]}'
murmur undo
```

## Spaces and macOS limits

Murmur observes application and window changes through Accessibility and `NSWorkspace`, with periodic reconciliation for apps that miss notifications. It matches Accessibility windows to on-screen Quartz window IDs when available, with a frame-matching fallback. This helps distinguish overlapping tiled and floating windows. Ambiguous windows can be skipped; full-screen, hidden, minimized, dialog and non-resizable windows aren’t tiled. App-imposed minimum sizes can prevent a clean split. Multi-display and Space membership are best effort.

**Another display:** With **System Settings → Desktop & Dock → Displays have separate Spaces** enabled, each monitor has its own visible desktop. Murmur can move a window to the desktop currently visible on another monitor. Use the menu, `Option+Space` then `m`, or MCP `send_to_display`. By default it cycles through connected displays; use `murmur status` to see their names and IDs. A named shortcut target is optional:

```toml
# At the root of config.toml, before any table headers:
default_display_target = "desk"

[display_targets]
desk = "DELL U2723QE" # Replace with the exact display name shown by status
```

`send_to_display` can also take `{"target":"desk"}` or an explicit `display` ID. Full-screen Spaces and windows that refuse movement may not accept placement.

**A numbered desktop:** Create desktops with the **+** in Mission Control. Enable **Switch to Desktop 1**, **2**, etc. under **System Settings → Keyboard → Keyboard Shortcuts → Mission Control**, for both the origin and the destination. Turn off **Automatically rearrange Spaces based on most recent use** so the numbers stay predictable.

Set `experimental_space_send = true` at the root of `config.toml`. Choose **Send Window to Desktop** in the menu, press `Option+Space` then the desktop number, or call MCP `send_to_space` with `{"desktop":3}`. If you have an existing `[prefix_keys]` table, add e.g. `send_to_space_3 = "3"`; an explicit table replaces the defaults. This only targets desktops 1–9 on the main display. The menu command and keyboard shortcut show a brief on-screen result. For programmatic sends, check `last_space_transfer` in `murmur status` or MCP `status`. No SIP changes or injection into Dock are required.

macOS doesn’t expose a supported API for this move. Where the newer private SkyLight operation is available, Murmur sends the window directly and verifies its desktop membership. This path doesn’t drag, switch desktops, or require Mission Control shortcuts. On older systems without that operation, Murmur tries the legacy move and can fall back to a verified title-bar drag using enabled **Switch to Desktop** shortcuts for both desktops. If the move fails, you can drag the window onto the destination desktop in Mission Control. Leave `experimental_space_send = false` to disable it.

## Build and distribution

Use macOS 13 or later, a recent stable Rust toolchain, and Xcode or the Command Line Tools. `cargo test --locked` tests layout, window/group transitions, config validation, and MCP request handling. `scripts/package.sh` produces the native app, ZIP, retina tray icons, and app icon. For both Apple Silicon and Intel, install `aarch64-apple-darwin` and `x86_64-apple-darwin` Rust targets and run `scripts/package.sh --universal`.

The included CI builds a universal test artifact. For a public release, use a Developer ID Application identity (`MURMUR_SIGN_IDENTITY`) and a notarytool keychain profile (`MURMUR_NOTARY_PROFILE`) with the packaging script. Then upload the signed, notarized ZIP to the corresponding GitHub release and generate the cask:

```sh
zip="$PWD/dist/Murmur-0.1.19-macos-universal.zip"
scripts/cask.sh "$zip" "https://github.com/OlofMoriya/murmur/releases/download/v0.1.19/$(basename "$zip")"
```

Save that output as `Casks/murmur.rb` in the distribution tap. No GitHub release or remote tap update has been published.
