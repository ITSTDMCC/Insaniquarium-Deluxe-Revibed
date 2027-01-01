//! The Bevy side: window, timing, input, screen upload, sound playback, file loading.
//!
//! This replaces the parts of `SexyAppBase` that talk to Windows and DirectX (window
//! creation, the message pump, DirectDraw presentation, DirectSound). Game state lives in
//! the [`G`] resource and is only touched from these systems, on Bevy's main schedule.
//!
//! Timing: the framework runs logic in fixed `mFrameTime` steps of 10 ms (100 updates per
//! second) and redraws dirty widgets after updating; [`run_app`] does the same with Bevy's
//! frame time as the clock.

pub mod audio;
pub mod choices;
pub mod cursor;
pub mod debug;
pub mod music;
pub mod openmpt;
pub mod perf;
pub mod screen_upload;
pub mod soft_present;
pub mod upscale;

use crate::sexy::prelude::*;
use crate::sexy::vfs::Vfs;
use bevy::asset::RenderAssetUsages;
use bevy::input::mouse::MouseWheel;
use bevy::prelude::*;
use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat};
use bevy::tasks::{AsyncComputeTaskPool, Task, block_on, futures_lite::future};
use std::path::PathBuf;

pub const SCREEN_W: u32 = 640;
pub const SCREEN_H: u32 = 480;
/// `SexyAppBase::mFrameTime` default (ms per logic update), used until the app exists.
pub const FRAME_TIME_MS: f64 = 10.0;

/// The app's `mFrameTime` (+0x44c): `SexyAppBase::Process` runs one logic update per that
/// many milliseconds. WinFishApp's constructor sets 28 (about 36 updates a second).
fn frame_time_ms(g: &mut G) -> f64 {
    let app = g.globals.DAT_005eb6a4;
    if app == NULL {
        return FRAME_TIME_MS;
    }
    let t = g.sab(app).field_0x44c;
    if t > 0 { t as f64 } else { FRAME_TIME_MS }
}

/// Where the game's install lives (images/, data/, properties/, sounds/).
#[derive(Resource, Clone)]
pub struct GameDir(pub PathBuf);

#[derive(Resource)]
struct VfsTask(Task<std::io::Result<Vfs>>);

/// Host-side bookkeeping that is not part of the original program's state.
#[derive(Resource, Default)]
pub struct HostState {
    pub booted: bool,
    pub screen: Option<Handle<Image>>,
    pub accum_ms: f64,
    pub last_mouse: Option<(i32, i32)>,
    pub frames: u64,
    /// When the host started (the origin of `G::tick_count`).
    pub started: Option<std::time::Instant>,
    /// Logic updates run under `WINFISH_FIXED_STEPS`.
    pub fixed_updates: u64,
    /// The screen mode last given to the window (`mIsWindowed`), once the app exists.
    pub applied_windowed: Option<bool>,
    /// The saved window size and position were given to the window (once, after boot).
    pub window_restored: bool,
    /// The saved window size and position, held back while the game starts in full screen
    /// (moving or resizing a full-screen window pulls it off the screen) and given to the
    /// window when it first turns windowed.
    pub window_pending: Option<(Option<(u32, u32)>, Option<IVec2>)>,
    /// The window's last size and position, and when they last changed (saved once settled).
    pub window_seen: Option<(u32, u32, i32, i32)>,
    pub window_changed: Option<std::time::Instant>,
    /// Game time gained (or lost) against the clock under the debug menu's game speed (ms).
    pub speed_offset_ms: f64,
    /// The 640x480 screen as last sent to the GPU.
    pub uploaded: Vec<u32>,
    /// Evens out the frame times fed to the update clock (see [`Pacer`]).
    pub pacer: Pacer,
}

/// (Port addition) Frame pacing for the update clock. With vsync every frame lasts one
/// refresh, but the measured frame time wobbles by a millisecond or so around it. Fed to the
/// fixed 28 ms update clock as is, that wobble moves updates to the neighbouring frame now
/// and then, so the picture advances unevenly (a frame with two updates next to one with
/// none). Frame times within 1.5 ms of a whole number of refreshes count as exactly that;
/// the difference is kept and paid back 0.1 ms a frame, so the game clock still follows
/// real time over the long run.
#[derive(Default)]
pub struct Pacer {
    /// Recent frame times (ms), for the refresh interval.
    recent: std::collections::VecDeque<f64>,
    refresh_ms: f64,
    /// Measured time not yet given to the clock (ms; can be negative).
    owed_ms: f64,
}

impl Pacer {
    pub fn step(&mut self, dt: f64) -> f64 {
        if !(dt > 0.0) {
            return dt.max(0.0);
        }
        self.recent.push_back(dt);
        if self.recent.len() > 64 {
            self.recent.pop_front();
        }
        if self.recent.len() % 16 == 0 || self.refresh_ms == 0.0 {
            let mut v: Vec<f64> = self.recent.iter().copied().collect();
            v.sort_by(|a, b| a.total_cmp(b));
            self.refresh_ms = v[v.len() / 2];
        }
        let r = self.refresh_ms;
        // Only plausible vsync intervals (30..360 Hz) are snapped to.
        if !(2.7..=34.0).contains(&r) {
            return dt + std::mem::take(&mut self.owed_ms);
        }
        let n = (dt / r).round();
        if n < 1.0 || n > 4.0 || (dt - n * r).abs() > 1.5 {
            // A real hitch or a change of refresh rate: no snapping.
            return dt + std::mem::take(&mut self.owed_ms);
        }
        let snapped = n * r;
        self.owed_ms += dt - snapped;
        if self.owed_ms.abs() >= 2.0 * r {
            return snapped + std::mem::take(&mut self.owed_ms);
        }
        // Paid back a little at a time, too little to move an update to another frame.
        let part = self.owed_ms.clamp(-0.1, 0.1);
        self.owed_ms -= part;
        snapped + part
    }
}

