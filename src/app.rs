use crate::{
    config::{self, Config},
    ipc::{self, Request},
    layout::{Direction, Rect},
    model::{Command, Drag, Effect, Group, Model, Point, Snapshot, Window},
    picker::{self, Picker},
    transactions::{Checkpoint, GroupChange, Preview, State, Undo},
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    cell::{Cell, RefCell},
    collections::VecDeque,
    ffi::{CStr, CString, c_char},
    path::PathBuf,
    sync::mpsc::Receiver,
    time::{Duration, Instant},
};

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
struct Binding {
    id: u32,
    key: u32,
    mods: u32,
}
unsafe extern "C" {
    fn pg_run();
    fn pg_scan();
    fn pg_place(id: u64, rect: Rect) -> bool;
    fn pg_focus(id: u64) -> bool;
    fn pg_bind(binding: Binding) -> i32;
    fn pg_unbind(id: u32);
    fn pg_status(text: *const c_char, state: MenuState);
    fn pg_space_feedback(text: *const c_char, ok: bool);
    fn pg_guide_update(json: *const c_char, space_send: bool);
    fn pg_prefix_open(bindings: *const Binding, count: usize, chord_mods: u32) -> bool;
    fn pg_prefix_close();
    fn pg_drag_preview(visible: bool, rect: Rect);
    fn pg_drag_hit_at(x: f64, y: f64, covered: *mut bool) -> u64;
    fn pg_picker_clear();
    fn pg_picker_mark(display: u32, rect: Rect, label: *const c_char, right: bool);
    fn pg_picker_show();
    fn pg_grouping_feedback(text: *const c_char, display: u32, preview: bool, ok: bool);
    fn pg_grouping_feedback_hide();
    fn pg_name_group_dialog(display: u32, group: u64, name: *const c_char, key: *const c_char);
    fn pg_space_start(id: u64, desktop: u32, display: u32) -> *const c_char;
}

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
    static SAMPLE: RefCell<Snapshot> = RefCell::new(Snapshot::default());
    static SPACE_RESULT: RefCell<Option<(bool, String)>> = const { RefCell::new(None) };
    static SPACE_CHANGED: Cell<bool> = const { Cell::new(false) };
}
#[repr(u32)]
#[derive(Clone, Copy, PartialEq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
enum MenuState {
    Active = 0,
    Paused = 1,
    NeedsAccessibility = 2,
    Prefix = 3,
}

const PREVIEW_APPLY: u32 = 203;
const PREVIEW_CANCEL: u32 = 204;

struct MouseDrag {
    drag: Drag,
    started: Instant,
    drop: Option<(Point, Instant)>,
    preview: Option<Rect>,
}

struct ResizeVerify {
    due: Instant,
    group: Group,
    group_gap: bool,
    action: u64,
    state: State,
}

struct App {
    requests: Receiver<Request>,
    model: Model,
    config: Config,
    path: PathBuf,
    observed: Option<String>,
    config_error: Option<String>,
    action_error: Option<String>,
    bindings: Vec<Binding>,
    bindings_initialized: bool,
    prefix_until: Option<Instant>,
    picker: Option<Picker>,
    last_shortcut: Option<&'static str>,
    last_float_toggle: Option<Value>,
    last_drag: Option<Value>,
    mouse_drag: Option<MouseDrag>,
    trusted: bool,
    last_scan: Instant,
    space_settles_at: Instant,
    last_config: Instant,
    pending_tile: Option<Instant>,
    confirm_auto_tile: bool,
    last_auto_reflow: Option<Value>,
    resize_verify: Option<ResizeVerify>,
    space_busy: bool,
    reflow_after_space: bool,
    space_shortcut_desktop: Option<u8>,
    space_result: Option<Value>,
    preview: Option<Preview>,
    history: VecDeque<Undo>,
    preview_prefix: Option<u64>,
    next_token: u64,
    config_version: u64,
    guide_version: Option<u64>,
    dirty: bool,
    message: Option<(MenuState, String)>,
}

