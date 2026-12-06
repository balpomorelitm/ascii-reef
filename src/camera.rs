//! Optional webcam input. Frames stay on the capture worker, which publishes
//! motion, hand position and feeding events to the reef.

use std::ffi::c_void;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

use windows::core::{implement, s, w, Error, Interface, Ref, Result, HRESULT, PWSTR};
use windows::Win32::Foundation::{E_FAIL, HMODULE};
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::{CoInitializeEx, CoTaskMemFree, CoUninitialize, COINIT_MULTITHREADED};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32};

use crate::gesture::{Gesture, Pinch};
use crate::{hand, log};

const WIDTH: usize = 48;
const HEIGHT: usize = 36;
const PIXELS: usize = WIDTH * HEIGHT;
const COLOR_EDGE: usize = 320;
const FRAME_INTERVAL: Duration = Duration::from_millis(100);
const IDLE_HAND_INTERVAL: Duration = Duration::from_millis(300);
const FRAME_TIMEOUT: Duration = Duration::from_secs(4);
const MOTION_TIMEOUT: Duration = Duration::from_millis(550);
const VIDEO_STREAM: u32 = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;

type Frame = [u8; PIXELS];

#[derive(Clone, Copy, Default)]
pub struct Motion {
    /// Mirrored screen coordinates in -1..=1, positive to the right and down.
    pub x: f32,
    pub y: f32,
    pub active: bool,
    pub startle: bool,
}

#[derive(Default)]
struct MotionState {
    latest: Motion,
    updated: Option<Instant>,
}

impl MotionState {
    fn publish(&mut self, mut motion: Motion, now: Instant) {
        // Keep a startle from being overwritten by a newer camera frame.
        if motion.active {
            motion.startle |= self.latest.startle
                && self.updated.is_some_and(|updated| now.duration_since(updated) <= MOTION_TIMEOUT);
            self.latest = motion;
            self.updated = Some(now);
        }
    }

    fn take(&mut self, now: Instant) -> Motion {
        if self.updated.is_some_and(|updated| now.duration_since(updated) <= MOTION_TIMEOUT) {
            let motion = self.latest;
            self.latest.startle = false;
            motion
        } else {
            *self = Self::default();
            Motion::default()
        }
    }
}

#[derive(Default)]
pub struct Interaction {
    pub motion: Motion,
    pub gesture: Gesture,
}

#[derive(Default)]
struct CameraState {
    motion: MotionState,
    pinched: Option<(Instant, (f32, f32))>,
    food: Option<(Instant, f32)>,
}

impl CameraState {
    fn publish(&mut self, motion: Motion, gesture: Gesture, now: Instant) {
        self.motion.publish(motion, now);
        self.pinched = gesture.pinched.map(|position| (now, position));
        if motion.startle {
            self.food = None;
        } else if let Some(x) = gesture.food {
            self.food = Some((now, x));
        }
    }

    fn take(&mut self, now: Instant) -> Interaction {
        let fresh = |when| now.duration_since(when) <= MOTION_TIMEOUT;
        let motion = self.motion.take(now);
        let food = self.food.take().filter(|(when, _)| fresh(*when)).map(|(_, x)| x);
        let pinched = self.pinched.filter(|(when, _)| fresh(*when)).map(|(_, position)| position);
        let gesture = if motion.startle { Gesture::default() } else { Gesture { pinched, food } };
        Interaction { motion, gesture }
    }
}

pub struct Camera {
    stop: Sender<CaptureEvent>,
    state: Arc<Mutex<CameraState>>,
}

impl Camera {
    pub fn start() -> Option<Self> {
        let (stop, events) = mpsc::channel();
        let state = Arc::new(Mutex::new(CameraState::default()));
        let worker_state = state.clone();
        let callback_events = stop.clone();
        match thread::Builder::new().name("reef-camera".into()).spawn(move || {
            if let Err(error) = capture(callback_events, events, &worker_state) {
                log::warn(format!("camera unavailable: {error}"));
            }
            if let Ok(mut shared) = worker_state.lock() {
                *shared = CameraState::default();
            }
        }) {
            Ok(_) => Some(Self { stop, state }),
            Err(error) => {
                log::warn(format!("cannot start the camera worker: {error}"));
                None
            }
        }
    }