pub struct WinFishPlugin {
    pub game_dir: PathBuf,
    /// Show the picture without the GPU (`soft_present`); the renderer was not started.
    pub software: bool,
    /// Use the HD art in the game folder's `hd` directory (`--hd`); off by default.
    pub hd: bool,
}

impl Plugin for WinFishPlugin {
    fn build(&self, app: &mut App) {
        let mut g = G::default();
        g.hd.enabled = self.hd;
        if self.software {
            app.add_plugins(soft_present::plugin);
        }
        app.insert_resource(g)
            .insert_resource(GameDir(self.game_dir.clone()))
            .insert_resource(ClearColor(bevy::color::Color::BLACK))
            .init_resource::<HostState>()
            .init_resource::<debug::DebugMenu>()
            .add_systems(Last, choices::pace)
            .add_systems(Startup, (setup_screen, start_vfs_load, debug::setup, cursor::setup))
            .add_plugins(audio::plugin)
            .add_plugins(music::plugin)
            .add_plugins(upscale::plugin)
            .add_plugins(screen_upload::plugin)
            .add_systems(Update, (poll_vfs_load, close_requested, focus, debug::keys, input, debug::auto_collect, run_app, audio::play_sounds, music::sync_music, upload_screen, refresh_screen_material, flush_saves, restore_window, apply_screen_mode, remember_window, fit_screen, cursor::update, debug::overlay).chain());
    }
}

/// `SexyAppBase::SwitchScreenMode` (replaced) on the window: the game's `mIsWindowed`
/// (Options' Fullscreen checkbox, the saved `ScreenMode`) picks a normal window or a
/// borderless full-screen window on the current monitor. The original also switched the
/// display to 640x480; here the monitor keeps its mode and the picture is scaled up
/// (`fit_screen`). Exclusive full screen would gain nothing at the monitor's own mode, and
/// on Windows switching into it could leave the game frozen.
fn apply_screen_mode(mut g: ResMut<G>, mut host: ResMut<HostState>, mut windows: Query<&mut Window>) {
    let app = g.globals.DAT_005eb6a4;
    if !host.booted || app == NULL {
        return;
    }
    let windowed = g.sab(app).field_0x33b;
    if host.applied_windowed == Some(windowed) {
        return;
    }
    let Ok(mut window) = windows.single_mut() else { return };
    window.mode = if windowed {
        if let Some((size, pos)) = host.window_pending.take() {
            set_window_geometry(&mut window, size, pos);
        }
        bevy::window::WindowMode::Windowed
    } else {
        bevy::window::WindowMode::BorderlessFullscreen(bevy::window::MonitorSelection::Current)
    };
    info!("screen mode: {}", if windowed { "windowed" } else { "full screen" });
    host.applied_windowed = Some(windowed);
}

/// (Port addition) Gives the window the size and position it had when the game last ran
/// (`PortWindow*` in the saved registry), once, after boot. Full screen is the game's own
/// saved `ScreenMode`, applied by `apply_screen_mode`; a game starting in full screen gets
/// them when it turns windowed.
fn restore_window(mut g: ResMut<G>, mut host: ResMut<HostState>, mut windows: Query<&mut Window>) {
    if !host.booted || host.window_restored {
        return;
    }
    host.window_restored = true;
    let read = |g: &mut G, k: &str| crate::sexy::app_host::registry_read_integer(g, k);
    let size = match (read(&mut g, "PortWindowWidth"), read(&mut g, "PortWindowHeight")) {
        (Some(w), Some(h)) if w >= 320 && h >= 240 => Some((w as u32, h as u32)),
        _ => None,
    };
    let pos = match (read(&mut g, "PortWindowX"), read(&mut g, "PortWindowY")) {
        (Some(x), Some(y)) => Some(IVec2::new(x, y)),
        _ => None,
    };
    let app = g.globals.DAT_005eb6a4;
    if app != NULL && !g.sab(app).field_0x33b {
        host.window_pending = Some((size, pos));
        return;
    }
    let Ok(mut window) = windows.single_mut() else { return };
    set_window_geometry(&mut window, size, pos);
}

fn set_window_geometry(window: &mut Window, size: Option<(u32, u32)>, pos: Option<IVec2>) {
    if let Some((w, h)) = size {
        window.resolution.set_physical_resolution(w, h);
    }
    if let Some(p) = pos {
        window.position = bevy::window::WindowPosition::At(p);
    }
}