fn bindings(cfg: &Config, prefix: bool) -> Vec<Binding> {
    cfg.bindings(prefix)
        .expect("validated config")
        .into_iter()
        .map(|(id, key, mods)| Binding {
            id: if prefix { id + 100 } else { id },
            key,
            mods,
        })
        .collect()
}
fn bind(b: Binding) -> Result<(), String> {
    let code = unsafe { pg_bind(b) };
    if code == 0 {
        return Ok(());
    }
    let source = if b.id >= 100 {
        config::PREFIX
    } else {
        config::ACTIONS
    };
    let action = source
        .iter()
        .find(|(_, id)| *id == b.id % 100)
        .map(|(a, _)| *a)
        .unwrap_or("unknown");
    Err(format!(
        "macOS could not register {action} ({code}); check for a shortcut conflict"
    ))
}
fn unbind(b: Binding) {
    unsafe { pg_unbind(b.id) }
}
fn read_config(path: &PathBuf) -> Result<String, String> {
    use std::io::Read;
    let mut file = std::fs::File::open(path)
        .map_err(|e| format!("{}: {e}", path.display()))?
        .take(64 * 1024 + 1);
    let mut text = String::new();
    file.read_to_string(&mut text).map_err(|e| e.to_string())?;
    if text.len() > 64 * 1024 {
        return Err("config exceeds 64 KiB".into());
    }
    Ok(text)
}
impl App {
    fn new(path: PathBuf, requests: Receiver<Request>) -> Self {
        let now = Instant::now() - Duration::from_secs(5);
        let config = Config::default();
        let mut config_error = None;
        if !path.exists() {
            let initial = match config::legacy_config_path() {
                Some(old) => read_config(&old),
                None => toml::to_string_pretty(&config).map_err(|e| e.to_string()),
            };
            if let Err(e) = initial
                .and_then(|text| config::atomic_write(&path, &text).map_err(|e| e.to_string()))
            {
                config_error = Some(format!("Could not create config: {e}"));
            }
        }
        Self {
            requests,
            model: Model::default(),
            config,
            path,
            observed: None,
            config_error,
            action_error: None,
            bindings: vec![],
            bindings_initialized: false,
            prefix_until: None,
            picker: None,
            last_shortcut: None,
            last_float_toggle: None,
            last_drag: None,
            mouse_drag: None,
            trusted: false,
            last_scan: now,
            space_settles_at: now,
            last_config: now,
            pending_tile: None,
            confirm_auto_tile: false,
            last_auto_reflow: None,
            resize_verify: None,
            space_busy: false,
            reflow_after_space: false,
            space_shortcut_desktop: None,
            space_result: None,
            preview: None,
            history: VecDeque::new(),
            preview_prefix: None,
            next_token: 0,
            config_version: 0,
            guide_version: None,
            dirty: true,
            message: None,
        }
    }
    fn tick(&mut self, dirty: bool, trusted: bool) {
        let now = Instant::now();
        self.dirty |= dirty || self.trusted != trusted;
        self.trusted = trusted;
        if SPACE_CHANGED.with(|changed| changed.replace(false)) {
            self.space_settles_at = now + Duration::from_millis(450);
            self.reflow_after_space = true;
            self.dirty = true;
            self.pending_tile = None;
            self.resize_verify = None;
            self.close_prefix();
            self.clear_preview();
            if self.mouse_drag.take().is_some() {
                unsafe {
                    pg_drag_preview(false, Rect::default());
                }
            }
        }
        let switching = self.switching_space();
        if let Some((ok, message)) = SPACE_RESULT.with(|r| r.borrow_mut().take()) {
            self.space_busy = false;
            // Always replan from a fresh snapshot. A pending placement may have
            // been dropped at the start of the transfer, even if the next
            // snapshot has the same topology (including after a failed drag).
            self.reflow_after_space = true;
            self.dirty = true;
            self.space_result = Some(json!({"ok":ok,"message":message}));
            if let Some(desktop) = self.space_shortcut_desktop.take() {
                Self::space_feedback(desktop, ok, &message);
            }
            if !ok {
                self.action_error = Some(message);
            }
        }
        if !trusted && self.preview.is_some() {
            self.clear_preview();
        }
        if !trusted || self.prefix_until.is_some_and(|t| now >= t) {
            self.close_prefix();
        }
        if !self.bindings_initialized
            || now.duration_since(self.last_config) >= Duration::from_millis(450)
        {
            self.last_config = now;
            self.reload_file();
        }
        if self.mouse_drag.as_ref().is_some_and(|d| {
            !trusted
                || self.model.paused
                || (!self.config.drag_swap && !self.config.resize_tiles)
                || now.duration_since(d.started) > Duration::from_secs(30)
        }) {
            self.mouse_drag = None;
            unsafe {
                pg_drag_preview(false, Rect::default());
            }
        }
        let drop_ready = self
            .mouse_drag
            .as_ref()
            .and_then(|d| d.drop)
            .filter(|(_, t)| now >= *t);
        if let Some((point, _)) = drop_ready {
            let drag = self.mouse_drag.take().unwrap().drag;
            self.rescan();
            let before = self.model.checkpoint(&self.config);
            if let Some(adjusted) = self.model.resize_drop(&self.config, &drag, point) {
                if let Some(last_drag) = &mut self.last_drag {
                    last_drag["resized"] = json!(adjusted);
                }
                if adjusted {
                    let action = self.remember(
                        if drag.group_gap() {
                            "Group resize"
                        } else {
                            "Tile resize"
                        },
                        before,
                    );
                    self.resize_verify = Some(ResizeVerify {
                        due: Instant::now() + Duration::from_millis(320),
                        group: drag.group(&self.model),
                        group_gap: drag.group_gap(),
                        action,
                        state: self.model.checkpoint(&self.config).state,
                    });
                }
                self.pending_tile = Some(now);
                self.confirm_auto_tile = false;
            } else {
                let swapped = self.model.swap_drop(&self.config, drag, point);
                if let Some(last_drag) = &mut self.last_drag {
                    last_drag["swapped"] = json!(swapped);
                }
                if swapped {
                    self.remember("Window swap", before);
                    self.pending_tile = Some(now);
                    self.confirm_auto_tile = false;
                }
            }
        } else if trusted
            && !switching
            && !self.space_busy
            && self.mouse_drag.is_none()
            && (self.reflow_after_space
                || now.duration_since(self.last_scan) >= Duration::from_secs(1)
                || self.dirty && now.duration_since(self.last_scan) >= Duration::from_millis(230))
        {
            self.rescan();
        }
        if self.pending_tile.is_some_and(|t| now >= t)
            && trusted
            && !switching
            && !self.space_busy
            && self.mouse_drag.is_none()
        {
            let confirm = std::mem::take(&mut self.confirm_auto_tile);
            self.pending_tile = None;
            if !self.model.paused {
                // A notification can arrive in the middle of a WindowServer/AX transition.
                // Recheck before writing any frames; a new topology restarts the debounce.
                if confirm {
                    self.rescan();
                }
                if self.pending_tile.is_none() && !self.switching_space() {
                    let (tiles, failures) = self.retile();
                    if confirm {
                        self.last_auto_reflow =
                            Some(json!({"tile_count":tiles,"placement_failures":failures}));
                    }
                    if failures > 0 {
                        self.action_error = Some(format!("Could not place {failures} window(s)"));
                    }
                }
            }
        }
        if self.resize_verify.as_ref().is_some_and(|v| now >= v.due) && self.mouse_drag.is_none() {
            let verify = self.resize_verify.take().unwrap();
            if trusted
                && !self.model.paused
                && !self.space_busy
                && self.history.back().is_some_and(|u| u.id == verify.action)
            {
                self.rescan();
                if self.model.checkpoint(&self.config).state == verify.state
                    && if verify.group_gap {
                        self.model
                            .groups_overlap(&self.config, verify.group.display)
                    } else {
                        self.model.group_has_overlap(&self.config, verify.group)
                    }
                    && self.undo_layout(Some(verify.action)).is_ok()
                {
                    self.action_error =
                        Some("Resize reverted: a window could not fit the requested tile".into());
                    if let Some(last_drag) = &mut self.last_drag {
                        last_drag["resize_reverted"] = json!(true);
                    }
                }
            }
        }
        for _ in 0..4 {
            let Ok(req) = self.requests.try_recv() else {
                break;
            };
            let r = self.request(&req.method, req.args);
            let _ = req.reply.send(r);
        }
        self.publish();
    }
    fn space_feedback(desktop: u8, ok: bool, message: &str) {
        let text = if ok {
            format!("Sent window to Desktop {desktop}")
        } else {
            format!("Couldn’t send to Desktop {desktop}: {message}")
        };
        if let Ok(text) = CString::new(text) {
            unsafe { pg_space_feedback(text.as_ptr(), ok) };
        }
    }
    fn switching_space(&self) -> bool {
        Instant::now() < self.space_settles_at || SPACE_CHANGED.with(Cell::get)
    }
    fn rescan(&mut self) {
        if self.space_busy || self.switching_space() {
            return;
        }
        self.last_scan = Instant::now();
        self.dirty = false;
        SAMPLE.with(|s| {
            *s.borrow_mut() = Snapshot::default();
        });
        unsafe {
            pg_scan();
        }
        let snap = SAMPLE.with(|s| std::mem::take(&mut *s.borrow_mut()));
        if self.switching_space() {
            self.dirty = true;
            return;
        }
        if !self.model.paused
            && let Some(id) = self.model.focus_after_close(&snap, &self.config)
        {
            unsafe {
                pg_focus(id);
            }
        }
        self.update_layout_from_scan(snap);
    }
    fn update_layout_from_scan(&mut self, snap: Snapshot) {
        let changed = self.model.update(snap, &self.config);
        if changed && self.picker.is_some() {
            self.close_prefix();
        }
        if std::mem::take(&mut self.reflow_after_space) {
            self.pending_tile = Some(Instant::now());
            self.confirm_auto_tile = true;
        } else if changed {
            self.pending_tile = Some(Instant::now() + Duration::from_millis(170));
            self.confirm_auto_tile = true;
        }
    }
    fn menu_state(&self) -> MenuState {
        if self.model.paused {
            MenuState::Paused
        } else if !self.trusted {
            MenuState::NeedsAccessibility
        } else if self.prefix_until.is_some() {
            MenuState::Prefix
        } else {
            MenuState::Active
        }
    }
    fn publish(&mut self) {
        if self.guide_version != Some(self.config_version) {
            if let Ok(text) = CString::new(crate::guide::content(&self.config).to_string()) {
                unsafe { pg_guide_update(text.as_ptr(), self.config.experimental_space_send) };
            }
            self.guide_version = Some(self.config_version);
        }
        let state = self.menu_state();
        let label = if state == MenuState::Paused {
            "Murmur is paused".to_owned()
        } else if !self.trusted {
            "Grant Accessibility permission".to_owned()
        } else if self.space_busy {
            "Sending window to desktop…".to_owned()
        } else if self.prefix_until.is_some() {
            if self.preview_prefix.is_some() {
                "Layout preview: Return to apply · Esc to cancel".to_owned()
            } else if let Some(entry) = self.picker.as_ref().and_then(Picker::selected) {
                format!(
                    "{}: pick a window · Return last used · Esc cancel",
                    entry.name
                )
            } else if self.picker.as_ref().is_some_and(|p| !p.entries.is_empty()) {
                "Shortcut mode: group letter then window number · Esc cancel".to_owned()
            } else if self.config.experimental_space_send {
                "Shortcut mode: 1–9 send to desktop · m send to display · Esc cancel".to_owned()
            } else {
                "Shortcut mode: m send to display · Esc cancel".to_owned()
            }
        } else if let Some(e) = &self.config_error {
            format!("Config: {}", e.lines().next().unwrap_or("error"))
        } else if let Some(e) = &self.action_error {
            e.clone()
        } else {
            "Murmur is managing this desktop".to_owned()
        };
        if self
            .message
            .as_ref()
            .is_none_or(|(old_state, old_label)| *old_state != state || *old_label != label)
        {
            if let Ok(text) = CString::new(&*label) {
                unsafe {
                    pg_status(text.as_ptr(), state);
                }
            }
            self.message = Some((state, label));
        }
    }
    fn close_prefix(&mut self) {
        if self.preview_prefix.take().is_some() {
            self.draw_preview_hint();
        }
        if self.prefix_until.take().is_some() {
            unsafe {
                pg_prefix_close();
            }
        }
        if self.picker.take().is_some() {
            unsafe {
                pg_picker_clear();
            }
        }
    }
    fn arm_prefix(&mut self, keys: &[Binding], timeout: u64) -> Result<(), String> {
        if keys.is_empty() {
            return Err("No shortcut-mode keys are configured".into());
        }
        let chord_mods = self
            .bindings
            .iter()
            .find(|b| b.id == 9)
            .map_or(0, |b| b.mods);
        if !unsafe { pg_prefix_open(keys.as_ptr(), keys.len(), chord_mods) } {
            self.close_prefix();
            return Err(
                "macOS blocked shortcut-mode keys. Check Accessibility and Input Monitoring."
                    .into(),
            );
        }
        self.prefix_until = Some(Instant::now() + Duration::from_millis(timeout));
        Ok(())
    }
    fn picker_binding(id: u32, key: &str) -> Binding {
        let (key, mods) = config::key(key).expect("known picker key");
        Binding { id, key, mods }
    }
    fn draw_picker(&self) {
        unsafe {
            pg_picker_clear();
        }
        let Some(picker) = &self.picker else {
            return;
        };
        for (i, entry) in picker.entries.iter().enumerate() {
            if picker.selected.is_some_and(|n| n != i) {
                continue;
            }
            let g = &entry.group;
            let mark = |rect: Rect, label: &str, right: bool| {
                if let Ok(label) = CString::new(label) {
                    unsafe {
                        pg_picker_mark(g.group.display, rect, label.as_ptr(), right);
                    }
                }
            };
            mark(g.frame, "", false);
            let page = picker.page();
            let pages = Picker::page_count(entry);
            let page_hint = if picker.selected.is_some() && pages > 1 {
                format!("  {}/{} [ ]", page + 1, pages)
            } else {
                String::new()
            };
            mark(
                g.frame,
                &format!("{}  {}{}", entry.key, entry.name, page_hint),
                false,
            );
            if g.stacked {
                let list = Picker::page_windows(entry, page)
                    .map(|(n, w)| format!("{}{}  {}", entry.key, n, w.title))
                    .collect::<Vec<_>>()
                    .join("\n");
                mark(
                    Rect {
                        y: g.frame.y + 32.,
                        h: (g.frame.h - 32.).max(1.),
                        ..g.frame
                    },
                    &list,
                    true,
                );
            } else {
                for (n, w) in Picker::page_windows(entry, page) {
                    mark(w.rect, &format!("{}{}", entry.key, n), true);
                }
            }
        }
        unsafe {
            pg_picker_show();
        }
    }
    fn picker_action(&mut self, id: u32) -> Result<(), String> {
        if self.prefix_until.is_none_or(|t| Instant::now() >= t) {
            self.close_prefix();
            return Ok(());
        }
        let Some(p) = &mut self.picker else {
            return Ok(());
        };
        if id == picker::CANCEL {
            self.close_prefix();
            return Ok(());
        }
        if (picker::GROUP_KEY..picker::GROUP_KEY + 26).contains(&id) {
            if !p.select((id - picker::GROUP_KEY) as usize) {
                self.close_prefix();
                return Ok(());
            }
        } else if id == picker::PREV || id == picker::NEXT {
            p.advance(id == picker::NEXT);
        } else if let Some(window) = p.window(id) {
            self.close_prefix();
            self.last_shortcut = Some("pick_window");
            return self.command(Command::FocusWindow { window }).map(|_| ());
        }
        let keys: Vec<_> = (1..=9)
            .map(|n| Self::picker_binding(picker::DIGIT + n - 1, &n.to_string()))
            .chain([
                Self::picker_binding(picker::RECENT, "enter"),
                Self::picker_binding(picker::CANCEL, "escape"),
                Self::picker_binding(picker::PREV, "["),
                Self::picker_binding(picker::NEXT, "]"),
            ])
            .collect();
        self.arm_prefix(&keys, self.config.group_picker_timeout_ms)?;
        self.draw_picker();
        Ok(())
    }
    fn open_prefix(&mut self) -> Result<(), String> {
        if self.switching_space() {
            return Err("wait for the desktop switch to finish".into());
        }
        if self.model.paused {
            return Err("Murmur is paused; resume it first".into());
        }
        if !self.trusted {
            return Err("grant Murmur Accessibility permission in System Settings".into());
        }
        if self.prefix_until.is_some() {
            return Ok(());
        }
        let mut keys = bindings(&self.config, true);
        if !self.config.experimental_space_send {
            keys.retain(|b| !(141..=149).contains(&b.id));
        }
        if self.space_busy {
            return Err("wait for the desktop send to finish".into());
        }
        if self.dirty
            && self.mouse_drag.is_none()
            && self.last_scan.elapsed() >= Duration::from_millis(120)
        {
            self.rescan();
        }
        if let Some(id) = self.preview.as_ref().map(|plan| plan.id) {
            let keys = [
                Self::picker_binding(PREVIEW_APPLY, "enter"),
                Self::picker_binding(PREVIEW_CANCEL, "escape"),
            ];
            self.arm_prefix(&keys, self.config.group_picker_timeout_ms)?;
            self.preview_prefix = Some(id);
            self.draw_preview_hint();
            return Ok(());
        }
        let reserved = keys.iter().filter(|b| b.mods == 0).map(|b| b.key).collect();
        let picker = Picker::new(self.model.picker_groups(&self.config), &reserved);
        keys.extend(
            picker.entries.iter().enumerate().map(|(i, e)| {
                Self::picker_binding(picker::GROUP_KEY + i as u32, &e.key.to_string())
            }),
        );
        let timeout = if picker.entries.is_empty() {
            self.config.prefix_timeout_ms
        } else {
            self.config.group_picker_timeout_ms
        };
        self.arm_prefix(&keys, timeout)?;
        if !picker.entries.is_empty() {
            self.picker = Some(picker);
            self.draw_picker();
        }
        Ok(())
    }
    fn install(&mut self, cfg: &Config, paused: bool) -> Result<(), String> {
        self.close_prefix();
        let mut next = bindings(cfg, false);
        if paused {
            next.retain(|binding| binding.id == config::TOGGLE_PAUSE);
        }
        if next == self.bindings {
            return Ok(());
        }
        let old = std::mem::take(&mut self.bindings);
        for &b in &old {
            if !next.contains(&b) {
                unbind(b);
            }
        }
        let mut active = old
            .iter()
            .copied()
            .filter(|b| next.contains(b))
            .collect::<Vec<_>>();
        for &b in &next {
            if active.contains(&b) {
                continue;
            }
            if let Err(e) = bind(b) {
                for &x in &active {
                    if !old.contains(&x) {
                        unbind(x);
                    }
                }
                self.bindings = old
                    .into_iter()
                    .filter(|b| active.contains(b) || bind(*b).is_ok())
                    .collect();
                return Err(e);
            }
            active.push(b);
        }
        self.bindings = next;
        Ok(())
    }
    fn reload_file(&mut self) {
        let first = !self.bindings_initialized;
        let result = read_config(&self.path).and_then(|text| {
            if !first && self.observed.as_ref() == Some(&text) {
                return Ok(false);
            }
            self.observed = Some(text.clone());
            let new = config::parse(&text)?;
            if first {
                self.config = new;
                let mut first_error = None;
                for b in bindings(&self.config, false) {
                    match bind(b) {
                        Ok(()) => self.bindings.push(b),
                        Err(e) => {
                            first_error.get_or_insert(e);
                        }
                    }
                }
                self.bindings_initialized = true;
                if let Some(e) = first_error {
                    return Err(e);
                }
            } else {
                self.install(&new, self.model.paused)?;
                self.config = new;
            }
            Ok(true)
        });
        match result {
            Ok(true) => {
                self.config_error = None;
                self.config_version += 1;
            }
            Ok(false) => {}
            Err(e) => {
                if first && !self.bindings_initialized {
                    for b in bindings(&self.config, false) {
                        if bind(b).is_ok() {
                            self.bindings.push(b);
                        }
                    }
                    self.bindings_initialized = true;
                }
                if self.config_error.as_ref() != Some(&e) {
                    eprintln!("Murmur config: {e}");
                }
                self.config_error = Some(e);
            }
        }
    }
    fn prefix_hint(&self) -> String {
        self.config
            .shortcuts
            .get("prefix")
            .and_then(|s| crate::guide::chord(s))
            .unwrap_or_else(|| "Enter Shortcut Mode".into())
    }
    fn grouping_feedback(display: u32, text: &str, preview: bool, ok: bool) {
        if let Ok(text) = CString::new(text) {
            unsafe { pg_grouping_feedback(text.as_ptr(), display, preview, ok) };
        }
    }
    fn draw_preview_hint(&self) {
        let Some(plan) = &self.preview else { return };
        let prefix = self.prefix_hint();
        let hint = if self.preview_prefix.is_some() {
            "Return Apply · Esc Cancel".to_owned()
        } else {
            format!("{prefix} → Return Apply · {prefix} → Esc Cancel")
        };
        let display = plan.marks.first().map_or(0, |mark| mark.display);
        let text = format!(
            "Layout preview · {} windows → {} groups · {hint}",
            plan.assigned,
            plan.marks.len()
        );
        Self::grouping_feedback(display, &text, true, true);
    }
    fn clear_preview(&mut self) {
        if self.preview.take().is_some() {
            if self.preview_prefix.is_some() {
                self.close_prefix();
            }
            unsafe {
                pg_picker_clear();
                pg_grouping_feedback_hide();
            }
        }
    }
    fn token(&mut self) -> u64 {
        self.next_token += 1;
        self.next_token
    }
    fn remember(&mut self, label: &'static str, before: Checkpoint) -> u64 {
        self.clear_preview();
        unsafe { pg_grouping_feedback_hide() };
        if self.history.len() >= 32 {
            self.history.pop_front();
        }
        let id = self.token();
        self.history.push_back(Undo { id, label, before });
        id
    }
    fn layout_ready(&self) -> Result<(), String> {
        if self.switching_space() {
            return Err("wait for the desktop switch to finish".into());
        }
        if !self.trusted {
            return Err("grant Murmur Accessibility permission first".into());
        }
        if self.model.paused {
            return Err("resume Murmur first".into());
        }
        if self.space_busy || self.mouse_drag.is_some() {
            return Err("finish moving windows first".into());
        }
        Ok(())
    }
    fn preview_grouping(&mut self, changes: Vec<GroupChange>) -> Result<Value, String> {
        self.layout_ready()?;
        let before = self.model.checkpoint(&self.config);
        let (planned, marks, assigned) = self.model.draft_grouping(&self.config, &changes)?;
        let unchanged = before.state.slots.len().saturating_sub(assigned);
        let summary = format!(
            "Assign {assigned} window(s) to {} group(s). {unchanged} unlisted window(s) keep their membership but may retile.",
            changes.len()
        );
        self.clear_preview();
        self.close_prefix();
        let id = self.token();
        for mark in &marks {
            let label = format!("{}  ·  {}", mark.label, mark.windows);
            if let Ok(text) = CString::new(label) {
                unsafe {
                    pg_picker_mark(mark.display, mark.frame, std::ptr::null(), false);
                    pg_picker_mark(mark.display, mark.frame, text.as_ptr(), false);
                }
            }
        }
        unsafe {
            pg_picker_show();
        }
        let result = json!({"plan_id":id,"summary":summary,"groups":marks,"assigned_windows":assigned,"applied":false});
        self.preview = Some(Preview {
            id,
            current: before.state,
            planned,
            config_version: self.config_version,
            marks,
            summary,
            assigned,
        });
        self.draw_preview_hint();
        Ok(result)
    }
    fn apply_grouping(&mut self, id: u64) -> Result<Value, String> {
        self.layout_ready()?;
        if self.preview.as_ref().is_none_or(|p| p.id != id) {
            return Err("no matching grouping preview".into());
        }
        self.rescan();
        let before = self.model.checkpoint(&self.config);
        let stale = self
            .preview
            .as_ref()
            .is_none_or(|p| p.current != before.state || p.config_version != self.config_version);
        if stale {
            self.clear_preview();
            return Err("Layout changed; request a fresh preview".into());
        }
        let plan = self.preview.take().unwrap();
        let display = plan.marks.first().map_or(0, |mark| mark.display);
        unsafe { pg_picker_clear() };
        self.close_prefix();
        self.model.restore_checkpoint(&self.config, &plan.planned);
        self.pending_tile = None;
        let (tiles, failures) = self.retile();
        self.dirty = true;
        let undo_id = self.remember("Grouping plan", before);
        let message = if failures == 0 {
            "Layout applied".to_owned()
        } else {
            format!("Layout applied · {failures} placement failure(s)")
        };
        let undo = self
            .config
            .prefix_keys
            .get("undo_layout")
            .and_then(|s| crate::guide::chord(s))
            .map(|key| format!("{} → {key} to undo", self.prefix_hint()))
            .unwrap_or_else(|| "Undo Layout Change in the menu".into());
        Self::grouping_feedback(
            display,
            &format!("{message} · {undo}"),
            false,
            failures == 0,
        );
        Ok(
            json!({"applied":true,"assigned_windows":plan.assigned,"undo_id":undo_id,"tile_count":tiles,"placement_failures":failures}),
        )
    }
    fn cancel_grouping(&mut self, id: u64) -> Result<Value, String> {
        if self.preview.as_ref().is_none_or(|p| p.id != id) {
            return Err("no matching grouping preview".into());
        }
        self.clear_preview();
        Ok(json!({"cancelled":true,"plan_id":id}))
    }
    fn undo_layout(&mut self, expected: Option<u64>) -> Result<Value, String> {
        self.layout_ready()?;
        self.rescan();
        let item = self.history.back().ok_or("no layout change to undo")?;
        if expected.is_some_and(|id| id != item.id) {
            return Err("that change is no longer the most recent undo item".into());
        }
        let id = item.id;
        let label = item.label;
        let count = item.before.state.slots.len();
        let (skipped, floats) = self.model.restore_checkpoint(&self.config, &item.before);
        if skipped == count {
            return Err("none of those windows are visible on their original displays; switch back and retry".into());
        }
        self.history.pop_back();
        self.clear_preview();
        unsafe { pg_grouping_feedback_hide() };
        self.close_prefix();
        self.pending_tile = None;
        let (tiles, mut failures) = self.retile();
        failures += floats
            .into_iter()
            .filter(|(id, rect)| !unsafe { pg_place(*id, *rect) })
            .count();
        self.dirty = true;
        Ok(
            json!({"undone":label,"undo_id":id,"skipped_windows":skipped,"tile_count":tiles,"placement_failures":failures}),
        )
    }
    fn retile(&self) -> (usize, usize) {
        self.retile_on(None)
    }
    fn retile_on(&self, display: Option<u32>) -> (usize, usize) {
        let mut frames = self.model.frames(&self.config);
        if let Some(display) = display {
            frames.retain(|id, _| self.model.snap.windows[id].screen == display);
        }
        let failures = frames
            .iter()
            .filter(|(id, r)| !unsafe { pg_place(**id, **r) })
            .count();
        (frames.len(), failures)
    }
    fn command(&mut self, command: Command) -> Result<Value, String> {
        if self.space_busy || self.switching_space() {
            return Err("wait for the desktop move or switch to finish".into());
        }
        if let Command::SetPaused { paused } = &command {
            if *paused == self.model.paused {
                return Ok(json!({"paused":paused}));
            }
            self.install(&self.config.clone(), *paused)?;
            self.pending_tile = None;
            if !*paused && self.trusted {
                self.rescan();
            }
        } else {
            if self.model.paused {
                return Err("Murmur is paused; resume it first".into());
            }
            if !self.trusted {
                return Err("grant Murmur Accessibility permission in System Settings".into());
            }
            if matches!(&command, Command::ResetGroups { .. }) && self.mouse_drag.is_some() {
                return Err("finish dragging before resetting groups".into());
            }
            if matches!(
                &command,
                Command::ToggleFloat { window: None } | Command::ResetGroups { .. }
            ) || self.dirty && self.last_scan.elapsed() >= Duration::from_millis(120)
            {
                self.rescan();
            }
        }
        let history = match &command {
            Command::MoveWindow { .. }
            | Command::SendToGroup { .. }
            | Command::SendToGroupId { .. }
            | Command::NewGroup { .. } => Some("Group rearrangement"),
            Command::SetLayout { .. }
            | Command::CycleLayout { .. }
            | Command::ToggleStack { .. } => Some("Layout change"),
            Command::ToggleFloat { .. } => Some("Floating change"),
            Command::NameGroup { .. } => Some("Group naming"),
            Command::ResetGroups { .. } => Some("Reset groups"),
            _ => None,
        }
        .map(|label| (label, self.model.checkpoint(&self.config)));
        let effect = self.model.command(&self.config, command)?;
        let result = match effect {
            Effect::None => Ok(json!({"changed_frames":false,"paused":self.model.paused})),
            Effect::Focus(id) => {
                if unsafe { pg_focus(id) } {
                    self.dirty = true;
                    Ok(json!({"focused":id}))
                } else {
                    Err(format!("macOS refused to raise window {id}"))
                }
            }
            Effect::FloatChanged {
                id,
                floating,
                previous_group,
                refocus,
            } => {
                self.pending_tile = None;
                self.mouse_drag = None;
                unsafe {
                    pg_drag_preview(false, Rect::default());
                }
                let mut frames = self.model.frames(&self.config);
                if !floating
                    && !frames
                        .remove(&id)
                        .is_some_and(|frame| unsafe { pg_place(id, frame) })
                {
                    self.model.restore_float_state(id, true, previous_group);
                    if let Some(w) = self.model.snap.windows.get(&id) {
                        unsafe {
                            pg_place(id, w.rect);
                        }
                    }
                    self.dirty = true;
                    self.last_float_toggle = Some(json!({"window":id,"floating":true,"ok":false}));
                    return Err(format!(
                        "macOS would not place window {id} back in its tile; it remains floating"
                    ));
                }
                let failures = frames
                    .iter()
                    .filter(|(id, rect)| !unsafe { pg_place(**id, **rect) })
                    .count();
                if refocus {
                    unsafe {
                        pg_focus(id);
                    }
                }
                self.dirty = true;
                if failures > 0 {
                    self.action_error = Some(format!("Could not place {failures} other window(s)"));
                }
                let result = json!({"window":id,"floating":floating,"ok":true,"tile_count":frames.len() + usize::from(!floating),"placement_failures":failures});
                self.last_float_toggle = Some(result.clone());
                Ok(result)
            }
            Effect::MoveToSpace {
                id,
                desktop,
                display,
            } => {
                if self.mouse_drag.is_some() {
                    return Err("finish dragging before sending a window to another desktop".into());
                }
                let error = unsafe { pg_space_start(id, u32::from(desktop), display) };
                if !error.is_null() {
                    let error = unsafe { CStr::from_ptr(error) }
                        .to_string_lossy()
                        .into_owned();
                    self.space_result = Some(
                        json!({"ok":false,"phase":"preflight","window":id,"desktop":desktop,"message":error}),
                    );
                    return Err(error);
                }
                self.pending_tile = None;
                self.resize_verify = None;
                self.space_busy = true;
                self.space_result = None;
                Ok(json!({"queued":true,"desktop":desktop,"window":id,"experimental":true}))
            }
            Effect::MoveToDisplay { id, display, frame } => {
                if !unsafe { pg_place(id, frame) } {
                    return Err(format!(
                        "macOS refused to place window {id} on display {display}"
                    ));
                }
                self.pending_tile = None;
                self.dirty = true;
                Ok(
                    json!({"placement_requested":true,"window":id,"target_display":display,"destination":"visible_space"}),
                )
            }
            Effect::RetileDisplay(display) => {
                let (n, failures) = self.retile_on(Some(display));
                self.dirty = true;
                if failures > 0 {
                    self.action_error = Some(format!("Could not place {failures} window(s)"));
                }
                Ok(json!({"tile_count":n,"placement_failures":failures,"display":display}))
            }
            Effect::Retile if !self.trusted => {
                Ok(json!({"paused":self.model.paused,"changed_frames":false}))
            }
            Effect::Retile => {
                self.pending_tile = None;
                let (n, failures) = self.retile();
                if failures > 0 {
                    self.action_error = Some(format!("Could not place {failures} window(s)"));
                }
                Ok(json!({"tile_count":n,"placement_failures":failures,"paused":self.model.paused}))
            }
        };
        if result.is_ok()
            && let Some((label, before)) = history
            && before.state != self.model.checkpoint(&self.config).state
        {
            self.remember(label, before);
        }
        result
    }
    fn save_config(&mut self, text: String, expected: Option<&str>) -> Result<Value, String> {
        if text.len() > 64 * 1024 {
            return Err("config exceeds 64 KiB".into());
        }
        if let Some(expected) = expected
            && read_config(&self.path)? != expected
        {
            return Err("config changed on disk; read it again before writing".into());
        }
        let next = config::parse(&text)?;
        self.install(&next, self.model.paused)?;
        if let Err(e) = config::atomic_write(&self.path, &text) {
            let prior = self.config.clone();
            if let Err(e) = self.install(&prior, self.model.paused) {
                self.config_error = Some(e);
            }
            return Err(format!("could not save config: {e}"));
        }
        self.config = next;
        self.config_version += 1;
        self.config_error = None;
        self.observed = Some(text);
        Ok(json!({"saved":true,"reloaded":true,"retiled":false,"path":self.path}))
    }
    fn request(&mut self, method: &str, args: Value) -> Result<Value, String> {
        #[derive(Default, Deserialize)]
        #[serde(default, deny_unknown_fields)]
        struct Status {
            include_titles: bool,
        }
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Write {
            toml: String,
            expected_toml: Option<String>,
        }
        #[derive(Default, Deserialize)]
        #[serde(default, deny_unknown_fields)]
        struct Gaps {
            gap: Option<f64>,
            outer_gap: Option<f64>,
            retile: bool,
        }
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Draft {
            groups: Vec<GroupChange>,
        }
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct PlanId {
            plan_id: u64,
        }
        #[derive(Default, Deserialize)]
        #[serde(default, deny_unknown_fields)]
        struct UndoArgs {
            undo_id: Option<u64>,
        }
        match method {
            "preview_grouping" => {
                let input: Draft = serde_json::from_value(args).map_err(|e| e.to_string())?;
                self.preview_grouping(input.groups)
            }
            "apply_grouping" | "cancel_grouping" => {
                let input: PlanId = serde_json::from_value(args).map_err(|e| e.to_string())?;
                if method == "apply_grouping" {
                    self.apply_grouping(input.plan_id)
                } else {
                    self.cancel_grouping(input.plan_id)
                }
            }
            "undo_layout" => {
                let input: UndoArgs =
                    serde_json::from_value(if args.is_null() { json!({}) } else { args })
                        .map_err(|e| e.to_string())?;
                self.undo_layout(input.undo_id)
            }
            "status" => {
                let args: Status =
                    serde_json::from_value(if args.is_null() { json!({}) } else { args })
                        .map_err(|e| e.to_string())?;
                let mut status = if self.trusted {
                    self.model.status(&self.config, args.include_titles)
                } else {
                    Model::default().status(&self.config, false)
                };
                status["paused"] = json!(self.model.paused);
                status["menu_state"] = json!(self.menu_state());
                status["prefix_active"] = json!(self.prefix_until.is_some());
                status["picker_group"] = json!(
                    self.picker
                        .as_ref()
                        .and_then(Picker::selected)
                        .map(|g| g.group.group)
                );
                status["last_shortcut"] = json!(self.last_shortcut);
                status["last_float_toggle"] = json!(self.last_float_toggle);
                status["last_drag"] = json!(self.last_drag);
                status["last_auto_reflow"] = json!(self.last_auto_reflow);
                status["grouping_preview"] = json!(
                    self.preview
                        .as_ref()
                        .map(|p| json!({"plan_id":p.id,"summary":p.summary,"groups":p.marks}))
                );
                status["undo"] = json!(
                    self.history
                        .back()
                        .map(|u| json!({"undo_id":u.id,"action":u.label}))
                );
                status["action_error"] = json!(self.action_error);
                status["accessibility"] = json!(self.trusted);
                status["native_space_transfer"] = json!(self.config.experimental_space_send);
                status["space_transfer_in_progress"] = json!(self.space_busy);
                status["desktop_switch_in_progress"] = json!(self.switching_space());
                status["last_space_transfer"] = json!(self.space_result);
                status["config_path"] = json!(self.path);
                status["config_error"] = json!(self.config_error);
                Ok(status)
            }
            "command" => {
                let command = serde_json::from_value(args).map_err(|e| e.to_string())?;
                self.action_error = None;
                self.command(command)
            }
            "config_read" => Ok(
                json!({"path":self.path,"toml":read_config(&self.path)?,"reload_error":self.config_error}),
            ),
            "config_write" => {
                let args: Write = serde_json::from_value(args).map_err(|e| e.to_string())?;
                self.save_config(args.toml, args.expected_toml.as_deref())
            }
            "set_gaps" => {
                let args: Gaps = serde_json::from_value(args).map_err(|e| e.to_string())?;
                let before = read_config(&self.path)?;
                let after = config::patch_gaps(&before, args.gap, args.outer_gap)?;
                let mut result = self.save_config(after, Some(&before))?;
                result["gap"] = json!(self.config.gap);
                result["outer_gap"] = json!(self.config.outer_gap);
                if args.retile {
                    match self.command(Command::Retile) {
                        Ok(report) => {
                            result["retiled"] = json!(true);
                            result["placement"] = report;
                        }
                        Err(error) => result["retile_error"] = json!(error),
                    }
                }
                Ok(result)
            }
            _ => Err(format!("unknown method {method}")),
        }
    }
    fn mouse(&mut self, phase: u32, point: Point) {
        if self.space_busy || self.switching_space() {
            return;
        }
        if phase == 0 {
            if self.picker.is_some() {
                self.close_prefix();
            }
            if self.mouse_drag.as_ref().is_some_and(|d| d.drop.is_some()) {
                return;
            }
            self.mouse_drag = if self.trusted
                && !self.model.paused
                && (self.config.drag_swap || self.config.resize_tiles)
                && self.model.might_drag_tile(&self.config, point)
            {
                let mut covered = false;
                let mut grabbed = unsafe { pg_drag_hit_at(point.0, point.1, &mut covered) };
                let drag = if grabbed == 0 && !covered {
                    self.model
                        .gap_drag(&self.config, point)
                        .and_then(|(drag, (x, y))| {
                            grabbed = unsafe { pg_drag_hit_at(x, y, &mut covered) };
                            drag.matches_source(&self.model, &self.config, grabbed)
                                .then_some(drag)
                        })
                } else {
                    self.model.begin_drag(&self.config, grabbed, point)
                };
                self.last_drag = Some(
                    json!({"source":(grabbed!=0).then_some(grabbed), "floating":self.model.is_floating(grabbed), "accepted":drag.is_some()}),
                );
                drag.map(|drag| MouseDrag {
                    drag,
                    started: Instant::now(),
                    drop: None,
                    preview: None,
                })
            } else {
                None
            };
        } else if let Some(d) = &mut self.mouse_drag
            && d.drop.is_none()
        {
            let preview = if phase == 1 {
                d.drag.preview(point)
            } else {
                None
            };
            if preview != d.preview {
                d.preview = preview;
                unsafe {
                    pg_drag_preview(preview.is_some(), preview.unwrap_or_default());
                }
            }
            if phase == 2 {
                d.drop = Some((point, Instant::now() + Duration::from_millis(160)));
            }
        }
    }
    fn armed_preview(&self) -> Option<u64> {
        let plan = self.preview.as_ref()?;
        (self
            .prefix_until
            .is_some_and(|until| Instant::now() < until)
            && self.preview_prefix == Some(plan.id))
        .then_some(plan.id)
    }
    fn preview_action(&mut self, action: u32) -> Result<(), String> {
        let Some(id) = self.armed_preview() else {
            self.close_prefix();
            return Ok(());
        };
        let display = self
            .preview
            .as_ref()
            .and_then(|plan| plan.marks.first())
            .map_or(0, |mark| mark.display);
        self.last_shortcut = Some(if action == PREVIEW_APPLY {
            "apply_grouping"
        } else {
            "cancel_grouping"
        });
        let result = if action == PREVIEW_APPLY {
            self.apply_grouping(id)
        } else {
            self.cancel_grouping(id)
        };
        self.close_prefix();
        if let Err(error) = &result
            && self.preview.is_none()
        {
            Self::grouping_feedback(display, error, false, false);
        }
        result.map(|_| ())
    }
    fn action(&mut self, mut id: u32) -> Result<(), String> {
        if matches!(id, PREVIEW_APPLY | PREVIEW_CANCEL) {
            return self.preview_action(id);
        }
        if (picker::GROUP_KEY..=picker::NEXT).contains(&id) {
            return self.picker_action(id);
        }
        let actions = if (100..256).contains(&id) {
            config::PREFIX
        } else {
            config::ACTIONS
        };
        if let Some((name, _)) = actions.iter().find(|(_, action)| *action == id % 100) {
            self.last_shortcut = Some(name);
        }
        if (100..256).contains(&id) {
            if self.prefix_until.is_none_or(|t| Instant::now() >= t) {
                self.close_prefix();
                return Ok(());
            }
            self.close_prefix();
            id -= 100;
        } else if id != 9 {
            self.close_prefix();
        }
        let dir = |i| {
            [
                Direction::Left,
                Direction::Down,
                Direction::Up,
                Direction::Right,
            ][i as usize]
        };
        let command = match id {
            1..=4 => Command::FocusDirection {
                direction: dir(id - 1),
                window: None,
            },
            5..=8 => Command::MoveWindow {
                direction: dir(id - 5),
                window: None,
            },
            9 => return self.open_prefix(),
            10 => Command::Retile,
            11 => Command::ToggleFloat { window: None },
            12 => Command::CycleLayout { window: None },
            13 => Command::NewGroup { window: None },
            15 => Command::ToggleStack { window: None },
            41..=49 => {
                let desktop = (id - 40) as u8;
                let result = self.command(Command::SendToSpace {
                    desktop,
                    window: None,
                });
                match &result {
                    Ok(_) => self.space_shortcut_desktop = Some(desktop),
                    Err(message) => Self::space_feedback(desktop, false, message),
                }
                return result.map(|_| ());
            }
            14 => Command::SendToDisplay {
                window: None,
                display: None,
                target: None,
            },
            21..=24 => Command::SendToGroup {
                direction: dir(id - 21),
                window: None,
            },
            config::TOGGLE_PAUSE => Command::SetPaused {
                paused: !self.model.paused,
            },
            35 => return self.undo_layout(None).map(|_| ()),
            36 => Command::ResetGroups { display: None },
            34 => {
                if !self.trusted {
                    return Err("grant Murmur Accessibility permission first".into());
                }
                let group = self.model.focused_group(&self.config)?;
                let label = self
                    .model
                    .picker_groups(&self.config)
                    .into_iter()
                    .find(|g| g.group == group)
                    .and_then(|g| g.label);
                let title = CString::new(label.as_ref().map_or("", |l| l.name.as_str()))
                    .unwrap_or_default();
                let key = CString::new(label.map_or_else(String::new, |l| l.key.to_string()))
                    .unwrap_or_default();
                unsafe {
                    pg_name_group_dialog(group.display, group.id, title.as_ptr(), key.as_ptr());
                }
                return Ok(());
            }
            31 => {
                let status = std::process::Command::new("/usr/bin/open")
                    .arg("-t")
                    .arg(&self.path)
                    .spawn()
                    .map_err(|e| e.to_string())?;
                // Reap the open helper without blocking AppKit's event loop.
                std::thread::spawn(move || {
                    let _ = { status }.wait();
                });
                return Ok(());
            }
            _ => return Ok(()),
        };
        self.command(command).map(|_| ())
    }
}

