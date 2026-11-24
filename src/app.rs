use crate::{
    config::{self, Config},
    ipc::{self, Request},
    layout::{Direction, Rect},
    model::{Command, Drag, Effect, Model, Point, Snapshot, Window},
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    cell::RefCell,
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
    fn pg_prefix_open(bindings: *const Binding, count: usize, chord_mods: u32) -> bool;
    fn pg_prefix_close();
    fn pg_drag_preview(visible: bool, rect: Rect);
}

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
    static SAMPLE: RefCell<Snapshot> = RefCell::new(Snapshot::default());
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

struct MouseDrag {
    drag: Drag,
    started: Instant,
    drop: Option<(Point, Instant)>,
    preview: Option<Rect>,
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
    last_shortcut: Option<&'static str>,
    mouse_drag: Option<MouseDrag>,
    trusted: bool,
    last_scan: Instant,
    last_config: Instant,
    pending_tile: Option<Instant>,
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
            last_shortcut: None,
            mouse_drag: None,
            trusted: false,
            last_scan: now,
            last_config: now,
            pending_tile: None,
            dirty: true,
            message: None,
        }
    }
    fn tick(&mut self, dirty: bool, trusted: bool) {
        let now = Instant::now();
        self.dirty |= dirty || self.trusted != trusted;
        self.trusted = trusted;
        if self.prefix_until.is_some_and(|t| now >= t) {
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
                || !self.config.drag_swap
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
            if self.model.swap_drop(&self.config, drag, point) {
                self.pending_tile = Some(now);
            }
        } else if trusted
            && self.mouse_drag.is_none()
            && (now.duration_since(self.last_scan) >= Duration::from_secs(1)
                || self.dirty && now.duration_since(self.last_scan) >= Duration::from_millis(230))
        {
            self.rescan();
        }
        if self.pending_tile.is_some_and(|t| now >= t) && trusted && self.mouse_drag.is_none() {
            self.pending_tile = None;
            if !self.model.paused {
                let (_, failures) = self.retile();
                if failures > 0 {
                    self.action_error = Some(format!("Could not place {failures} window(s)"));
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
    fn rescan(&mut self) {
        self.last_scan = Instant::now();
        self.dirty = false;
        SAMPLE.with(|s| {
            *s.borrow_mut() = Snapshot::default();
        });
        unsafe {
            pg_scan();
        }
        let snap = SAMPLE.with(|s| std::mem::take(&mut *s.borrow_mut()));
        if !self.model.paused
            && let Some(id) = self.model.focus_after_close(&snap, &self.config)
        {
            unsafe {
                pg_focus(id);
            }
        }
        if self.model.update(snap, &self.config) {
            self.pending_tile = Some(Instant::now() + Duration::from_millis(170));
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
        let state = self.menu_state();
        let label = if state == MenuState::Paused {
            "Murmur is paused".to_owned()
        } else if !self.trusted {
            "Grant Accessibility permission".to_owned()
        } else if self.prefix_until.is_some() {
            "Shortcut mode: f float · m send to display · Esc cancel".to_owned()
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
        if self.prefix_until.take().is_some() {
            unsafe {
                pg_prefix_close();
            }
        }
    }
    fn open_prefix(&mut self) -> Result<(), String> {
        if self.model.paused {
            return Err("Murmur is paused; resume it first".into());
        }
        if !self.trusted {
            return Err("grant Murmur Accessibility permission in System Settings".into());
        }
        if self.prefix_until.is_some() {
            return Ok(());
        }
        let keys = bindings(&self.config, true);
        if keys.is_empty() {
            return Err("No shortcut-mode keys are configured".into());
        }
        let chord_mods = self
            .bindings
            .iter()
            .find(|b| b.id == 9)
            .map_or(0, |b| b.mods);
        if !unsafe { pg_prefix_open(keys.as_ptr(), keys.len(), chord_mods) } {
            return Err("macOS blocked shortcut-mode keys. Try the direct shortcut or check Accessibility and Input Monitoring.".into());
        }
        self.prefix_until =
            Some(Instant::now() + Duration::from_millis(self.config.prefix_timeout_ms));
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
            Ok(true) => self.config_error = None,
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
    fn retile(&self) -> (usize, usize) {
        let frames = self.model.frames(&self.config);
        let failures = frames
            .iter()
            .filter(|(id, r)| !unsafe { pg_place(**id, **r) })
            .count();
        (frames.len(), failures)
    }
    fn command(&mut self, command: Command) -> Result<Value, String> {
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
            if self.dirty && self.last_scan.elapsed() >= Duration::from_millis(120) {
                self.rescan();
            }
        }
        let effect = self.model.command(&self.config, command)?;
        match effect {
            Effect::None => Ok(json!({"changed_frames":false,"paused":self.model.paused})),
            Effect::Focus(id) => {
                if unsafe { pg_focus(id) } {
                    self.dirty = true;
                    Ok(json!({"focused":id}))
                } else {
                    Err(format!("macOS refused to raise window {id}"))
                }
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
        }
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
        match method {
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
                status["last_shortcut"] = json!(self.last_shortcut);
                status["action_error"] = json!(self.action_error);
                status["accessibility"] = json!(self.trusted);
                status["native_space_transfer"] = json!(false);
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
        if phase == 0 {
            if self.mouse_drag.as_ref().is_some_and(|d| d.drop.is_some()) {
                return;
            }
            self.mouse_drag = if self.trusted && !self.model.paused && self.config.drag_swap {
                self.model
                    .begin_drag(&self.config, point)
                    .map(|drag| MouseDrag {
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
    fn action(&mut self, mut id: u32) -> Result<(), String> {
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
