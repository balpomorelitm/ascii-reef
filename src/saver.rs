//! The screen saver itself. Windows version of AsciiReefView.swift:
//!
//!   /s          full screen across the monitors, with music
//!   /p          inside the little preview box of the Screen Saver Settings dialog
//!   /w          in an ordinary window, for working on it
//!   /wallpaper  behind the desktop icons, with a tray icon (wallpaper.rs)
//!
//! Frames are paced at 30 or 60 per second (the setting) by a high
//! resolution waitable timer, at 15 and without music on battery.
//! The window procedure only records what happened (input, a display
//! change, the monitors going to sleep, the power source) and the loop
//! acts on it.

use std::cell::Cell;
use std::collections::hash_map::RandomState;
use std::hash::{BuildHasher, Hasher};
use std::time::{Duration, Instant};

use windows::core::{w, Result, BOOL, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_USE_IMMERSIVE_DARK_MODE};
use windows::Win32::Graphics::Gdi::{
    EnumDisplayMonitors, GetMonitorInfoW, GetStockObject, BLACK_BRUSH, HBRUSH, HDC, HMONITOR, MONITORINFO,
    SC_SCREENSAVE,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Power::{
    GetSystemPowerStatus, RegisterPowerSettingNotification, UnregisterPowerSettingNotification, HPOWERNOTIFY,
    POWERBROADCAST_SETTING, SYSTEM_POWER_STATUS,
};
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::System::SystemServices::{GUID_ACDC_POWER_SOURCE, GUID_CONSOLE_DISPLAY_STATE};
use windows::Win32::System::Threading::{
    CreateMutexW, CreateWaitableTimerExW, SetWaitableTimer, CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, INFINITE,
    TIMER_ALL_ACCESS,
};
use windows::Win32::UI::HiDpi::{
    AdjustWindowRectExForDpi, GetDpiForWindow, GetWindowDpiAwarenessContext, SetThreadDpiAwarenessContext,
};
use windows::Win32::UI::Input::KeyboardAndMouse::VK_ESCAPE;
use windows::Win32::UI::WindowsAndMessaging::*;

use ascii_reef::gpu::{cell_width, Gpu, Grid, Viewport, WindowTarget};
use ascii_reef::ReefScene;

use crate::camera::{Camera, Interaction};
use crate::log;
use crate::music::Music;
use crate::settings::Settings;
use crate::wallpaper::{self, Desktop, Wallpaper};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Mode {
    Full,
    Preview(HWND),
    Window,
    Wallpaper,
}

const CLASS: PCWSTR = w!("AsciiReefSaver");
/// How far the mouse may drift before the saver closes, in pixels.
const MOUSE_SLACK: i32 = 6;
/// A new scene now and then on a very long run, before its clock loses precision.
const SCENE_HOURS: f32 = 6.0;
/// Frames per second on battery.
const BATTERY_FPS: u32 = 15;
/// The most scene time one frame catches up, in seconds, rounded up to whole
/// slots: a frame that takes a quarter second still moves in real time, with
/// room to spare for the rounding.
const MAX_CATCH_UP: f64 = 0.3;
/// Limit the rasterization work for unusually large or offset multi-monitor canvases.
const MAX_CANVAS_CELLS: f64 = 180_000.0;

/// What the window procedure tells the loop.
struct Flags {
    full: Cell<bool>,
    window: Cell<bool>,
    origin: Cell<Option<POINT>>,
    grace_until: Cell<Option<Instant>>,
    display_changed: Cell<bool>,
    display_off: Cell<bool>,
    on_battery: Cell<bool>,
    tearing_down: Cell<bool>,
    wallpaper: Cell<bool>,
    /// a wallpaper window was destroyed from outside (Explorer went away)
    lost: Cell<bool>,
}

thread_local! {
    static FLAGS: Flags = const {
        Flags {
            full: Cell::new(false),
            window: Cell::new(false),
            origin: Cell::new(None),
            grace_until: Cell::new(None),
            display_changed: Cell::new(false),
            display_off: Cell::new(false),
            on_battery: Cell::new(false),
            tearing_down: Cell::new(false),
            wallpaper: Cell::new(false),
            lost: Cell::new(false),
        }
    };
}

fn in_grace() -> bool {
    FLAGS.with(|f| f.grace_until.get().is_some_and(|t| Instant::now() < t))
}

fn grace(d: Duration) {
    FLAGS.with(|f| f.grace_until.set(Some(Instant::now() + d)));
}

pub(crate) fn quit(why: &str) {
    log::info(format!("closing: {why}"));
    unsafe { PostQuitMessage(0) };
}

/// Display changes and power notifications, for the saver's windows and the
/// wallpaper's tray window alike.
pub(crate) unsafe fn shared_message(msg: u32, wp: WPARAM, lp: LPARAM) -> Option<LRESULT> {
    match msg {
        WM_DISPLAYCHANGE => {
            FLAGS.with(|f| f.display_changed.set(true));
            None
        }
        WM_POWERBROADCAST if wp.0 == PBT_POWERSETTINGCHANGE as usize => {
            let s = &*(lp.0 as *const POWERBROADCAST_SETTING);
            if s.DataLength >= 4 {
                let value = std::ptr::read_unaligned(s.Data.as_ptr() as *const u32);
                if s.PowerSetting == GUID_CONSOLE_DISPLAY_STATE {
                    // 0 off, 1 on, 2 dimmed
                    FLAGS.with(|f| f.display_off.set(value == 0));
                    log::info(format!("display state {value}"));
                } else if s.PowerSetting == GUID_ACDC_POWER_SOURCE {
                    // 0 AC, 1 battery, 2 a UPS or another short-term source
                    FLAGS.with(|f| f.on_battery.set(value != 0));
                    log::info(format!("power source {value}"));
                }
            }
            Some(LRESULT(1))
        }
        _ => None,
    }
}

fn cursor() -> Option<POINT> {
    let mut p = POINT::default();
    unsafe { GetCursorPos(&mut p) }.ok().map(|_| p)
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let (full, window) = FLAGS.with(|f| (f.full.get(), f.window.get()));
    match msg {
        WM_SETCURSOR if full => {
            SetCursor(None);
            return LRESULT(1);
        }
        WM_SYSCOMMAND if full => {
            let cmd = (wp.0 & 0xFFF0) as u32;
            if cmd == SC_SCREENSAVE || cmd == SC_NEXTWINDOW || cmd == SC_PREVWINDOW || cmd == SC_KEYMENU {
                return LRESULT(0);
            }
        }
        WM_ACTIVATEAPP if full && wp.0 == 0 => {
            if !in_grace() {
                quit("another program became active");
            }
        }
        WM_KEYDOWN | WM_SYSKEYDOWN | WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN | WM_XBUTTONDOWN
        | WM_MOUSEWHEEL | WM_MOUSEHWHEEL
            if full =>
        {
            quit("input");
            return LRESULT(0);
        }
        WM_KEYDOWN if window && wp.0 == VK_ESCAPE.0 as usize => {
            quit("Escape");
            return LRESULT(0);
        }
        WM_MOUSEMOVE if full => {
            if let Some(now) = cursor() {
                let moved = FLAGS.with(|f| match f.origin.get() {
                    None => {
                        f.origin.set(Some(now));
                        false
                    }
                    Some(o) => (now.x - o.x).abs() > MOUSE_SLACK || (now.y - o.y).abs() > MOUSE_SLACK,
                });
                if moved {
                    quit("mouse moved");
                }
            }
            return LRESULT(0);
        }
        WM_CLOSE => {
            // a wallpaper window closes only with the program (the tray's Quit)
            if !FLAGS.with(|f| f.wallpaper.get()) {
                quit("window closed");
            }
            return LRESULT(0);
        }
        WM_DESTROY => {
            if !FLAGS.with(|f| f.tearing_down.get()) {
                if FLAGS.with(|f| f.wallpaper.get()) {
                    // Explorer's desktop went away with it; attach again
                    FLAGS.with(|f| f.lost.set(true));
                } else {
                    // the preview box went away, or the window was destroyed
                    quit("window destroyed");
                }
            }
            return LRESULT(0);
        }
        _ => {}
    }
    if let Some(r) = shared_message(msg, wp, lp) {
        return r;
    }
    DefWindowProcW(hwnd, msg, wp, lp)
}

/// Random seeds without a crate: std seeds its hasher keys from the OS.
fn random_u64(salt: u64) -> u64 {
    let mut h = RandomState::new().build_hasher();
    h.write_u64(salt);
    let mut t = 0i64;
    unsafe {
        let _ = windows::Win32::System::Performance::QueryPerformanceCounter(&mut t);
    }
    h.write_i64(t);
    h.finish()
}

/// Frames per second for the loop: the setting, at most 30 in the preview
/// box, which is too small to show the difference, and 15 on battery.
fn frame_rate(setting: u32, preview: bool, battery: bool) -> u32 {
    let fps = crate::settings::frame_rate_from(setting);
    if battery {
        fps.min(BATTERY_FPS)
    } else if preview {
        fps.min(30)
    } else {
        fps
    }
}

/// `ASCIIREEF_BATTERY=1` saves power as if on battery, `0` never does.
fn battery_override() -> Option<bool> {
    std::env::var("ASCIIREEF_BATTERY").ok().map(|v| v.trim() != "0")
}

fn on_battery_now() -> bool {
    let mut s = SYSTEM_POWER_STATUS::default();
    // 0 offline, 1 online, 255 unknown
    unsafe { GetSystemPowerStatus(&mut s) }.is_ok() && s.ACLineStatus == 0
}

fn local_minute() -> u16 {
    let time = unsafe { GetLocalTime() };
    time.wHour * 60 + time.wMinute
}

/// Frame times on a fixed grid of 1/fps seconds. A frame moves the scene by
/// the grid slots that passed since the last one, counted to the nearest
/// slot: exactly one on a frame that's on time, timer jitter or not, so the
/// scene's fixed 60 Hz step lands the same way every frame (measured times
/// would give 1 or 3 steps now and then instead of 2, a visible stutter). A
/// machine that can't keep up still moves the scene in real time, to within
/// half a frame, down to about 4 frames per second. After a longer stall (the
/// machine was busy or asleep) the scene doesn't race to catch up.
struct Pacer {
    fps: u32,
    epoch: Instant,
    slot: u64,
}

impl Pacer {
    fn new(fps: u32, now: Instant) -> Pacer {
        Pacer { fps, epoch: now, slot: 0 }
    }

    /// When the next frame is due.
    fn next(&self) -> Instant {
        self.epoch + Duration::from_secs_f64((self.slot + 1) as f64 / self.fps as f64)
    }

    /// How far one slot moves the scene, in seconds.
    fn step(&self) -> f32 {
        1.0 / self.fps as f32
    }

    /// A frame drawn at `now`: how many slots to move the scene, each one a
    /// separate `advance(step)` (the scene drops anything over 0.1 s in one
    /// call, and two slots at 15 fps are 0.133 s).
    fn frame(&mut self, now: Instant) -> u32 {
        let slot = (now.saturating_duration_since(self.epoch).as_secs_f64() * self.fps as f64).round() as u64;
        let slots = slot.saturating_sub(self.slot).max(1);
        self.slot += slots;
        let most = (MAX_CATCH_UP * self.fps as f64).ceil() as u64;
        slots.min(most) as u32
    }
}

/// Moves `scene` by `steps` slots of `step` seconds, one `advance` each.
fn move_scene(scene: &mut ReefScene, step: f32, steps: u32) {
    for _ in 0..steps {
        scene.advance(step);
    }
}

fn render_scene(scene: &mut ReefScene, step: f32, steps: u32, interaction: &Interaction, food: Option<f32>) {
    let motion = interaction.motion;
    scene.set_viewer_motion(motion.active.then_some((motion.x, motion.y)), motion.startle);
    scene.show_pinched_hand(interaction.gesture.pinched);
    if let Some(x) = food {
        scene.offer_food(x);
    }
    move_scene(scene, step, steps);
    scene.render();
}

fn random_seed(salt: u64) -> u64 {
    // same range as the Swift version: 1...UInt64.max >> 1
    (random_u64(salt) >> 1).max(1)
}

struct View {
    hwnd: HWND,
    target: Option<WindowTarget>,
    grid: Grid,
    scene: Option<ReefScene>,
    frames: u64,
    /// the monitor's DPI when the window can't tell (0: ask the window)
    dpi: u32,
    /// the monitor, in physical screen coordinates (full screen or wallpaper)
    screen: RECT,
    /// hidden behind a maximized or full-screen window, so not drawn
    covered: bool,
}

impl View {
    fn new(hwnd: HWND) -> View {
        View {
            hwnd,
            target: None,
            grid: Grid::new(),
            scene: None,
            frames: 0,
            dpi: 0,
            screen: RECT::default(),
            covered: false,
        }
    }

    fn prepare_target(&mut self, gpu: &Gpu) -> Result<Option<(u32, u32)>> {
        if self.covered {
            return Ok(None);
        }
        let mut rc = RECT::default();
        if unsafe { GetClientRect(self.hwnd, &mut rc) }.is_err() {
            return Ok(None);
        }
        let (w, h) = ((rc.right - rc.left).max(0) as u32, (rc.bottom - rc.top).max(0) as u32);
        if w < 16 || h < 16 {
            return Ok(None);
        }
        match &mut self.target {
            Some(target) => target.resize(gpu, w, h)?,
            None => self.target = Some(WindowTarget::new(gpu, self.hwnd, w, h)?),
        }
        Ok(Some((w, h)))
    }
}

#[derive(Clone, Copy)]
struct CanvasLayout {
    bounds: RECT,
    reference: RECT,
    top: RECT,
    seam: Option<i32>,
}

impl CanvasLayout {
    fn from_monitors(monitors: &[RECT]) -> Option<Self> {
        let [first, _, ..] = monitors else { return None };
        let area = |r: &RECT| i64::from(r.right - r.left) * i64::from(r.bottom - r.top);
        let bounds = monitors.iter().fold(*first, |r, m| RECT {
            left: r.left.min(m.left),
            top: r.top.min(m.top),
            right: r.right.max(m.right),
            bottom: r.bottom.max(m.bottom),
        });

        // Disconnected displays keep separate reefs so the fish doesn't have
        // to disappear into an unviewable gap between them.
        let mut reached = vec![false; monitors.len()];
        let mut open = vec![0];
        reached[0] = true;
        while let Some(i) = open.pop() {
            let a = monitors[i];
            for (j, b) in monitors.iter().enumerate() {
                let x = a.right.min(b.right) - a.left.max(b.left);
                let y = a.bottom.min(b.bottom) - a.top.max(b.top);
                if !reached[j] && (x > 0 && y >= 0 || y > 0 && x >= 0) {
                    reached[j] = true;
                    open.push(j);
                }
            }
        }
        if !reached.into_iter().all(|r| r) {
            return None;
        }

        let bottom = *monitors.iter().filter(|m| m.bottom == bounds.bottom).max_by_key(|m| area(m))?;
        let top = *monitors.iter().filter(|m| m.top == bounds.top).min_by_key(|m| m.left)?;
        let stacked =
            monitors.iter().any(|m| m.bottom == bottom.top && m.right.min(bottom.right) > m.left.max(bottom.left));
        let reference = if stacked { bottom } else { *monitors.iter().max_by_key(|m| area(m))? };
        let seam = stacked.then_some(bottom.top - bounds.top);
        Some(Self { bounds, reference, top, seam })
    }

    fn dimensions(self) -> (u32, u32) {
        ((self.bounds.right - self.bounds.left) as u32, (self.bounds.bottom - self.bounds.top) as u32)
    }

    fn cell_width(self, size: f64) -> u32 {
        let (w, h) = self.dimensions();
        let (rw, rh) = (self.reference.right - self.reference.left, self.reference.bottom - self.reference.top);
        let limit = ((f64::from(w) * f64::from(h) / (2.0 * MAX_CANVAS_CELLS)).sqrt().ceil()) as u32;
        cell_width(rw as u32, rh as u32, 1.0, size).max(limit)
    }

    fn crop(self, screen: RECT, w: u32, h: u32) -> Viewport {
        Viewport { x: screen.left - self.bounds.left, y: screen.top - self.bounds.top, w, h }
    }

    fn food_x(self, x: f32) -> f32 {
        if self.seam.is_none() {
            return x;
        }
        let width = (self.top.right - self.top.left) as f32;
        let local_x = (x + 1.0) * 0.5 * width;
        let canvas_x = (self.top.left - self.bounds.left) as f32 + local_x;
        canvas_x * 2.0 / self.dimensions().0 as f32 - 1.0
    }
}

struct SharedReef {
    layout: CanvasLayout,
    grid: Grid,
    scene: Option<ReefScene>,
}

struct App {
    mode: Mode,
    gpu: Gpu,
    views: Vec<View>,
    shared: Option<SharedReef>,
    settings: Settings,
    camera: Option<Camera>,
    music: Option<Music>,
    music_attempted: bool,
    /// true when `ASCIIREEF_BATTERY` decides, so the power source isn't watched
    battery_forced: bool,
    power: Vec<HPOWERNOTIFY>,
    seeds: u64,
    wall: Option<Wallpaper>,
}

fn monitor_rects() -> Vec<RECT> {
    unsafe extern "system" fn each(mon: HMONITOR, _: HDC, _: *mut RECT, data: LPARAM) -> BOOL {
        let list = &mut *(data.0 as *mut Vec<RECT>);
        let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        if GetMonitorInfoW(mon, &mut mi).as_bool() {
            list.push(mi.rcMonitor);
        }
        TRUE
    }
    let mut rects: Vec<RECT> = Vec::new();
    unsafe {
        let _ = EnumDisplayMonitors(None, None, Some(each), LPARAM(&mut rects as *mut Vec<RECT> as isize));
    }
    rects
}

fn window_alive(h: HWND) -> bool {
    unsafe { IsWindow(Some(h)) }.as_bool()
}

fn dark_title(hwnd: HWND) {
    let on = BOOL(1);
    unsafe {
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            &on as *const BOOL as *const _,
            std::mem::size_of::<BOOL>() as u32,
        );
    }
}

