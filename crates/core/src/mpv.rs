//! Dynamically loads the LGPL libmpv runtime shipped beside the application.
//! The playback handle is confined to its worker thread; UI code communicates
//! through a small command/event channel.

use std::{
    ffi::{c_char, c_int, c_void, CStr, CString},
    path::{Path, PathBuf},
    sync::{atomic::AtomicU64, Arc, Mutex},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use anyhow::{anyhow, Context};
use crossbeam_channel::{self as mpsc, Receiver, Sender};
use libloading::Library;

use crate::{Playback, State};

type Handle = *mut c_void;
type Create = unsafe extern "C" fn() -> Handle;
type SetOption = unsafe extern "C" fn(Handle, *const c_char, *const c_char) -> c_int;
type Initialize = unsafe extern "C" fn(Handle) -> c_int;
type RequestEvent = unsafe extern "C" fn(Handle, c_int, c_int) -> c_int;
type Command = unsafe extern "C" fn(Handle, *const *const c_char) -> c_int;
type CommandAsync = unsafe extern "C" fn(Handle, u64, *const *const c_char) -> c_int;
type WaitEvent = unsafe extern "C" fn(Handle, f64) -> *const MpvEvent;
type GetProperty = unsafe extern "C" fn(Handle, *const c_char, c_int, *mut c_void) -> c_int;
type GetPropertyString = unsafe extern "C" fn(Handle, *const c_char) -> *mut c_char;
type Free = unsafe extern "C" fn(*mut c_void);
type ErrorString = unsafe extern "C" fn(c_int) -> *const c_char;
type Terminate = unsafe extern "C" fn(Handle);

const FORMAT_FLAG: c_int = 3;
const FORMAT_INT64: c_int = 4;
const FORMAT_DOUBLE: c_int = 5;
const EVENT_NONE: c_int = 0;
const EVENT_SHUTDOWN: c_int = 1;
const EVENT_START_FILE: c_int = 6;
const EVENT_END_FILE: c_int = 7;
const EVENT_FILE_LOADED: c_int = 8;
const EVENT_SEEK: c_int = 20;
const EVENT_PLAYBACK_RESTART: c_int = 21;

#[repr(C)]
struct MpvEvent {
    id: c_int,
    error: c_int,
    reply_userdata: u64,
    data: *mut c_void,
}

#[derive(Debug, Clone)]
pub struct VideoFrame {
    pub id: u64,
    pub width: u32,
    pub height: u32,
    pub stride: usize,
    pub pixels: Vec<u8>,
}

#[derive(Debug, Clone)]
pub enum PlayerCommand {
    Open(String),
    /// Opens a media file directly at an optional saved resume timestamp in a single pass.
    OpenAt { path: String, start: Option<f64> },
    TogglePause,
    SetPaused(bool),
    /// Accurate seek (used on single click, scrubber release, or resume).
    Seek(f64),
    /// Fast keyframe seek (used while actively dragging the scrubber bar).
    SeekFast(f64),
    Skip(f64),
    SetVolume(f64),
    SetMuted(bool),
    SetSpeed(f64),
    SetLoop(bool),
    Restart,
    AddSubtitle(String),
    SelectAudioTrack(i64),
    SelectSubtitleTrack(i64),
    CycleAudioTrack,
    CycleSubtitleTrack,
    Stop,
}

#[derive(Debug, Clone)]
pub enum PlayerEvent {
    State(State),
    TrimHint,
    UnsupportedAudio {
        path: String,
        start: Option<f64>,
        reason: String,
    },
    Error(String),
}

pub struct MpvPlayer {
    commands: Sender<PlayerCommand>,
    events: Receiver<PlayerEvent>,
    recycle_tx: Sender<Vec<u8>>,
    video_mode: bool,
    worker: Option<JoinHandle<()>>,
}

impl MpvPlayer {
    pub fn start(
        runtime: Option<PathBuf>,
        hardware_decode: bool,
        video_wid: Option<isize>,
        render_size: Arc<AtomicU64>,
        latest_frame: Arc<Mutex<Option<VideoFrame>>>,
    ) -> anyhow::Result<Self> {
        let (commands_tx, commands_rx) = mpsc::unbounded();
        let (events_tx, events_rx) = mpsc::unbounded();
        let (recycle_tx, recycle_rx) = mpsc::bounded(1);
        let (ready_tx, ready_rx) = mpsc::bounded(1);
        let video_mode = video_wid.is_some();
        let worker = thread::Builder::new()
            .name("masuzu-mpv".into())
            .spawn(move || {
                let engine = Engine::new(runtime.as_deref(), hardware_decode, video_wid);
                match engine {
                    Ok(engine) => {
                        if ready_tx.send(Ok(())).is_err() {
                            return;
                        }
                        engine.run(commands_rx, events_tx, latest_frame, render_size, recycle_rx);
                    }
                    Err(error) => {
                        let _ = ready_tx.send(Err(error.to_string()));
                    }
                }
            })?;
        match ready_rx.recv_timeout(Duration::from_secs(8)) {
            Ok(Ok(())) => Ok(Self {
                commands: commands_tx,
                events: events_rx,
                recycle_tx,
                video_mode,
                worker: Some(worker),
            }),
            Ok(Err(error)) => {
                let _ = worker.join();
                Err(anyhow!(error))
            }
            Err(error) => {
                drop(worker);
                Err(anyhow!("libmpv did not initialize: {error}"))
            }
        }
    }

    pub fn send(&self, command: PlayerCommand) -> anyhow::Result<()> {
        self.commands
            .send(command)
            .context("the playback engine is not running")
    }

    pub fn is_video_mode(&self) -> bool {
        self.video_mode
    }

    pub fn try_event(&self) -> Option<PlayerEvent> {
        self.events.try_recv().ok()
    }

    /// Returns a consumed CPU frame buffer back to the decode thread so 60fps
    /// video playback reuses 2 pooled buffers instead of churning 8MB/frame on
    /// the Windows heap.
    pub fn recycle_frame(&self, frame: VideoFrame) {
        if frame.pixels.capacity() > 0 {
            let _ = self.recycle_tx.try_send(frame.pixels);
        }
    }
}

impl Drop for MpvPlayer {
    fn drop(&mut self) {
        let _ = self.commands.send(PlayerCommand::Stop);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

struct Engine {
    _library: Library,
    handle: Handle,
    video_wid: Option<isize>,
    command: Command,
    command_async: CommandAsync,
    wait_event: WaitEvent,
    get_property: GetProperty,
    get_property_string: GetPropertyString,
    free: Free,
    error_string: ErrorString,
    terminate: Terminate,
}

#[derive(Clone, Copy)]
enum QueuedSeek {
    Absolute { pos: f64, fast: bool },
}

// libloading's library is retained for the complete lifetime of all function
// pointers. The handle never crosses the worker thread boundary.
unsafe impl Send for Engine {}

impl Engine {
    fn new(
        runtime: Option<&Path>,
        hardware_decode: bool,
        video_wid: Option<isize>,
    ) -> anyhow::Result<Self> {
        let path = runtime.map(Path::to_path_buf).unwrap_or_else(runtime_path);
        let library = unsafe { Library::new(&path) }
            .with_context(|| format!("loading LGPL libmpv from {}", path.display()))?;
        unsafe {
            let create: Create = *library.get(b"mpv_create\0")?;
            let set_option: SetOption = *library.get(b"mpv_set_option_string\0")?;
            let initialize: Initialize = *library.get(b"mpv_initialize\0")?;
            let request_event: RequestEvent = *library.get(b"mpv_request_event\0")?;
            let command: Command = *library.get(b"mpv_command\0")?;
            let command_async: CommandAsync = *library.get(b"mpv_command_async\0")?;
            let wait_event: WaitEvent = *library.get(b"mpv_wait_event\0")?;
            let get_property: GetProperty = *library.get(b"mpv_get_property\0")?;
            let get_property_string: GetPropertyString =
                *library.get(b"mpv_get_property_string\0")?;
            let free: Free = *library.get(b"mpv_free\0")?;
            let error_string: ErrorString = *library.get(b"mpv_error_string\0")?;
            let terminate: Terminate = *library.get(b"mpv_terminate_destroy\0")?;

            let handle = create();
            if handle.is_null() {
                return Err(anyhow!("mpv_create returned a null handle"));
            }
            let env_hwdec = std::env::var("MASUZU_HWDEC")
                .ok()
                .filter(|v| !v.trim().is_empty());
            let wid_str = video_wid.map(|wid| wid.to_string());
            let video_hwdec = if let Some(ref custom) = env_hwdec {
                custom.as_str()
            } else if hardware_decode {
                "d3d11va,nvdec,dxva2,auto-safe"
            } else {
                "no"
            };
            let mut options: Vec<(&str, &str)> = vec![
                ("terminal", "no"),
                ("config", "no"),
                ("idle", "yes"),
                ("keep-open", "yes"),
                ("keep-open-pause", "yes"),
                // Bypass libmpv's zimg graphengine tile scaler when software
                // fallback scaling is used, matching FFmpeg fast-bilinear.
                ("sws-allow-zimg", "no"),
                ("sws-fast", "yes"),
                ("sws-scaler", "fast-bilinear"),
                ("force-window", "no"),
                ("osc", "no"),
                ("input-vo-keyboard", "no"),
                ("input-cursor", "no"),
                ("osd-level", "0"),
                ("osd-bar", "no"),
                ("cover-art-auto", "no"),
                ("audio-file-auto", "no"),
                ("vd-lavc-threads", "0"),
                ("vd-lavc-dr", "yes"),
                ("vd-lavc-fast", "yes"),
                ("vd-lavc-skiploopfilter", "nonref"),
                ("vd-lavc-skipidct", "nonref"),
                // Exact high-resolution seeking so clicking or releasing at 00:49
                // lands accurately on 00:49 instead of snapping back to 00:47.
                ("hr-seek", "yes"),
                ("hr-seek-framedrop", "yes"),
                ("audio-buffer", "0.08"),
                ("audio-display", "no"),
                ("cache", "no"),
                ("demuxer-donate-buffer", "no"),
                ("demuxer-hysteresis-secs", "0"),
                ("video-reversal-buffer", "0"),
                ("load-scripts", "no"),
                ("ytdl", "no"),
            ];
            if let Some(ref wid) = wid_str {
                options.extend_from_slice(&[
                    ("wid", wid.as_str()),
                    ("vo", "gpu"),
                    ("gpu-api", "d3d11"),
                    ("gpu-context", "d3d11"),
                    ("gpu-dumb-mode", "yes"),
                    ("fbo-format", "rgba8"),
                    ("d3d11-flip", "yes"),
                    ("d3d11-sync-interval", "0"),
                    ("gpu-shader-cache", "no"),
                    ("keepaspect", "yes"),
                    ("hwdec", video_hwdec),
                    ("hwdec-extra-frames", "8"),
                    ("demuxer-max-bytes", "6MiB"),
                    ("demuxer-max-back-bytes", "2MiB"),
                    ("demuxer-readahead-secs", "1.0"),
                ]);
            } else {
                options.extend_from_slice(&[
                    ("vo", "null"),
                    ("vid", "no"),
                    ("hwdec", "no"),
                    ("keepaspect", "no"),
                    ("demuxer-max-bytes", "512KiB"),
                    ("demuxer-max-back-bytes", "128KiB"),
                    ("demuxer-readahead-secs", "0.5"),
                ]);
            }
            for (name, value) in options {
                let option_name = c(name)?;
                let option_value = c(value)?;
                // Ignore unsupported/deprecated options on older libmpv builds while
                // keeping core options strict.
                let code = set_option(handle, option_name.as_ptr(), option_value.as_ptr());
                if code < 0 && matches!(name, "vo" | "idle" | "config") {
                    let message = mpv_error(code, error_string);
                    terminate(handle);
                    return Err(anyhow!("configuring mpv ({name}): {message}"));
                }
            }
            for event in [
                EVENT_SHUTDOWN,
                EVENT_START_FILE,
                EVENT_END_FILE,
                EVENT_FILE_LOADED,
                EVENT_SEEK,
                EVENT_PLAYBACK_RESTART,
            ] {
                check(
                    request_event(handle, event, 1),
                    error_string,
                    "subscribing to libmpv events",
                )?;
            }
            let code = initialize(handle);
            if code < 0 {
                let message = mpv_error(code, error_string);
                terminate(handle);
                return Err(anyhow!("initializing libmpv: {message}"));
            }
            Ok(Self {
                _library: library,
                handle,
                video_wid,
                command,
                command_async,
                wait_event,
                get_property,
                get_property_string,
                free,
                error_string,
                terminate,
            })
        }
    }

    fn configure_profile_for_path(&mut self, path: &str) -> anyhow::Result<()> {
        if self.video_wid.is_none() || is_audio_path(path) {
            let _ = self.cmd(&["set", "vid", "no"]);
            let _ = self.cmd(&["set", "hwdec", "no"]);
            let _ = self.cmd(&["set", "demuxer-max-bytes", "512KiB"]);
            let _ = self.cmd(&["set", "demuxer-max-back-bytes", "128KiB"]);
            let _ = self.cmd(&["set", "demuxer-readahead-secs", "0.5"]);
        } else {
            let _ = self.cmd(&["set", "vid", "auto"]);
            let _ = self.cmd(&["set", "demuxer-max-bytes", "6MiB"]);
            let _ = self.cmd(&["set", "demuxer-max-back-bytes", "2MiB"]);
            let _ = self.cmd(&["set", "demuxer-readahead-secs", "1.0"]);
        }
        Ok(())
    }

    fn run(
        mut self,
        commands: Receiver<PlayerCommand>,
        events: Sender<PlayerEvent>,
        latest_frame: Arc<Mutex<Option<VideoFrame>>>,
        _render_size: Arc<AtomicU64>,
        recycle_rx: Receiver<Vec<u8>>,
    ) {
        let mut loaded = false;
        let mut file_ready = false;
        let mut loop_enabled = false;
        let mut last_path: Option<String> = None;
        let mut pending_seek: Option<(f64, bool)> = None;
        let mut queued_seek: Option<QueuedSeek> = None;
        let mut seek_in_flight: Option<(bool, Instant)> = None;
        let mut active_seek_target: Option<(f64, bool, Instant)> = None;
        let mut last_emit = Instant::now() - Duration::from_secs(1);
        let mut state = State::default();

        loop {
            let poll_timeout = if seek_in_flight.is_some() || queued_seek.is_some() {
                Duration::from_millis(4)
            } else if file_ready && state.playback == Playback::Playing {
                Duration::from_millis(12)
            } else {
                Duration::from_millis(25)
            };

            // Drain all queued commands and coalesce bursts of seeks/skips/volumes
            // so rapid scrubber dragging never backs up the decode pipeline.
            let mut batch = Vec::new();
            match commands.recv_timeout(poll_timeout) {
                Ok(cmd) => batch.push(cmd),
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
            while let Ok(cmd) = commands.try_recv() {
                batch.push(cmd);
            }

            let mut stop_requested = false;
            let mut latest_seek: Option<(f64, bool)> = None;
            let mut accumulated_skip: f64 = 0.0;
            let mut latest_volume: Option<f64> = None;
            let mut command_state_dirty = false;

            for command in batch {
                let open_req = match command {
                    PlayerCommand::Open(path) => Some((path, None)),
                    PlayerCommand::OpenAt { path, start } => Some((path, start)),
                    other => {
                        match other {
                            PlayerCommand::Stop => {
                                stop_requested = true;
                                break;
                            }
                            PlayerCommand::SetLoop(enabled) => {
                                loop_enabled = enabled;
                                if let Err(error) = self.apply(PlayerCommand::SetLoop(enabled)) {
                                    let _ = events.send(PlayerEvent::Error(error.to_string()));
                                }
                                if enabled
                                    && loaded
                                    && file_ready
                                    && self.boolean("eof-reached").unwrap_or(false)
                                {
                                    queued_seek = None;
                                    seek_in_flight = None;
                                    active_seek_target = Some((0.0, true, Instant::now()));
                                    state.position = 0.0;
                                    let _ = self.cmd(&["seek", "0", "absolute+exact"]);
                                    let _ = self.cmd(&["set", "pause", "no"]);
                                }
                                command_state_dirty = true;
                            }
                            PlayerCommand::Restart => {
                                if loaded && file_ready {
                                    pending_seek = None;
                                    queued_seek = None;
                                    seek_in_flight = None;
                                    active_seek_target = Some((0.0, true, Instant::now()));
                                    state.position = 0.0;
                                    if let Err(error) = self.cmd(&["seek", "0", "absolute+exact"]) {
                                        let _ = events.send(PlayerEvent::Error(error.to_string()));
                                    } else {
                                        let _ = self.cmd(&["set", "pause", "no"]);
                                    }
                                    command_state_dirty = true;
                                } else if !loaded {
                                    if let Some(path) = last_path.clone() {
                                        loaded = true;
                                        file_ready = false;
                                        if let Err(error) = self.configure_profile_for_path(&path) {
                                            let _ = events.send(PlayerEvent::Error(error.to_string()));
                                        }
                                        let _ = self.cmd(&["set", "start", "none"]);
                                        let _ = self.apply(PlayerCommand::SetLoop(loop_enabled));
                                        if let Err(error) = self.apply(PlayerCommand::Open(path)) {
                                            let _ = events.send(PlayerEvent::Error(error.to_string()));
                                        } else {
                                            let _ = self.apply(PlayerCommand::SetPaused(false));
                                        }
                                        command_state_dirty = true;
                                    }
                                }
                            }
                            PlayerCommand::TogglePause => {
                                if loaded && file_ready {
                                    if self.boolean("eof-reached").unwrap_or(false) {
                                        // macOS QuickTime behavior: pressing Play at EOF
                                        // restarts cleanly from 00:00 and resumes playback.
                                        active_seek_target = Some((0.0, true, Instant::now()));
                                        state.position = 0.0;
                                        let _ = self.cmd(&["seek", "0", "absolute+exact"]);
                                        let _ = self.cmd(&["set", "pause", "no"]);
                                    } else if let Err(error) = self.apply(PlayerCommand::TogglePause) {
                                        let _ = events.send(PlayerEvent::Error(error.to_string()));
                                    }
                                    command_state_dirty = true;
                                } else if !loaded {
                                    if let Some(path) = last_path.clone() {
                                        loaded = true;
                                        file_ready = false;
                                        if let Err(error) = self.configure_profile_for_path(&path) {
                                            let _ = events.send(PlayerEvent::Error(error.to_string()));
                                        }
                                        let _ = self.cmd(&["set", "start", "none"]);
                                        let _ = self.apply(PlayerCommand::SetLoop(loop_enabled));
                                        if let Err(error) = self.apply(PlayerCommand::Open(path)) {
                                            let _ = events.send(PlayerEvent::Error(error.to_string()));
                                        } else {
                                            let _ = self.apply(PlayerCommand::SetPaused(false));
                                        }
                                        command_state_dirty = true;
                                    }
                                }
                            }
                            PlayerCommand::Seek(position) => {
                                accumulated_skip = 0.0;
                                latest_seek = Some((position, false));
                            }
                            PlayerCommand::SeekFast(position) => {
                                accumulated_skip = 0.0;
                                latest_seek = Some((position, true));
                            }
                            PlayerCommand::Skip(delta) if delta.is_finite() => {
                                accumulated_skip += delta;
                            }
                            PlayerCommand::SetVolume(volume) => {
                                latest_volume = Some(volume);
                            }
                            other => {
                                if let Err(error) = self.apply(other) {
                                    let _ = events.send(PlayerEvent::Error(error.to_string()));
                                }
                                command_state_dirty = true;
                            }
                        }
                        None
                    }
                };
                if let Some((path, start)) = open_req {
                    loaded = true;
                    file_ready = false;
                    last_path = Some(path.clone());
                    pending_seek = None;
                    queued_seek = None;
                    seek_in_flight = None;
                    active_seek_target = None;
                    latest_seek = None;
                    accumulated_skip = 0.0;
                    while recycle_rx.try_recv().is_ok() {}
                    if let Ok(mut latest) = latest_frame.lock() {
                        *latest = None;
                    }
                    if let Err(error) = self.configure_profile_for_path(&path) {
                        let _ = events.send(PlayerEvent::Error(error.to_string()));
                    }
                    if let Some(pos) = start.filter(|v| v.is_finite() && *v > 0.5) {
                        let _ = self.cmd(&["set", "start", &format!("+{pos:.3}")]);
                        state.position = pos;
                    } else {
                        let _ = self.cmd(&["set", "start", "none"]);
                    }
                    let _ = self.apply(PlayerCommand::SetLoop(loop_enabled));
                    if let Err(error) = self.apply(PlayerCommand::Open(path)) {
                        let _ = events.send(PlayerEvent::Error(error.to_string()));
                    } else {
                        let _ = self.apply(PlayerCommand::SetPaused(false));
                    }
                    command_state_dirty = true;
                }
            }
            if stop_requested {
                break;
            }
            if let Some(volume) = latest_volume {
                if let Err(error) = self.apply(PlayerCommand::SetVolume(volume)) {
                    let _ = events.send(PlayerEvent::Error(error.to_string()));
                }
            }
            if let Some((position, fast)) = latest_seek {
                let clamped = position
                    .max(0.0)
                    .min(state.duration.unwrap_or(f64::MAX).max(0.0));
                state.position = clamped;
                active_seek_target = Some((clamped, !fast, Instant::now()));
                if !file_ready {
                    pending_seek = Some((clamped, fast));
                    if !loaded {
                        if let Some(path) = last_path.clone() {
                            loaded = true;
                            if let Err(error) = self.configure_profile_for_path(&path) {
                                let _ = events.send(PlayerEvent::Error(error.to_string()));
                            }
                            let _ = self.apply(PlayerCommand::SetLoop(loop_enabled));
                            if let Err(error) = self.apply(PlayerCommand::Open(path)) {
                                let _ = events.send(PlayerEvent::Error(error.to_string()));
                            } else {
                                let _ = self.apply(PlayerCommand::SetPaused(true));
                            }
                        }
                    }
                } else if !fast && self.boolean("eof-reached").unwrap_or(false) {
                    // Synchronous exact seek when recovering from EOF so
                    // eof-reached clears immediately before a subsequent Play click.
                    queued_seek = None;
                    seek_in_flight = None;
                    if let Err(error) =
                        self.cmd(&["seek", &clamped.to_string(), "absolute+exact"])
                    {
                        let _ = events.send(PlayerEvent::Error(error.to_string()));
                    }
                    command_state_dirty = true;
                } else {
                    // Coalesce into `queued_seek` so at most ONE async seek is
                    // ever in flight inside libmpv's C command queue.
                    queued_seek = Some(QueuedSeek::Absolute { pos: clamped, fast });
                    command_state_dirty = true;
                }
            } else if accumulated_skip.abs() > f64::EPSILON && file_ready {
                let duration_max = state.duration.unwrap_or(f64::MAX).max(0.0);
                let base_pos = active_seek_target
                    .map(|(target, _, _)| target)
                    .unwrap_or(state.position);
                let target = (base_pos + accumulated_skip).clamp(0.0, duration_max);
                state.position = target;
                active_seek_target = Some((target, true, Instant::now()));
                queued_seek = Some(QueuedSeek::Absolute {
                    pos: target,
                    fast: false,
                });
                command_state_dirty = true;
            }

            // Expire or preempt in-flight seek guards quickly so scrubbing and
            // rapid skips never stall behind a long 4K GOP exact seek.
            if let Some((in_flight_exact, since)) = seek_in_flight {
                let elapsed = since.elapsed();
                let expired = if in_flight_exact {
                    match queued_seek {
                        Some(QueuedSeek::Absolute { fast: true, .. }) => {
                            elapsed >= Duration::from_millis(16)
                        }
                        Some(_) => elapsed >= Duration::from_millis(25),
                        None => elapsed >= Duration::from_millis(2200),
                    }
                } else {
                    elapsed >= Duration::from_millis(50)
                };
                if expired {
                    seek_in_flight = None;
                }
            }

            if file_ready && seek_in_flight.is_none() {
                if let Some(seek_req) = queued_seek.take() {
                    let (res, is_exact) = self.dispatch_queued_seek(seek_req);
                    if let Err(error) = res {
                        let _ = events.send(PlayerEvent::Error(error.to_string()));
                    } else {
                        seek_in_flight = Some((is_exact, Instant::now()));
                    }
                    command_state_dirty = true;
                }
            }

            // Drain all pending libmpv events in a single pass.
            let mut state_dirty = command_state_dirty;
            let mut metadata_dirty = false;
            let mut shutdown = false;
            loop {
                let event = unsafe { (self.wait_event)(self.handle, 0.0) };
                if event.is_null() {
                    break;
                }
                let event_id = unsafe { (*event).id };
                if event_id == EVENT_NONE {
                    break;
                }
                match event_id {
                    EVENT_SHUTDOWN => {
                        shutdown = true;
                        break;
                    }
                    EVENT_START_FILE => {
                        loaded = true;
                        file_ready = false;
                        queued_seek = None;
                        seek_in_flight = None;
                        active_seek_target = None;
                        state.playback = Playback::Loading;
                        state_dirty = true;
                    }
                    EVENT_FILE_LOADED => {
                        file_ready = true;
                        metadata_dirty = true;
                        state_dirty = true;
                        seek_in_flight = None;
                        let _ = self.cmd(&["set", "start", "none"]);
                        if let Some((position, fast)) = pending_seek.take() {
                            active_seek_target = Some((position, !fast, Instant::now()));
                            queued_seek = Some(QueuedSeek::Absolute {
                                pos: position,
                                fast,
                            });
                        }
                        let _ = events.send(PlayerEvent::TrimHint);
                    }
                    EVENT_SEEK => {
                        state_dirty = true;
                    }
                    EVENT_PLAYBACK_RESTART => {
                        state_dirty = true;
                        seek_in_flight = None;
                        // Immediately dispatch the latest coalesced seek if the user
                        // continued moving or released the scrubber while the previous
                        // ~17ms keyframe seek was in flight.
                        if let Some(seek_req) = queued_seek.take() {
                            let (res, is_exact) = self.dispatch_queued_seek(seek_req);
                            if let Err(error) = res {
                                let _ = events.send(PlayerEvent::Error(error.to_string()));
                            } else {
                                seek_in_flight = Some((is_exact, Instant::now()));
                            }
                        } else if let Some((target, is_exact, since)) = active_seek_target {
                            let eof = self.boolean("eof-reached").unwrap_or(false);
                            let landed = if !is_exact
                                || eof
                                || since.elapsed() >= Duration::from_millis(2200)
                            {
                                true
                            } else {
                                self.number("time-pos")
                                    .is_some_and(|pos| exact_seek_landed(pos, target, state.duration, false))
                            };
                            if landed {
                                active_seek_target = None;
                            }
                        }
                    }
                    EVENT_END_FILE => {
                        if loaded {
                            state.playback = Playback::Ended;
                            let _ = events.send(PlayerEvent::State(state.clone()));
                        }
                        loaded = false;
                        file_ready = false;
                        pending_seek = None;
                        queued_seek = None;
                        seek_in_flight = None;
                        active_seek_target = None;
                    }
                    _ => {}
                }
            }
            if shutdown {
                break;
            }

            if loaded && (state_dirty || last_emit.elapsed() >= Duration::from_millis(50)) {
                if let Some((target, is_exact, since)) = active_seek_target {
                    if since.elapsed() >= Duration::from_millis(2200) {
                        active_seek_target = None;
                        state.position = self.number("time-pos").unwrap_or(state.position).max(0.0);
                    } else if is_exact
                        || ((seek_in_flight.is_some() || queued_seek.is_some())
                            && since.elapsed() < Duration::from_millis(120))
                    {
                        // Hold the requested seek position while libmpv completes the seek
                        // so the scrubber/clock never snaps back for a single frame.
                        state.position = target;
                    } else if let Some(pos) = self.number("time-pos") {
                        state.position = pos.max(0.0);
                        active_seek_target = None;
                    }
                } else {
                    state.position = self.number("time-pos").unwrap_or(state.position).max(0.0);
                }
                state.seeking = active_seek_target.is_some()
                    || seek_in_flight.is_some()
                    || queued_seek.is_some();
                state.duration = self
                    .number("duration")
                    .filter(|value| value.is_finite() && *value > 0.0);
                state.buffering = self.boolean("paused-for-cache").unwrap_or(false);
                if metadata_dirty || state.dimensions.width == 0 {
                    state.title = self.string("media-title").unwrap_or_default();
                    // Read source dimensions (`width`/`height`) before `dwidth`/`dheight`
                    // so the pre-queue 720p filter never alters the native video aspect ratio.
                    let w = self
                        .integer("width")
                        .or_else(|| self.integer("dwidth"))
                        .unwrap_or(0)
                        .max(0) as u32;
                    let h = self
                        .integer("height")
                        .or_else(|| self.integer("dheight"))
                        .unwrap_or(0)
                        .max(0) as u32;
                    state.dimensions = crate::Dimensions {
                        width: w,
                        height: h,
                    };
                    state.tracks = self.tracks().unwrap_or_default();
                    state.chapters = self.chapters().unwrap_or_default();
                    state.artist = self.string("metadata/by-key/ARTIST").unwrap_or_default();
                    state.album = self.string("metadata/by-key/ALBUM").unwrap_or_default();
                }
                state.playback = if !file_ready {
                    Playback::Loading
                } else if self.boolean("eof-reached").unwrap_or(false) {
                    Playback::Ended
                } else if self.boolean("pause").unwrap_or(false) {
                    Playback::Paused
                } else {
                    Playback::Playing
                };
                if events.send(PlayerEvent::State(state.clone())).is_err() {
                    break;
                }
                last_emit = Instant::now();
            }
        }

        unsafe {
            (self.terminate)(self.handle);
        }
    }

    fn dispatch_queued_seek(&self, seek_req: QueuedSeek) -> (anyhow::Result<()>, bool) {
        let QueuedSeek::Absolute { pos, fast } = seek_req;
        if fast {
            (self.apply(PlayerCommand::SeekFast(pos)), false)
        } else {
            (self.apply(PlayerCommand::Seek(pos)), true)
        }
    }

    fn apply(&self, command: PlayerCommand) -> anyhow::Result<()> {
        match command {
            PlayerCommand::Open(path) | PlayerCommand::OpenAt { path, .. } => {
                self.cmd(&["loadfile", &path, "replace"])
            }
            PlayerCommand::TogglePause => self.cmd_async(&["cycle", "pause"]),
            PlayerCommand::SetPaused(value) => {
                self.cmd_async(&["set", "pause", if value { "yes" } else { "no" }])
            }
            PlayerCommand::Seek(value) if value.is_finite() => {
                self.cmd_async(&["seek", &value.to_string(), "absolute+exact"])
            }
            PlayerCommand::SeekFast(value) if value.is_finite() => {
                self.cmd_async(&["seek", &value.to_string(), "absolute+keyframes"])
            }
            PlayerCommand::Skip(value) if value.is_finite() => {
                self.cmd_async(&["seek", &value.to_string(), "relative+exact"])
            }
            PlayerCommand::SetVolume(value) if value.is_finite() => self.cmd_async(&[
                "set",
                "volume",
                &(value.clamp(0.0, 1.0) * 100.0).to_string(),
            ]),
            PlayerCommand::SetMuted(value) => {
                self.cmd_async(&["set", "mute", if value { "yes" } else { "no" }])
            }
            PlayerCommand::SetSpeed(value)
                if value.is_finite() && (0.1..=16.0).contains(&value) =>
            {
                self.cmd_async(&["set", "speed", &value.to_string()])
            }
            PlayerCommand::SetLoop(enabled) => {
                self.cmd_async(&["set", "loop-file", if enabled { "inf" } else { "no" }])
            }
            PlayerCommand::Restart => self.cmd(&["seek", "0", "absolute+exact"]),
            PlayerCommand::AddSubtitle(path) => self.cmd_async(&["sub-add", &path, "select"]),
            PlayerCommand::SelectAudioTrack(id) => {
                self.cmd_async(&["set", "aid", &id.to_string()])
            }
            PlayerCommand::SelectSubtitleTrack(id) => {
                self.cmd_async(&["set", "sid", &id.to_string()])
            }
            PlayerCommand::CycleAudioTrack => self.cmd_async(&["cycle", "aid"]),
            PlayerCommand::CycleSubtitleTrack => self.cmd_async(&["cycle", "sid"]),
            PlayerCommand::Stop => self.cmd(&["stop"]),
            _ => Ok(()),
        }
    }

    fn cmd(&self, args: &[&str]) -> anyhow::Result<()> {
        let values = args
            .iter()
            .map(|value| c(value))
            .collect::<anyhow::Result<Vec<_>>>()?;
        let mut pointers = values
            .iter()
            .map(|value| value.as_ptr())
            .collect::<Vec<_>>();
        pointers.push(std::ptr::null());
        let code = unsafe { (self.command)(self.handle, pointers.as_ptr()) };
        check(code, self.error_string, "executing a playback command")
    }

    fn cmd_async(&self, args: &[&str]) -> anyhow::Result<()> {
        let values = args
            .iter()
            .map(|value| c(value))
            .collect::<anyhow::Result<Vec<_>>>()?;
        let mut pointers = values
            .iter()
            .map(|value| value.as_ptr())
            .collect::<Vec<_>>();
        pointers.push(std::ptr::null());
        let code = unsafe { (self.command_async)(self.handle, 0, pointers.as_ptr()) };
        check(code, self.error_string, "queueing a playback command")
    }

    fn number(&self, name: &str) -> Option<f64> {
        self.get(name, FORMAT_DOUBLE)
    }
    fn integer(&self, name: &str) -> Option<i64> {
        self.get(name, FORMAT_INT64)
    }
    fn boolean(&self, name: &str) -> Option<bool> {
        self.get::<i32>(name, FORMAT_FLAG).map(|value| value != 0)
    }

    fn get<T: Copy>(&self, name: &str, format: c_int) -> Option<T> {
        let name = CString::new(name).ok()?;
        let mut output = std::mem::MaybeUninit::<T>::uninit();
        let result = unsafe {
            (self.get_property)(
                self.handle,
                name.as_ptr(),
                format,
                output.as_mut_ptr().cast(),
            )
        };
        if result < 0 {
            None
        } else {
            Some(unsafe { output.assume_init() })
        }
    }

    fn string(&self, name: &str) -> Option<String> {
        let name = CString::new(name).ok()?;
        let value = unsafe { (self.get_property_string)(self.handle, name.as_ptr()) };
        if value.is_null() {
            return None;
        }
        let result = unsafe { CStr::from_ptr(value) }
            .to_string_lossy()
            .into_owned();
        unsafe { (self.free)(value.cast()) };
        Some(result)
    }

    fn tracks(&self) -> anyhow::Result<Vec<crate::Track>> {
        let Some(value) = self.string("track-list") else {
            return Ok(Vec::new());
        };
        Ok(serde_json::from_str::<Vec<serde_json::Value>>(&value)
            .map(|items| {
                items
                    .into_iter()
                    .map(|item| crate::Track {
                        id: item
                            .get("id")
                            .and_then(serde_json::Value::as_i64)
                            .unwrap_or_default(),
                        kind: item
                            .get("type")
                            .and_then(serde_json::Value::as_str)
                            .unwrap_or_default()
                            .to_owned(),
                        title: item
                            .get("title")
                            .and_then(serde_json::Value::as_str)
                            .unwrap_or_default()
                            .to_owned(),
                        lang: item
                            .get("lang")
                            .and_then(serde_json::Value::as_str)
                            .unwrap_or_default()
                            .to_owned(),
                        artwork: item
                            .get("albumart")
                            .and_then(serde_json::Value::as_bool)
                            .unwrap_or(false),
                        selected: item
                            .get("selected")
                            .and_then(serde_json::Value::as_bool)
                            .unwrap_or(false),
                    })
                    .collect()
            })
            .unwrap_or_default())
    }

    fn chapters(&self) -> anyhow::Result<Vec<crate::Chapter>> {
        let Some(value) = self.string("chapter-list") else {
            return Ok(Vec::new());
        };
        Ok(serde_json::from_str::<Vec<serde_json::Value>>(&value)
            .map(|items| {
                items
                    .into_iter()
                    .map(|item| crate::Chapter {
                        time: item
                            .get("time")
                            .and_then(serde_json::Value::as_f64)
                            .unwrap_or_default(),
                        title: item
                            .get("title")
                            .and_then(serde_json::Value::as_str)
                            .unwrap_or_default()
                            .to_owned(),
                    })
                    .collect()
            })
            .unwrap_or_default())
    }
}

fn exact_seek_landed(pos: f64, target: f64, duration: Option<f64>, eof: bool) -> bool {
    if eof {
        return true;
    }
    if let Some(dur) = duration.filter(|d| d.is_finite() && *d > 0.0) {
        if target >= (dur - 0.6).max(0.0) && pos >= (dur - 0.8).max(0.0) {
            return true;
        }
    }
    pos >= target - 0.08 && pos <= target + 0.60
}

fn is_audio_path(path: &str) -> bool {
    let Some(ext) = Path::new(path).extension().and_then(|e| e.to_str()) else {
        return false;
    };
    ["mp3", "aac", "m4a", "flac", "wav", "ogg", "opus"]
        .iter()
        .any(|known| ext.eq_ignore_ascii_case(known))
}

fn c(value: &str) -> anyhow::Result<CString> {
    CString::new(value).context("mpv argument contains a NUL byte")
}

fn check(result: c_int, error_string: ErrorString, context: &str) -> anyhow::Result<()> {
    if result >= 0 {
        return Ok(());
    }
    Err(anyhow!("{context}: {}", mpv_error(result, error_string)))
}

fn mpv_error(code: c_int, error_string: ErrorString) -> String {
    let message = unsafe { error_string(code) };
    if message.is_null() {
        return format!("libmpv error {code}");
    }
    unsafe { CStr::from_ptr(message) }
        .to_string_lossy()
        .into_owned()
}

fn runtime_path() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|path| path.parent().map(|dir| dir.join("libmpv-2.dll")))
        .filter(|path| path.exists())
        .unwrap_or_else(|| {
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../.runtime/libmpv-2.dll")
        })
}

#[cfg(test)]
mod tests {
    use super::exact_seek_landed;

    #[test]
    fn exact_seek_landed_rejects_keyframe_snap_back_and_accepts_exact_frame() {
        assert!(!exact_seek_landed(91.4, 95.5, Some(156.0), false));
        assert!(!exact_seek_landed(95.0, 95.5, Some(156.0), false));
        assert!(exact_seek_landed(95.46, 95.5, Some(156.0), false));
        assert!(exact_seek_landed(95.5, 95.5, Some(156.0), false));
        assert!(exact_seek_landed(95.75, 95.5, Some(156.0), false));
        assert!(exact_seek_landed(155.3, 155.8, Some(156.0), false));
        assert!(exact_seek_landed(0.0, 156.0, Some(156.0), true));
    }
}
