//! Pure-Rust streaming audio player powered by `symphonia` and Win32 `waveOut`.
//!
//! Avoids loading heavyweight native libraries (e.g., `libmpv-2.dll`) or
//! spawning audio thread pools during MP3 / AAC / FLAC / WAV / Ogg playback,
//! keeping private working set and CPU overhead minimal while matching the
//! `PlayerCommand` / `PlayerEvent` interface used by `MpvPlayer`.

use std::{
    collections::VecDeque,
    fs::File,
    io::{Read, Seek, SeekFrom},
    path::Path,
    sync::Arc,
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use anyhow::{anyhow, Context};
use crossbeam_channel::{self as mpsc, Receiver, Sender};
use symphonia::{
    core::{
        audio::SampleBuffer,
        codecs::{CodecRegistry, Decoder, DecoderOptions, CODEC_TYPE_NULL},
        errors::Error as SymError,
        formats::{FormatOptions, FormatReader, SeekMode, SeekTo},
        io::{MediaSourceStream, MediaSourceStreamOptions},
        meta::{Limit, MetadataOptions, MetadataRevision, StandardTagKey},
        probe::{Hint, Probe},
        units::{Time, TimeBase},
    },
    default::{get_codecs, get_probe},
};

use crate::{
    mpv::{PlayerCommand, PlayerEvent},
    Playback, State, Track,
};

const SUPPORTED_EXTS: &[&str] = &["mp3", "aac", "m4a", "flac", "wav", "ogg"];
const SLOT_COUNT: usize = 4;
const SLOT_FRAMES: usize = 1536; // ~35 ms at 44.1 kHz stereo = 6 KB/slot (24 KB total)
const STATE_EMIT_INTERVAL: Duration = Duration::from_millis(200);

/// Returns `true` when the file extension can be handled by the ultra-lean
/// pure-Rust audio engine (`symphonia` + Win32 `waveOut`).
pub fn can_handle(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| SUPPORTED_EXTS.iter().any(|k| ext.eq_ignore_ascii_case(k)))
}

#[cfg(windows)]
mod win_audio {
    use std::ffi::c_void;
    use windows::Win32::{
        Foundation::{CloseHandle, HANDLE, WAIT_EVENT, WAIT_OBJECT_0},
        Media::Audio::{
            waveOutClose, waveOutOpen, waveOutPause, waveOutPrepareHeader, waveOutReset,
            waveOutRestart, waveOutUnprepareHeader, waveOutWrite, CALLBACK_EVENT, HWAVEOUT,
            WAVEFORMATEX, WAVEHDR, WAVE_FORMAT_PCM, WAVE_MAPPER, WHDR_DONE, WHDR_PREPARED,
        },
        System::Threading::{CreateEventW, SetEvent, WaitForMultipleObjects, INFINITE},
    };

    pub struct EventHandle(isize);

    impl EventHandle {
        pub fn new_auto() -> anyhow::Result<Self> {
            let h = unsafe { CreateEventW(None, false, false, None) }
                .map_err(|e| anyhow::anyhow!("CreateEventW failed: {e}"))?;
            Ok(Self(h.0 as isize))
        }

        pub fn signal(&self) {
            if self.0 != 0 {
                unsafe {
                    let _ = SetEvent(HANDLE(self.0 as *mut c_void));
                }
            }
        }

        pub fn raw(&self) -> HANDLE {
            HANDLE(self.0 as *mut c_void)
        }

        pub fn wait_two(first: &Self, second: &Self, timeout_ms: Option<u32>) -> Option<usize> {
            let handles = [first.raw(), second.raw()];
            let ms = timeout_ms.unwrap_or(INFINITE);
            let res: WAIT_EVENT = unsafe { WaitForMultipleObjects(&handles, false, ms) };
            let idx = res.0.wrapping_sub(WAIT_OBJECT_0.0);
            if (idx as usize) < handles.len() {
                Some(idx as usize)
            } else {
                None
            }
        }
    }

    impl Drop for EventHandle {
        fn drop(&mut self) {
            if self.0 != 0 {
                unsafe {
                    let _ = CloseHandle(HANDLE(self.0 as *mut c_void));
                }
                self.0 = 0;
            }
        }
    }

    pub struct WaveSlot {
        hdr: Box<WAVEHDR>,
        pcm: Box<[i16]>,
        pub in_flight: bool,
        prepared: bool,
        pub end_pos: f64,
        pub seq: u64,
    }

    impl WaveSlot {
        fn new(frames: usize) -> Self {
            let pcm = vec![0i16; frames * 2].into_boxed_slice();
            let hdr = Box::new(WAVEHDR::default());
            Self {
                hdr,
                pcm,
                in_flight: false,
                prepared: false,
                end_pos: 0.0,
                seq: 0,
            }
        }

        pub fn pcm_mut(&mut self) -> &mut [i16] {
            &mut self.pcm
        }
    }