impl App {
    fn create_windows(&mut self) -> Result<()> {
        let hinst: HINSTANCE = unsafe { GetModuleHandleW(None)? }.into();
        match self.mode {
            Mode::Full => {
                let rects = monitor_rects();
                for r in &rects {
                    let hwnd = unsafe {
                        CreateWindowExW(
                            WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
                            CLASS,
                            w!("ASCII Reef"),
                            WS_POPUP | WS_VISIBLE,
                            r.left,
                            r.top,
                            r.right - r.left,
                            r.bottom - r.top,
                            None,
                            None,
                            Some(hinst),
                            None,
                        )?
                    };
                    let mut view = View::new(hwnd);
                    view.screen = *r;
                    self.views.push(view);
                }
                if let Some(first) = self.views.first() {
                    unsafe {
                        let _ = SetForegroundWindow(first.hwnd);
                    }
                }
                self.shared = CanvasLayout::from_monitors(&rects).map(|layout| SharedReef {
                    layout,
                    grid: Grid::new(),
                    scene: None,
                });
                log::info(format!("full screen on {} monitor(s): {:?}", rects.len(), rects));
            }
            Mode::Preview(parent) => {
                let mut rc = RECT::default();
                unsafe {
                    // Work in the dialog's DPI mode (Windows won't mix modes
                    // across a parent and child), then measure it in that mode.
                    SetThreadDpiAwarenessContext(GetWindowDpiAwarenessContext(parent));
                    GetClientRect(parent, &mut rc)?;
                }
                let hwnd = unsafe {
                    CreateWindowExW(
                        WINDOW_EX_STYLE(0),
                        CLASS,
                        w!("ASCII Reef"),
                        WS_CHILD | WS_VISIBLE | WS_DISABLED,
                        0,
                        0,
                        rc.right - rc.left,
                        rc.bottom - rc.top,
                        Some(parent),
                        None,
                        Some(hinst),
                        None,
                    )?
                };
                self.views.push(View::new(hwnd));
                log::info(format!("preview in {:?}, {}x{}", parent, rc.right, rc.bottom));
            }
            Mode::Window => {
                let dpi = unsafe { windows::Win32::UI::HiDpi::GetDpiForSystem() }.max(96);
                let (cw, ch) = (1280 * dpi as i32 / 96, 800 * dpi as i32 / 96);
                let mut r = RECT { left: 0, top: 0, right: cw, bottom: ch };
                unsafe {
                    let _ = AdjustWindowRectExForDpi(&mut r, WS_OVERLAPPEDWINDOW, false, WINDOW_EX_STYLE(0), dpi);
                }
                let hwnd = unsafe {
                    CreateWindowExW(
                        WINDOW_EX_STYLE(0),
                        CLASS,
                        w!("ASCII Reef"),
                        WS_OVERLAPPEDWINDOW,
                        CW_USEDEFAULT,
                        CW_USEDEFAULT,
                        r.right - r.left,
                        r.bottom - r.top,
                        None,
                        None,
                        Some(hinst),
                        None,
                    )?
                };
                dark_title(hwnd);
                unsafe {
                    let _ = ShowWindow(hwnd, SW_SHOWNORMAL);
                }
                self.views.push(View::new(hwnd));
            }
            Mode::Wallpaper => self.attach(hinst),
        }
        if self.power.is_empty() {
            // the wallpaper's windows come and go with Explorer; its tray window stays
            let owner = self.wall.as_ref().map(|w| w.tray).or(self.views.first().map(|v| v.hwnd));
            if let Some(owner) = owner {
                let h = HANDLE(owner.0);
                let display = (matches!(self.mode, Mode::Full | Mode::Wallpaper)
                    || (self.mode == Mode::Window && self.settings.camera))
                    .then_some(&GUID_CONSOLE_DISPLAY_STATE);
                let source = (!self.battery_forced).then_some(&GUID_ACDC_POWER_SOURCE);
                for guid in [display, source].into_iter().flatten() {
                    match unsafe { RegisterPowerSettingNotification(h, guid, DEVICE_NOTIFY_WINDOW_HANDLE) } {
                        Ok(p) => self.power.push(p),
                        Err(e) => log::warn(format!("no power notifications for {guid:?}: {e}")),
                    }
                }
            }
        }
        Ok(())
    }