/// (Port addition) Saves the window's size and position (in windowed mode) a second after
/// they stop changing, so the next launch opens the same way.
fn remember_window(mut g: ResMut<G>, mut host: ResMut<HostState>, windows: Query<&Window>) {
    if !host.window_restored {
        return;
    }
    let Ok(window) = windows.single() else { return };
    if !matches!(window.mode, bevy::window::WindowMode::Windowed) {
        return;
    }
    // (The position is known once the window has been moved; until then it stays automatic.)
    let (x, y) = match window.position {
        bevy::window::WindowPosition::At(p) => (p.x, p.y),
        _ => (i32::MIN, i32::MIN),
    };
    let now = (window.physical_width(), window.physical_height(), x, y);
    if host.window_seen != Some(now) {
        // The first look is what was restored; only later changes are saved.
        if host.window_seen.is_some() {
            host.window_changed = Some(std::time::Instant::now());
        }
        host.window_seen = Some(now);
        return;
    }
    if host.window_changed.is_some_and(|t| t.elapsed().as_secs_f32() >= 1.0) {
        host.window_changed = None;
        use crate::sexy::app_host::registry_write;
        registry_write(&mut g, "PortWindowWidth", now.0.to_string());
        registry_write(&mut g, "PortWindowHeight", now.1.to_string());
        if now.2 != i32::MIN {
            registry_write(&mut g, "PortWindowX", now.2.to_string());
            registry_write(&mut g, "PortWindowY", now.3.to_string());
        }
    }
}

/// Scales the 640x480 picture to the window, keeping its shape (black bars on the long
/// sides); `input` maps the mouse back through the same scale.
fn fit_screen(windows: Query<&Window>, mut quads: Query<&mut Transform, With<ScreenQuad>>) {
    let Ok(window) = windows.single() else { return };
    let s = (window.width() / SCREEN_W as f32).min(window.height() / SCREEN_H as f32);
    if !(s > 0.0) {
        return;
    }
    let scale = Vec3::new(s, s, 1.0);
    for mut t in &mut quads {
        if t.scale != scale {
            t.scale = scale;
        }
    }
}

/// The quad the screen is drawn on.
#[derive(Component)]
struct ScreenQuad;

/// The screen image changes every frame; touching the material rebinds it to the new
/// texture.
fn refresh_screen_material(host: Res<HostState>, quads: Query<&MeshMaterial2d<upscale::UpscaleMaterial>>, mut materials: ResMut<Assets<upscale::UpscaleMaterial>>) {
    for m in &quads {
        if let Some(mut mat) = materials.get_mut(&m.0)
            && let Some(screen) = &host.screen
            && mat.screen != *screen
        {
            mat.screen = screen.clone();
        }
    }
}

fn setup_screen(
    mut commands: Commands,
    mut images: ResMut<Assets<Image>>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<upscale::UpscaleMaterial>>,
    mut host: ResMut<HostState>,
) {
    // (One axis-aligned quad has no edges to smooth; multisampling would only cost GPU time.)
    commands.spawn((Camera2d, Msaa::Off));
    let img = Image::new_fill(
        Extent3d { width: SCREEN_W, height: SCREEN_H, depth_or_array_layers: 1 },
        TextureDimension::D2,
        &[0, 0, 0, 255],
        TextureFormat::Bgra8UnormSrgb,
        RenderAssetUsages::RENDER_WORLD,
    );
    let handle = images.add(img);
    commands.spawn((
        Mesh2d(meshes.add(Rectangle::new(SCREEN_W as f32, SCREEN_H as f32))),
        MeshMaterial2d(materials.add(upscale::UpscaleMaterial::new(handle.clone()))),
        Transform::default(),
        ScreenQuad,
    ));
    host.screen = Some(handle);
}

fn start_vfs_load(mut commands: Commands, dir: Res<GameDir>) {
    let root = dir.0.clone();
    let task = AsyncComputeTaskPool::get().spawn(async move { Vfs::load_dir(&root) });
    commands.insert_resource(VfsTask(task));
}

fn poll_vfs_load(mut commands: Commands, task: Option<ResMut<VfsTask>>, mut g: ResMut<G>, mut host: ResMut<HostState>) {
    perf::frame(g.objs.len());
    let Some(mut task) = task else { return };
    if let Some(result) = block_on(future::poll_once(&mut task.0)) {
        commands.remove_resource::<VfsTask>();
        match result {
            Ok(vfs) => {
                info!("loaded {} game files", vfs.len());
                g.vfs = vfs;
                crate::sexy::app_host::registry_load(&mut g);
                choices::restore_art(&mut g);
                crate::game::boot::FUN_005024f0(&mut g);
                host.booted = true;
            }
            Err(e) => error!("cannot read the game install: {e}"),
        }
    }
}

/// Window input -> `WidgetManager` mouse/key handlers (what `SexyAppBase`'s window procedure
/// did with WM_MOUSEMOVE, WM_LBUTTONDOWN, ...). Coordinates are mapped to the 640x480 screen.
/// The window procedure's `WM_ACTIVATEAPP` (replaced): `mActive` follows the window's
/// focus, and losing it is the app's `LostFocus()`. Scripted test runs keep the app active,
/// since their window is usually in the background.
fn focus(mut g: ResMut<G>, host: Res<HostState>, mut events: MessageReader<bevy::window::WindowFocused>) {
    let scripted = std::env::var_os("WINFISH_SCRIPT").is_some() || std::env::var_os("WINFISH_AUTOPLAY").is_some();
    for e in events.read() {
        if !host.booted || scripted {
            continue;
        }
        let app = g.globals.DAT_005eb6a4;
        if app == NULL {
            continue;
        }
        g.sab(app).field_0x4ca = e.focused;
        if !e.focused {
            crate::game::win_fish_app::vfunction84(&mut g, app);
        }
    }
}

