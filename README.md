# Murmur

<p align="center">
  <img src="assets/readme-banner.svg" width="960" alt="Murmur — Windows move in formation. A flock of starlings sweeps across four glowing window tiles.">
</p>

<p align="center">
  <strong>macOS 13+ · Rust · Menu bar · Local MCP</strong> ·
  <a href="https://github.com/OlofMoriya/murmur/actions/workflows/macos.yml">CI builds</a>
</p>

<p align="center">
  <a href="#try-murmur">Quick start</a> · <a href="#shortcuts">Shortcuts</a> · <a href="#config">Config</a> · <a href="#mcp-and-cli">MCP &amp; CLI</a> · <a href="#build-and-distribution">Build</a>
</p>

**Open four windows. Get a 2×2 grid. Never drag a window just to make room for the next one.** Murmur is a tiling window manager that lives in your menu bar and works with native macOS Spaces.

| Make room | Find your window | Ask your MCP client |
| --- | --- | --- |
| New windows tile automatically. Drag a shared divider to give an app more space. | Hit <kbd>⌥</kbd> <kbd>Space</kbd>, then a group letter and window number. | Describe a layout, [preview it on your desktop](#mcp-and-cli), and apply it when it looks right. |

## See it in action

![Illustrated demo: one editor tile, then an editor and terminal side by side, then four apps in a two-by-two grid](assets/demo-tiling.svg)

*Open another app and the grid makes room for it. The fourth window completes the default 2×2 layout.*

## Try Murmur

From a checkout on macOS 13 or later with Rust, `jq`, and Xcode or the Command Line Tools:

```sh
scripts/package.sh
open "$PWD/dist/Murmur.app"
```

1. **Grant Accessibility.** Follow the prompt, or open **System Settings → Privacy & Security → Accessibility**. Enable the exact copy you launched; add it with **+** if it isn’t listed.
2. **Watch the grid grow.** Open four Finder or TextEdit windows on a fresh Space. Eligible windows already on screen tile as soon as access is granted.
3. **Take a break.** Press <kbd>⌥</kbd> <kbd>⇧</kbd> <kbd>Space</kbd> to pause or resume. Pausing or quitting leaves windows where they are.

<details>
<summary>Install with the local Homebrew cask</summary>

Run `scripts/install-local.sh` from this checkout to build the app and generate a checksummed cask. It installs Murmur in `/Applications` and links `murmur` into Homebrew’s bin directory. If it’s already installed, run `brew reinstall --cask olofmoriya/murmur-local/murmur` after the script finishes.

To install or upgrade from the private GitHub release instead of building from source, sign in with `gh auth login --hostname github.com` and run `scripts/install-release.sh` (or `scripts/install-release.sh vVERSION` to select a release). It verifies the archive checksum and refreshes the local Homebrew cask. A plain `brew upgrade` can only see the version already recorded by that cask.

Run only one copy at a time. The cask is ad-hoc signed; if macOS blocks it, try the locally built bundle above. No global security setting needs to change.

</details>

## Shortcuts

The menu-bar icon shows **starlings** while active, a **pause symbol** while paused, and a **warning triangle** when Murmur needs Accessibility access. A **keyboard icon** means the shortcut prefix is waiting for a key.

Open **Guide & Shortcuts…** from the menu bar for a quick guide and the shortcuts from your loaded config. The guide updates when Murmur reloads a valid config.

### Visual group picker

![Illustrated demo: Option+Space opens the picker, T selects Terminals, and 2 focuses the Server window](assets/demo-picker.svg)

Press **Option+Space** to outline the visible groups and see keyboard badges. Type a group letter and then a window number, such as **`t` → `2`**. An unnamed group gets a temporary letter. Stacked groups show a numbered list; for groups with more than nine windows, press `[` or `]` after selecting the group to page through them. Press **Return** after the group letter to focus its last-used window (or its first window if no focus history is available). Press **Esc** to cancel.

Use **Name Focused Group…** in the menu to set a session name and a preferred letter. For example, name a group **Terminals** with key `t`. This does not sort or move windows. Labels, layouts, and group membership are preserved when you switch Spaces during the same Murmur session. They are not saved across app restarts. Automatic sorting by app is not part of this feature. Number keys pressed before a group letter still go to the existing experimental desktop-send bindings, if enabled.

| Shortcut | Action |
| --- | --- |
| `Option+h/j/k/l` | Focus left/down/up/right |
| `Option+Shift+h/j/k/l` | Swap with the neighboring tile on this display, even across groups. Across groups, both windows trade memberships. |
| `Option+Shift+Space` | Pause or resume Murmur (`toggle_pause` in `[shortcuts]`) |
| `Option+Space`, then `h/j/k/l` | Send to the neighboring group on this display |
| `Option+Shift+F` | Toggle floating; press again to return the focused window to tiling |
| `Control+.` or `Option+Space`, then `g` | Cycle grid → horizontal → vertical → mixed; if stacked, restore the previous layout |
| `Control+,` | Stack all tiled windows on the focused display’s current desktop, or restore their previous layouts |
| `Option+J/K` in a stack | Bring the next/previous window to the front |
| `Option+Space`, then `m` | Send the window to the configured display or the next display |
| `Option+Space`, then `1`–`9` | Send the focused window to a numbered desktop on the main display (experimental; opt in below) |
| `Option+Space`, then `n` | Move the focused window to a new group |
| `Option+Space`, then `r` | Retile visible groups |
| `Option+Space`, then `u` | Undo the last layout change |
| `Esc` | Cancel shortcut mode or the picker. The picker expires after 4.5 seconds by default. |

<details>
<summary>Shortcut not firing?</summary>

If `Option+Space` doesn’t switch to the keyboard icon, try **Enter Shortcut Mode** in the menu. If that works, another app may be intercepting `Option+Space`; try changing `prefix` in `[shortcuts]` (for example, `prefix = "alt+;"`). `murmur status` shows `prefix_active`, `last_shortcut`, and registration or action errors. If macOS blocks the follow-up keys, check Accessibility and Input Monitoring. Direct shortcuts such as `Option+Shift+F` don’t use the prefix.

</details>

### Mouse moves

**Swap tiles.** Drag a tiled window by its title bar and drop the pointer inside another tiled window on the same display to swap their slots, including across groups. A white border marks the target window while you drag. Floating, excluded, and resized windows don’t trigger a swap. Murmur verifies which window you grabbed, so dragging a float over a tile does not highlight or swap that tile. Set `drag_swap = false` to disable this.

**Resize a split.** Drag the gap between two groups to resize both groups, including stacks. Drag the gap between tiles in the same group, or resize a tiled window at a shared edge, to resize the adjacent tiles. Changes apply when you release. Unsupported edges and stacked windows snap back to their tiled sizes. Floating windows resize normally. A successful resize can be undone, and custom sizes apply while the same group order and base layout are in use. Set `resize_tiles = false` to disable automatic resize reflow.

<details>
<summary>How groups, stacking, and floating work</summary>

**Full-display stack.** `Control+,` gives every visible tiled window on the focused display the full usable tile area, regardless of its group. Floating windows and other displays are left alone. Press it again (or use the cycle-layout shortcut) to return to the group layouts without recreating them. Switching macOS Spaces exits this temporary mode. To stack just one group, set its layout to `stacked` instead.

Groups split the display side by side by default, so up/down group moves only have a destination if you configure a vertical or grid group arrangement. In a stacked group, each member uses the full group rectangle; focusing a member raises it above the others. A new window joins the previously focused visible tiled group when possible. Switching layouts keeps window order. Floating windows can be clicked or focused explicitly through MCP, but have no active group, take no tile, and are skipped by the picker and directional focus. They remain floating until you toggle them back; they normally return to their previous group. If macOS refuses to place the window, it stays floating and `murmur status` reports the failure in `last_float_toggle`. Excluded windows are never moved or returned by the managed-window listing. System Settings is excluded by default. When you close a focused managed window, Murmur keeps macOS’s next focus if it’s a managed window; otherwise it tries the nearest visible managed window, preferring the same group and display.

</details>

### Reset groups

Choose **Groups & Layout → Reset Groups on This Desktop**, run `murmur reset-groups`, or call MCP `reset_groups`. This puts the tiled windows on the focused display’s current desktop into one unnamed group with the configured default layout. It leaves floats and other desktops alone. Use **Undo Layout Change** or `murmur undo` to restore the previous groups. To add a shortcut, bind `reset_groups` in `[shortcuts]` or `[prefix_keys]`.

## Config

Choose **Open Config** from the menu, or run `murmur config path`. The default is `~/.config/murmur/config.toml` (overridable with `MURMUR_CONFIG` or `XDG_CONFIG_HOME` in the app environment). On first launch, Murmur copies your existing Panegrid config if the new file doesn’t exist. `murmur config defaults` prints the defaults and `murmur config validate FILE` checks an edited file. Defaults include a single column-width tile at count one, two side-by-side tiles at two, `[2, 1]` at three, and `[2, 2]` at four. Other counts use a roughly square fallback grid.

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

**Ask for a layout. See it before a window moves.** Murmur’s local Model Context Protocol (MCP) server lets a compatible client inspect windows, change layouts, and preview a new grouping on your desktop. Review the outlines, then press **Option+Space → Return** to apply or **Option+Space → Esc** to cancel. The preview doesn’t steal focus.

![Illustrated MCP demo: a client asks Murmur to group two terminals, and Murmur displays a proposed layout with keyboard hints for applying or canceling](assets/demo-mcp.svg)

Try asking your client: “Put my two terminal windows in a group called Terminals. Preview it first.”

Start the Murmur app first, then add the server to your MCP client:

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
- `preview_grouping` takes a batch such as `{"groups":[{"name":"Terminals","windows":[12,17],"layout":"grid","key":"t"}]}`. Get current window IDs from `status`. Murmur shows proposed group outlines and a keyboard hint without moving windows. Each proposed group must stay on one display. Unlisted windows keep their membership, but their tiles can reflow.
- Apply with the keyboard or call `apply_grouping` with the returned `plan_id` after user approval. Murmur rejects stale plans. `cancel_grouping` dismisses a preview without changing the layout.
- After applying, a brief toast shows how to undo. Choose **Undo Layout Change** from the menu, run `murmur undo`, or call `undo_layout`. Undo also covers layout changes from normal shortcut commands. It restores session grouping, order, layout, and floating state for eligible windows that are still visible on their original displays. Moves between displays, configuration changes, and native desktop transfers are not undone. Default configs bind `Option+Space` then `u`; add `undo_layout = "u"` under `[prefix_keys]` if using an existing custom table.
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

<details>
<summary>Which windows can Murmur tile?</summary>

Murmur observes application and window changes through Accessibility and `NSWorkspace`, with periodic reconciliation for apps that miss notifications. It matches Accessibility windows to on-screen Quartz window IDs when available, with a frame-matching fallback. This helps distinguish overlapping tiled and floating windows. Ambiguous windows can be skipped; full-screen, hidden, minimized, dialog and non-resizable windows aren’t tiled. App-imposed minimum sizes can prevent a clean split. Multi-display and Space membership are best effort.

</details>

### Move to another display

With **System Settings → Desktop & Dock → Displays have separate Spaces** enabled, each monitor has its own visible desktop. Murmur can move a window to the desktop currently visible on another monitor. Use the menu, `Option+Space` then `m`, or MCP `send_to_display`. By default it cycles through connected displays; use `murmur status` to see their names and IDs. A named shortcut target is optional:

```toml
# At the root of config.toml, before any table headers:
default_display_target = "desk"

[display_targets]
desk = "DELL U2723QE" # Replace with the exact display name shown by status
```

`send_to_display` can also take `{"target":"desk"}` or an explicit `display` ID. Full-screen Spaces and windows that refuse movement may not accept placement.

### Send to a numbered desktop · Experimental

Create desktops with the **+** in Mission Control. Enable **Switch to Desktop 1**, **2**, etc. under **System Settings → Keyboard → Keyboard Shortcuts → Mission Control**, for both the origin and the destination. Turn off **Automatically rearrange Spaces based on most recent use** so the numbers stay predictable.

Set `experimental_space_send = true` at the root of `config.toml`. Choose **Send Window to Desktop** in the menu, press `Option+Space` then the desktop number, or call MCP `send_to_space` with `{"desktop":3}`. If you have an existing `[prefix_keys]` table, add e.g. `send_to_space_3 = "3"`; an explicit table replaces the defaults. This only targets desktops 1–9 on the main display. The menu command and keyboard shortcut show a brief on-screen result. For programmatic sends, check `last_space_transfer` in `murmur status` or MCP `status`. No SIP changes or injection into Dock are required.

macOS doesn’t expose a supported API for this move. Where the newer private SkyLight operation is available, Murmur sends the window directly and verifies its desktop membership. This path doesn’t drag, switch desktops, or require Mission Control shortcuts. On older systems without that operation, Murmur tries the legacy move and can fall back to a verified title-bar drag using enabled **Switch to Desktop** shortcuts for both desktops. If the move fails, you can drag the window onto the destination desktop in Mission Control. Leave `experimental_space_send = false` to disable it.

## Build and distribution

Use macOS 13 or later, a recent stable Rust toolchain, and Xcode or the Command Line Tools. `cargo test --locked` tests layout, window/group transitions, config validation, and MCP request handling. `scripts/package.sh` produces the native app, ZIP, retina tray icons, and app icon. For both Apple Silicon and Intel, install `aarch64-apple-darwin` and `x86_64-apple-darwin` Rust targets and run `scripts/package.sh --universal`.

[macOS CI](https://github.com/OlofMoriya/murmur/actions/workflows/macos.yml) builds an ad-hoc-signed universal test archive. For a public release, set `MURMUR_SIGN_IDENTITY` to a Developer ID Application identity and `MURMUR_NOTARY_PROFILE` to a notarytool keychain profile before packaging:

```sh
zip=$(scripts/package.sh --universal)
filename=$(basename "$zip")
version=${filename#Murmur-}
version=${version%-macos-universal.zip}
scripts/cask.sh "$zip" "https://github.com/OlofMoriya/murmur/releases/download/v$version/$filename"
```

Upload the signed, notarized ZIP to the corresponding GitHub release and save the cask output as `Casks/murmur.rb` in the distribution tap.