    fn destroy_windows(&mut self) {
        for p in self.power.drain(..) {
            unsafe {
                let _ = UnregisterPowerSettingNotification(p);
            }
        }
        self.drop_views();
    }

    fn drop_views(&mut self) {
        self.shared = None;
        FLAGS.with(|f| f.tearing_down.set(true));
        for v in self.views.drain(..) {
            drop(v.target);
            unsafe {
                let _ = DestroyWindow(v.hwnd);
            }
        }
        FLAGS.with(|f| f.tearing_down.set(false));
    }

    /// Wallpaper: a window behind the desktop icons on every monitor. Without
    /// Explorer's desktop there are no windows, and the loop tries again.
    fn attach(&mut self, hinst: HINSTANCE) {
        let Some(wall) = &mut self.wall else { return };
        let Some(desk) = Desktop::find() else { return };
        // work in Explorer's DPI mode, as the preview does in the dialog's
        unsafe {
            SetThreadDpiAwarenessContext(GetWindowDpiAwarenessContext(desk.parent()));
        }
        let rects = monitor_rects();
        // a window create_view destroys itself after a failure isn't a lost desktop
        FLAGS.with(|f| f.tearing_down.set(true));
        for r in &rects {
            match desk.create_view(hinst, CLASS, *r) {
                Ok(hwnd) => {
                    let mut v = View::new(hwnd);
                    v.dpi = wallpaper::monitor_dpi(r);
                    v.screen = *r;
                    self.views.push(v);
                }
                Err(e) => log::warn(format!("cannot put a window behind the icons on {r:?}: {e}")),
            }
        }
        FLAGS.with(|f| f.tearing_down.set(false));
        log::info(format!(
            "wallpaper ({:?} desktop) on {} of {} monitor(s): {:?}",
            desk.layout,
            self.views.len(),
            rects.len(),
            rects
        ));
        if self.views.len() < rects.len() {
            wall.retry.failed(Instant::now());
            log::info(format!("trying the missing monitors again in {} s", wall.retry.wait().as_secs()));
        } else {
            wall.retry.succeeded();
        }
        wall.ever_attached |= !self.views.is_empty();
        wall.desktop = Some(desk);
    }