#[unsafe(no_mangle)]
extern "C" fn pg_group_named(display: u32, id: u64, name: *const c_char, key: *const c_char) {
    let text = |ptr: *const c_char| {
        if ptr.is_null() {
            String::new()
        } else {
            unsafe { CStr::from_ptr(ptr) }
                .to_string_lossy()
                .into_owned()
        }
    };
    APP.with(|state| {
        if let Ok(mut app) = state.try_borrow_mut()
            && let Some(app) = app.as_mut()
        {
            app.action_error = app
                .command(Command::NameGroup {
                    name: text(name),
                    key: Some(text(key)),
                    group: Some(Group { display, id }),
                    window: None,
                })
                .err();
            app.publish();
        }
    });
}
#[unsafe(no_mangle)]
extern "C" fn pg_space_changed() {
    SPACE_CHANGED.with(|changed| changed.set(true));
}

#[unsafe(no_mangle)]
extern "C" fn pg_space_finished(ok: bool, message: *const c_char) {
    let text = unsafe { CStr::from_ptr(message) }
        .to_string_lossy()
        .into_owned();
    SPACE_RESULT.with(|r| *r.borrow_mut() = Some((ok, text)));
}

#[unsafe(no_mangle)]
extern "C" fn pg_tick(dirty: bool, trusted: bool) {
    APP.with(|state| {
        if let Ok(mut app) = state.try_borrow_mut()
            && let Some(app) = app.as_mut()
        {
            app.tick(dirty, trusted);
        }
    });
}
#[unsafe(no_mangle)]
extern "C" fn pg_mouse(phase: u32, x: f64, y: f64) {
    APP.with(|state| {
        if let Ok(mut app) = state.try_borrow_mut()
            && let Some(app) = app.as_mut()
        {
            app.mouse(phase, (x, y));
        }
    });
}
#[unsafe(no_mangle)]
extern "C" fn pg_action(id: u32) {
    APP.with(|state| {
        if let Ok(mut app) = state.try_borrow_mut()
            && let Some(app) = app.as_mut()
        {
            app.action_error = None;
            if let Err(e) = app.action(id) {
                app.action_error = Some(e);
            }
            app.publish();
        }
    });
}
#[unsafe(no_mangle)]
extern "C" fn pg_screen(screen: u32, rect: Rect, name: *const c_char) {
    SAMPLE.with(|s| {
        let mut snapshot = s.borrow_mut();
        snapshot.screens.insert(screen, rect);
        snapshot.screen_names.insert(
            screen,
            unsafe { CStr::from_ptr(name) }
                .to_string_lossy()
                .into_owned(),
        );
    });
}
#[unsafe(no_mangle)]
extern "C" fn pg_closed(id: u64) {
    SAMPLE.with(|s| {
        let mut snap = s.borrow_mut();
        snap.windows.remove(&id);
        snap.closed.insert(id);
    });
}
#[unsafe(no_mangle)]
extern "C" fn pg_window(
    id: u64,
    screen: u32,
    rect: Rect,
    bundle: *const c_char,
    title: *const c_char,
    visible: bool,
    focused: bool,
    eligible: bool,
) {
    let copy = |p| unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned();
    SAMPLE.with(|s| {
        s.borrow_mut().windows.insert(
            id,
            Window {
                id,
                screen,
                rect,
                bundle: copy(bundle),
                title: copy(title),
                visible,
                focused,
                eligible,
            },
        );
    });
}