    pub struct WaveOutDevice {
        hwo: HWAVEOUT,
        pub sample_rate: u32,
        pub slots: Vec<WaveSlot>,
        paused: bool,
        next_seq: u64,
    }

    impl WaveOutDevice {
        pub fn open(sample_rate: u32, slot_count: usize, slot_frames: usize, wave_event: &EventHandle) -> anyhow::Result<Self> {
            let sample_rate = sample_rate.max(8000);
            let wfx = WAVEFORMATEX {
                wFormatTag: WAVE_FORMAT_PCM as u16,
                nChannels: 2,
                nSamplesPerSec: sample_rate,
                nAvgBytesPerSec: sample_rate * 4,
                nBlockAlign: 4,
                wBitsPerSample: 16,
                cbSize: 0,
            };
            let mut hwo = HWAVEOUT::default();
            let err = unsafe {
                waveOutOpen(
                    Some(&mut hwo),
                    WAVE_MAPPER,
                    &wfx,
                    wave_event.raw().0 as usize,
                    0,
                    CALLBACK_EVENT,
                )
            };
            if err != 0 {
                return Err(anyhow::anyhow!("waveOutOpen({sample_rate} Hz) failed with mmresult {err}"));
            }
            let slots = (0..slot_count).map(|_| WaveSlot::new(slot_frames)).collect();
            Ok(Self {
                hwo,
                sample_rate,
                slots,
                paused: false,
                next_seq: 1,
            })
        }

        pub fn in_flight_count(&self) -> usize {
            self.slots.iter().filter(|s| s.in_flight).count()
        }

        pub fn reclaim_done(&mut self) -> Option<f64> {
            let mut highest_seq = 0u64;
            let mut done_pos = None;
            for slot in &mut self.slots {
                if slot.in_flight && (slot.hdr.dwFlags & WHDR_DONE) != 0 {
                    slot.in_flight = false;
                    if slot.seq > highest_seq {
                        highest_seq = slot.seq;
                        done_pos = Some(slot.end_pos);
                    }
                }
            }
            done_pos
        }

        pub fn next_free_slot_idx(&self) -> Option<usize> {
            self.slots.iter().position(|s| !s.in_flight)
        }

        pub fn submit_slot(&mut self, idx: usize, sample_count: usize, end_pos: f64) -> anyhow::Result<()> {
            if self.paused {
                let _ = unsafe { waveOutRestart(self.hwo) };
                self.paused = false;
            }
            let slot = &mut self.slots[idx];
            if slot.prepared && (slot.hdr.dwFlags & WHDR_PREPARED) != 0 {
                let _ = unsafe {
                    waveOutUnprepareHeader(
                        self.hwo,
                        slot.hdr.as_mut(),
                        std::mem::size_of::<WAVEHDR>() as u32,
                    )
                };
                slot.prepared = false;
            }
            let byte_len = (sample_count * std::mem::size_of::<i16>()) as u32;
            slot.hdr.lpData = windows::core::PSTR(slot.pcm.as_mut_ptr().cast::<u8>());
            slot.hdr.dwBufferLength = byte_len;
            slot.hdr.dwBytesRecorded = 0;
            slot.hdr.dwUser = 0;
            slot.hdr.dwFlags = 0;
            slot.hdr.dwLoops = 0;
            slot.hdr.lpNext = std::ptr::null_mut();
            slot.hdr.reserved = 0;

            let prep_err = unsafe {
                waveOutPrepareHeader(
                    self.hwo,
                    slot.hdr.as_mut(),
                    std::mem::size_of::<WAVEHDR>() as u32,
                )
            };
            if prep_err != 0 {
                return Err(anyhow::anyhow!("waveOutPrepareHeader failed: {prep_err}"));
            }
            slot.prepared = true;

            let write_err = unsafe {
                waveOutWrite(
                    self.hwo,
                    slot.hdr.as_mut(),
                    std::mem::size_of::<WAVEHDR>() as u32,
                )
            };
            if write_err != 0 {
                let _ = unsafe {
                    waveOutUnprepareHeader(
                        self.hwo,
                        slot.hdr.as_mut(),
                        std::mem::size_of::<WAVEHDR>() as u32,
                    )
                };
                slot.prepared = false;
                return Err(anyhow::anyhow!("waveOutWrite failed: {write_err}"));
            }
            slot.in_flight = true;
            slot.end_pos = end_pos;
            slot.seq = self.next_seq;
            self.next_seq = self.next_seq.wrapping_add(1);
            Ok(())
        }

        pub fn pause(&mut self) {
            if !self.paused {
                unsafe {
                    let _ = waveOutPause(self.hwo);
                }
                self.paused = true;
            }
        }

        pub fn resume(&mut self) {
            if self.paused {
                unsafe {
                    let _ = waveOutRestart(self.hwo);
                }
                self.paused = false;
            }
        }