    fn detach(&mut self) {
        let frames: Vec<u64> = self.views.iter().map(|v| v.frames).collect();
        self.drop_views();
        if let Some(d) = self.wall.as_mut().and_then(|w| w.desktop.take()) {
            d.detached();
            log::info(format!("detached after frames per window {frames:?}"));
        }
    }

    /// Nothing to draw: no desktop, paused, locked, the displays off, or every monitor covered.
    fn wallpaper_idle(&self) -> bool {
        self.views.is_empty()
            || wallpaper::paused()
            || FLAGS.with(|f| f.display_off.get())
            || self.views.iter().all(|v| v.covered)
    }

    /// The wallpaper's housekeeping: settings changes, Explorer restarts,
    /// display changes and covered monitors. Returns the frame rate to use.
    fn wallpaper_tick(&mut self, hinst: HINSTANCE, battery: bool) -> u32 {
        let now = Instant::now();
        let Some(wall) = &mut self.wall else { return frame_rate(self.settings.frame_rate, false, battery) };
        if wall.settings_changed() {
            let s = Settings::load();
            if s != self.settings {
                log::info(format!("settings changed: {s:?}"));
                self.settings = s;
            }
        }
        let due = wallpaper::take_check_now() | (now >= wall.next_check);
        let gone = due && !(wall.desktop.is_some_and(|d| d.alive()) && self.views.iter().all(|v| window_alive(v.hwnd)));
        let retry = due && !gone && wall.retry.due(now);
        let told = FLAGS.with(|f| f.lost.replace(false) | f.display_changed.replace(false));
        if told || gone || retry {
            let had = !self.views.is_empty();
            if told {
                log::info("the desktop changed; attaching again");
            } else if retry {
                log::info("some monitors have no window; attaching again");
            }
            self.detach();
            self.attach(hinst);
            if had && self.views.is_empty() {
                log::info("waiting for Explorer's desktop");
            }
        }
        if due {
            let monitors: Vec<RECT> = self.views.iter().map(|v| v.screen).collect();
            let covered = if monitors.is_empty() { Vec::new() } else { wallpaper::covered(&monitors) };
            for (i, (v, c)) in self.views.iter_mut().zip(covered).enumerate() {
                if v.covered != c {
                    log::info(format!("monitor {i} {}", if c { "covered; not drawing it" } else { "uncovered" }));
                    v.covered = c;
                }
                // a new scale in Display settings comes without a display change
                let dpi = wallpaper::monitor_dpi(&v.screen);
                if dpi != 0 && dpi != v.dpi {
                    log::info(format!("monitor {i} DPI {} -> {dpi}", v.dpi));
                    v.dpi = dpi;
                }
            }
            let wall = self.wall.as_mut().expect("wallpaper");
            if let Some(d) = &wall.desktop {
                d.keep_order();
            }
            wall.keep_icon();
            wall.schedule_check(now);
        }
        frame_rate(self.settings.frame_rate, false, battery)
    }