    pub fn interaction(&self) -> Interaction {
        self.state.lock().map(|mut state| state.take(Instant::now())).unwrap_or_default()
    }
}

impl Drop for Camera {
    fn drop(&mut self) {
        let _ = self.stop.send(CaptureEvent::Stop);
    }
}

/// Compare with the frame from roughly 300 ms earlier. This lets an
/// approaching hand build up enough apparent motion even at a modest speed.
struct Detector {
    history: [Frame; 3],
    background: Frame,
    frame_index: usize,
    warmup: usize,
    still_frames: usize,
    gaze: Option<(f32, f32)>,
    startle_armed: bool,
}

impl Default for Detector {
    fn default() -> Self {
        Self {
            history: [[0; PIXELS]; 3],
            background: [0; PIXELS],
            frame_index: 0,
            warmup: 10,
            still_frames: 0,
            gaze: None,
            startle_armed: true,
        }
    }
}

impl Detector {
    fn update(&mut self, frame: &Frame) -> Motion {
        let frame_index = self.frame_index;
        self.frame_index = (frame_index + 1) % self.history.len();
        let reference = &mut self.history[frame_index];
        if self.warmup > 0 {
            self.warmup -= 1;
            *reference = *frame;
            self.background = *frame;
            return Motion::default();
        }

        let exposure = exposure_shift(reference, frame);
        let previous_exposure = exposure_shift(&self.background, reference);
        let current_exposure = exposure_shift(&self.background, frame);
        let mut changed = 0;
        let mut advancing = 0;
        let mut foreground = 0;
        let mut sum_x = 0.0;
        let mut sum_y = 0.0;
        let mut weight_sum = 0.0;
        for (index, (&previous, &current)) in reference.iter().zip(frame).enumerate() {
            let background = i16::from(self.background[index]);
            let current_deviation = (i16::from(current) - background - current_exposure).unsigned_abs();
            if current_deviation >= 18 {
                foreground += 1;
            }
            let difference = (i16::from(current) - i16::from(previous) - exposure).unsigned_abs();
            if difference < 18 {
                continue;
            }
            changed += 1;
            let previous_deviation = (i16::from(previous) - background - previous_exposure).unsigned_abs();
            let current_deviation = (i16::from(current) - background - current_exposure).unsigned_abs();
            if current_deviation > previous_deviation + 10 {
                advancing += 1;
            }
            let weight = f32::from(difference.min(60));
            sum_x += (index % WIDTH) as f32 * weight;
            sum_y += (index / WIDTH) as f32 * weight;
            weight_sum += weight;
        }
        *reference = *frame;

        if changed <= PIXELS * 6 / 100 {
            self.startle_armed = true;
        }
        if changed < PIXELS / 40 {
            self.gaze = None;
            self.still_frames += 1;
            if self.still_frames >= 50 && foreground < PIXELS * 24 / 100 {
                self.background = *frame;
                self.still_frames = 0;
            }
            return Motion::default();
        }
        self.still_frames = 0;
        let x = 1.0 - 2.0 * sum_x / weight_sum / (WIDTH - 1) as f32;
        let y = 2.0 * sum_y / weight_sum / (HEIGHT - 1) as f32 - 1.0;
        let startle = self.startle_armed
            && foreground >= PIXELS * 24 / 100
            && changed >= PIXELS / 12
            && advancing >= changed * 3 / 5;
        self.startle_armed &= !startle;
        let (x, y) = match self.gaze {
            Some((old_x, old_y)) if !startle => (old_x * 0.6 + x * 0.4, old_y * 0.6 + y * 0.4),
            _ => (x, y),
        };
        self.gaze = Some((x, y));
        Motion { x, y, active: true, startle }
    }
}