fn input(
    mut g: ResMut<G>,
    mut host: ResMut<HostState>,
    windows: Query<&Window>,
    buttons: Res<ButtonInput<MouseButton>>,
    mut wheel: MessageReader<MouseWheel>,
    mut keys: MessageReader<bevy::input::keyboard::KeyboardInput>,
    debug_menu: Res<debug::DebugMenu>,
) {
    if !host.booted {
        return;
    }
    let wm = crate::game::boot::widget_manager(&mut g);
    if debug_menu.scripted_escape && debug::running_tank(&mut g) != NULL {
        let board = debug::running_tank(&mut g);
        crate::game::board::vfunction3_for_ButtonListener(&mut g, board, 0x7b);
    }
    if wm == NULL {
        return;
    }
    let Ok(window) = windows.single() else { return };
    let pos = window.cursor_position().map(|p| {
        let sx = window.width() / SCREEN_W as f32;
        let sy = window.height() / SCREEN_H as f32;
        let s = sx.min(sy);
        let ox = (window.width() - SCREEN_W as f32 * s) / 2.0;
        let oy = (window.height() - SCREEN_H as f32 * s) / 2.0;
        (((p.x - ox) / s) as i32, ((p.y - oy) / s) as i32)
    });
    match (pos, host.last_mouse) {
        (Some(p), last) if Some(p) != last => {
            crate::sexy::widget_manager::FUN_0046da50(&mut g, wm, p.0, p.1);
            host.last_mouse = Some(p);
        }
        (None, Some(_)) => {
            crate::sexy::widget_manager::FUN_0046db70(&mut g, wm);
            host.last_mouse = None;
        }
        _ => {}
    }
    if let Some((x, y)) = pos {
        // (The middle button toggles hold-to-collect, see `debug::auto_collect`.)
        for (b, clicks) in [(MouseButton::Left, 1), (MouseButton::Right, -1)] {
            if buttons.just_pressed(b) {
                crate::sexy::widget_manager::FUN_0046d940(&mut g, wm, x, y, clicks);
            }
            if buttons.just_released(b) {
                crate::sexy::widget_manager::FUN_0046d890(&mut g, wm, x, y, clicks);
            }
        }
    }
    for ev in wheel.read() {
        crate::sexy::widget_manager::FUN_0046dba0(&mut g, wm, ev.y as i32);
    }
    // WM_KEYDOWN / WM_KEYUP with Windows virtual-key codes, WM_CHAR with the typed byte.
    for ev in keys.read() {
        // F1 and the debug menu's keys are not the game's.
        if debug::captures(&debug_menu, ev.key_code) {
            continue;
        }
        // (Port addition) Escape in a running tank opens the pause menu, as the Menu button does.
        if ev.key_code == KeyCode::Escape && debug::running_tank(&mut g) != NULL {
            if ev.state.is_pressed() {
                let board = debug::running_tank(&mut g);
                crate::game::board::vfunction3_for_ButtonListener(&mut g, board, 0x7b);
            }
            continue;
        }
        if let Some(vk) = virtual_key(ev.key_code) {
            if ev.state.is_pressed() {
                crate::sexy::widget_manager::FUN_0046dc10(&mut g, wm, vk);
            } else {
                crate::sexy::widget_manager::FUN_0046dc50(&mut g, wm, vk);
            }
        }
        if ev.state.is_pressed() {
            let ch = match &ev.logical_key {
                bevy::input::keyboard::Key::Character(s) => s.chars().next().filter(|c| c.is_ascii()).map(|c| c as u8),
                bevy::input::keyboard::Key::Space => Some(b' '),
                bevy::input::keyboard::Key::Backspace => Some(8),
                bevy::input::keyboard::Key::Enter => Some(b'\r'),
                bevy::input::keyboard::Key::Tab => Some(b'\t'),
                bevy::input::keyboard::Key::Escape => Some(27),
                _ => None,
            };
            if let Some(c) = ch {
                crate::sexy::widget_manager::FUN_0046dbc0(&mut g, wm, c);
            }
        }
    }
    // Test hook: WINFISH_SCRIPT="<frame>:<action>:<arg>;..." runs input on that frame:
    // `click:<x>,<y>` (left press + release), `type:<text>` (WM_CHAR per byte), `vk:<code>`
    // (key down + up, decimal virtual-key code), `shells:<n>` (sets the profile's shells), `levels:<n>`, `finished:<n>`, `stories:<hexmask>`.
    // `WINFISH_SCRIPT=@<file>` reads the script
    // from a file. The script is parsed once into a per-frame table.
    static SCRIPT: std::sync::OnceLock<std::collections::HashMap<u64, Vec<(String, String)>>> = std::sync::OnceLock::new();
    let script = SCRIPT.get_or_init(|| {
        let mut table: std::collections::HashMap<u64, Vec<(String, String)>> = std::collections::HashMap::new();
        let Some(s) = std::env::var("WINFISH_SCRIPT").ok() else { return table };
        let text = match s.strip_prefix('@') {
            Some(path) => std::fs::read_to_string(path).unwrap_or_default(),
            None => s,
        };
        for step in text.trim().split(';') {
            let mut parts = step.splitn(3, ':');
            let (Some(f), Some(action), Some(arg)) = (parts.next(), parts.next(), parts.next()) else { continue };
            if let Ok(f) = f.parse::<u64>() {
                table.entry(f).or_default().push((action.to_string(), arg.to_string()));
            }
        }
        table
    });
    if let Some(steps) = script.get(&host.frames) {
        for (action, arg) in steps {
            script_action(&mut g, wm, action, arg);
        }
    }
    // Test hook: WINFISH_AUTOPLAY=1 plays by looking at the game state (see `autoplay`).
    static AUTOPLAY: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    if *AUTOPLAY.get_or_init(|| std::env::var("WINFISH_AUTOPLAY").is_ok()) {
        autoplay(&mut g, wm, host.frames);
    }
}