    fn hide_windows(&self) {
        for v in &self.views {
            unsafe {
                let _ = ShowWindow(v.hwnd, SW_HIDE);
            }
        }
    }

    /// One frame on every window, the scene moved `steps` times by `step`
    /// seconds. False when the GPU went away.
    fn frame(&mut self, step: f32, steps: u32) -> bool {
        let preview = matches!(self.mode, Mode::Preview(_));
        let interaction = self.camera.as_ref().map(Camera::interaction).unwrap_or_default();
        let mut sizes = Vec::with_capacity(self.views.len());
        for view in &mut self.views {
            match view.prepare_target(&self.gpu) {
                Ok(size) => sizes.push(size),
                Err(error) => {
                    log::error(format!("cannot prepare a swap chain: {error}"));
                    return false;
                }
            }
        }
        if self.shared.is_some() {
            return self.frame_shared(step, steps, &interaction, &sizes);
        }
        for (v, size) in self.views.iter_mut().zip(sizes) {
            let Some((w, h)) = size else { continue };
            let dpi = if v.dpi != 0 { v.dpi } else { unsafe { GetDpiForWindow(v.hwnd) } };
            let scale = if dpi == 0 { 1.0 } else { dpi as f64 / 96.0 };
            let size = self.settings.char_size as f64 / 100.0;
            let resized = match v.grid.layout(&self.gpu, w, h, scale, size) {
                Ok(r) => r,
                Err(e) => {
                    log::error(format!("layout for {w}x{h} failed: {e}"));
                    return false;
                }
            };
            let stale = match &v.scene {
                None => true,
                Some(s) => s.cols != v.grid.cols || s.rows != v.grid.rows || s.time > SCENE_HOURS * 3600.0,
            };
            if resized || stale {
                self.seeds += 1;
                let seed = random_seed(self.seeds);
                v.scene = Some(ReefScene::new(v.grid.cols, v.grid.rows, v.grid.cell_aspect(), seed));
                log::info(format!(
                    "scene {}x{} cells of {}x{} px ({}), seed {seed}",
                    v.grid.cols, v.grid.rows, v.grid.cell_w, v.grid.cell_h, v.grid.font
                ));
            }
            let (Some(scene), Some(target)) = (&mut v.scene, &v.target) else { continue };
            // the status line needs room; never in the preview box
            let thumbnail = (w as f64) / scale < 520.0 || (h as f64) / scale < 340.0;
            scene.show_hud = self.settings.status_line && !thumbnail && !preview;
            render_scene(scene, step, steps, &interaction, interaction.gesture.food);
            match target.rtv() {
                Some(rtv) => {
                    v.grid.draw(&self.gpu, scene, self.settings.theme, rtv);
                }
                None => target.clear(&self.gpu),
            }
            if !target.present() {
                log::warn("the GPU was removed or reset");
                return false;
            }
            v.frames += 1;
        }
        true
    }