        pub fn reset(&mut self) {
            unsafe {
                let _ = waveOutReset(self.hwo);
            }
            for slot in &mut self.slots {
                if slot.prepared {
                    unsafe {
                        let _ = waveOutUnprepareHeader(
                            self.hwo,
                            slot.hdr.as_mut(),
                            std::mem::size_of::<WAVEHDR>() as u32,
                        );
                    }
                    slot.prepared = false;
                }
                slot.in_flight = false;
                slot.hdr.dwFlags = 0;
            }
            self.paused = false;
        }
    }

    impl Drop for WaveOutDevice {
        fn drop(&mut self) {
            self.reset();
            if !self.hwo.is_invalid() {
                unsafe {
                    let _ = waveOutClose(self.hwo);
                }
                self.hwo = HWAVEOUT::default();
            }
        }
    }
}

pub struct AudioPlayer {
    commands: Sender<PlayerCommand>,
    events: Receiver<PlayerEvent>,
    #[cfg(windows)]
    cmd_event: Arc<win_audio::EventHandle>,
    worker: Option<JoinHandle<()>>,
}

impl AudioPlayer {
    #[cfg(windows)]
    pub fn start() -> anyhow::Result<Self> {
        let (commands_tx, commands_rx) = mpsc::unbounded();
        let (events_tx, events_rx) = mpsc::unbounded();
        let cmd_event = Arc::new(win_audio::EventHandle::new_auto()?);
        let cmd_event_worker = cmd_event.clone();
        let (ready_tx, ready_rx) = mpsc::bounded(1);
        let worker = thread::Builder::new()
            .name("masuzu-audio".into())
            .spawn(move || match win_audio::EventHandle::new_auto() {
                Ok(wave_event) => {
                    let _ = ready_tx.send(Ok(()));
                    Worker::new(cmd_event_worker, wave_event)
                        .run(commands_rx, events_tx);
                }
                Err(error) => {
                    let _ = ready_tx.send(Err(error.to_string()));
                }
            })?;
        match ready_rx.recv_timeout(Duration::from_secs(4)) {
            Ok(Ok(())) => Ok(Self {
                commands: commands_tx,
                events: events_rx,
                cmd_event,
                worker: Some(worker),
            }),
            Ok(Err(error)) => {
                let _ = worker.join();
                Err(anyhow!(error))
            }
            Err(error) => {
                drop(worker);
                Err(anyhow!("audio engine did not initialize: {error}"))
            }
        }
    }

    #[cfg(not(windows))]
    pub fn start() -> anyhow::Result<Self> {
        Err(anyhow!("AudioPlayer requires Windows"))
    }

    pub fn send(&self, command: PlayerCommand) -> anyhow::Result<()> {
        self.commands
            .send(command)
            .context("the audio playback engine is not running")?;
        #[cfg(windows)]
        self.cmd_event.signal();
        Ok(())
    }

    pub fn try_event(&self) -> Option<PlayerEvent> {
        self.events.try_recv().ok()
    }
}