/// One scripted input action (see `WINFISH_SCRIPT`).
fn script_action(g: &mut G, wm: Ptr, action: &str, arg: &str) {
    match action {
        "click" => {
            if let Some((x, y)) = arg.split_once(',') {
                click(g, wm, x.parse().unwrap_or(0), y.parse().unwrap_or(0));
            }
        }
        "type" => {
            for b in arg.bytes() {
                crate::sexy::widget_manager::FUN_0046dbc0(g, wm, b);
            }
        }
        "vk" => {
            let vk: u32 = arg.parse().unwrap_or(0);
            crate::sexy::widget_manager::FUN_0046dc10(g, wm, vk);
            crate::sexy::widget_manager::FUN_0046dc50(g, wm, vk);
        }
        // `shells:<n>` sets the current profile's shells (test setup only; not a game path).
        "shells" => {
            let app = g.globals.DAT_005eb6a4;
            let profile = g.wfa(app).offset_0x18c;
            if profile != NULL {
                g.profile(profile).field_0x48 = arg.parse().unwrap_or(0);
            }
        }
        // `levels:<n>`: the first n levels finished (n pets earned), the adventure placed
        // after them (test setup only).
        "levels" => {
            let app = g.globals.DAT_005eb6a4;
            let profile = g.wfa(app).offset_0x18c;
            if profile != NULL {
                let n = arg.parse::<usize>().unwrap_or(0).min(24);
                let p = g.profile(profile);
                for i in 0..24 {
                    p.field_0x0[i] = i < n;
                }
                p.field_0x18 = n as i32;
                p.field_0x1c = (n / 6) as i32 + 1;
                p.field_0x20 = (n % 6) as i32 + 1;
            }
        }
        // `stories:<mask>`: the unlocked stories (profile +0x7c; test setup only).
        "stories" => {
            let app = g.globals.DAT_005eb6a4;
            let profile = g.wfa(app).offset_0x18c;
            if profile != NULL {
                g.profile(profile).field_0x7c = i64::from_str_radix(arg.trim_start_matches("0x"), 16).unwrap_or(0) as i32;
            }
        }
        // `ending:<lost pets, comma separated>`: opens the ending as if the final battle had
        // just been won losing those pets (test setup only).
        "ending" => {
            let app = g.globals.DAT_005eb6a4;
            g.globals.DAT_005e8fe0.resize(0x28, 0);
            g.globals.DAT_005e9080 = 0;
            for p in arg.split(',').filter(|s| !s.is_empty()) {
                let n = g.globals.DAT_005e9080 as usize;
                g.globals.DAT_005e8fe0[n] = p.parse().unwrap_or(0);
                g.globals.DAT_005e9080 += 1;
            }
            crate::game::win_fish_app::FUN_0054b360(g, app);
            crate::game::interlude_screen::FUN_0054bd80(g, app);
        }
        // `finished:<n>`: the adventure counted as beaten n times (test setup only).
        "finished" => {
            let app = g.globals.DAT_005eb6a4;
            let profile = g.wfa(app).offset_0x18c;
            if profile != NULL {
                let n: i32 = arg.parse().unwrap_or(1);
                let p = g.profile(profile);
                p.field_0x50 = n;
                p.field_0x59 = 0 < n;
            }
        }
        _ => {}
    }
}

/// A left click (move, press, release) at (x, y).
fn click(g: &mut G, wm: Ptr, x: i32, y: i32) {
    crate::sexy::widget_manager::FUN_0046da50(g, wm, x, y);
    crate::sexy::widget_manager::FUN_0046d940(g, wm, x, y, 1);
    crate::sexy::widget_manager::FUN_0046d890(g, wm, x, y, 1);
}