    fn frame_shared(&mut self, step: f32, steps: u32, interaction: &Interaction, sizes: &[Option<(u32, u32)>]) -> bool {
        let Some(shared) = &mut self.shared else { return false };
        if sizes.iter().all(Option::is_none) {
            return true;
        }
        let layout = shared.layout;
        let (w, h) = layout.dimensions();
        let cell_w = layout.cell_width(self.settings.char_size as f64 / 100.0);
        let grid = &mut shared.grid;
        if let Err(error) = grid.layout_canvas(&self.gpu, w, h, cell_w) {
            log::warn(format!("shared reef layout failed, using a reef on each display: {error}"));
            self.shared = None;
            return true;
        }
        let changed = shared
            .scene
            .as_ref()
            .is_none_or(|s| s.cols != grid.cols || s.rows != grid.rows || s.time > SCENE_HOURS * 3600.0);
        if changed {
            self.seeds += 1;
            let seed = random_seed(self.seeds);
            let (cols, rows, aspect) = (grid.cols, grid.rows, grid.cell_aspect());
            let mut scene = match layout.seam {
                Some(seam) => ReefScene::new_spanning(cols, rows, aspect, seed, grid.row_at(seam)),
                None => ReefScene::new(cols, rows, aspect, seed),
            };
            let hud_col = grid.column_at(layout.top.left - layout.bounds.left).ceil().max(0.0) as usize;
            scene.set_hud_origin(hud_col, 0);
            shared.scene = Some(scene);
            log::info(format!("shared reef {w}x{h} px, {cols}x{rows} cells, seam {:?}, seed {seed}", layout.seam));
        }
        let Some(scene) = &mut shared.scene else { return false };
        scene.show_hud = self.settings.status_line;
        let food = interaction.gesture.food.map(|x| layout.food_x(x));
        render_scene(scene, step, steps, interaction, food);
        if !grid.upload_frame(&self.gpu, scene) {
            return false;
        }
        for (view, size) in self.views.iter_mut().zip(sizes) {
            let (Some((w, h)), Some(target)) = (size, &view.target) else { continue };
            if let Some(rtv) = target.rtv() {
                let crop = layout.crop(view.screen, *w, *h);
                grid.draw_cropped(&self.gpu, scene.time, self.settings.theme, rtv, crop);
            } else {
                target.clear(&self.gpu);
            }
            if !target.present() {
                log::warn("the GPU was removed or reset");
                return false;
            }
            view.frames += 1;
        }
        true
    }

    fn update_music_permission(&mut self, battery: bool) -> bool {
        // The small preview and the live wallpaper are always silent.
        if !self.settings.music || !matches!(self.mode, Mode::Full | Mode::Window) {
            return false;
        }
        let quiet = self.settings.quiet_hours && self.settings.is_quiet_at(local_minute());
        if !quiet && !battery {
            return true;
        }
        if let Some(music) = self.music.take() {
            if quiet {
                log::info("music: quiet hours started");
                music.stop_now();
            } else {
                music.fade_out(0.4);
            }
        }
        // Start once when music is next allowed, even if an earlier start failed.
        self.music_attempted = false;
        false
    }

    fn tick_music(&mut self) {
        if !self.music_attempted {
            self.music_attempted = true;
            self.music = Music::start(self.settings.gain(), random_u64(0x6d_75_73_69_63));
        }
        if let Some(music) = &mut self.music {
            music.tick();
        }
    }

    /// Build the device and every swap chain again after a device loss.
    fn recover(&mut self) -> bool {
        for v in &mut self.views {
            v.target = None;
            v.grid = Grid::new();
        }
        if let Some(shared) = &mut self.shared {
            shared.grid = Grid::new();
        }
        match Gpu::new(false) {
            Ok(g) => {
                log::info(format!("new device: {} ({})", g.adapter, g.kind));
                self.gpu = g;
                true
            }
            Err(e) => {
                log::error(format!("cannot get the GPU back: {e}"));
                false
            }
        }
    }
}

fn register_class() -> Result<()> {
    let hinst: HINSTANCE = unsafe { GetModuleHandleW(None)? }.into();
    let icon = unsafe { LoadIconW(Some(hinst), PCWSTR(std::ptr::without_provenance(1))) }.unwrap_or_default();
    let wc = WNDCLASSEXW {
        cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
        style: CS_HREDRAW | CS_VREDRAW,
        lpfnWndProc: Some(wndproc),
        hInstance: hinst,
        hIcon: icon,
        hIconSm: icon,
        hCursor: unsafe { LoadCursorW(None, IDC_ARROW) }.unwrap_or_default(),
        hbrBackground: HBRUSH(unsafe { GetStockObject(BLACK_BRUSH) }.0),
        lpszClassName: CLASS,
        ..Default::default()
    };
    if unsafe { RegisterClassExW(&wc) } == 0 {
        return Err(windows::core::Error::from_thread());
    }
    Ok(())
}

/// A start-up failure: logged, and shown when the user started the wallpaper.
fn fatal(mode: Mode, text: String) -> i32 {
    log::error(&text);
    if mode == Mode::Wallpaper {
        crate::message_box(&format!("ASCII Reef can't start the wallpaper.\n\n{text}"));
    }
    1
}