impl Drop for AudioPlayer {
    fn drop(&mut self) {
        let _ = self.commands.send(PlayerCommand::Stop);
        #[cfg(windows)]
        self.cmd_event.signal();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

struct OpenedMedia {
    format: Box<dyn FormatReader>,
    decoder: Box<dyn Decoder>,
    track_id: u32,
    sample_rate: u32,
    time_base: Option<TimeBase>,
    duration: Option<f64>,
    state: State,
    decode_eof: bool,
    pcm_queue: VecDeque<f32>, // interleaved stereo f32
    sample_buf: Option<SampleBuffer<f32>>,
    resample_phase: f64,
    media_pos_decoded: f64,
    completed_pos: f64,
    queued_end_pos: f64,
    last_clock_anchor: Instant,
}

#[cfg(windows)]
struct Worker {
    cmd_event: Arc<win_audio::EventHandle>,
    wave_event: win_audio::EventHandle,
    wave_out: Option<win_audio::WaveOutDevice>,
    media: Option<OpenedMedia>,
    volume: f64,
    muted: bool,
    speed: f64,
    loop_enabled: bool,
    last_emit: Instant,
}

#[cfg(windows)]
impl Worker {
    fn new(cmd_event: Arc<win_audio::EventHandle>, wave_event: win_audio::EventHandle) -> Self {
        Self {
            cmd_event,
            wave_event,
            wave_out: None,
            media: None,
            volume: 0.75,
            muted: false,
            speed: 1.0,
            loop_enabled: false,
            last_emit: Instant::now() - STATE_EMIT_INTERVAL,
        }
    }

    fn run(mut self, commands: Receiver<PlayerCommand>, events: Sender<PlayerEvent>) {
        loop {
            let timeout_ms = match self.media.as_ref().map(|m| &m.state.playback) {
                Some(Playback::Playing) => Some(90),
                _ => None, // Block with 0% CPU when Idle, Paused, or Ended.
            };
            win_audio::EventHandle::wait_two(&self.cmd_event, &self.wave_event, timeout_ms);

            let mut stop_requested = false;
            let mut latest_open: Option<(String, Option<f64>)> = None;
            let mut latest_seek: Option<(f64, bool)> = None;
            let mut accumulated_skip: f64 = 0.0;
            let mut dirty = false;

            while let Ok(cmd) = commands.try_recv() {
                match cmd {
                    PlayerCommand::Stop => {
                        stop_requested = true;
                        break;
                    }
                    PlayerCommand::Open(path) => {
                        latest_open = Some((path, None));
                        latest_seek = None;
                        accumulated_skip = 0.0;
                    }
                    PlayerCommand::OpenAt { path, start } => {
                        latest_open = Some((path, start));
                        latest_seek = None;
                        accumulated_skip = 0.0;
                    }
                    PlayerCommand::Seek(pos) | PlayerCommand::SeekFast(pos) => {
                        latest_seek = Some((pos, false));
                        accumulated_skip = 0.0;
                    }
                    PlayerCommand::Skip(delta) => {
                        if let Some((pos, _)) = latest_seek.take() {
                            latest_seek = Some(((pos + delta).max(0.0), false));
                        } else {
                            accumulated_skip += delta;
                        }
                    }
                    PlayerCommand::Restart => {
                        latest_seek = Some((0.0, true));
                        accumulated_skip = 0.0;
                    }
                    PlayerCommand::TogglePause => {
                        self.toggle_pause();
                        dirty = true;
                    }
                    PlayerCommand::SetPaused(paused) => {
                        self.set_paused(paused);
                        dirty = true;
                    }
                    PlayerCommand::SetVolume(vol) => {
                        self.volume = vol.clamp(0.0, 1.0);
                    }
                    PlayerCommand::SetMuted(muted) => {
                        self.muted = muted;
                    }
                    PlayerCommand::SetSpeed(speed) => {
                        let clamped = speed.clamp(0.5, 2.0);
                        if (self.speed - clamped).abs() > 0.001 {
                            self.speed = clamped;
                        }
                    }
                    PlayerCommand::SetLoop(enabled) => {
                        self.loop_enabled = enabled;
                        if enabled
                            && self
                                .media
                                .as_ref()
                                .is_some_and(|m| m.state.playback == Playback::Ended)
                        {
                            self.seek_to(0.0, true);
                            dirty = true;
                        }
                    }
                    PlayerCommand::AddSubtitle(_)
                    | PlayerCommand::SelectAudioTrack(_)
                    | PlayerCommand::SelectSubtitleTrack(_)
                    | PlayerCommand::CycleAudioTrack
                    | PlayerCommand::CycleSubtitleTrack => {}
                }
            }

            if stop_requested {
                break;
            }

            if let Some((path, start)) = latest_open {
                match self.open_file(&path, start) {
                    Ok(()) => {
                        dirty = true;
                        let _ = events.send(PlayerEvent::TrimHint);
                    }
                    Err(err) => {
                        let _ = events.send(PlayerEvent::UnsupportedAudio {
                            path,
                            start,
                            reason: err.to_string(),
                        });
                    }
                }
            }

            if let Some((target, force_play)) = latest_seek {
                self.seek_to(target, force_play);
                dirty = true;
                let _ = events.send(PlayerEvent::TrimHint);
            } else if accumulated_skip.abs() > 0.001 {
                let cur = self.current_position();
                self.seek_to((cur + accumulated_skip).max(0.0), false);
                dirty = true;
            }

            if self.service_audio(&events) {
                dirty = true;
            }

            let now = Instant::now();
            let playing = self
                .media
                .as_ref()
                .is_some_and(|m| m.state.playback == Playback::Playing);
            if dirty || (playing && now.duration_since(self.last_emit) >= STATE_EMIT_INTERVAL) {
                self.emit_state(&events);
                self.last_emit = now;
            }
        }

        if let Some(mut wo) = self.wave_out.take() {
            wo.reset();
        }
    }

    fn open_file(&mut self, path_str: &str, start: Option<f64>) -> anyhow::Result<()> {
        if let Some(wo) = &mut self.wave_out {
            wo.reset();
        }
        self.media = None;

        let path = Path::new(path_str);
        let codecs: &'static CodecRegistry = get_codecs();
        let probe: &'static Probe = get_probe();
        let mut opened = open_symphonia_media(path, codecs, probe)?;

        let want_reopen = self
            .wave_out
            .as_ref()
            .is_none_or(|wo| wo.sample_rate != opened.sample_rate);
        if want_reopen {
            self.wave_out = None;
            self.wave_out = Some(win_audio::WaveOutDevice::open(
                opened.sample_rate,
                SLOT_COUNT,
                SLOT_FRAMES,
                &self.wave_event,
            )?);
        }

        opened.state.playback = Playback::Playing;
        opened.last_clock_anchor = Instant::now();
        self.media = Some(opened);

        if let Some(start_pos) = start.filter(|&s| s > 0.2) {
            self.seek_to(start_pos, true);
        }
        Ok(())
    }

    fn current_position(&self) -> f64 {
        let Some(media) = &self.media else {
            return 0.0;
        };
        let mut pos = if media.state.playback == Playback::Playing {
            let elapsed = media.last_clock_anchor.elapsed().as_secs_f64() * self.speed;
            let ceiling = if media.queued_end_pos > media.completed_pos {
                media.queued_end_pos
            } else {
                media.media_pos_decoded
            };
            (media.completed_pos + elapsed).min(ceiling)
        } else {
            media.state.position
        };
        if let Some(dur) = media.duration {
            pos = pos.clamp(0.0, dur);
        }
        pos.max(0.0)
    }

    fn toggle_pause(&mut self) {
        let Some(media) = &mut self.media else {
            return;
        };
        match media.state.playback {
            Playback::Playing => {
                let pos = self.current_position();
                if let Some(media) = &mut self.media {
                    media.state.position = pos;
                    media.state.playback = Playback::Paused;
                }
                if let Some(wo) = &mut self.wave_out {
                    wo.pause();
                }
            }
            Playback::Paused => {
                if let Some(media) = &mut self.media {
                    media.state.playback = Playback::Playing;
                    media.last_clock_anchor = Instant::now();
                }
                if let Some(wo) = &mut self.wave_out {
                    wo.resume();
                }
            }
            Playback::Ended => {
                self.seek_to(0.0, true);
            }
            Playback::Idle | Playback::Loading => {}
        }
    }

    fn set_paused(&mut self, paused: bool) {
        let Some(current) = self.media.as_ref().map(|m| m.state.playback.clone()) else {
            return;
        };
        if paused && current == Playback::Playing {
            self.toggle_pause();
        } else if !paused && matches!(current, Playback::Paused | Playback::Ended) {
            self.toggle_pause();
        }
    }

    fn seek_to(&mut self, target_secs: f64, force_play: bool) {
        let Some(media) = &mut self.media else {
            return;
        };
        let dur_limit = media.duration.unwrap_or(f64::MAX);
        let max_seek = if dur_limit.is_finite() && dur_limit > 0.25 && target_secs > 0.0 {
            (dur_limit - 0.15).max(0.0)
        } else {
            dur_limit.max(0.0)
        };
        let clamped = target_secs.clamp(0.0, max_seek);

        if let Some(wo) = &mut self.wave_out {
            wo.reset();
        }
        media.pcm_queue.clear();
        media.resample_phase = 0.0;
        media.decode_eof = false;

        let seek_time = Time::from(clamped);
        let make_req = || SeekTo::Time {
            time: seek_time,
            track_id: Some(media.track_id),
        };
        let seeked = match media.format.seek(SeekMode::Coarse, make_req()) {
            Ok(s) => Ok(s),
            Err(SymError::SeekError(_)) => media.format.seek(SeekMode::Accurate, make_req()),
            Err(err) => Err(err),
        };
        media.decoder.reset();

        let landed = match seeked {
            Ok(info) => media
                .time_base
                .map(|tb| {
                    let t = tb.calc_time(info.actual_ts);
                    t.seconds as f64 + t.frac
                })
                .unwrap_or(clamped),
            Err(_) => {
                // Near-EOF seek overflow: step cleanly to target clamped near end.
                clamped
            }
        };
        media.media_pos_decoded = landed;
        media.completed_pos = landed;
        media.queued_end_pos = landed;
        media.state.position = landed;
        media.last_clock_anchor = Instant::now();
        if force_play {
            media.state.playback = Playback::Playing;
        } else if media.state.playback == Playback::Ended {
            media.state.playback = Playback::Paused;
        }
    }

    fn service_audio(&mut self, events: &Sender<PlayerEvent>) -> bool {
        let Some(media) = &mut self.media else {
            return false;
        };
        if media.state.playback != Playback::Playing {
            return false;
        }

        if let Some(wo) = &mut self.wave_out {
            if let Some(done_pos) = wo.reclaim_done() {
                media.completed_pos = done_pos;
                media.last_clock_anchor = Instant::now();
            }
        }

        loop {
            let free_idx = match &self.wave_out {
                Some(wo) => wo.next_free_slot_idx(),
                None => break,
            };
            let Some(slot_idx) = free_idx else {
                break;
            };

            let needed_src_frames =
                ((SLOT_FRAMES as f64 * self.speed).ceil() as usize).saturating_add(4);
            while media.pcm_queue.len() / 2 < needed_src_frames && !media.decode_eof {
                if !decode_next_packet(media) {
                    media.decode_eof = true;
                    break;
                }
            }

            let available_frames = media.pcm_queue.len() / 2;
            if available_frames == 0 {
                break;
            }

            let gain = if self.muted {
                0.0
            } else {
                self.volume.clamp(0.0, 1.0) as f32
            };
            let sr = media.sample_rate.max(1) as f64;
            let mut out_frames = 0usize;
            let src_consumed;
            let end_pos;

            {
                let Some(wo) = &mut self.wave_out else {
                    break;
                };
                let dst = wo.slots[slot_idx].pcm_mut();
                if (self.speed - 1.0).abs() < 1e-4 {
                    let count = SLOT_FRAMES.min(available_frames);
                    for i in 0..count {
                        let l = media.pcm_queue.pop_front().unwrap_or(0.0) * gain;
                        let r = media.pcm_queue.pop_front().unwrap_or(0.0) * gain;
                        dst[i * 2] = float_to_i16(l);
                        dst[i * 2 + 1] = float_to_i16(r);
                    }
                    out_frames = count;
                    src_consumed = count;
                    media.resample_phase = 0.0;
                } else {
                    let mut phase = media.resample_phase;
                    while out_frames < SLOT_FRAMES {
                        let i0 = phase.floor() as usize;
                        let frac = (phase - i0 as f64) as f32;
                        let i1 = i0 + 1;
                        if i1 >= available_frames {
                            break;
                        }
                        let l0 = media.pcm_queue[i0 * 2];
                        let r0 = media.pcm_queue[i0 * 2 + 1];
                        let l1 = media.pcm_queue[i1 * 2];
                        let r1 = media.pcm_queue[i1 * 2 + 1];
                        dst[out_frames * 2] = float_to_i16((l0 + (l1 - l0) * frac) * gain);
                        dst[out_frames * 2 + 1] = float_to_i16((r0 + (r1 - r0) * frac) * gain);
                        out_frames += 1;
                        phase += self.speed;
                    }
                    if out_frames == 0 && media.decode_eof {
                        // Drain remaining tail frame cleanly at EOF.
                        let l = media.pcm_queue.pop_front().unwrap_or(0.0) * gain;
                        let r = media.pcm_queue.pop_front().unwrap_or(0.0) * gain;
                        dst[0] = float_to_i16(l);
                        dst[1] = float_to_i16(r);
                        out_frames = 1;
                        src_consumed = available_frames;
                        media.pcm_queue.clear();
                        media.resample_phase = 0.0;
                    } else {
                        let drop_frames = phase.floor() as usize;
                        for _ in 0..(drop_frames * 2).min(media.pcm_queue.len()) {
                            media.pcm_queue.pop_front();
                        }
                        src_consumed = drop_frames;
                        media.resample_phase = phase - drop_frames as f64;
                    }
                }
                media.queued_end_pos += src_consumed as f64 / sr;
                end_pos = media.queued_end_pos;
            }

            if out_frames == 0 {
                break;
            }
            if let Some(wo) = &mut self.wave_out {
                if let Err(err) = wo.submit_slot(slot_idx, out_frames * 2, end_pos) {
                    let _ = events.send(PlayerEvent::Error(err.to_string()));
                    break;
                }
            }
        }

        // Check natural end of file after all hardware slots finish playing.
        let in_flight = self.wave_out.as_ref().map_or(0, |wo| wo.in_flight_count());
        let media = self.media.as_ref().unwrap();
        if media.decode_eof && media.pcm_queue.is_empty() && in_flight == 0 {
            if self.loop_enabled {
                self.seek_to(0.0, true);
                let _ = self.service_audio(events);
                return true;
            }
            if let Some(media) = &mut self.media {
                media.state.playback = Playback::Ended;
                if let Some(dur) = media.duration {
                    media.state.position = dur;
                    media.completed_pos = dur;
                } else {
                    media.state.position = media.queued_end_pos;
                }
            }
            return true;
        }
        false
    }

    fn emit_state(&mut self, events: &Sender<PlayerEvent>) {
        let Some(media) = &self.media else {
            return;
        };
        let mut snapshot = media.state.clone();
        snapshot.position = self.current_position();
        let _ = events.send(PlayerEvent::State(snapshot));
    }
}

#[inline]
fn float_to_i16(sample: f32) -> i16 {
    (sample.clamp(-1.0, 1.0) * i16::MAX as f32) as i16
}

fn open_symphonia_media(
    path: &Path,
    codecs: &CodecRegistry,
    probe: &Probe,
) -> anyhow::Result<OpenedMedia> {
    let file = Box::new(File::open(path).with_context(|| format!("opening {}", path.display()))?);
    let mss = MediaSourceStream::new(file, MediaSourceStreamOptions::default());

    let mut hint = Hint::new();
    if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
        hint.with_extension(ext);
    }

    let format_opts = FormatOptions {
        enable_gapless: true,
        ..Default::default()
    };
    let metadata_opts = MetadataOptions {
        limit_metadata_bytes: Limit::Maximum(512 * 1024),
        // Skip loading multi-MB embedded cover artwork (APIC) bytes in compact audio mode.
        limit_visual_bytes: Limit::Maximum(0),
    };

    let mut probed = probe
        .format(&hint, mss, &format_opts, &metadata_opts)
        .with_context(|| format!("probing audio format for {}", path.display()))?;

    let track = probed
        .format
        .tracks()
        .iter()
        .find(|t| t.codec_params.codec != CODEC_TYPE_NULL)
        .ok_or_else(|| anyhow!("no decodable audio track in {}", path.display()))?;

    let track_id = track.id;
    let params = track.codec_params.clone();
    let sample_rate = params.sample_rate.unwrap_or(44100);
    let src_channels = params.channels.map_or(2, |c| c.count());
    let time_base = params
        .time_base
        .or_else(|| (sample_rate > 0).then(|| TimeBase::new(1, sample_rate)));

    let mut duration = params.n_frames.and_then(|n| {
        if let Some(tb) = time_base {
            let t = tb.calc_time(n);
            Some(t.seconds as f64 + t.frac)
        } else if sample_rate > 0 {
            Some(n as f64 / f64::from(sample_rate))
        } else {
            None
        }
    });
    if duration.is_none()
        && path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("mp3"))
    {
        duration = estimate_mp3_duration(path);
    }

