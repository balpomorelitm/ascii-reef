//! The settings window, opened from Screen Saver Settings. Options are saved
//! as soon as they change.
//!
//! Drawn with Direct2D in a dark theme. Mouse, Tab and Shift+Tab, Up and
//! Down between items, Left and Right (Home, End, Page Up, Page Down) on the
//! sliders and the choices, Space to toggle, Enter or Escape to close.

use std::cell::RefCell;

use windows::core::{w, Result, BOOL, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct2D::Common::{D2D1_ALPHA_MODE_IGNORE, D2D1_COLOR_F, D2D1_PIXEL_FORMAT, D2D_RECT_F};
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_CAPTION_COLOR, DWMWA_USE_IMMERSIVE_DARK_MODE};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::{
    BeginPaint, EndPaint, GetMonitorInfoW, InvalidateRect, MonitorFromPoint, MonitorFromWindow, ScreenToClient, HDC,
    MONITORINFO, MONITOR_DEFAULTTONEAREST, PAINTSTRUCT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::HiDpi::{AdjustWindowRectExForDpi, GetDpiForMonitor, GetDpiForWindow, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows_numerics::Vector2;

use ascii_reef::gpu::Theme;

use crate::log;
use crate::settings::{char_size_from, Settings, CHAR_SIZES, FRAME_RATES, MINUTES_PER_DAY};

pub(crate) const CLASS: PCWSTR = w!("AsciiReefSettings");

// layout, in device independent pixels
const W: f32 = 440.0;
const PAD: f32 = 28.0;
const TRACK_L: f32 = 180.0;
const TRACK_R: f32 = 356.0;
const ROW_TOP: f32 = 66.0;
const ROW_H: f32 = 36.0;
const TIME_L: f32 = 156.0;
const TIME_M: f32 = 288.0;
const TIME_BUTTON_W: f32 = 28.0;
/// The option rows, top to bottom.
const ROWS: [Item; 8] =
    [Item::Music, Item::Volume, Item::QuietHours, Item::Status, Item::Rate, Item::Colors, Item::Size, Item::Camera];
const H: f32 = ROW_TOP + ROW_H * ROWS.len() as f32 + 72.0;

// Catppuccin Mocha, with the clownfish's orange as the accent
const BASE: u32 = 0x1e1e2e;
const SURFACE0: u32 = 0x313244;
const SURFACE1: u32 = 0x45475a;
const SURFACE2: u32 = 0x585b70;
const OVERLAY0: u32 = 0x6c7086;
const OVERLAY1: u32 = 0x7f849c;
const SUBTEXT: u32 = 0xa6adc8;
const TEXT: u32 = 0xcdd6f4;
const RED: u32 = 0xf38ba8;
const ACCENT: u32 = 0xff7e1a;
const ACCENT_HOT: u32 = 0xff9640;
const ACCENT_DOWN: u32 = 0xe66c10;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Item {
    Music,
    Volume,
    QuietHours,
    QuietStart,
    QuietEnd,
    Status,
    Rate,
    Colors,
    Size,
    Camera,
    Done,
}

const ORDER: [Item; 11] = [
    Item::Music,
    Item::Volume,
    Item::QuietHours,
    Item::QuietStart,
    Item::QuietEnd,
    Item::Status,
    Item::Rate,
    Item::Colors,
    Item::Size,
    Item::Camera,
    Item::Done,
];

fn rect(l: f32, t: f32, r: f32, b: f32) -> D2D_RECT_F {
    D2D_RECT_F { left: l, top: t, right: r, bottom: b }
}

fn rgba(hex: u32, a: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F {
        r: ((hex >> 16) & 0xff) as f32 / 255.0,
        g: ((hex >> 8) & 0xff) as f32 / 255.0,
        b: (hex & 0xff) as f32 / 255.0,
        a,
    }
}

fn rgb(hex: u32) -> D2D1_COLOR_F {
    rgba(hex, 1.0)
}

fn inside(r: &D2D_RECT_F, x: f32, y: f32) -> bool {
    x >= r.left && x < r.right && y >= r.top && y < r.bottom
}

fn row(item: Item) -> D2D_RECT_F {
    if item == Item::Done {
        return rect(W - PAD - 92.0, H - 22.0 - 34.0, W - PAD, H - 22.0);
    }
    let slot = match item {
        Item::QuietStart | Item::QuietEnd => Item::QuietHours,
        _ => item,
    };
    let k = ROWS.iter().position(|&i| i == slot).unwrap_or(0) as f32;
    let (l, r) = match item {
        Item::QuietHours => (16.0, TIME_L),
        Item::QuietStart => (TIME_L, TIME_M),
        Item::QuietEnd => (TIME_M, W - 16.0),
        _ => (16.0, W - 16.0),
    };
    rect(l, ROW_TOP + ROW_H * k, r, ROW_TOP + ROW_H * (k + 1.0))
}

/// Segment `i` of `n` in a choice row; `segment(item, 0, 1)` is the whole control.
fn segment(item: Item, i: usize, n: usize) -> D2D_RECT_F {
    let y = mid(&row(item));
    let w = (W - PAD - TRACK_L) / n as f32;
    let l = TRACK_L + w * i as f32;
    rect(l, y - 13.0, l + w, y + 13.0)
}

fn time_stepper(item: Item) -> D2D_RECT_F {
    let r = row(item);
    rect(r.left + 4.0, r.top + 2.0, r.right - 4.0, r.bottom - 2.0)
}

fn time_button(item: Item, i: usize) -> D2D_RECT_F {
    let r = time_stepper(item);
    let l = if i == 0 { r.left } else { r.right - TIME_BUTTON_W };
    rect(l, r.top, l + TIME_BUTTON_W, r.bottom)
}

fn mid(r: &D2D_RECT_F) -> f32 {
    (r.top + r.bottom) / 2.0
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

struct Formats {
    title: IDWriteTextFormat,
    body: IDWriteTextFormat,
    value: IDWriteTextFormat,
    small: IDWriteTextFormat,
    button: IDWriteTextFormat,
    choice: IDWriteTextFormat,
    mono: IDWriteTextFormat,
}

fn format(
    dw: &IDWriteFactory,
    family: PCWSTR,
    weight: DWRITE_FONT_WEIGHT,
    size: f32,
    align: DWRITE_TEXT_ALIGNMENT,
) -> Result<IDWriteTextFormat> {
    unsafe {
        let f = dw.CreateTextFormat(
            family,
            None::<&IDWriteFontCollection>,
            weight,
            DWRITE_FONT_STYLE_NORMAL,
            DWRITE_FONT_STRETCH_NORMAL,
            size,
            w!("en-us"),
        )?;
        f.SetTextAlignment(align)?;
        f.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
        f.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
        Ok(f)
    }
}

impl Formats {
    fn new(dw: &IDWriteFactory) -> Result<Formats> {
        let ui = w!("Segoe UI");
        Ok(Formats {
            title: format(dw, ui, DWRITE_FONT_WEIGHT_SEMI_BOLD, 20.0, DWRITE_TEXT_ALIGNMENT_LEADING)?,
            body: format(dw, ui, DWRITE_FONT_WEIGHT_NORMAL, 14.0, DWRITE_TEXT_ALIGNMENT_LEADING)?,
            value: format(dw, ui, DWRITE_FONT_WEIGHT_NORMAL, 13.0, DWRITE_TEXT_ALIGNMENT_TRAILING)?,
            small: format(dw, ui, DWRITE_FONT_WEIGHT_NORMAL, 12.0, DWRITE_TEXT_ALIGNMENT_LEADING)?,
            button: format(dw, ui, DWRITE_FONT_WEIGHT_SEMI_BOLD, 14.0, DWRITE_TEXT_ALIGNMENT_CENTER)?,
            choice: format(dw, ui, DWRITE_FONT_WEIGHT_SEMI_BOLD, 13.0, DWRITE_TEXT_ALIGNMENT_CENTER)?,
            mono: format(dw, w!("Cascadia Mono"), DWRITE_FONT_WEIGHT_NORMAL, 15.0, DWRITE_TEXT_ALIGNMENT_TRAILING)?,
        })
    }
}

/// What a message handler wants done once the state is no longer borrowed
/// (these calls send messages of their own).
enum After {
    Nothing,
    Close,
    Move(RECT),
}

struct Ui {
    hwnd: HWND,
    owner: Option<HWND>,
    d2d: ID2D1Factory,
    fonts: Formats,
    round: ID2D1StrokeStyle,
    rt: Option<(ID2D1DCRenderTarget, ID2D1SolidColorBrush)>,
    s: Settings,
    focus: Item,
    hover: Option<Item>,
    /// the segment of a choice row under the mouse
    hover_segment: Option<usize>,
    pressed: Option<Item>,
    /// the slider following the mouse
    dragging: Option<Item>,
    keys: bool,
    tracking: bool,
    dpi: f32,
    error: bool,
    painted: bool,
}

thread_local! {
    static UI: RefCell<Option<Ui>> = const { RefCell::new(None) };
}

impl Ui {
    fn enabled(&self, item: Item) -> bool {
        match item {
            Item::Volume => self.s.music,
            Item::QuietStart | Item::QuietEnd => self.s.quiet_hours,
            _ => true,
        }
    }

    fn to_dip(&self, lp: LPARAM) -> (f32, f32) {
        let x = (lp.0 & 0xffff) as i16 as f32;
        let y = ((lp.0 >> 16) & 0xffff) as i16 as f32;
        let k = 96.0 / self.dpi;
        (x * k, y * k)
    }

    fn hit(&self, x: f32, y: f32) -> Option<Item> {
        ORDER.into_iter().find(|&i| self.enabled(i) && inside(&row(i), x, y))
    }

    fn redraw(&self) {
        unsafe {
            let _ = InvalidateRect(Some(self.hwnd), None, false);
        }
    }

    fn save(&mut self) {
        match self.s.save() {
            Ok(()) => self.error = false,
            Err(e) => {
                log::error(format!("cannot save the settings: {e}"));
                self.error = true;
            }
        }
        self.redraw();
    }

    /// A slider row's value and range, or None for other rows.
    fn slider(&self, item: Item) -> Option<(i32, i32, i32)> {
        match item {
            Item::Volume => Some((self.s.volume as i32, 0, 100)),
            Item::Size => Some((self.s.char_size as i32, *CHAR_SIZES.start() as i32, *CHAR_SIZES.end() as i32)),
            _ => None,
        }
    }

    /// How far a slider moves for Left and Right (and a wheel notch), and
    /// for Page Up and Page Down.
    fn steps(item: Item) -> (i32, i32) {
        if item == Item::Size {
            (10, 25)
        } else {
            (5, 10)
        }
    }

    fn set_slider(&mut self, item: Item, v: i32) {
        match item {
            Item::Volume => {
                let v = v.clamp(0, 100) as u32;
                if v != self.s.volume {
                    self.s.volume = v;
                    self.save();
                }
            }
            Item::Size => {
                let v = char_size_from(v.max(0) as u32);
                if v != self.s.char_size {
                    self.s.char_size = v;
                    self.save();
                }
            }
            _ => {}
        }
    }

    /// The slider value under `x`; the character size moves in 5% steps.
    fn slider_at(&mut self, item: Item, x: f32) {
        if let Some((_, lo, hi)) = self.slider(item) {
            let k = ((x - TRACK_L) / (TRACK_R - TRACK_L)).clamp(0.0, 1.0);
            let v = lo as f32 + k * (hi - lo) as f32;
            let snap = if item == Item::Size { 5.0 } else { 1.0 };
            self.set_slider(item, ((v / snap).round() * snap) as i32);
        }
    }

    /// The selected segment of a choice row, and how many it has.
    fn choice(&self, item: Item) -> (usize, usize) {
        match item {
            Item::Rate => (FRAME_RATES.iter().position(|&r| r == self.s.frame_rate).unwrap_or(0), FRAME_RATES.len()),
            Item::Colors => (self.s.theme.index() as usize, Theme::ALL.len()),
            _ => (0, 0),
        }
    }

    fn choose(&mut self, item: Item, i: usize) {
        match item {
            Item::QuietStart | Item::QuietEnd => {
                let step = Ui::time_step();
                self.adjust_quiet_time(item, if i == 0 { -step } else { step });
            }
            Item::Rate => {
                let r = FRAME_RATES[i.min(FRAME_RATES.len() - 1)];
                if r != self.s.frame_rate {
                    self.s.frame_rate = r;
                    self.save();
                }
            }
            Item::Colors => {
                let t = Theme::ALL[i.min(Theme::ALL.len() - 1)];
                if t != self.s.theme {
                    self.s.theme = t;
                    self.save();
                }
            }
            _ => {}
        }
    }

    fn segment_at(&self, item: Item, x: f32, y: f32) -> Option<usize> {
        if matches!(item, Item::QuietStart | Item::QuietEnd) {
            return (0..2).find(|&i| inside(&time_button(item, i), x, y));
        }
        let (_, n) = self.choice(item);
        (0..n).find(|&i| inside(&segment(item, i, n), x, y))
    }

    fn time_step() -> i32 {
        if unsafe { GetKeyState(VK_SHIFT.0 as i32) } < 0 {
            1
        } else {
            15
        }
    }

    fn adjust_quiet_time(&mut self, item: Item, minutes: i32) {
        let time = match item {
            Item::QuietStart => &mut self.s.quiet_start,
            Item::QuietEnd => &mut self.s.quiet_end,
            _ => return,
        };
        *time = (i32::from(*time) + minutes).rem_euclid(i32::from(MINUTES_PER_DAY)) as u16;
        self.save();
    }

    fn activate(&mut self, item: Item) -> After {
        match item {
            Item::Music => {
                self.s.music = !self.s.music;
                self.save();
            }
            Item::QuietHours => {
                self.s.quiet_hours = !self.s.quiet_hours;
                self.save();
            }
            Item::Status => {
                self.s.status_line = !self.s.status_line;
                self.save();
            }
            Item::Camera => {
                self.s.camera = !self.s.camera;
                self.save();
            }
            Item::Rate | Item::Colors => {
                let (i, n) = self.choice(item);
                self.choose(item, (i + 1) % n);
            }
            Item::Done => return After::Close,
            Item::Volume | Item::Size | Item::QuietStart | Item::QuietEnd => {}
        }
        After::Nothing
    }

    fn move_focus(&mut self, step: isize) {
        let n = ORDER.len() as isize;
        let mut i = ORDER.iter().position(|&x| x == self.focus).unwrap_or(0) as isize;
        for _ in 0..n {
            i = (i + step).rem_euclid(n);
            if self.enabled(ORDER[i as usize]) {
                break;
            }
        }
        self.focus = ORDER[i as usize];
        self.keys = true;
        self.redraw();
    }

    fn key(&mut self, vk: VIRTUAL_KEY) -> After {
        let item = self.focus;
        let slider = self.slider(item).filter(|_| self.enabled(item));
        let on_slider = slider.is_some();
        let (v, lo, hi) = slider.unwrap_or_default();
        let (small, page) = Ui::steps(item);
        let (chosen, choices) = self.choice(item);
        let on_choice = choices > 0;
        let on_time = matches!(item, Item::QuietStart | Item::QuietEnd) && self.enabled(item);
        match vk {
            VK_TAB => {
                let back = unsafe { GetKeyState(VK_SHIFT.0 as i32) } < 0;
                self.move_focus(if back { -1 } else { 1 });
            }
            VK_UP => self.move_focus(-1),
            VK_DOWN => self.move_focus(1),
            VK_LEFT if on_time => self.adjust_quiet_time(item, -Ui::time_step()),
            VK_RIGHT if on_time => self.adjust_quiet_time(item, Ui::time_step()),
            VK_NEXT if on_time => self.adjust_quiet_time(item, -60),
            VK_PRIOR if on_time => self.adjust_quiet_time(item, 60),
            VK_LEFT if on_slider => self.set_slider(item, v - small),
            VK_RIGHT if on_slider => self.set_slider(item, v + small),
            VK_NEXT if on_slider => self.set_slider(item, v - page),
            VK_PRIOR if on_slider => self.set_slider(item, v + page),
            VK_HOME if on_slider => self.set_slider(item, lo),
            VK_END if on_slider => self.set_slider(item, hi),
            VK_LEFT if on_choice => self.choose(self.focus, chosen.saturating_sub(1)),
            VK_RIGHT if on_choice => self.choose(self.focus, chosen + 1),
            VK_HOME if on_choice => self.choose(self.focus, 0),
            VK_END if on_choice => self.choose(self.focus, choices - 1),
            VK_SPACE => {
                self.keys = true;
                let a = self.activate(self.focus);
                if self.focus == Item::Music && !self.s.music {
                    self.redraw();
                }
                return a;
            }
            VK_RETURN | VK_ESCAPE => return After::Close,
            _ => return After::Nothing,
        }
        self.keys = true;
        self.redraw();
        After::Nothing
    }

    fn target(&mut self) -> Result<(ID2D1DCRenderTarget, ID2D1SolidColorBrush)> {
        if let Some(t) = &self.rt {
            return Ok(t.clone());
        }
        // A DC render target draws into whatever device context the paint
        // message hands over. That's the one Windows redirects for
        // PrintWindow, magnifiers and Remote Desktop; an HwndRenderTarget
        // goes around it. Software, since the window is small.
        let props = D2D1_RENDER_TARGET_PROPERTIES {
            r#type: D2D1_RENDER_TARGET_TYPE_SOFTWARE,
            pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_IGNORE },
            dpiX: self.dpi,
            dpiY: self.dpi,
            ..Default::default()
        };
        let rt = unsafe { self.d2d.CreateDCRenderTarget(&props)? };
        unsafe { rt.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE) };
        let brush = unsafe { rt.CreateSolidColorBrush(&rgb(TEXT), None)? };
        self.rt = Some((rt.clone(), brush.clone()));
        Ok((rt, brush))
    }

    /// Draws the window into `hdc`: the paint DC for WM_PAINT, the caller's
    /// for WM_PRINTCLIENT.
    fn paint(&mut self, hdc: HDC) {
        let (rt, brush) = match self.target() {
            Ok(t) => t,
            Err(e) => {
                log::error(format!("settings window: no render target: {e}"));
                return;
            }
        };
        let mut rc = RECT::default();
        let drawn = unsafe { GetClientRect(self.hwnd, &mut rc) }
            .and_then(|_| unsafe { rt.BindDC(hdc, &rc) })
            .and_then(|_| self.draw(&rt, &brush));
        match drawn {
            Ok(()) => {
                if !self.painted {
                    self.painted = true;
                    log::info(format!("settings window: first paint at {} dpi", self.dpi));
                }
            }
            Err(e) => {
                if e.code() != D2DERR_RECREATE_TARGET {
                    log::error(format!("settings window: drawing failed: {e}"));
                }
                self.rt = None;
            }
        }
    }

    fn draw(&self, rt: &ID2D1RenderTarget, brush: &ID2D1SolidColorBrush) -> Result<()> {
        let rt = rt.clone();
        let brush = brush.clone();
        unsafe { rt.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE) };
        let text = |s: &str, f: &IDWriteTextFormat, r: D2D_RECT_F, c: D2D1_COLOR_F| unsafe {
            brush.SetColor(&c);
            rt.DrawText(&wide(s), f, &r, &brush, D2D1_DRAW_TEXT_OPTIONS_NONE, DWRITE_MEASURING_MODE_NATURAL);
        };
        let fill = |r: D2D_RECT_F, radius: f32, c: D2D1_COLOR_F| unsafe {
            brush.SetColor(&c);
            rt.FillRoundedRectangle(&D2D1_ROUNDED_RECT { rect: r, radiusX: radius, radiusY: radius }, &brush);
        };
        let stroke = |r: D2D_RECT_F, radius: f32, c: D2D1_COLOR_F, width: f32| unsafe {
            brush.SetColor(&c);
            rt.DrawRoundedRectangle(
                &D2D1_ROUNDED_RECT { rect: r, radiusX: radius, radiusY: radius },
                &brush,
                width,
                None,
            );
        };
        let f = &self.fonts;
        unsafe {
            rt.BeginDraw();
            rt.Clear(Some(&rgb(BASE)));
        }

        text("ASCII Reef", &f.title, rect(PAD, 16.0, 260.0, 54.0), rgb(TEXT));
        text("><(((\u{ba}>", &f.mono, rect(200.0, 16.0, W - PAD, 54.0), rgba(ACCENT, 0.85));

        // hover wash behind a row
        for item in ROWS {
            if (self.hover == Some(item) || self.dragging == Some(item)) && self.enabled(item) {
                fill(row(item), 8.0, rgba(SURFACE0, 0.6));
            }
        }

        // checkboxes
        for (item, label, on) in [
            (Item::Music, "Play ambient music", self.s.music),
            (Item::QuietHours, "Quiet hours", self.s.quiet_hours),
            (Item::Status, "Show the status line", self.s.status_line),
            (Item::Camera, "Use the camera to react to movement", self.s.camera),
        ] {
            let r = row(item);
            let y = mid(&r);
            let hot = self.hover == Some(item);
            let b = rect(PAD, y - 9.0, PAD + 18.0, y + 9.0);
            if on {
                fill(b, 4.0, rgb(if hot { ACCENT_HOT } else { ACCENT }));
                unsafe {
                    brush.SetColor(&rgb(BASE));
                    rt.DrawLine(
                        Vector2 { X: PAD + 4.5, Y: y + 0.5 },
                        Vector2 { X: PAD + 8.0, Y: y + 4.0 },
                        &brush,
                        2.0,
                        &self.round,
                    );
                    rt.DrawLine(
                        Vector2 { X: PAD + 8.0, Y: y + 4.0 },
                        Vector2 { X: PAD + 14.0, Y: y - 3.5 },
                        &brush,
                        2.0,
                        &self.round,
                    );
                }
            } else {
                fill(b, 4.0, rgb(SURFACE0));
                stroke(b, 4.0, rgb(if hot { OVERLAY1 } else { SURFACE2 }), 1.5);
            }
            let subtext = match item {
                Item::QuietHours => Some("Local time"),
                Item::Camera => Some("Video stays on this PC"),
                _ => None,
            };
            let bottom = if subtext.is_some() { y + 2.0 } else { r.bottom };
            text(label, &f.body, rect(PAD + 30.0, r.top, r.right - 8.0, bottom), rgb(TEXT));
            if let Some(subtext) = subtext {
                text(subtext, &f.small, rect(PAD + 30.0, y + 2.0, r.right - 8.0, r.bottom), rgb(SUBTEXT));
            }
        }

        // Quiet hours use 24-hour local time.
        for (item, label, minutes) in
            [(Item::QuietStart, "From", self.s.quiet_start), (Item::QuietEnd, "Until", self.s.quiet_end)]
        {
            let r = time_stepper(item);
            let on = self.enabled(item);
            let left = r.left + TIME_BUTTON_W;
            let right = r.right - TIME_BUTTON_W;
            let time = format!("{:02}:{:02}", minutes / 60, minutes % 60);
            fill(r, 6.0, rgb(SURFACE0));
            text(label, &f.choice, rect(left, r.top, right, r.top + 15.0), rgb(if on { SUBTEXT } else { OVERLAY1 }));
            text(&time, &f.button, rect(left, r.top + 14.0, right, r.bottom), rgb(if on { TEXT } else { OVERLAY1 }));
            for (i, label) in ["\u{2212}", "+"].into_iter().enumerate() {
                let b = time_button(item, i);
                if on && self.hover == Some(item) && self.hover_segment == Some(i) {
                    fill(rect(b.left + 2.0, b.top + 2.0, b.right - 2.0, b.bottom - 2.0), 4.0, rgb(SURFACE1));
                }
                text(label, &f.button, b, rgb(if on { TEXT } else { OVERLAY1 }));
            }
        }

        // sliders
        for (item, label) in [(Item::Volume, "Volume"), (Item::Size, "Character size")] {
            let Some((v, lo, hi)) = self.slider(item) else { continue };
            let r = row(item);
            let y = mid(&r);
            let on = self.enabled(item);
            let at = |v: i32| TRACK_L + (v - lo) as f32 / (hi - lo) as f32 * (TRACK_R - TRACK_L);
            let x = at(v);
            text(
                label,
                &f.body,
                rect(PAD + 30.0, r.top, TRACK_L - 8.0, r.bottom),
                rgb(if on { TEXT } else { OVERLAY0 }),
            );
            fill(rect(TRACK_L, y - 2.0, TRACK_R, y + 2.0), 2.0, rgb(if on { SURFACE1 } else { SURFACE0 }));
            fill(rect(TRACK_L, y - 2.0, x.max(TRACK_L + 0.1), y + 2.0), 2.0, rgb(if on { ACCENT } else { SURFACE2 }));
            if item == Item::Size {
                // a mark at the usual size
                let m = at(Settings::default().char_size as i32);
                fill(rect(m - 1.0, y + 5.0, m + 1.0, y + 10.0), 1.0, rgb(OVERLAY0));
            }
            let big = on && (self.hover == Some(item) || self.dragging == Some(item));
            let radius = if big { 9.0 } else { 8.0 };
            unsafe {
                let e = D2D1_ELLIPSE { point: Vector2 { X: x, Y: y }, radiusX: radius, radiusY: radius };
                brush.SetColor(&rgb(if on { TEXT } else { SURFACE2 }));
                rt.FillEllipse(&e, &brush);
                if on {
                    brush.SetColor(&rgb(ACCENT));
                    rt.DrawEllipse(&e, &brush, 2.0, None);
                }
            }
            let pct = format!("{v}%");
            text(
                &pct,
                &f.value,
                rect(TRACK_R + 8.0, r.top, W - PAD, r.bottom),
                rgb(if on { SUBTEXT } else { OVERLAY0 }),
            );
        }

        // choices
        let rates: Vec<String> = FRAME_RATES.iter().map(|fps| format!("{fps} fps")).collect();
        let themes: Vec<String> = Theme::ALL.iter().map(|t| t.name().to_string()).collect();
        for (item, label, names) in [(Item::Rate, "Frame rate", &rates), (Item::Colors, "Colors", &themes)] {
            let r = row(item);
            text(label, &f.body, rect(PAD + 30.0, r.top, TRACK_L - 8.0, r.bottom), rgb(TEXT));
            let (chosen, n) = self.choice(item);
            fill(segment(item, 0, 1), 7.0, rgb(SURFACE0));
            for (i, name) in names.iter().enumerate() {
                let s = segment(item, i, n);
                let inner = rect(s.left + 3.0, s.top + 3.0, s.right - 3.0, s.bottom - 3.0);
                let hot = self.hover == Some(item) && self.hover_segment == Some(i);
                if i == chosen {
                    fill(inner, 5.0, rgb(if hot { ACCENT_HOT } else { ACCENT }));
                } else if hot {
                    fill(inner, 5.0, rgb(SURFACE1));
                }
                text(name, &f.choice, s, rgb(if i == chosen { BASE } else { SUBTEXT }));
            }
        }

        // Done
        {
            let r = row(Item::Done);
            let hot = self.hover == Some(Item::Done);
            let down = hot && self.pressed == Some(Item::Done);
            fill(
                r,
                8.0,
                rgb(if down {
                    ACCENT_DOWN
                } else if hot {
                    ACCENT_HOT
                } else {
                    ACCENT
                }),
            );
            text("Done", &f.button, r, rgb(BASE));
        }

        // footer
        let r = row(Item::Done);
        if self.error {
            text(
                "Couldn't save the settings (see the log)",
                &f.small,
                rect(PAD, r.top, r.left - 8.0, r.bottom),
                rgb(RED),
            );
        } else if matches!(self.focus, Item::QuietStart | Item::QuietEnd) {
            text(
                "Arrows 15 min \u{b7} Shift 1 min \u{b7} Page keys 1 h",
                &f.small,
                rect(PAD, r.top, r.left - 8.0, r.bottom),
                rgb(SUBTEXT),
            );
        } else {
            let v = format!("Version {}", ascii_reef::VERSION);
            text(&v, &f.small, rect(PAD, r.top, r.left - 8.0, r.bottom), rgb(OVERLAY1));
        }

        // keyboard focus
        if self.keys {
            let r = row(self.focus);
            if self.focus == Item::Done {
                stroke(rect(r.left - 3.0, r.top - 3.0, r.right + 3.0, r.bottom + 3.0), 10.0, rgba(ACCENT, 0.9), 1.5);
            } else {
                stroke(rect(r.left + 1.0, r.top + 1.0, r.right - 1.0, r.bottom - 1.0), 8.0, rgba(ACCENT, 0.8), 1.5);
            }
        }

        unsafe { rt.EndDraw(None, None) }
    }

    fn handle(&mut self, msg: u32, wp: WPARAM, lp: LPARAM) -> Option<(LRESULT, After)> {
        let zero = Some((LRESULT(0), After::Nothing));
        match msg {
            WM_PRINTCLIENT => {
                self.paint(HDC(wp.0 as *mut _));
                zero
            }
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                let hdc = unsafe { BeginPaint(self.hwnd, &mut ps) };
                if !hdc.is_invalid() {
                    self.paint(hdc);
                }
                unsafe {
                    let _ = EndPaint(self.hwnd, &ps);
                }
                zero
            }
            WM_ERASEBKGND => Some((LRESULT(1), After::Nothing)),
            WM_DPICHANGED => {
                self.dpi = (wp.0 & 0xffff) as f32;
                if let Some((rt, _)) = &self.rt {
                    unsafe { rt.SetDpi(self.dpi, self.dpi) };
                }
                let r = unsafe { *(lp.0 as *const RECT) };
                Some((LRESULT(0), After::Move(r)))
            }
            WM_MOUSEMOVE => {
                let (x, y) = self.to_dip(lp);
                if !self.tracking {
                    let mut t = TRACKMOUSEEVENT {
                        cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                        dwFlags: TME_LEAVE,
                        hwndTrack: self.hwnd,
                        dwHoverTime: 0,
                    };
                    self.tracking = unsafe { TrackMouseEvent(&mut t) }.is_ok();
                }
                if let Some(item) = self.dragging {
                    self.slider_at(item, x);
                }
                let h = self.hit(x, y);
                let hs = h.and_then(|item| self.segment_at(item, x, y));
                if h != self.hover || hs != self.hover_segment {
                    self.hover = h;
                    self.hover_segment = hs;
                    self.redraw();
                }
                zero
            }
            WM_MOUSELEAVE => {
                self.tracking = false;
                if self.hover.is_some() {
                    self.hover = None;
                    self.hover_segment = None;
                    self.redraw();
                }
                zero
            }
            WM_LBUTTONDOWN => {
                let (x, y) = self.to_dip(lp);
                self.keys = false;
                if let Some(item) = self.hit(x, y) {
                    self.focus = item;
                    self.pressed = Some(item);
                    unsafe { SetCapture(self.hwnd) };
                    // on the track or its knob; a click on the label or the
                    // value only focuses the row
                    if self.slider(item).is_some() && (TRACK_L - 12.0..=TRACK_R + 12.0).contains(&x) {
                        self.dragging = Some(item);
                        self.slider_at(item, x);
                    }
                }
                self.redraw();
                zero
            }
            WM_LBUTTONUP => {
                let (x, y) = self.to_dip(lp);
                let pressed = self.pressed.take();
                let was_dragging = self.dragging.take().is_some();
                unsafe {
                    let _ = ReleaseCapture();
                }
                self.redraw();
                if !was_dragging {
                    if let Some(item) = pressed {
                        if self.hit(x, y) == Some(item) {
                            if let Some(i) = self.segment_at(item, x, y) {
                                self.choose(item, i);
                                return zero;
                            }
                            let a = self.activate(item);
                            return Some((LRESULT(0), a));
                        }
                    }
                }
                zero
            }
            WM_CAPTURECHANGED => {
                self.dragging = None;
                self.pressed = None;
                self.redraw();
                zero
            }
            WM_MOUSEWHEEL => {
                let mut p = POINT { x: (lp.0 & 0xffff) as i16 as i32, y: ((lp.0 >> 16) & 0xffff) as i16 as i32 };
                unsafe {
                    let _ = ScreenToClient(self.hwnd, &mut p);
                }
                let k = 96.0 / self.dpi;
                let (x, y) = (p.x as f32 * k, p.y as f32 * k);
                let under = ROWS.into_iter().find(|&i| self.enabled(i) && inside(&row(i), x, y));
                if let Some((item, (v, _, _))) = under.and_then(|i| self.slider(i).map(|s| (i, s))) {
                    let notches = ((wp.0 >> 16) & 0xffff) as i16 as i32 / 120;
                    self.set_slider(item, v + notches * Ui::steps(item).0);
                }
                zero
            }
            WM_KEYDOWN => {
                let a = self.key(VIRTUAL_KEY(wp.0 as u16));
                Some((LRESULT(0), a))
            }
            WM_CLOSE => Some((LRESULT(0), After::Close)),
            _ => None,
        }
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if msg == WM_DESTROY {
        PostQuitMessage(0);
        return LRESULT(0);
    }
    // a message sent while the state is borrowed (by a call made from a
    // handler) gets the default treatment
    let handled = UI.with(|u| match u.try_borrow_mut() {
        Ok(mut g) => g.as_mut().and_then(|ui| ui.handle(msg, wp, lp)),
        Err(_) => None,
    });
    match handled {
        Some((r, after)) => {
            match after {
                After::Nothing => {}
                After::Close => close(hwnd),
                After::Move(rc) => {
                    let _ = SetWindowPos(
                        hwnd,
                        None,
                        rc.left,
                        rc.top,
                        rc.right - rc.left,
                        rc.bottom - rc.top,
                        SWP_NOZORDER | SWP_NOACTIVATE,
                    );
                }
            }
            r
        }
        None => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

fn close(hwnd: HWND) {
    let owner = UI.with(|u| u.borrow().as_ref().and_then(|ui| ui.owner));
    unsafe {
        if let Some(o) = owner {
            // before the window goes, so the owner gets the focus back
            let _ = EnableWindow(o, true);
        }
        let _ = DestroyWindow(hwnd);
    }
}

/// Where to put the window: over its owner, or in the middle of the
/// screen the pointer is on. Returns the rectangle and the DPI there.
fn placement(owner: Option<HWND>) -> (RECT, u32) {
    unsafe {
        let mon = match owner {
            Some(o) => MonitorFromWindow(o, MONITOR_DEFAULTTONEAREST),
            None => {
                let mut p = POINT::default();
                let _ = GetCursorPos(&mut p);
                MonitorFromPoint(p, MONITOR_DEFAULTTONEAREST)
            }
        };
        let (mut dx, mut dy) = (96u32, 96u32);
        let _ = GetDpiForMonitor(mon, MDT_EFFECTIVE_DPI, &mut dx, &mut dy);
        let dpi = dx.max(96);
        let style = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU;
        let mut r = RECT {
            left: 0,
            top: 0,
            right: (W * dpi as f32 / 96.0).round() as i32,
            bottom: (H * dpi as f32 / 96.0).round() as i32,
        };
        let _ = AdjustWindowRectExForDpi(&mut r, style, false, WINDOW_EX_STYLE(0), dpi);
        let (ww, wh) = (r.right - r.left, r.bottom - r.top);
        let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        let _ = GetMonitorInfoW(mon, &mut mi);
        let area = mi.rcWork;
        let mut center = RECT::default();
        let around = match owner {
            Some(o) if GetWindowRect(o, &mut center).is_ok() => center,
            _ => area,
        };
        let x = ((around.left + around.right) / 2 - ww / 2).clamp(area.left, (area.right - ww).max(area.left));
        let y = ((around.top + around.bottom) / 2 - wh / 2).clamp(area.top, (area.bottom - wh).max(area.top));
        (RECT { left: x, top: y, right: x + ww, bottom: y + wh }, dpi)
    }
}

fn open(owner: Option<HWND>) -> Result<()> {
    let hinst: HINSTANCE = unsafe { GetModuleHandleW(None)? }.into();
    let icon = unsafe { LoadIconW(Some(hinst), PCWSTR(std::ptr::without_provenance(1))) }.unwrap_or_default();
    let wc = WNDCLASSEXW {
        cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
        lpfnWndProc: Some(wndproc),
        hInstance: hinst,
        hIcon: icon,
        hIconSm: icon,
        hCursor: unsafe { LoadCursorW(None, IDC_ARROW)? },
        lpszClassName: CLASS,
        ..Default::default()
    };
    if unsafe { RegisterClassExW(&wc) } == 0 {
        return Err(windows::core::Error::from_thread());
    }

    let d2d: ID2D1Factory = unsafe { D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)? };
    let dwrite: IDWriteFactory = unsafe { DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)? };
    let fonts = Formats::new(&dwrite)?;
    let caps = D2D1_STROKE_STYLE_PROPERTIES {
        startCap: D2D1_CAP_STYLE_ROUND,
        endCap: D2D1_CAP_STYLE_ROUND,
        dashCap: D2D1_CAP_STYLE_FLAT,
        lineJoin: D2D1_LINE_JOIN_ROUND,
        miterLimit: 10.0,
        dashStyle: D2D1_DASH_STYLE_SOLID,
        dashOffset: 0.0,
    };
    let round = unsafe { d2d.CreateStrokeStyle(&caps, None)? };

    let (r, _) = placement(owner);
    let hwnd = unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            CLASS,
            w!("ASCII Reef Settings"),
            WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU,
            r.left,
            r.top,
            r.right - r.left,
            r.bottom - r.top,
            owner,
            None,
            Some(hinst),
            None,
        )?
    };
    unsafe {
        let dark = BOOL(1);
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, &dark as *const BOOL as *const _, 4);
        // COLORREF is 0x00bbggrr
        let caption: u32 = ((BASE & 0xff) << 16) | (BASE & 0xff00) | ((BASE >> 16) & 0xff);
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_CAPTION_COLOR, &caption as *const u32 as *const _, 4);
    }
    let dpi = unsafe { GetDpiForWindow(hwnd) }.max(96) as f32;
    UI.with(|u| {
        *u.borrow_mut() = Some(Ui {
            hwnd,
            owner,
            d2d,
            fonts,
            round,
            rt: None,
            s: Settings::load(),
            focus: Item::Done,
            hover: None,
            hover_segment: None,
            pressed: None,
            dragging: None,
            keys: false,
            tracking: false,
            dpi,
            error: false,
            painted: false,
        })
    });
    if let Some(o) = owner {
        unsafe {
            let _ = EnableWindow(o, false);
        }
    }
    unsafe {
        let _ = ShowWindow(hwnd, SW_SHOWNORMAL);
        let _ = SetForegroundWindow(hwnd);
    }

    let mut msg = MSG::default();
    while unsafe { GetMessageW(&mut msg, None, 0, 0) }.as_bool() {
        unsafe {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    UI.with(|u| u.borrow_mut().take());
    Ok(())
}

pub fn run(owner: Option<HWND>) -> i32 {
    let owner = owner.filter(|&o| unsafe { IsWindow(Some(o)) }.as_bool());
    match open(owner) {
        Ok(()) => 0,
        Err(e) => {
            log::error(format!("cannot open the settings window: {e}"));
            crate::message_box(&format!("ASCII Reef could not open its settings window.\n\n{e}"));
            1
        }
    }
}