/// Test-only player (`WINFISH_AUTOPLAY`): every 4th frame one click chosen from the game
/// state, the way a person would play. In a tank (not paused): shoot an alien, collect
/// a coin, feed a hungry guppy (at most two pellets out), buy the egg (shop slot 7) with
/// 3000 shells, guppies (slot 1) while there are fewer than 4, and with 1000 shells or more
/// the other slots (2..7) in turn. Elsewhere it cycles through the
/// spots of the menu and screen buttons (continue, adventure, dialog OK, dialog Yes). Pure input:
/// it never writes game state.
fn autoplay(g: &mut G, wm: Ptr, frame: u64) {
    use crate::game::board_level::vec_index;
    if frame % 4 != 0 {
        return;
    }
    let app = g.globals.DAT_005e8f28;
    if app == NULL {
        return;
    }
    let board = g.wfa(app).offset_0x4;
    let in_tank = board != NULL && g.is_live(board) && g.wc(board).offset_0x10 != NULL && !g.board(board).field_0x8 && g.sab(app).offset_0x32c.is_empty() && g.sab(app).offset_0x320.is_empty();
    if in_tank {
        let center = |g: &mut G, o: Ptr| {
            let wc = g.wc(o).clone();
            (wc.offset_0x2c + wc.offset_0x34 / 2, wc.offset_0x30 + wc.offset_0x38 / 2)
        };
        let aliens = g.board(board).offset_0xc[vec_index(0xb8)].clone();
        if let Some(&a) = aliens.first() {
            let (x, y) = center(g, a);
            click(g, wm, x, y);
            return;
        }
        let coins = g.board(board).offset_0xc[vec_index(0xa8)].clone();
        for c in coins {
            if !g.coin(c).offset_0x44 {
                let (x, y) = center(g, c);
                if (0..640).contains(&x) && (75..480).contains(&y) {
                    click(g, wm, x, y);
                    return;
                }
            }
        }
        let money = g.board(board).field_0x364;
        let guppies = g.board(board).offset_0xc[vec_index(0xa0)].clone();
        let food = g.board(board).offset_0xc[vec_index(0xac)].len();
        if food < 2 {
            for f in &guppies {
                if g.go(*f).offset_0x14 < 300 {
                    let (x, y) = center(g, *f);
                    click(g, wm, x, (y - 30).max(90));
                    return;
                }
            }
        }
        if frame % 200 == 0 {
            if money >= 3000 {
                click(g, wm, 0x1b4 + 0x1d, 33);
                return;
            }
            if guppies.len() < 4 && money >= 100 {
                click(g, wm, 47, 33);
                return;
            }
            if money >= 1000 {
                // The shop slots' x (`FUN_005409b0`), centers; slots 2..7 in turn.
                const XS: [i32; 6] = [0x57, 0x90, 0xd9, 0x122, 0x16b, 0x1b4];
                let x = XS[((frame / 200) % 6) as usize] + 0x1d;
                click(g, wm, x, 33);
                return;
            }
        }
        return;
    }
    if frame % 120 == 0 {
        const SPOTS: [(i32, i32); 7] = [(320, 431), (320, 458), (460, 85), (320, 270), (320, 300), (320, 440), (243, 271)];
        let (x, y) = SPOTS[((frame / 120) % SPOTS.len() as u64) as usize];
        if frame % 1200 == 0 {
            let paused = board != NULL && g.is_live(board) && g.board(board).field_0x8;
            info!("autoplay frame {frame}: menus (dialogs {}, list {}, board paused {paused})", g.sab(app).offset_0x320.len(), g.sab(app).offset_0x32c.len());
        }
        click(g, wm, x, y);
    }
}

/// Windows virtual-key code for a Bevy key code (the keys the game reads).
fn virtual_key(k: KeyCode) -> Option<u32> {
    Some(match k {
        KeyCode::Backspace => 0x08,
        KeyCode::Tab => 0x09,
        KeyCode::Enter | KeyCode::NumpadEnter => 0x0d,
        KeyCode::ShiftLeft | KeyCode::ShiftRight => 0x10,
        KeyCode::ControlLeft | KeyCode::ControlRight => 0x11,
        KeyCode::AltLeft | KeyCode::AltRight => 0x12,
        KeyCode::Pause => 0x13,
        KeyCode::Escape => 0x1b,
        KeyCode::Space => 0x20,
        KeyCode::PageUp => 0x21,
        KeyCode::PageDown => 0x22,
        KeyCode::End => 0x23,
        KeyCode::Home => 0x24,
        KeyCode::ArrowLeft => 0x25,
        KeyCode::ArrowUp => 0x26,
        KeyCode::ArrowRight => 0x27,
        KeyCode::ArrowDown => 0x28,
        KeyCode::Insert => 0x2d,
        KeyCode::Delete => 0x2e,
        KeyCode::Digit0 => 0x30,
        KeyCode::Digit1 => 0x31,
        KeyCode::Digit2 => 0x32,
        KeyCode::Digit3 => 0x33,
        KeyCode::Digit4 => 0x34,
        KeyCode::Digit5 => 0x35,
        KeyCode::Digit6 => 0x36,
        KeyCode::Digit7 => 0x37,
        KeyCode::Digit8 => 0x38,
        KeyCode::Digit9 => 0x39,
        KeyCode::KeyA => 0x41,
        KeyCode::KeyB => 0x42,
        KeyCode::KeyC => 0x43,
        KeyCode::KeyD => 0x44,
        KeyCode::KeyE => 0x45,
        KeyCode::KeyF => 0x46,
        KeyCode::KeyG => 0x47,
        KeyCode::KeyH => 0x48,
        KeyCode::KeyI => 0x49,
        KeyCode::KeyJ => 0x4a,
        KeyCode::KeyK => 0x4b,
        KeyCode::KeyL => 0x4c,
        KeyCode::KeyM => 0x4d,
        KeyCode::KeyN => 0x4e,
        KeyCode::KeyO => 0x4f,
        KeyCode::KeyP => 0x50,
        KeyCode::KeyQ => 0x51,
        KeyCode::KeyR => 0x52,
        KeyCode::KeyS => 0x53,
        KeyCode::KeyT => 0x54,
        KeyCode::KeyU => 0x55,
        KeyCode::KeyV => 0x56,
        KeyCode::KeyW => 0x57,
        KeyCode::KeyX => 0x58,
        KeyCode::KeyY => 0x59,
        KeyCode::KeyZ => 0x5a,
        KeyCode::F1 => 0x70,
        KeyCode::F2 => 0x71,
        KeyCode::F3 => 0x72,
        KeyCode::F4 => 0x73,
        KeyCode::F5 => 0x74,
        KeyCode::F6 => 0x75,
        KeyCode::F7 => 0x76,
        KeyCode::F8 => 0x77,
        KeyCode::F9 => 0x78,
        KeyCode::F10 => 0x79,
        KeyCode::F11 => 0x7a,
        KeyCode::F12 => 0x7b,
        _ => return None,
    })
}