pub fn run() -> Result<(), String> {
    let requests = ipc::start().map_err(|e| e.to_string())?;
    APP.with(|state| {
        *state.borrow_mut() = Some(App::new(config::config_path(), requests));
    });
    unsafe {
        pg_run();
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grouping_shortcuts_require_a_live_prefix_for_the_matching_plan() {
        let (_, requests) = std::sync::mpsc::channel();
        let config = tempfile::NamedTempFile::new().unwrap();
        let mut app = App::new(config.path().to_path_buf(), requests);
        app.preview = Some(Preview {
            id: 2,
            current: app.model.checkpoint(&app.config).state,
            planned: app.model.checkpoint(&app.config),
            config_version: 0,
            marks: Vec::new(),
            summary: String::new(),
            assigned: 0,
        });
        for (token, until) in [
            (None, None),
            (Some(2), Some(Instant::now() - Duration::from_secs(1))),
            (Some(1), Some(Instant::now() + Duration::from_secs(1))),
        ] {
            app.preview_prefix = token;
            app.prefix_until = until;
            // Avoid drawing a real HUD in the unit test when disarming.
            assert_eq!(app.armed_preview(), None);
        }
        app.preview_prefix = Some(2);
        app.prefix_until = Some(Instant::now() + Duration::from_secs(1));
        assert_eq!(app.armed_preview(), Some(2));
    }

    #[test]
    fn desktop_reflow_requeues_canceled_placement_even_if_topology_is_unchanged() {
        let (_, requests) = std::sync::mpsc::channel();
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml");
        let mut app = App::new(path, requests);
        let snapshot = || Snapshot {
            screens: [(1, Rect::default())].into(),
            ..Snapshot::default()
        };
        app.update_layout_from_scan(snapshot());
        assert!(app.pending_tile.take().is_some());
        app.update_layout_from_scan(snapshot());
        assert!(app.pending_tile.is_none());

        app.reflow_after_space = true;
        app.update_layout_from_scan(snapshot());
        assert!(app.pending_tile.is_some_and(|due| due <= Instant::now()));
        assert!(!app.reflow_after_space);
        assert!(app.confirm_auto_tile);
    }

    #[test]
    fn automatic_reflow_waits_for_a_stable_scan() {
        let (_, requests) = std::sync::mpsc::channel();
        let config = tempfile::NamedTempFile::new().unwrap();
        let mut app = App::new(config.path().to_path_buf(), requests);
        let scan = |w| Snapshot {
            screens: [(
                1,
                Rect {
                    w,
                    h: 800.,
                    ..Rect::default()
                },
            )]
            .into(),
            ..Snapshot::default()
        };
        app.update_layout_from_scan(scan(1000.));
        assert!(app.confirm_auto_tile);
        app.pending_tile = None;
        app.update_layout_from_scan(scan(800.));
        assert!(app.pending_tile.is_some_and(|due| due > Instant::now()));
        app.pending_tile = None;
        app.update_layout_from_scan(scan(800.));
        assert!(app.pending_tile.is_none());
    }
}