pub fn run(mode: Mode) -> i32 {
    let full = mode == Mode::Full;
    let wallpaper = mode == Mode::Wallpaper;
    FLAGS.with(|f| {
        f.full.set(full);
        f.window.set(mode == Mode::Window);
        f.wallpaper.set(wallpaper);
    });

    if full || wallpaper {
        // the system can start a second screen saver, and a second wallpaper
        // would draw over the first; one is enough
        let name = if full { w!("Local\\AsciiReef.Saver") } else { w!("Local\\AsciiReef.Wallpaper") };
        let m = unsafe { CreateMutexW(None, false, name) };
        let running = match &m {
            Ok(_) => (unsafe { GetLastError() }) == ERROR_ALREADY_EXISTS,
            // made by a copy running as administrator: this one may not open it
            Err(e) => e.code() == ERROR_ACCESS_DENIED.to_hresult(),
        };
        if running {
            log::info("already running");
            return 0;
        }
        // keep the handle open for the life of the process
        std::mem::forget(m);
    }
    if let Mode::Preview(parent) = mode {
        if !unsafe { IsWindow(Some(parent)) }.as_bool() {
            log::warn(format!("preview window {parent:?} does not exist"));
            return 1;
        }
    }

    let settings = Settings::load();
    let battery_forced = battery_override();
    FLAGS.with(|f| f.on_battery.set(battery_forced.unwrap_or_else(on_battery_now)));
    let force_warp = std::env::var_os("ASCIIREEF_WARP").is_some();
    let gpu = match Gpu::new(force_warp) {
        Ok(g) => g,
        Err(e) => return fatal(mode, format!("no Direct3D 11 device: {e}")),
    };
    log::info(format!(
        "start {:?}, {} ({}), settings {:?}, version {}",
        mode,
        gpu.adapter,
        gpu.kind,
        settings,
        ascii_reef::VERSION
    ));
    if let Err(e) = register_class() {
        return fatal(mode, format!("RegisterClassEx failed: {e}"));
    }
    if full {
        FLAGS.with(|f| f.origin.set(cursor()));
        unsafe { ShowCursor(false) };
    }
    grace(Duration::from_millis(1500));

    let mut app = App {
        mode,
        gpu,
        views: Vec::new(),
        shared: None,
        settings,
        camera: None,
        music: None,
        music_attempted: false,
        battery_forced: battery_forced.is_some(),
        power: Vec::new(),
        seeds: 0,
        wall: None,
    };
    if wallpaper {
        match Wallpaper::start() {
            Ok(w) => app.wall = Some(w),
            Err(e) => return fatal(mode, format!("cannot make the tray icon's window: {e}")),
        }
    }
    let close = |mut app: App| {
        app.destroy_windows();
        if let Some(w) = app.wall.take() {
            w.end();
        }
    };
    if let Err(e) = app.create_windows() {
        close(app);
        return fatal(mode, format!("cannot create the window: {e}"));
    }
    if app.views.is_empty() {
        if !wallpaper {
            log::error("no monitors to draw on");
            return 1;
        }
        log::info("no Explorer desktop to draw on yet; trying again every second");
    }

    let timer = unsafe {
        CreateWaitableTimerExW(None, PCWSTR::null(), CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, TIMER_ALL_ACCESS.0)
            .or_else(|_| CreateWaitableTimerExW(None, PCWSTR::null(), 0, TIMER_ALL_ACCESS.0))
    };
    let timer = match timer {
        Ok(t) => t,
        Err(e) => {
            close(app);
            return fatal(mode, format!("no timer: {e}"));
        }
    };

    let hinst: HINSTANCE = unsafe { GetModuleHandleW(None) }.map(Into::into).unwrap_or_default();
    let preview = matches!(mode, Mode::Preview(_));
    let mut battery = FLAGS.with(|f| f.on_battery.get());
    let mut pacer = Pacer::new(frame_rate(app.settings.frame_rate, preview, battery), Instant::now());
    log::info(format!("{} frames per second{}", pacer.fps, if battery { ", on battery" } else { "" }));
    let started = Instant::now();
    let mut code = 0;
    let mut msg = MSG::default();
    // wallpaper: nothing to draw, so wake up only for the next look around
    let mut idle = false;
    let camera_enabled = settings.camera && matches!(mode, Mode::Full | Mode::Window);
    let mut camera_attempted = false;
    'run: loop {
        let next = match &app.wall {
            Some(w) if idle => w.next_check,
            _ => pacer.next(),
        };
        let wait = next.saturating_duration_since(Instant::now());
        if !wait.is_zero() {
            // negative: relative, in 100 ns units
            let due = -((wait.as_nanos() / 100) as i64).max(1);
            let settings_event = app.wall.as_ref().and_then(|w| w.settings_event());
            let handles = [timer, settings_event.unwrap_or_default()];
            let count = if settings_event.is_some() { 2 } else { 1 };
            unsafe {
                let _ = SetWaitableTimer(timer, &due, 0, None, None, false);
                MsgWaitForMultipleObjectsEx(Some(&handles[..count]), INFINITE, QS_ALLINPUT, MWMO_INPUTAVAILABLE);
            }
        }
        while unsafe { PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE) }.as_bool() {
            if msg.message == WM_QUIT {
                break 'run;
            }
            unsafe {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        if let Mode::Preview(parent) = mode {
            if !unsafe { IsWindow(Some(parent)) }.as_bool() {
                break 'run;
            }
        }
        if full && FLAGS.with(|f| f.display_changed.replace(false)) {
            log::info("displays changed; making the windows again");
            grace(Duration::from_millis(1500));
            app.destroy_windows();
            if let Err(e) = app.create_windows() {
                log::error(format!("cannot create the windows again: {e}"));
                code = 1;
                break 'run;
            }
        }
        if battery != FLAGS.with(|f| f.on_battery.get()) {
            battery = !battery;
            pacer = Pacer::new(frame_rate(app.settings.frame_rate, preview, battery), Instant::now());
            log::info(format!(
                "{}: {} frames per second",
                if battery { "on battery" } else { "on AC power" },
                pacer.fps
            ));
        }
        if wallpaper {
            let fps = app.wallpaper_tick(hinst, battery);
            if app.wall.as_ref().is_some_and(|w| w.gave_up()) {
                code = fatal(
                    mode,
                    "There's no Windows desktop to draw on. The wallpaper needs Explorer as the shell.".into(),
                );
                break 'run;
            }
            if app.wallpaper_idle() {
                if !idle {
                    log::info("nothing to draw; waiting");
                    idle = true;
                }
                continue;
            }
            if idle || fps != pacer.fps {
                log::info(format!("drawing at {fps} frames per second"));
                idle = false;
                pacer = Pacer::new(fps, Instant::now());
                continue;
            }
        }
        let now = Instant::now();
        if now < pacer.next() {
            continue;
        }
        let slots = pacer.frame(now);
        // Playback can outlive rendering while the monitors are asleep.
        let music_allowed = app.update_music_permission(battery);
        if FLAGS.with(|f| f.display_off.get()) {
            drop(app.camera.take());
            camera_attempted = false;
            continue;
        }
        if !app.frame(pacer.step(), slots) {
            if !app.recover() {
                code = 1;
                break 'run;
            }
            continue;
        }
        if camera_enabled && !camera_attempted {
            camera_attempted = true;
            app.camera = Camera::start();
        }
        if music_allowed {
            app.tick_music();
        }
    }

    // the screen comes back at once; the music fades out behind it
    app.hide_windows();
    drop(app.camera.take());
    let frames: Vec<u64> = app.views.iter().map(|v| v.frames).collect();
    let secs = started.elapsed().as_secs_f64();
    if let Some(m) = app.music.take() {
        log::info(format!("music at {:.1} s, playing {}", m.position(), m.is_playing()));
        m.fade_out(0.4);
    }
    // the desktop's own wallpaper shows again
    app.detach();
    close(app);
    unsafe {
        let _ = CloseHandle(timer);
    }
    log::info(format!("stopped after {secs:.1} s, frames per window {frames:?}"));
    code
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stacked_displays_share_physical_pixels_and_a_seam() {
        let bottom = RECT { left: 0, top: 0, right: 3840, bottom: 2160 };
        let top = RECT { left: 274, top: -1440, right: 3714, bottom: 0 };
        let layout = CanvasLayout::from_monitors(&[bottom, top]).unwrap();
        assert_eq!(layout.dimensions(), (3840, 3600));
        assert_eq!(layout.reference, bottom);
        assert_eq!(layout.seam, Some(1440));
        let lower = layout.crop(bottom, 3840, 2160);
        let upper = layout.crop(top, 3440, 1440);
        assert_eq!((lower.x, lower.y), (0, 1440));
        assert_eq!((upper.x, upper.y), (274, 0));
        assert_eq!(upper.y as u32 + upper.h, lower.y as u32);
        assert!(layout.food_x(-1.0) > -1.0 && layout.food_x(1.0) < 1.0);
    }

    #[test]
    fn adjacent_horizontal_displays_share_a_reef_and_disconnected_displays_do_not() {
        let left = RECT { left: -1280, top: 0, right: 0, bottom: 720 };
        let mut right = RECT { left: 0, top: 180, right: 1600, bottom: 1080 };
        let layout = CanvasLayout::from_monitors(&[left, right]).unwrap();
        assert_eq!(layout.dimensions(), (2880, 1080));
        assert!(layout.seam.is_none());
        assert_eq!(layout.food_x(0.4), 0.4);
        right.left += 20;
        assert!(CanvasLayout::from_monitors(&[left, right]).is_none());
    }

    #[test]
    fn preview_never_runs_faster_than_30() {
        assert_eq!(frame_rate(30, false, false), 30);
        assert_eq!(frame_rate(60, false, false), 60);
        assert_eq!(frame_rate(60, true, false), 30);
        assert_eq!(frame_rate(30, true, false), 30);
        assert_eq!(frame_rate(144, false, false), 60);
    }

    #[test]
    fn battery_runs_at_15() {
        for (setting, preview) in [(30, false), (60, false), (60, true)] {
            assert_eq!(frame_rate(setting, preview, true), 15);
        }
    }

    #[test]
    fn a_frame_on_time_is_a_whole_number_of_scene_steps() {
        let step = 1.0f32 / 60.0;
        for (fps, steps) in [(15u32, 4.0f32), (30, 2.0), (60, 1.0)] {
            let mut scene = ReefScene::new(60, 20, 2.0, 7);
            for frame in 0..3000 {
                let before = scene.time;
                scene.advance(1.0 / fps as f32);
                let n = ((scene.time - before) / step).round();
                assert_eq!(n, steps, "{fps} fps, frame {frame}");
            }
        }
    }

    fn ms(t: f64) -> Duration {
        Duration::from_secs_f64(t / 1000.0)
    }

    #[test]
    fn frames_on_time_move_exactly_one_frame() {
        for fps in [15u32, 30, 60] {
            let t0 = Instant::now();
            let mut p = Pacer::new(fps, t0);
            let interval = 1000.0 / fps as f64;
            for k in 1..5000u64 {
                // the timer wakes up 1% to 45% of a frame late
                let late = interval * (0.01 + 0.44 * ((k * 7919 % 13) as f64 / 12.0));
                let now = t0 + ms(k as f64 * interval + late);
                assert!(now >= p.next(), "{fps} fps frame {k} drawn before it was due");
                assert_eq!(p.frame(now), 1, "{fps} fps frame {k}");
            }
            assert_eq!(p.step(), 1.0 / fps as f32);
        }
    }

    #[test]
    fn a_slow_machine_still_moves_in_real_time() {
        // frames that take longer than the rate allows, on battery (15) and on AC,
        // down to a little under 4 frames per second at every rate
        for (fps, frame_ms) in [
            (15u32, 70.0),
            (15, 80.0),
            (15, 100.0),
            (15, 200.0),
            (15, 260.0),
            (30, 40.0),
            (30, 100.0),
            (30, 260.0),
            (60, 25.0),
            (60, 260.0),
        ] {
            let t0 = Instant::now();
            let mut p = Pacer::new(fps, t0);
            let mut scene = ReefScene::new(60, 20, 2.0, 7);
            let start = scene.time as f64;
            let mut now = t0;
            for _ in 0..(60_000.0 / frame_ms) as usize {
                now = (now + ms(frame_ms)).max(p.next());
                let slots = p.frame(now);
                move_scene(&mut scene, p.step(), slots);
                let real = now.duration_since(t0).as_secs_f64();
                let moved = scene.time as f64 - start;
                // half a frame from rounding to the grid, plus one 60 Hz step held in the scene
                let slack = 0.5 / fps as f64 + 1.0 / 60.0 + 1e-3;
                assert!(
                    (moved - real).abs() <= slack,
                    "{fps} fps, {frame_ms} ms frames: scene {moved} s, real {real} s"
                );
                assert!(p.next() > now, "the next frame is already due");
            }
        }
    }

    #[test]
    fn after_a_stall_the_scene_does_not_race_to_catch_up() {
        let t0 = Instant::now();
        let mut p = Pacer::new(60, t0);
        let now = t0 + ms(10_000.0);
        assert_eq!(p.frame(now), 18, "0.3 s at 60 fps");
        assert!(p.next() > now);
        assert_eq!(p.frame(p.next()), 1);
    }
}