/// Fixed 10 ms logic steps, then one redraw of the dirty widgets.
fn run_app(mut g: ResMut<G>, mut host: ResMut<HostState>, time: Res<Time>, debug_menu: Res<debug::DebugMenu>) {
    if !host.booted {
        return;
    }
    g.now_time64 = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    // Test hook: WINFISH_FIXED_STEPS=<n> runs exactly n logic updates per rendered frame and
    // derives GetTickCount from the update count, so scripted runs are reproducible.
    static FIXED: std::sync::OnceLock<Option<u32>> = std::sync::OnceLock::new();
    let fixed = *FIXED.get_or_init(|| std::env::var("WINFISH_FIXED_STEPS").ok().and_then(|v| v.parse::<u32>().ok()));
    if let Some(n) = fixed {
        g.tick_count = (host.fixed_updates as f64 * frame_time_ms(&mut g)) as u32;
        crate::game::boot::loading_thread_slice(&mut g);
        for _ in 0..n {
            crate::game::boot::update_frame(&mut g);
            host.fixed_updates += 1;
        }
        crate::game::boot::draw_frame(&mut g);
        return;
    }
    let started = *host.started.get_or_insert_with(std::time::Instant::now);
    // The debug menu's game speed (1 normally) scales the time the game sees.
    let speed = debug_menu.speed();
    let dt = time.delta_secs_f64() * 1000.0;
    host.speed_offset_ms += dt * (speed - 1.0);
    g.tick_count = (started.elapsed().as_millis() as f64 + host.speed_offset_ms).max(0.0) as u32;
    perf::span(perf::Section::Loading, || crate::game::boot::loading_thread_slice(&mut g));
    host.accum_ms += host.pacer.step(dt) * speed;
    // At most 10 catch-up updates per frame, like the framework's frame skip limit.
    let max_steps = (10.0 * speed.max(1.0)) as i32;
    let mut steps = 0;
    let frame_ms = frame_time_ms(&mut g);
    perf::span(perf::Section::Update, || {
        while host.accum_ms >= frame_ms && steps < max_steps {
            crate::game::boot::update_frame(&mut g);
            host.accum_ms -= frame_ms;
            steps += 1;
        }
    });
    perf::updates(steps as u64, steps == max_steps);
    if steps == max_steps {
        host.accum_ms = 0.0;
    }
    perf::span(perf::Section::Draw, || crate::game::boot::draw_frame(&mut g));
}

/// Writes the files the game saved this frame (`users.dat`, `user%d.dat`, ...) to the
/// install folder on the I/O task pool, creating folders as needed (the original's
/// `MkDir` + synchronous write). Systems never wait on the disk.
fn flush_saves(mut g: ResMut<G>, host: Res<HostState>) {
    if g.vfs.dirty.is_empty() && g.vfs.deleted.is_empty() {
        return;
    }
    // The app has shut down and the host is exiting this frame: the last saves (profile,
    // registry) are written before the process ends instead of on the task pool.
    let exiting = host.booted && g.globals.DAT_005e8f28 == NULL;
    let files: Vec<(String, Vec<u8>)> = g.vfs.dirty.drain().collect();
    let deleted: Vec<String> = std::mem::take(&mut g.vfs.deleted);
    // Test hook: WINFISH_NO_SAVE=1 keeps saves in memory only (scripted runs).
    if std::env::var_os("WINFISH_NO_SAVE").is_some() {
        return;
    }
    let root = g.vfs.root.clone();
    let write = move || {
        for rel in deleted {
            let _ = std::fs::remove_file(root.join(&rel));
        }
        for (rel, data) in files {
            let path = root.join(&rel);
            if let Some(dir) = path.parent() {
                let _ = std::fs::create_dir_all(dir);
            }
            if let Err(e) = std::fs::write(&path, &data) {
                bevy::log::error!("could not save {}: {e}", path.display());
            }
        }
    };
    if exiting {
        write();
    } else {
        bevy::tasks::IoTaskPool::get().spawn(async move { write() }).detach();
    }
}

/// The window's close button: what the original's `WM_CLOSE` did, `Shutdown()` (which writes
/// the registry and the profile); `upload_screen` then ends the app. Before the game has
/// booted the app just exits.
fn close_requested(mut g: ResMut<G>, host: Res<HostState>, mut events: MessageReader<bevy::window::WindowCloseRequested>, mut exit: MessageWriter<AppExit>) {
    if events.read().count() == 0 {
        return;
    }
    let app = g.globals.DAT_005eb6a4;
    if host.booted && app != NULL {
        crate::sexy::sexy_app_base::vfunction43(&mut g, app);
    } else {
        exit.write(AppExit::Success);
    }
}

fn upload_screen(g: ResMut<G>, host: ResMut<HostState>, images: ResMut<Assets<Image>>, exit: MessageWriter<AppExit>, upload: Res<screen_upload::ScreenUpload>) {
    perf::span(perf::Section::Upload, || upload_screen_inner(g, host, images, exit, &upload));
}