    let decoder = codecs
        .make(&params, &DecoderOptions::default())
        .with_context(|| format!("creating audio decoder for {}", path.display()))?;

    let mut title = String::new();
    let mut artist = String::new();
    let mut album = String::new();

    if let Some(md) = probed.metadata.get() {
        if let Some(rev) = md.current() {
            extract_tags(rev, &mut title, &mut artist, &mut album);
        }
    }
    if let Some(rev) = probed.format.metadata().current() {
        extract_tags(rev, &mut title, &mut artist, &mut album);
    }
    if title.is_empty() {
        title = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("Masuzu Player")
            .to_owned();
    }

    let state = State {
        playback: Playback::Paused,
        position: 0.0,
        duration,
        tracks: vec![Track {
            id: 1,
            kind: "audio".to_owned(),
            title: format!("{sample_rate} Hz · {src_channels} ch"),
            lang: String::new(),
            artwork: false,
            selected: true,
        }],
        title,
        artist,
        album,
        ..State::default()
    };

    Ok(OpenedMedia {
        format: probed.format,
        decoder,
        track_id,
        sample_rate,
        time_base,
        duration,
        state,
        decode_eof: false,
        pcm_queue: VecDeque::with_capacity(SLOT_FRAMES * 4),
        sample_buf: None,
        resample_phase: 0.0,
        media_pos_decoded: 0.0,
        completed_pos: 0.0,
        queued_end_pos: 0.0,
        last_clock_anchor: Instant::now(),
    })
}