// Camera auto-exposure and room lighting often shift the entire frame
// together. Subtract a common shift only if most pixels agree.
fn exposure_shift(reference: &Frame, frame: &Frame) -> i16 {
    let mut differences = [0usize; 511];
    for (&previous, &current) in reference.iter().zip(frame) {
        let delta = i16::from(current) - i16::from(previous);
        differences[(delta + 255) as usize] += 1;
    }
    differences
        .iter()
        .enumerate()
        .scan(0, |seen, (index, count)| {
            *seen += count;
            Some((index, *seen))
        })
        .find(|&(_, seen)| seen > PIXELS / 2)
        .map_or(0, |(center, _)| {
            let near = center.saturating_sub(4)..=(center + 4).min(510);
            if differences[near].iter().sum::<usize>() >= PIXELS * 3 / 5 {
                center as i16 - 255
            } else {
                0
            }
        })
}

// Dynamically load the optional media components so Windows N can still
// launch the saver without the Media Feature Pack.
type Proc = unsafe extern "system" fn() -> isize;
type Startup = unsafe extern "system" fn(u32, u32) -> HRESULT;
type Shutdown = unsafe extern "system" fn() -> HRESULT;
type Attributes = unsafe extern "system" fn(*mut *mut c_void, u32) -> HRESULT;
type MediaType = unsafe extern "system" fn(*mut *mut c_void) -> HRESULT;
type Devices = unsafe extern "system" fn(*mut c_void, *mut *mut Option<IMFActivate>, *mut u32) -> HRESULT;
type Reader = unsafe extern "system" fn(*mut c_void, *mut c_void, *mut *mut c_void) -> HRESULT;

struct Api {
    startup: Startup,
    shutdown: Shutdown,
    attributes: Attributes,
    media_type: MediaType,
    devices: Devices,
    reader: Reader,
}

