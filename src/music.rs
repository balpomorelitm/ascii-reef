//! The ambient loop, played with the Media Foundation media engine: one
//! player for the whole process, a random starting point, a slow fade in and a short fade out.
//!
//! mfplat.dll is loaded at run time, not linked: Windows N editions without
//! the Media Feature Pack don't have it, and the saver should still run
//! there, just silently.

use std::ffi::c_void;
use std::mem::ManuallyDrop;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use windows::core::{implement, s, w, Interface, Result, BSTR, HRESULT};
use windows::Win32::Foundation::{E_FAIL, HMODULE};
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32};
use windows::Win32::UI::Shell::SHCreateMemStream;

use crate::log;

static AMBIENT: &[u8] = include_bytes!("../assets/ambient.m4a");

/// Seconds the volume takes to come up (Music.swift's fadeDuration: 4).
const FADE_IN: f64 = 4.0;

type StartupFn = unsafe extern "system" fn(u32, u32) -> HRESULT;
type ShutdownFn = unsafe extern "system" fn() -> HRESULT;
type CreateAttributesFn = unsafe extern "system" fn(*mut *mut c_void, u32) -> HRESULT;
type ByteStreamOnStreamFn = unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> HRESULT;
/// What GetProcAddress hands back.
type Proc = unsafe extern "system" fn() -> isize;

struct Api {
    shutdown: ShutdownFn,
    create_attributes: CreateAttributesFn,
    byte_stream_on_stream: ByteStreamOnStreamFn,
}