fn extract_tags(rev: &MetadataRevision, title: &mut String, artist: &mut String, album: &mut String) {
    for tag in rev.tags() {
        let val = tag.value.to_string();
        let trimmed = val.trim();
        if trimmed.is_empty() {
            continue;
        }
        match tag.std_key {
            Some(StandardTagKey::TrackTitle) if title.is_empty() => *title = trimmed.to_owned(),
            Some(StandardTagKey::Artist) if artist.is_empty() => *artist = trimmed.to_owned(),
            Some(StandardTagKey::Album) if album.is_empty() => *album = trimmed.to_owned(),
            _ => {}
        }
    }
}

fn decode_next_packet(media: &mut OpenedMedia) -> bool {
    loop {
        let packet = match media.format.next_packet() {
            Ok(packet) => packet,
            Err(SymError::ResetRequired) => {
                media.decoder.reset();
                continue;
            }
            Err(_) => return false,
        };
        if packet.track_id() != media.track_id {
            continue;
        }
        match media.decoder.decode(&packet) {
            Ok(audio_buf) => {
                let spec = *audio_buf.spec();
                let frames = audio_buf.frames();
                if frames == 0 {
                    continue;
                }
                let ch_count = spec.channels.count().max(1);
                let cap_samples = audio_buf.capacity() * ch_count;
                let need_new = media
                    .sample_buf
                    .as_ref()
                    .is_none_or(|b| b.capacity() < cap_samples);
                if need_new {
                    media.sample_buf =
                        Some(SampleBuffer::<f32>::new(audio_buf.capacity() as u64, spec));
                }
                let buf = media.sample_buf.as_mut().unwrap();
                buf.copy_interleaved_ref(audio_buf);
                let samples = buf.samples();
                match ch_count {
                    1 => {
                        for &s in samples {
                            media.pcm_queue.push_back(s);
                            media.pcm_queue.push_back(s);
                        }
                    }
                    2 => {
                        media.pcm_queue.extend(samples.iter().copied());
                    }
                    n => {
                        for frame in samples.chunks_exact(n) {
                            media.pcm_queue.push_back(frame[0]);
                            media.pcm_queue.push_back(frame[1]);
                        }
                    }
                }
                let actual_frames = samples.len() / ch_count;
                media.media_pos_decoded += actual_frames as f64 / media.sample_rate.max(1) as f64;
                return true;
            }
            Err(SymError::DecodeError(_)) => continue,
            Err(_) => return false,
        }
    }
}