impl Api {
    fn load() -> Option<Self> {
        unsafe {
            // The DLLs remain loaded until process exit, like the music DLL.
            let platform: HMODULE = LoadLibraryExW(w!("mfplat.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32).ok()?;
            let capture: HMODULE = LoadLibraryExW(w!("mf.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32).ok()?;
            let reader: HMODULE = LoadLibraryExW(w!("mfreadwrite.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32).ok()?;
            Some(Self {
                startup: std::mem::transmute::<Proc, Startup>(GetProcAddress(platform, s!("MFStartup"))?),
                shutdown: std::mem::transmute::<Proc, Shutdown>(GetProcAddress(platform, s!("MFShutdown"))?),
                attributes: std::mem::transmute::<Proc, Attributes>(GetProcAddress(
                    platform,
                    s!("MFCreateAttributes"),
                )?),
                media_type: std::mem::transmute::<Proc, MediaType>(GetProcAddress(platform, s!("MFCreateMediaType"))?),
                devices: std::mem::transmute::<Proc, Devices>(GetProcAddress(capture, s!("MFEnumDeviceSources"))?),
                reader: std::mem::transmute::<Proc, Reader>(GetProcAddress(
                    reader,
                    s!("MFCreateSourceReaderFromMediaSource"),
                )?),
            })
        }
    }

    fn attributes(&self, capacity: u32) -> Result<IMFAttributes> {
        let mut raw = std::ptr::null_mut();
        unsafe {
            (self.attributes)(&mut raw, capacity).ok()?;
            Ok(IMFAttributes::from_raw(raw))
        }
    }
}

struct ComApartment;

impl ComApartment {
    fn start() -> Result<Self> {
        unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).ok()? };
        Ok(Self)
    }
}

impl Drop for ComApartment {
    fn drop(&mut self) {
        unsafe { CoUninitialize() };
    }
}

struct MediaFoundation(&'static Api);

impl MediaFoundation {
    fn start() -> Result<Self> {
        static API: OnceLock<Option<Api>> = OnceLock::new();
        let api = API.get_or_init(Api::load).as_ref().ok_or_else(|| failure("Media Foundation is unavailable"))?;
        unsafe { (api.startup)(MF_VERSION, MFSTARTUP_FULL).ok()? };
        Ok(Self(api))
    }
}

impl Drop for MediaFoundation {
    fn drop(&mut self) {
        let _ = unsafe { (self.0.shutdown)() };
    }
}

fn failure(message: &str) -> Error {
    Error::new(E_FAIL, message)
}

fn infrared(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    name.contains("infrared")
        || name.contains("infra-red")
        || name.split(|c: char| !c.is_alphanumeric()).any(|s| s == "ir")
}

fn open_source(api: &Api) -> Result<IMFMediaSource> {
    let attrs = api.attributes(1)?;
    unsafe {
        attrs.SetGUID(&MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE, &MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_GUID)?;
        let mut devices: *mut Option<IMFActivate> = std::ptr::null_mut();
        let mut count = 0;
        (api.devices)(attrs.as_raw(), &mut devices, &mut count).ok()?;
        let mut result = Err(failure("no color webcam was found"));
        if !devices.is_null() {
            let entries = std::slice::from_raw_parts_mut(devices, count as usize);
            for entry in entries {
                let Some(device) = entry.take() else { continue };
                if result.is_ok() {
                    continue;
                }
                let mut name = PWSTR::null();
                let mut len = 0;
                if device.GetAllocatedString(&MF_DEVSOURCE_ATTRIBUTE_FRIENDLY_NAME, &mut name, &mut len).is_ok() {
                    let is_infrared = name.to_string().is_ok_and(|name| infrared(&name));
                    CoTaskMemFree(Some(name.0.cast()));
                    if is_infrared {
                        continue;
                    }
                }
                result = device.ActivateObject();
            }
            CoTaskMemFree(Some(devices.cast()));
        }
        result
    }
}

#[derive(Clone, Copy)]
struct Format {
    width: usize,
    height: usize,
    stride: i32,
}

struct ColorFrame {
    rgb: Vec<u8>,
    width: usize,
    height: usize,
}

struct CapturedFrame {
    luma: Box<Frame>,
    color: Option<ColorFrame>,
}

impl Format {
    fn from_reader(reader: &IMFSourceReader) -> Result<Self> {
        unsafe {
            let media_type = reader.GetCurrentMediaType(VIDEO_STREAM)?;
            if media_type.GetGUID(&MF_MT_SUBTYPE)? != MFVideoFormat_RGB32 {
                return Err(failure("the webcam did not supply the requested RGB format"));
            }
            let size = media_type.GetUINT64(&MF_MT_FRAME_SIZE)?;
            let width = (size >> 32) as usize;
            let height = (size as u32) as usize;
            if !(1..=16384).contains(&width) || !(1..=16384).contains(&height) {
                return Err(failure("the webcam supplied an invalid frame size"));
            }
            // An RGB32 buffer without an explicit stride uses bottom-up DIB layout.
            let stride = media_type.GetUINT32(&MF_MT_DEFAULT_STRIDE).map(|v| v as i32).unwrap_or(-(width as i32 * 4));
            Ok(Self { width, height, stride })
        }
    }

    fn sample(self, bytes: &[u8], first_row: usize, stride: i32, want_color: bool) -> Option<CapturedFrame> {
        let stride = stride as isize;
        let row_bytes = self.width * 4;
        if stride.unsigned_abs() < row_bytes {
            return None;
        }
        let last_row = first_row.checked_add_signed(stride.checked_mul((self.height - 1) as isize)?)?;
        if first_row.max(last_row).checked_add(row_bytes)? > bytes.len() {
            return None;
        }
        let rgb_at = |column, row, width, height| {
            let x = (2 * column + 1) * self.width / (2 * width);
            let y = (2 * row + 1) * self.height / (2 * height);
            let pixel = (first_row as isize + y as isize * stride) as usize + x * 4;
            [bytes[pixel + 2], bytes[pixel + 1], bytes[pixel]]
        };
        let mut luma = Box::new([0; PIXELS]);
        for (index, value) in luma.iter_mut().enumerate() {
            let [red, green, blue] = rgb_at(index % WIDTH, index / WIDTH, WIDTH, HEIGHT).map(u16::from);
            *value = ((29 * blue + 150 * green + 77 * red) >> 8) as u8;
        }
        let color = want_color.then(|| {
            let edge = self.width.max(self.height);
            let target = edge.min(COLOR_EDGE);
            let width = (self.width * target / edge).max(1);
            let height = (self.height * target / edge).max(1);
            let mut rgb = Vec::with_capacity(width * height * 3);
            for row in 0..height {
                for column in 0..width {
                    rgb.extend_from_slice(&rgb_at(column, row, width, height));
                }
            }
            ColorFrame { rgb, width, height }
        });
        Some(CapturedFrame { luma, color })
    }

    fn copy_sample(self, sample: &IMFSample, want_color: bool) -> Result<CapturedFrame> {
        unsafe {
            let buffer = sample.ConvertToContiguousBuffer()?;
            let mut first = std::ptr::null_mut();
            let mut length = 0;
            if let Ok(two_d) = buffer.cast::<IMF2DBuffer2>() {
                let mut start = std::ptr::null_mut();
                let mut stride = 0;
                two_d.Lock2DSize(MF2DBuffer_LockFlags_Read, &mut first, &mut stride, &mut start, &mut length)?;
                let frame = if !start.is_null() {
                    (first as usize).checked_sub(start as usize).and_then(|offset| {
                        self.sample(std::slice::from_raw_parts(start, length as usize), offset, stride, want_color)
                    })
                } else {
                    None
                };
                two_d.Unlock2D()?;
                return frame.ok_or_else(|| failure("the webcam supplied an incomplete frame"));
            }
            buffer.Lock(&mut first, None, Some(&mut length))?;
            let frame = if !first.is_null() {
                let offset = if self.stride < 0 { self.stride.unsigned_abs() as usize * (self.height - 1) } else { 0 };
                self.sample(std::slice::from_raw_parts(first, length as usize), offset, self.stride, want_color)
            } else {
                None
            };
            buffer.Unlock()?;
            frame.ok_or_else(|| failure("the webcam supplied an incomplete frame"))
        }
    }
}

enum CaptureEvent {
    Stop,
    Frame(CapturedFrame),
    FormatChanged,
    Empty,
    Failed(Error),
}

#[implement(IMFSourceReaderCallback)]
struct Callback {
    events: Sender<CaptureEvent>,
    format: Arc<Mutex<Option<Format>>>,
    want_color: bool,
}

impl IMFSourceReaderCallback_Impl for Callback_Impl {
    fn OnReadSample(&self, status: HRESULT, _: u32, flags: u32, _: i64, sample: Ref<IMFSample>) -> Result<()> {
        let event = if let Err(error) = status.ok() {
            CaptureEvent::Failed(error)
        } else if flags & (MF_SOURCE_READERF_ERROR.0 | MF_SOURCE_READERF_ENDOFSTREAM.0) as u32 != 0 {
            CaptureEvent::Failed(failure("the webcam stream ended"))
        } else if flags
            & (MF_SOURCE_READERF_CURRENTMEDIATYPECHANGED.0 | MF_SOURCE_READERF_NATIVEMEDIATYPECHANGED.0) as u32
            != 0
        {
            CaptureEvent::FormatChanged
        } else if let Some((sample, format)) = sample.as_ref().zip(self.format.lock().ok().and_then(|format| *format)) {
            match format.copy_sample(sample, self.want_color) {
                Ok(frame) => CaptureEvent::Frame(frame),
                Err(error) => CaptureEvent::Failed(error),
            }
        } else {
            CaptureEvent::Empty
        };
        let _ = self.events.send(event);
        Ok(())
    }

    fn OnFlush(&self, _: u32) -> Result<()> {
        Ok(())
    }

    fn OnEvent(&self, _: u32, _: Ref<IMFMediaEvent>) -> Result<()> {
        Ok(())
    }
}

fn open_reader(api: &Api, source: &IMFMediaSource, callback: &IMFSourceReaderCallback) -> Result<IMFSourceReader> {
    let attrs = api.attributes(2)?;
    unsafe {
        attrs.SetUnknown(&MF_SOURCE_READER_ASYNC_CALLBACK, callback)?;
        attrs.SetUINT32(&MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING, 1)?;
        let mut raw = std::ptr::null_mut();
        (api.reader)(source.as_raw(), attrs.as_raw(), &mut raw).ok()?;
        let reader = IMFSourceReader::from_raw(raw);
        reader.SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, false)?;
        reader.SetStreamSelection(VIDEO_STREAM, true)?;
        let mut raw_type = std::ptr::null_mut();
        (api.media_type)(&mut raw_type).ok()?;
        let media_type = IMFMediaType::from_raw(raw_type);
        media_type.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
        media_type.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_RGB32)?;
        reader.SetCurrentMediaType(VIDEO_STREAM, None, &media_type)?;
        Ok(reader)
    }
}

fn capture(sender: Sender<CaptureEvent>, events: Receiver<CaptureEvent>, state: &Mutex<CameraState>) -> Result<()> {
    // A rapid display sleep and wake can overlap a new worker with cleanup.
    static CAMERA_ACCESS: Mutex<()> = Mutex::new(());
    let _access = CAMERA_ACCESS.lock().map_err(|_| failure("the camera worker could not take over"))?;
    if matches!(events.try_recv(), Ok(CaptureEvent::Stop)) {
        return Ok(());
    }
    let _com = ComApartment::start()?;
    let foundation = MediaFoundation::start()?;
    let mut tracker = match hand::Tracker::new() {
        Ok(tracker) => Some(tracker),
        Err(error) => {
            log::warn(format!("hand gestures unavailable: {error}"));
            None
        }
    };
    if matches!(events.try_recv(), Ok(CaptureEvent::Stop)) {
        return Ok(());
    }
    let format = Arc::new(Mutex::new(None));
    let callback = Callback { events: sender, format: format.clone(), want_color: tracker.is_some() }.into();
    let source = open_source(foundation.0)?;
    if matches!(events.try_recv(), Ok(CaptureEvent::Stop)) {
        let _ = unsafe { source.Shutdown() };
        return Ok(());
    }
    let reader = match open_reader(foundation.0, &source, &callback) {
        Ok(reader) => reader,
        Err(error) => {
            let _ = unsafe { source.Shutdown() };
            return Err(error);
        }
    };
    let update_format = || -> Result<()> {
        let updated = Format::from_reader(&reader)?;
        let mut format = format.lock().map_err(|_| failure("the webcam format is unavailable"))?;
        *format = Some(updated);
        Ok(())
    };
    update_format()?;
    let mut detector = Detector::default();
    let mut pinch = Pinch::default();
    let mut next_hand_check = Instant::now();
    let mut received_frame = false;
    loop {
        if matches!(events.try_recv(), Ok(CaptureEvent::Stop)) {
            return Ok(());
        }
        let requested = Instant::now();
        unsafe { reader.ReadSample(VIDEO_STREAM, 0, None, None, None, None)? };
        match events.recv_timeout(FRAME_TIMEOUT) {
            Ok(CaptureEvent::Stop) => return Ok(()),
            Ok(CaptureEvent::Failed(error)) => return Err(error),
            Ok(CaptureEvent::FormatChanged) => {
                update_format()?;
                detector = Detector::default();
                pinch.interrupt();
            }
            Ok(CaptureEvent::Frame(frame)) => {
                if !received_frame {
                    received_frame = true;
                    if let Some(format) = format.lock().ok().and_then(|format| *format) {
                        log::info(format!("camera active ({}x{})", format.width, format.height));
                    }
                }
                let detected = detector.update(&frame.luma);
                let gesture = if detected.startle {
                    pinch.interrupt();
                    Gesture::default()
                } else {
                    let mut hand = None;
                    if let Some((active, frame)) = tracker.as_mut().zip(frame.color.as_ref()) {
                        if detected.active || pinch.in_progress() || requested >= next_hand_check {
                            match active.observe(&frame.rgb, frame.width, frame.height) {
                                Ok(observation) => hand = observation,
                                Err(error) => {
                                    log::warn(format!("hand gesture tracking stopped: {error}"));
                                    tracker = None;
                                    pinch.interrupt();
                                }
                            }
                            let interval = if hand.is_some() { FRAME_INTERVAL } else { IDLE_HAND_INTERVAL };
                            next_hand_check = requested + interval;
                        }
                    }
                    pinch.update(hand, requested)
                };
                if let Ok(mut state) = state.lock() {
                    state.publish(detected, gesture, Instant::now());
                }
            }
            Ok(CaptureEvent::Empty) => {}
            Err(_) => return Err(failure("timed out waiting for the webcam")),
        }
        let remaining = FRAME_INTERVAL.saturating_sub(requested.elapsed());
        if matches!(events.recv_timeout(remaining), Ok(CaptureEvent::Stop)) {
            return Ok(());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ready() -> Detector {
        let mut detector = Detector::default();
        for _ in 0..10 {
            assert!(!detector.update(&[70; PIXELS]).active);
        }
        detector
    }

    fn patch(width: usize, height: usize) -> Frame {
        let mut frame = [70; PIXELS];
        for row in frame.chunks_exact_mut(WIDTH).skip(4).take(height) {
            row[2..2 + width].fill(140);
        }
        frame
    }

    #[test]
    fn room_light_changes_are_ignored() {
        assert!(!ready().update(&[130; PIXELS]).active);
    }

    #[test]
    fn ordinary_movement_tracks_the_mirrored_position() {
        let motion = ready().update(&patch(12, 12));
        assert!(motion.active);
        assert!(!motion.startle);
        assert!(motion.x > 0.6 && motion.y < -0.4);
    }

    #[test]
    fn close_motion_triggers_once_and_rearms_after_it_settles() {
        let mut detector = ready();
        let close = patch(25, 28);
        assert!(detector.update(&close).startle);
        assert!(!detector.update(&close).startle);
        for _ in 0..4 {
            detector.update(&close);
        }
        assert!(!detector.update(&[70; PIXELS]).startle);
        for _ in 0..4 {
            assert!(!detector.update(&[70; PIXELS]).startle);
        }
        assert!(detector.update(&close).startle);
    }

    #[test]
    fn an_object_occupying_more_of_the_frame_can_startle_the_fish() {
        let mut detector = ready();
        let distant = patch(16, 18);
        for _ in 0..4 {
            assert!(!detector.update(&distant).startle);
        }
        assert!(detector.update(&patch(20, 24)).startle);
    }

    #[test]
    fn startle_survives_one_new_frame_and_is_consumed_once() {
        let now = Instant::now();
        let mut state = MotionState::default();
        state.publish(Motion { active: true, startle: true, ..Motion::default() }, now);
        state.publish(Motion { active: true, ..Motion::default() }, now);
        assert!(state.take(now).startle);
        assert!(!state.take(now).startle);
        assert!(state.take(now).active);
        assert!(!state.take(now + MOTION_TIMEOUT + FRAME_INTERVAL).active);
    }

    #[test]
    fn food_survives_one_quiet_frame_and_is_consumed_once() {
        let now = Instant::now();
        let mut state = CameraState::default();
        state.publish(Motion::default(), Gesture { pinched: None, food: Some(0.4) }, now);
        state.publish(Motion::default(), Gesture::default(), now + FRAME_INTERVAL);
        assert_eq!(state.take(now + FRAME_INTERVAL).gesture.food, Some(0.4));
        assert_eq!(state.take(now + FRAME_INTERVAL).gesture.food, None);
    }

    #[test]
    fn a_startle_takes_priority_over_pending_food() {
        let now = Instant::now();
        let mut state = CameraState::default();
        state.publish(Motion::default(), Gesture { pinched: None, food: Some(0.4) }, now);
        state.publish(Motion { active: true, startle: true, ..Motion::default() }, Gesture::default(), now);
        let interaction = state.take(now);
        assert!(interaction.motion.startle);
        assert_eq!(interaction.gesture.food, None);
    }

    #[test]
    fn signed_pitch_maps_top_and_bottom_rows() {
        let format = Format { width: 1, height: 2, stride: -4 };
        let frame = format.sample(&[0, 0, 0, 0, 255, 255, 255, 0], 4, -4, false).unwrap();
        assert_eq!(frame.luma[0], 255);
        assert_eq!(frame.luma[PIXELS - 1], 0);
        assert!(frame.color.is_none());
        assert!(format.sample(&[0; 7], 4, -4, false).is_none());
    }

    #[test]
    fn gesture_pixels_are_top_down_rgb() {
        let format = Format { width: 1, height: 2, stride: -4 };
        let frame = format.sample(&[30, 20, 10, 0, 3, 2, 1, 0], 4, -4, true).unwrap();
        let color = frame.color.unwrap();
        assert_eq!((color.width, color.height), (1, 2));
        assert_eq!(color.rgb, [1, 2, 3, 10, 20, 30]);
    }
}
