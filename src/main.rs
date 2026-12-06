//! ASCII Reef for Windows: the screen saver (.scr).
//!
//! Windows starts a screen saver with one of these:
//!   /s           run full screen
//!   /p <hwnd>    draw inside the preview box of Screen Saver Settings
//!   /c[:<hwnd>]  show the settings window (no arguments does the same)
//! Besides those, /wallpaper draws the reef behind the desktop icons, and /w
//! runs it in an ordinary window for working on it.

#![windows_subsystem = "windows"]

mod camera;
mod config;
mod gesture;
mod hand;
mod log;
mod music;
mod saver;
mod settings;
mod wallpaper;

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};

use windows::core::{w, HSTRING};
use windows::Win32::Foundation::HWND;
use windows::Win32::System::Com::{CoInitializeEx, COINIT_APARTMENTTHREADED};
use windows::Win32::System::Diagnostics::Debug::{
    SetErrorMode, SEM_FAILCRITICALERRORS, SEM_NOGPFAULTERRORBOX, SEM_NOOPENFILEERRORBOX,
};
use windows::Win32::System::ErrorReporting::{WerSetFlags, WER_FAULT_REPORTING, WER_FAULT_REPORTING_NO_UI};
use windows::Win32::System::Threading::ExitProcess;
use windows::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONERROR, MB_OK};

#[derive(Debug, PartialEq)]
enum Command {
    Saver(saver::Mode),
    Config(Option<HWND>),
    /// /a: change password, a Windows 9x thing
    Nothing,
}

fn hwnd(s: &str) -> Option<HWND> {
    let s = s.trim();
    let n = match s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
        Some(hex) => u64::from_str_radix(hex, 16).ok()?,
        None => s.parse::<u64>().ok()?,
    };
    (n != 0).then_some(HWND(n as usize as *mut c_void))
}

fn parse(args: &[String]) -> Command {
    let Some(first) = args.first() else { return Command::Config(None) };
    let a = first.trim_start_matches(['/', '-']);
    // a whole word, before the first letter decides (it starts like /w)
    if a.eq_ignore_ascii_case("wallpaper") {
        return Command::Saver(saver::Mode::Wallpaper);
    }
    let mut chars = a.chars();
    let letter = chars.next().map(|c| c.to_ascii_lowercase());
    // the window handle comes as /p:1234 or /p 1234
    let rest = chars.as_str().trim_start_matches(':');
    let handle = if rest.is_empty() { args.get(1).and_then(|s| hwnd(s)) } else { hwnd(rest) };
    match letter {
        Some('s') => Command::Saver(saver::Mode::Full),
        Some('w') => Command::Saver(saver::Mode::Window),
        Some('p') | Some('l') => match handle {
            Some(h) => Command::Saver(saver::Mode::Preview(h)),
            None => Command::Nothing,
        },
        Some('a') => Command::Nothing,
        _ => Command::Config(handle),
    }
}

static SHOW_ERRORS: AtomicBool = AtomicBool::new(false);

pub fn message_box(text: &str) {
    unsafe {
        MessageBoxW(None, &HSTRING::from(text), w!("ASCII Reef"), MB_OK | MB_ICONERROR);
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let cmd = parse(&args);
    // the user started these, so a crash says so; the screen saver stays quiet
    let interactive = matches!(cmd, Command::Config(_) | Command::Saver(saver::Mode::Wallpaper));
    SHOW_ERRORS.store(interactive, Ordering::Relaxed);

    // A crash goes to the log, never to a Windows error dialog sitting on
    // top of the screen saver.
    std::panic::set_hook(Box::new(|info| {
        log::error(format!("crash: {info}"));
        if SHOW_ERRORS.load(Ordering::Relaxed) {
            let where_ = log::path().map(|p| p.display().to_string()).unwrap_or_default();
            message_box(&format!(
                "ASCII Reef ran into a problem and has to close.\n\n{info}\n\nDetails are in {where_}"
            ));
        }
        unsafe { ExitProcess(3) };
    }));
    if !interactive {
        unsafe {
            SetErrorMode(SEM_FAILCRITICALERRORS | SEM_NOGPFAULTERRORBOX | SEM_NOOPENFILEERRORBOX);
            let _ = WerSetFlags(WER_FAULT_REPORTING(WER_FAULT_REPORTING_NO_UI));
        }
    }
    let _ = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
    log::info(format!("args {args:?} -> {cmd:?}"));

    let code = match cmd {
        Command::Saver(mode) => saver::run(mode),
        Command::Config(owner) => config::run(owner),
        Command::Nothing => 0,
    };
    std::process::exit(code);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(a: &[&str]) -> Command {
        parse(&a.iter().map(|s| s.to_string()).collect::<Vec<_>>())
    }

    fn h(n: usize) -> HWND {
        HWND(n as *mut c_void)
    }

    #[test]
    fn screen_saver_arguments() {
        assert_eq!(p(&[]), Command::Config(None));
        assert_eq!(p(&["/s"]), Command::Saver(saver::Mode::Full));
        assert_eq!(p(&["/S"]), Command::Saver(saver::Mode::Full));
        assert_eq!(p(&["-s"]), Command::Saver(saver::Mode::Full));
        assert_eq!(p(&["/p", "1234"]), Command::Saver(saver::Mode::Preview(h(1234))));
        assert_eq!(p(&["/p:1234"]), Command::Saver(saver::Mode::Preview(h(1234))));
        assert_eq!(p(&["/P:0x4d2"]), Command::Saver(saver::Mode::Preview(h(1234))));
        assert_eq!(p(&["/p"]), Command::Nothing);
        assert_eq!(p(&["/c"]), Command::Config(None));
        assert_eq!(p(&["/c:5678"]), Command::Config(Some(h(5678))));
        assert_eq!(p(&["/c", "5678"]), Command::Config(Some(h(5678))));
        assert_eq!(p(&["/a", "99"]), Command::Nothing);
        assert_eq!(p(&["/w"]), Command::Saver(saver::Mode::Window));
    }

    #[test]
    fn the_wallpaper_switch_is_a_whole_word() {
        assert_eq!(p(&["/wallpaper"]), Command::Saver(saver::Mode::Wallpaper));
        assert_eq!(p(&["-Wallpaper"]), Command::Saver(saver::Mode::Wallpaper));
        assert_eq!(p(&["/WALLPAPER"]), Command::Saver(saver::Mode::Wallpaper));
        // anything else starting with w is still the window
        assert_eq!(p(&["/w"]), Command::Saver(saver::Mode::Window));
        assert_eq!(p(&["/window"]), Command::Saver(saver::Mode::Window));
        assert_eq!(p(&["/wall"]), Command::Saver(saver::Mode::Window));
    }
}