/// Fast fallback MPEG bitrate/duration estimator when container headers lack `n_frames`.
fn estimate_mp3_duration(path: &Path) -> Option<f64> {
    let mut file = File::open(path).ok()?;
    let file_len = file.metadata().ok()?.len();
    let mut header10 = [0u8; 10];
    if file.read_exact(&mut header10).is_err() {
        return None;
    }
    let mut offset = if &header10[0..3] == b"ID3" {
        let size = ((u64::from(header10[6] & 0x7f)) << 21)
            | ((u64::from(header10[7] & 0x7f)) << 14)
            | ((u64::from(header10[8] & 0x7f)) << 7)
            | u64::from(header10[9] & 0x7f);
        10 + size
    } else {
        0
    };
    let _ = file.seek(SeekFrom::Start(offset)).ok()?;
    let mut probe_buf = [0u8; 8192];
    let n = file.read(&mut probe_buf).ok()?;
    let buf = &probe_buf[..n];
    for i in 0..buf.len().saturating_sub(4) {
        if buf[i] == 0xff && (buf[i + 1] & 0xe0) == 0xe0 {
            let b1 = buf[i + 1];
            let b2 = buf[i + 2];
            let version_bits = (b1 >> 3) & 0x03;
            let layer_bits = (b1 >> 1) & 0x03;
            let br_idx = (b2 >> 4) as usize;
            if version_bits == 1 || layer_bits != 1 || br_idx == 0 || br_idx == 15 {
                continue;
            }
            const MPEG1_L3_KBPS: [u64; 16] =
                [0, 32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320, 0];
            const MPEG2_L3_KBPS: [u64; 16] =
                [0, 8, 16, 24, 32, 40, 48, 56, 64, 80, 96, 112, 128, 144, 160, 0];
            let kbps = if version_bits == 3 {
                MPEG1_L3_KBPS[br_idx]
            } else {
                MPEG2_L3_KBPS[br_idx]
            };
            if kbps > 0 && file_len > offset + i as u64 {
                offset += i as u64;
                let audio_bytes = file_len.saturating_sub(offset);
                return Some((audio_bytes as f64 * 8.0) / (kbps as f64 * 1000.0));
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn can_handle_matches_supported_audio_extensions() {
        for ok in ["a.mp3", "B.MP3", "c.flac", "d.wav", "e.aac", "f.m4a", "g.ogg"] {
            assert!(can_handle(Path::new(ok)), "{ok} should be supported");
        }
        for no in ["a.opus", "b.mp4", "c.avi", "d.mkv", "noext"] {
            assert!(!can_handle(Path::new(no)), "{no} should not be handled here");
        }
    }

    #[test]
    fn probe_and_seek_real_downloads_mp3_if_present() {
        let sample = Path::new(
            r"C:\Users\ROG\Downloads\Lost Frequencies - Tomorrowland Thailand 2026 (Full Set) - 320.MP3",
        );
        if !sample.is_file() {
            return;
        }
        let mut media = open_symphonia_media(sample, get_codecs(), get_probe())
            .expect("open real 320 MP3");
        let dur = media.duration.expect("duration should be detected");
        assert!(dur > 180.0 && dur < 220.0, "unexpected duration {dur}");
        assert!(media.state.audio_only());
        assert_eq!(media.sample_rate, 44100);
        assert!(decode_next_packet(&mut media));
        assert!(!media.pcm_queue.is_empty());

        // Coarse seek forward & backward.
        let req_fwd = SeekTo::Time {
            time: Time::from(120.0),
            track_id: Some(media.track_id),
        };
        let res_fwd = media
            .format
            .seek(SeekMode::Coarse, req_fwd)
            .expect("coarse forward seek");
        media.decoder.reset();
        let landed_fwd = media
            .time_base
            .map(|tb| {
                let t = tb.calc_time(res_fwd.actual_ts);
                t.seconds as f64 + t.frac
            })
            .unwrap_or(0.0);
        assert!((landed_fwd - 120.0).abs() < 3.0, "landed at {landed_fwd}");
        assert!(decode_next_packet(&mut media));

        let req_back = SeekTo::Time {
            time: Time::from(30.0),
            track_id: Some(media.track_id),
        };
        let res_back = media
            .format
            .seek(SeekMode::Coarse, req_back)
            .expect("coarse backward seek");
        media.decoder.reset();
        let landed_back = media
            .time_base
            .map(|tb| {
                let t = tb.calc_time(res_back.actual_ts);
                t.seconds as f64 + t.frac
            })
            .unwrap_or(0.0);
        assert!((landed_back - 30.0).abs() < 3.0, "landed at {landed_back}");
    }
}