fn upload_screen_inner(
    mut g: ResMut<G>,
    mut host: ResMut<HostState>,
    mut images: ResMut<Assets<Image>>,
    mut exit: MessageWriter<AppExit>,
    upload: &screen_upload::ScreenUpload,
) {
    let (Some(handle), true) = (host.screen.clone(), host.booted) else { return };
    let wm = crate::game::boot::widget_manager(&mut g);
    if wm == NULL {
        return;
    }
    let screen = crate::sexy::widget_manager::wm(&mut g, wm).offset_0xc;
    // Test hook: WINFISH_SNAPSHOT=<frames>:<file.png>[|<frames>:<file.png>...] saves the
    // screen after those many frames and quits after the last one.
    host.frames += 1;
    // `SexyAppBase::Shutdown` ended with `PostQuitMessage`: once `mShutdown` is set, the
    // host ends the app (the saves it queued still go out through `flush_saves`).
    let app = g.globals.DAT_005eb6a4;
    if app != NULL && g.sab(app).field_0x339 {
        crate::game::boot::FUN_005024f0_end(&mut g);
        exit.write(AppExit::Success);
    }
    static SNAPSHOTS: std::sync::OnceLock<Vec<(u64, String)>> = std::sync::OnceLock::new();
    let shots = SNAPSHOTS.get_or_init(|| {
        let spec = std::env::var("WINFISH_SNAPSHOT").unwrap_or_default();
        spec.split('|').filter_map(|s| s.split_once(':').map(|(n, p)| (n.parse::<u64>().unwrap_or(0), p.to_string()))).collect()
    });
    let last = shots.iter().map(|s| s.0).max().unwrap_or(0);
    for (n, path) in shots {
        if host.frames == *n {
            let data: Vec<u8> = g.image(screen).mBits.iter().flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8, 255]).collect();
            let _ = image::save_buffer(path, &data, SCREEN_W, SCREEN_H, image::ExtendedColorType::Rgba8);
            // With the HD screen up, it is saved too, as `<name>_hd.png`.
            if let Some((bits, w, h)) = crate::game::boot::screen_bits_hd(&g) {
                let hd: Vec<u8> = bits.iter().flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8, 255]).collect();
                let hd_path = path.strip_suffix(".png").map_or_else(|| format!("{path}_hd.png"), |stem| format!("{stem}_hd.png"));
                let _ = image::save_buffer(hd_path, &hd, w as u32, h as u32, image::ExtendedColorType::Rgba8);
            }
            if *n == last {
                exit.write(AppExit::Success);
            }
        }
    }
    // The HD screen (upscaled art), when it is up, replaces the picture. 0xAARRGGBB pixels
    // are BGRA bytes in memory, so both screens are copied as is into a BGRA texture.
    let hd = g.hd.active;
    let (w, h) = if hd { (g.hd.width as u32, g.hd.height as u32) } else { (SCREEN_W, SCREEN_H) };
    let format = TextureFormat::Bgra8UnormSrgb;
    // A size change gets a new image (the material is pointed at it in
    // `refresh_screen_material`).
    let replace = images.get(&handle).is_none_or(|img| img.width() != w || img.height() != h || img.texture_descriptor.format != format);
    if replace {
        let img = Image::new_fill(Extent3d { width: w, height: h, depth_or_array_layers: 1 }, TextureDimension::D2, &[0, 0, 0, 255], format, RenderAssetUsages::RENDER_WORLD);
        images.remove(&handle);
        host.screen = Some(images.add(img));
        g.hd.dirty = true;
        host.uploaded.clear();
    }
    let Some(handle) = host.screen.clone() else { return };
    // (Port change) Only a changed picture goes to the GPU: touching the image re-sends the
    // whole texture, and most frames between the game's 28 ms updates change nothing.
    let bits: &[u32] = if hd {
        if !std::mem::take(&mut g.hd.dirty) {
            return;
        }
        &g.hd.bits
    } else {
        let bits = &g.image(screen).mBits;
        if bits.len() != (w * h) as usize || host.uploaded == *bits {
            return;
        }
        host.uploaded.clear();
        host.uploaded.extend_from_slice(bits);
        &host.uploaded
    };
    // (The 640x480 screen is shown opaque; the HD screen's pixels go as they are.)
    let opaque = if hd { 0 } else { 0xff00_0000 };
    // Written straight into the texture (`screen_upload`); the image asset itself is not
    // touched after it is created.
    upload.send(handle.id(), w, h, bits, opaque);
}

#[cfg(test)]
mod tests {
    use super::Pacer;

    /// On a 60 Hz display whose measured frame times wobble by up to 0.7 ms, the clock
    /// advances by (nearly) one refresh every frame, and still keeps real time.
    #[test]
    fn pacer_evens_out_vsync_wobble() {
        let refresh = 1000.0 / 60.0;
        let mut seed = 12345u64;
        let mut wobble = || {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            ((seed >> 33) as f64 / (1u64 << 31) as f64 - 0.5) * 1.4
        };
        let (mut pacer, mut real, mut given, mut prev_end, mut worst) = (Pacer::default(), 0.0, 0.0, 0.0, 0f64);
        for k in 1..6000 {
            let end = k as f64 * refresh + wobble();
            let dt = end - prev_end;
            prev_end = end;
            real += dt;
            let step = pacer.step(dt);
            given += step;
            if k > 64 {
                worst = worst.max((step - refresh).abs());
            }
        }
        assert!(worst < 0.25, "a frame advanced the clock by {worst} ms more or less than a refresh");
        assert!((real - given).abs() < 2.0 * refresh, "clock drifted {} ms", real - given);
        // A real hitch (a 50 ms frame) is passed through as is.
        assert!((pacer.step(50.0) - 50.0).abs() < 0.2);
    }
}