fn load_api() -> Option<(Api, StartupFn)> {
    unsafe {
        let lib: HMODULE = LoadLibraryExW(w!("mfplat.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32).ok()?;
        let startup = GetProcAddress(lib, s!("MFStartup"))?;
        let shutdown = GetProcAddress(lib, s!("MFShutdown"))?;
        let attrs = GetProcAddress(lib, s!("MFCreateAttributes"))?;
        let bs = GetProcAddress(lib, s!("MFCreateMFByteStreamOnStream"))?;
        // the library stays loaded for the life of the process
        Some((
            Api {
                shutdown: std::mem::transmute::<Proc, ShutdownFn>(shutdown),
                create_attributes: std::mem::transmute::<Proc, CreateAttributesFn>(attrs),
                byte_stream_on_stream: std::mem::transmute::<Proc, ByteStreamOnStreamFn>(bs),
            },
            std::mem::transmute::<Proc, StartupFn>(startup),
        ))
    }
}

/// The engine calls this from its own threads; all it keeps is the last
/// error, for the frame loop to log.
#[implement(IMFMediaEngineNotify)]
struct Notify {
    error: Arc<AtomicU64>,
}

impl IMFMediaEngineNotify_Impl for Notify_Impl {
    fn EventNotify(&self, event: u32, param1: usize, param2: u32) -> Result<()> {
        if event == MF_MEDIA_ENGINE_EVENT_ERROR.0 as u32 {
            // param1: MF_MEDIA_ENGINE_ERR code, param2: HRESULT
            let packed = ((param1 as u64 & 0xffff) << 32) | param2 as u64 | (1 << 48);
            self.error.store(packed, Ordering::Relaxed);
        }
        Ok(())
    }
}

pub struct Music {
    api: Api,
    // released before MFShutdown, in Drop
    engine: ManuallyDrop<IMFMediaEngine>,
    error: Arc<AtomicU64>,
    target: f64,
    volume: f64,
    seed: u64,
    created: Instant,
    playing_since: Option<Instant>,
    failed: bool,
    slow_reported: bool,
}

impl Music {
    /// Opens the loop and starts loading it. Playback starts from `tick`
    /// once the length is known. None (and a line in the log) if there is
    /// no Media Foundation or the file can't be opened.
    pub fn start(volume: f64, seed: u64) -> Option<Music> {
        let Some((api, startup)) = load_api() else {
            log::warn("Media Foundation is not available (Windows N without the Media Feature Pack?); no music");
            return None;
        };
        if let Err(e) = unsafe { startup(MF_VERSION, MFSTARTUP_FULL) }.ok() {
            log::warn(format!("MFStartup failed: {e}; no music"));
            return None;
        }
        match Music::open(&api) {
            Ok((engine, error)) => {
                log::info(format!("music: loading ambient.m4a ({} bytes)", AMBIENT.len()));
                Some(Music {
                    api,
                    engine: ManuallyDrop::new(engine),
                    error,
                    target: volume.clamp(0.0, 1.0),
                    volume: 0.0,
                    seed,
                    created: Instant::now(),
                    playing_since: None,
                    failed: false,
                    slow_reported: false,
                })
            }
            Err(e) => {
                log::warn(format!("cannot open the music: {e}"));
                unsafe {
                    let _ = (api.shutdown)();
                }
                None
            }
        }
    }

    fn open(api: &Api) -> Result<(IMFMediaEngine, Arc<AtomicU64>)> {
        let error = Arc::new(AtomicU64::new(0));
        let notify: IMFMediaEngineNotify = Notify { error: error.clone() }.into();
        unsafe {
            let factory: IMFMediaEngineClassFactory =
                CoCreateInstance(&CLSID_MFMediaEngineClassFactory, None, CLSCTX_INPROC_SERVER)?;
            let mut raw = std::ptr::null_mut();
            (api.create_attributes)(&mut raw, 1).ok()?;
            let attrs = IMFAttributes::from_raw(raw);
            attrs.SetUnknown(&MF_MEDIA_ENGINE_CALLBACK, &notify)?;
            let engine = factory.CreateInstance(MF_MEDIA_ENGINE_AUDIOONLY.0 as u32, &attrs)?;
            let ex: IMFMediaEngineEx = engine.cast()?;

            let stream = SHCreateMemStream(Some(AMBIENT)).ok_or_else(|| windows::core::Error::from(E_FAIL))?;
            let mut raw_bs = std::ptr::null_mut();
            (api.byte_stream_on_stream)(stream.as_raw(), &mut raw_bs).ok()?;
            let bytes = IMFByteStream::from_raw(raw_bs);

            engine.SetPreload(MF_MEDIA_ENGINE_PRELOAD_AUTOMATIC)?;
            engine.SetLoop(true)?;
            engine.SetVolume(0.0)?;
            ex.SetSourceFromByteStream(&bytes, &BSTR::from("ambient.m4a"))?;
            Ok((engine, error))
        }
    }

    /// Call every frame: starts playback when the file is ready and brings
    /// the volume up.
    pub fn tick(&mut self) {
        if self.failed {
            return;
        }
        let err = self.error.load(Ordering::Relaxed);
        if err != 0 {
            let code = (err >> 32) & 0xffff;
            let hr = HRESULT(err as u32 as i32);
            log::warn(format!("music stopped: media engine error {code}, {hr} ({})", hr.message()));
            self.failed = true;
            return;
        }
        let engine = &self.engine;
        match self.playing_since {
            None => {
                if unsafe { engine.GetReadyState() } < MF_MEDIA_ENGINE_READY_HAVE_METADATA.0 as u16 {
                    if !self.slow_reported && self.created.elapsed() > Duration::from_secs(10) {
                        self.slow_reported = true;
                        log::warn("music: still not ready after 10 s");
                    }
                    return;
                }
                let duration = unsafe { engine.GetDuration() };
                // don't open on the same bar every time
                let mut at = 0.0;
                if duration.is_finite() && duration > 30.0 {
                    let u = (self.seed >> 11) as f64 / (1u64 << 53) as f64;
                    at = u * (duration - 10.0);
                    let _ = unsafe { engine.SetCurrentTime(at) };
                }
                if let Err(e) = unsafe { engine.Play() } {
                    log::warn(format!("music: cannot play: {e}"));
                    self.failed = true;
                    return;
                }
                log::info(format!("music: playing, {duration:.1} s long, from {at:.1} s, volume {:.2}", self.target));
                self.playing_since = Some(Instant::now());
            }
            Some(since) => {
                let k = (since.elapsed().as_secs_f64() / FADE_IN).min(1.0);
                let v = self.target * k;
                if (v - self.volume).abs() > 1e-4 {
                    self.volume = v;
                    let _ = unsafe { engine.SetVolume(v) };
                }
            }
        }
    }

    pub fn is_playing(&self) -> bool {
        !self.failed && self.playing_since.is_some() && unsafe { !self.engine.IsPaused().as_bool() }
    }

    /// Seconds into the file, for the log.
    pub fn position(&self) -> f64 {
        unsafe { self.engine.GetCurrentTime() }
    }

    /// Mute immediately and release the player when quiet hours begin.
    pub fn stop_now(self) {
        let _ = unsafe { self.engine.SetVolume(0.0) };
    }

    /// Bring the volume down over `secs` (blocking), then stop.
    pub fn fade_out(mut self, secs: f64) {
        if self.is_playing() && self.volume > 0.0 {
            let start = Instant::now();
            let from = self.volume;
            loop {
                let k = start.elapsed().as_secs_f64() / secs;
                if k >= 1.0 {
                    break;
                }
                self.volume = from * (1.0 - k);
                let _ = unsafe { self.engine.SetVolume(self.volume) };
                std::thread::sleep(Duration::from_millis(15));
            }
        }
        let _ = unsafe { self.engine.SetVolume(0.0) };
        self.volume = 0.0;
        // Drop does the rest
    }
}

impl Drop for Music {
    fn drop(&mut self) {
        unsafe {
            let _ = self.engine.Pause();
            let _ = self.engine.Shutdown();
            ManuallyDrop::drop(&mut self.engine);
            let _ = (self.api.shutdown)();
        }
    }
}
