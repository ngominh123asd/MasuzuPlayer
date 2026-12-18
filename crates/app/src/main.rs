#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::{
    env,
    path::PathBuf,
    sync::{atomic::AtomicU64, Arc, Mutex},
    time::{Duration, Instant},
};

use anyhow::Context;
use masuzu_core::{
    audio::{self, AudioPlayer},
    mpv::{MpvPlayer, PlayerCommand, PlayerEvent, VideoFrame},
    resume::Resume,
    settings::AppSettings,
    Playback, State,
};
use masuzu_platform_windows::{
    configure_popup_window, configure_window, copy_file_to_clipboard, copy_text_to_clipboard,
    ensure_single_instance, focus_popup_window, is_app_or_popup_foreground, is_audio_file,
    is_supported_media_file, open_with_default_app, position_popup_window,
    process_working_set_bytes, reveal_in_explorer, set_popup_opacity, trim_process_working_set,
    DisplayAwake, HighResTimerGuard, VideoSurfaceHost, WindowState, FILE_EXTENSIONS,
    SUBTITLE_EXTENSIONS,
};
use masuzu_render::{GdiPopupSurface, GdiRenderer, PlayerWindow, PopupSurface};
use masuzu_ui::{
    controls::{
        drag_threshold_crossed, shortcut_action, Action, Direction, HudLayout, HudVisibility,
        MarqueeState, MotionTargets, PopupMenu, PopupRowKind, ScanHold, UiMotion,
        AUDIO_WINDOW_HEIGHT_DP, AUDIO_WINDOW_WIDTH_DP,
    },
    theme::Tokens,
};
use rfd::FileDialog;
use winit::{
    application::ApplicationHandler,
    event::{ElementState, KeyEvent, MouseButton, MouseScrollDelta, WindowEvent},
    event_loop::{ActiveEventLoop, ControlFlow, EventLoop},
    keyboard::{KeyCode, ModifiersState, PhysicalKey},
    window::{WindowAttributes, WindowId},
};

const APP_NAME: &str = "Masuzu Player";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PlayerKind {
    RustAudio,
    MpvAudio,
    MpvVideo,
}

enum ActivePlayer {
    Audio(AudioPlayer),
    Mpv(MpvPlayer),
}

impl ActivePlayer {
    fn kind(&self) -> PlayerKind {
        match self {
            Self::Audio(_) => PlayerKind::RustAudio,
            Self::Mpv(mpv) => {
                if mpv.is_video_mode() {
                    PlayerKind::MpvVideo
                } else {
                    PlayerKind::MpvAudio
                }
            }
        }
    }

    fn send(&self, command: PlayerCommand) -> anyhow::Result<()> {
        match self {
            Self::Audio(audio) => audio.send(command),
            Self::Mpv(mpv) => mpv.send(command),
        }
    }

    fn try_event(&self) -> Option<PlayerEvent> {
        match self {
            Self::Audio(audio) => audio.try_event(),
            Self::Mpv(mpv) => mpv.try_event(),
        }
    }

    fn is_video_mode(&self) -> bool {
        matches!(self, Self::Mpv(mpv) if mpv.is_video_mode())
    }

    fn recycle_frame(&self, frame: VideoFrame) {
        if let Self::Mpv(mpv) = self {
            mpv.recycle_frame(frame);
        }
    }
}

enum ActivePopupSurface {
    Gdi(GdiPopupSurface),
    Gpu(PopupSurface),
}

impl ActivePopupSurface {
    fn window(&self) -> &Arc<winit::window::Window> {
        match self {
            Self::Gdi(ps) => ps.window(),
            Self::Gpu(ps) => ps.window(),
        }
    }

    fn id(&self) -> WindowId {
        match self {
            Self::Gdi(ps) => ps.id(),
            Self::Gpu(ps) => ps.id(),
        }
    }
}

enum ActiveRenderer {
    Gdi(GdiRenderer),
    Gpu(PlayerWindow),
}

impl ActiveRenderer {
    fn is_gpu(&self) -> bool {
        matches!(self, Self::Gpu(_))
    }

    fn resize(&mut self, width: u32, height: u32, scale_factor: f64) {
        match self {
            Self::Gdi(r) => r.resize(width, height, scale_factor),
            Self::Gpu(r) => r.resize(width, height, scale_factor),
        }
    }

    fn update_settings(&mut self, settings: AppSettings) {
        match self {
            Self::Gdi(r) => r.update_settings(settings),
            Self::Gpu(r) => r.update_settings(settings),
        }
    }

    fn release_video_resources(&mut self) {
        if let Self::Gpu(r) = self {
            r.release_video_resources();
        }
    }

    fn release_hud_overlay(&mut self) {
        if let Self::Gpu(r) = self {
            r.release_hud_overlay();
        }
    }

    fn trim_memory(&mut self) {
        match self {
            Self::Gdi(r) => r.trim_memory(),
            Self::Gpu(r) => r.trim_memory(),
        }
    }

    fn title_marquee_cycle_dp(
        &mut self,
        title: &str,
        window_width_px: u32,
        scale: f32,
    ) -> Option<f32> {
        match self {
            Self::Gdi(r) => r.title_marquee_cycle_dp(title, window_width_px, scale),
            Self::Gpu(r) => r.title_marquee_cycle_dp(title, window_width_px, scale),
        }
    }

    fn create_popup_surface(
        &self,
        window: Arc<winit::window::Window>,
    ) -> anyhow::Result<ActivePopupSurface> {
        match self {
            Self::Gdi(r) => r.create_popup_surface(window).map(ActivePopupSurface::Gdi),
            Self::Gpu(r) => r.create_popup_surface(window).map(ActivePopupSurface::Gpu),
        }
    }

    fn render_popup_surface(
        &mut self,
        popup_surface: &mut ActivePopupSurface,
        menu: &PopupMenu,
        motion: UiMotion,
        virtual_size: (u32, u32),
        min_tex_height: u32,
        settle_exact: bool,
    ) -> anyhow::Result<bool> {
        match (self, popup_surface) {
            (Self::Gdi(r), ActivePopupSurface::Gdi(ps)) => r.render_popup_surface(
                ps,
                menu,
                motion,
                virtual_size,
                min_tex_height,
                settle_exact,
            ),
            (Self::Gpu(r), ActivePopupSurface::Gpu(ps)) => r.render_popup_surface(
                ps,
                menu,
                motion,
                virtual_size,
                min_tex_height,
                settle_exact,
            ),
            _ => Ok(false),
        }
    }
}

struct App {
    // Declare `player` BEFORE `renderer`, `video_host`, and `window` so engines
    // shut down child surfaces/audio streams before `HWND_VIDEO` and `HWND_MAIN`
    // are destroyed on exit.
    player: Option<ActivePlayer>,
    // Declare `popup_surface` BEFORE `renderer` so secondary swapchains/DIBs
    // drop before their backing device/font resource on exit.
    popup_surface: Option<ActivePopupSurface>,
    renderer: Option<ActiveRenderer>,
    video_host: Option<VideoSurfaceHost>,
    window: Arc<winit::window::Window>,
    render_size: Arc<AtomicU64>,
    latest_frame: Arc<Mutex<Option<VideoFrame>>>,
    current_frame: Option<VideoFrame>,
    state: State,
    settings: AppSettings,
    hud: HudVisibility,
    motion: UiMotion,
    last_motion_tick: Instant,
    animating: bool,
    marquee_state: MarqueeState,
    last_title: String,
    pressed_button: Option<usize>,
    window_state: WindowState,
    awake: DisplayAwake,
    tokens: Tokens,
    settings_path: Option<PathBuf>,
    resume_path: Option<PathBuf>,
    resume: Resume,
    current_file: Option<PathBuf>,
    current_key: Option<String>,
    last_pointer: Instant,
    modifiers: ModifiersState,
    pointer: (f64, f64),
    dragging: Option<DragControl>,
    active_menu: Option<(MenuPage, f32, f32)>,
    last_menu_view: Option<PopupMenu>,
    menu_nav_seq: u32,
    menu_nav_dir: f32,
    menu_scroll_dp: f32,
    menu_scroll_target_dp: f32,
    popup_visible: bool,
    popup_pointer: (f64, f64),
    popup_anchor_screen: Option<(i32, i32)>,
    popup_last_rect: Option<(i32, i32, i32, i32)>,
    popup_last_alpha: Option<u8>,
    popup_last_hovered: Option<usize>,
    popup_last_slide_t: f32,
    popup_was_morphing: bool,
    popup_dirty: bool,
    popup_zorder_dirty: bool,
    popup_needs_focus: bool,
    popup_presented_current: bool,
    popup_opened_at: Option<Instant>,
    popup_dismissed: Option<(MenuPage, Instant)>,
    file_dialog_rx: Option<std::sync::mpsc::Receiver<DialogResult>>,
    scrub_position: Option<f64>,
    scrub_press_x: Option<f64>,
    scrub_dragged: bool,
    scrub_initial_exact: bool,
    last_sent_seek_pos: Option<f64>,
    last_scrub_seek: Instant,
    seek_settle_until: Option<Instant>,
    pending_ws_trim_at: Option<Instant>,
    last_periodic_trim: Instant,
    last_click: Instant,
    pending_video_click: Option<Instant>,
    video_press_origin: Option<(f64, f64)>,
    scanning: Option<ScanControl>,
    force_full_redraw: bool,
    title_only_redraw: bool,
    last_drawn_left_time: String,
    last_drawn_right_time: String,
    last_drawn_scrubber_x: f32,
    last_marquee_draw: Instant,
    last_drawn_marquee_px: f32,
    next_marquee_at: Option<Instant>,
    high_res_timer: HighResTimerGuard,
    video_hud_dirty: bool,
    last_video_hud_draw: Instant,
    last_seek_activity: Instant,
    last_hover_sig: (bool, Option<usize>, bool, bool, bool),
    close_requested: bool,
}

#[derive(Debug, Clone, Copy)]
enum DragControl {
    Volume,
    Scrubber,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MenuPage {
    Share,
    More,
    Speed,
    Audio,
    Subtitles,
    Display,
}

enum DialogResult {
    Media(Option<PathBuf>),
    Subtitle(Option<PathBuf>),
}

#[cfg(windows)]
#[derive(Clone, Copy)]
struct RawOwnerWindow(std::num::NonZeroIsize);

#[cfg(windows)]
impl raw_window_handle::HasWindowHandle for RawOwnerWindow {
    fn window_handle(
        &self,
    ) -> Result<raw_window_handle::WindowHandle<'_>, raw_window_handle::HandleError> {
        let handle = raw_window_handle::Win32WindowHandle::new(self.0);
        // SAFETY: The HWND stays alive for the lifetime of the player window;
        // the modal dialog thread only borrows it for IFileOpenDialog::Show.
        Ok(unsafe {
            raw_window_handle::WindowHandle::borrow_raw(
                raw_window_handle::RawWindowHandle::Win32(handle),
            )
        })
    }
}

#[cfg(windows)]
impl raw_window_handle::HasDisplayHandle for RawOwnerWindow {
    fn display_handle(
        &self,
    ) -> Result<raw_window_handle::DisplayHandle<'_>, raw_window_handle::HandleError> {
        let handle = raw_window_handle::WindowsDisplayHandle::new();
        // SAFETY: Windows display handle carries no pointer/lifetime invariant.
        Ok(unsafe {
            raw_window_handle::DisplayHandle::borrow_raw(
                raw_window_handle::RawDisplayHandle::Windows(handle),
            )
        })
    }
}

#[cfg(not(windows))]
#[derive(Clone, Copy)]
struct RawOwnerWindow;

#[cfg(not(windows))]
impl raw_window_handle::HasWindowHandle for RawOwnerWindow {
    fn window_handle(
        &self,
    ) -> Result<raw_window_handle::WindowHandle<'_>, raw_window_handle::HandleError> {
        Err(raw_window_handle::HandleError::NotSupported)
    }
}

#[cfg(not(windows))]
impl raw_window_handle::HasDisplayHandle for RawOwnerWindow {
    fn display_handle(
        &self,
    ) -> Result<raw_window_handle::DisplayHandle<'_>, raw_window_handle::HandleError> {
        Err(raw_window_handle::HandleError::NotSupported)
    }
}

struct ScanControl {
    hold: ScanHold,
    active: bool,
    last_step: Instant,
    was_playing: bool,
    original_muted: bool,
    original_speed: f64,
}

impl App {
    fn new(window: Arc<winit::window::Window>) -> anyhow::Result<Self> {
        configure_window(&window);
        let settings_path = AppSettings::config_path(None);
        let resume_path = settings_path
            .as_ref()
            .and_then(|path| path.parent().map(|parent| parent.join("resume.json")));
        let settings = settings_path
            .as_deref()
            .map(AppSettings::load)
            .unwrap_or_default();
        let resume = resume_path.as_deref().map(Resume::read).unwrap_or_default();
        let size = window.inner_size();
        let render_size = Arc::new(AtomicU64::new(pack_size(size.width, size.height)));
        let latest_frame = Arc::new(Mutex::new(None));
        let tokens = env::current_exe()
            .ok()
            .and_then(|exe| exe.parent().map(|dir| dir.join("assets").join("tokens.toml")))
            .filter(|path| path.is_file())
            .map(|path| Tokens::load(&path))
            .unwrap_or_else(|| Tokens::from_toml(include_str!("../../../assets/tokens.toml")));
        let renderer = ActiveRenderer::Gdi(
            GdiRenderer::new(window.clone(), settings.clone(), tokens)
                .context("initializing the Masuzu Player renderer")?,
        );
        Ok(Self {
            player: None,
            popup_surface: None,
            renderer: Some(renderer),
            video_host: None,
            window,
            render_size,
            latest_frame,
            current_frame: None,
            state: State::default(),
            motion: UiMotion {
                display_volume: settings.playback.volume as f32,
                ..UiMotion::default()
            },
            last_motion_tick: Instant::now(),
            animating: false,
            marquee_state: MarqueeState::Inactive,
            last_title: String::new(),
            pressed_button: None,
            settings,
            hud: HudVisibility::default(),
            window_state: WindowState::default(),
            awake: DisplayAwake::default(),
            tokens,
            settings_path,
            resume_path,
            resume,
            current_file: None,
            current_key: None,
            last_pointer: Instant::now(),
            modifiers: ModifiersState::empty(),
            pointer: (-1.0, -1.0),
            dragging: None,
            active_menu: None,
            last_menu_view: None,
            menu_nav_seq: 0,
            menu_nav_dir: 0.0,
            menu_scroll_dp: 0.0,
            menu_scroll_target_dp: 0.0,
            popup_visible: false,
            popup_pointer: (-1.0, -1.0),
            popup_anchor_screen: None,
            popup_last_rect: None,
            popup_last_alpha: None,
            popup_last_hovered: None,
            popup_last_slide_t: 1.0,
            popup_was_morphing: false,
            popup_dirty: false,
            popup_zorder_dirty: true,
            popup_needs_focus: false,
            popup_presented_current: false,
            popup_opened_at: None,
            popup_dismissed: None,
            file_dialog_rx: None,
            scrub_position: None,
            scrub_press_x: None,
            scrub_dragged: false,
            scrub_initial_exact: false,
            last_sent_seek_pos: None,
            last_scrub_seek: Instant::now() - Duration::from_secs(1),
            seek_settle_until: None,
            pending_ws_trim_at: Some(Instant::now() + Duration::from_millis(600)),
            last_periodic_trim: Instant::now(),
            last_click: Instant::now() - Duration::from_secs(1),
            pending_video_click: None,
            video_press_origin: None,
            scanning: None,
            force_full_redraw: true,
            title_only_redraw: false,
            last_drawn_left_time: String::new(),
            last_drawn_right_time: String::new(),
            last_drawn_scrubber_x: -1.0,
            last_marquee_draw: Instant::now() - Duration::from_secs(1),
            last_drawn_marquee_px: -1.0,
            next_marquee_at: None,
            high_res_timer: HighResTimerGuard::default(),
            video_hud_dirty: false,
            last_video_hud_draw: Instant::now() - Duration::from_secs(1),
            last_seek_activity: Instant::now() - Duration::from_secs(10),
            last_hover_sig: (false, None, false, false, false),
            close_requested: false,
        })
    }

    fn request_full_redraw(&mut self) {
        self.force_full_redraw = true;
        self.title_only_redraw = false;
        self.window.request_redraw();
    }

    fn is_zero_copy_video(&self) -> bool {
        !self.is_audio_mode()
            && self.state.playback != Playback::Idle
            && self
                .player
                .as_ref()
                .is_some_and(ActivePlayer::is_video_mode)
            && self.video_host.is_some()
    }

    fn apply_optimistic_skip(&mut self, delta: f64) {
        let now = Instant::now();
        self.last_seek_activity = now;
        let max_dur = self.state.duration.unwrap_or(f64::MAX).max(0.0);
        self.state.position = (self.state.position + delta).clamp(0.0, max_dur);
        self.seek_settle_until = Some(now + Duration::from_millis(2000));
        if let Some(player) = &self.player {
            let _ = player.send(PlayerCommand::Skip(delta));
        }
    }

    fn mark_video_hud_dirty_or_redraw(&mut self) {
        if self.is_zero_copy_video() {
            self.video_hud_dirty = true;
            if self.last_video_hud_draw.elapsed() >= Duration::from_millis(15)
                || self.motion.hud_opacity <= 0.01
            {
                self.force_full_redraw = true;
                self.window.request_redraw();
            }
        } else {
            self.request_full_redraw();
        }
    }

    fn is_audio_mode(&self) -> bool {
        if self.state.playback == Playback::Idle {
            return false;
        }
        if !self.state.tracks.is_empty() {
            return self.state.audio_only();
        }
        self.current_file.as_deref().is_some_and(is_audio_file)
    }

    fn sync_audio_window_mode(&mut self) {
        let want_audio = self.is_audio_mode();
        if self.window_state.audio_mode != want_audio {
            if !want_audio {
                self.close_external_popup();
            }
            self.window_state.set_audio_mode(
                &self.window,
                want_audio,
                AUDIO_WINDOW_WIDTH_DP,
                AUDIO_WINDOW_HEIGHT_DP,
            );
            let size = self.window.inner_size();
            self.resize(size.width, size.height);
            if let Some(host) = &self.video_host {
                if want_audio {
                    host.set_hud_visible(&self.window, false, false);
                    host.set_video_visible(&self.window, false);
                } else {
                    host.sync_bounds(
                        &self.window,
                        self.window_state.always_on_top || self.window_state.pip,
                    );
                }
            }
            if let Some(renderer) = &mut self.renderer {
                if want_audio {
                    renderer.release_video_resources();
                    renderer.release_hud_overlay();
                }
                renderer.trim_memory();
            }
            trim_process_working_set();
            self.request_full_redraw();
        }
    }

    /// Ensures the active renderer matches `want_gpu` (`PlayerWindow` for
    /// video / frosted GPU overlay, `GdiRenderer` for lean audio & idle).
    fn ensure_renderer(&mut self, want_gpu: bool) -> anyhow::Result<()> {
        if self
            .renderer
            .as_ref()
            .is_some_and(|r| r.is_gpu() == want_gpu)
        {
            return Ok(());
        }
        self.close_external_popup();
        self.popup_surface = None;
        self.renderer = None;
        if !want_gpu {
            self.video_host = None;
        }
        let renderer = if want_gpu {
            ActiveRenderer::Gpu(
                PlayerWindow::new(self.window.clone(), self.settings.clone(), self.tokens)
                    .context("initializing the Masuzu Player GPU renderer")?,
            )
        } else {
            ActiveRenderer::Gdi(
                GdiRenderer::new(self.window.clone(), self.settings.clone(), self.tokens)
                    .context("initializing the Masuzu Player GDI renderer")?,
            )
        };
        self.renderer = Some(renderer);
        self.force_full_redraw = true;
        self.title_only_redraw = false;
        Ok(())
    }

    /// Lazily spawns (or switches between) pure-Rust `AudioPlayer`, audio-only
    /// `libmpv`, and zero-copy `d3d11va` child-HWND `libmpv` on media open.
    fn ensure_player(&mut self, kind: PlayerKind) -> anyhow::Result<()> {
        if self
            .player
            .as_ref()
            .is_some_and(|player| player.kind() == kind)
        {
            return Ok(());
        }
        self.player = None;
        let player = match kind {
            PlayerKind::RustAudio => {
                if let Some(host) = &self.video_host {
                    host.set_hud_visible(&self.window, false, false);
                    host.set_video_visible(&self.window, false);
                }
                if let Some(renderer) = &mut self.renderer {
                    renderer.release_hud_overlay();
                }
                self.video_host = None;
                ActivePlayer::Audio(
                    AudioPlayer::start().context("starting the Rust streaming audio engine")?,
                )
            }
            PlayerKind::MpvAudio => {
                if let Some(host) = &self.video_host {
                    host.set_hud_visible(&self.window, false, false);
                    host.set_video_visible(&self.window, false);
                }
                if let Some(renderer) = &mut self.renderer {
                    renderer.release_hud_overlay();
                }
                self.video_host = None;
                ActivePlayer::Mpv(
                    MpvPlayer::start(
                        None,
                        false,
                        None,
                        self.render_size.clone(),
                        self.latest_frame.clone(),
                    )
                    .context("starting the bundled LGPL libmpv runtime")?,
                )
            }
            PlayerKind::MpvVideo => {
                if self.video_host.is_none() {
                    self.video_host = Some(VideoSurfaceHost::new(&self.window)?);
                }
                let topmost = self.window_state.always_on_top || self.window_state.pip;
                let host = self.video_host.as_ref().unwrap();
                host.sync_bounds(&self.window, topmost);
                host.set_video_visible(&self.window, true);
                let video_wid = Some(host.video_hwnd_raw());
                ActivePlayer::Mpv(
                    MpvPlayer::start(
                        None,
                        self.settings.playback.hwdec == "auto",
                        video_wid,
                        self.render_size.clone(),
                        self.latest_frame.clone(),
                    )
                    .context("starting the bundled LGPL libmpv runtime")?,
                )
            }
        };
        let _ = player.send(PlayerCommand::SetVolume(self.settings.playback.volume));
        let _ = player.send(PlayerCommand::SetMuted(self.settings.playback.muted));
        let _ = player.send(PlayerCommand::SetSpeed(self.settings.playback.default_speed));
        let _ = player.send(PlayerCommand::SetLoop(self.settings.playback.loop_playback));
        self.player = Some(player);
        Ok(())
    }

    fn open(&mut self, path: PathBuf) {
        if !is_supported_media_file(&path) {
            return;
        }
        let audio = is_audio_file(&path);
        let player_kind = if !audio {
            PlayerKind::MpvVideo
        } else if audio::can_handle(&path) {
            PlayerKind::RustAudio
        } else {
            PlayerKind::MpvAudio
        };
        // Drop old player before swapping renderers when switching video <-> audio
        // so libmpv tears down child D3D11 surfaces cleanly first.
        if self
            .player
            .as_ref()
            .is_some_and(|p| p.kind() != player_kind)
        {
            self.player = None;
        }
        if let Err(error) = self.ensure_renderer(!audio) {
            eprintln!("{error}");
            self.state.playback = Playback::Idle;
            self.request_full_redraw();
            return;
        }
        if let Err(error) = self.ensure_player(player_kind) {
            eprintln!("{error}");
            self.state.playback = Playback::Idle;
            self.request_full_redraw();
            return;
        }
        self.current_file = Some(path.clone());
        if audio {
            self.current_frame = None;
        }
        // Keep the previous decoded frame on screen until a new video delivers
        // its first frame so switching videos is seamless with zero black flash.
        self.scrub_position = None;
        self.scrub_press_x = None;
        self.scrub_dragged = false;
        self.scrub_initial_exact = false;
        self.last_sent_seek_pos = None;
        self.seek_settle_until = None;
        self.pending_ws_trim_at = Some(
            Instant::now() + Duration::from_millis(if audio { 800 } else { 500 }),
        );
        self.motion.reset_title_marquee();
        self.last_title.clear();
        self.last_drawn_left_time.clear();
        self.last_drawn_right_time.clear();
        self.last_drawn_scrubber_x = -1.0;
        self.last_drawn_marquee_px = -1.0;
        self.next_marquee_at = None;
        self.video_hud_dirty = true;
        if let Ok(mut latest_frame) = self.latest_frame.lock() {
            *latest_frame = None;
        }
        if let Some(renderer) = &mut self.renderer {
            renderer.release_video_resources();
            if audio {
                renderer.release_hud_overlay();
            }
            renderer.trim_memory();
        }
        trim_process_working_set();
        self.state.tracks.clear();
        self.state.playback = Playback::Loading;
        self.sync_audio_window_mode();
        self.current_key = self
            .settings
            .general
            .resume_playback
            .then(|| masuzu_core::resume::fingerprint(&path).ok())
            .flatten();
        self.window.set_title(&format!(
            "{} — {}",
            APP_NAME,
            path.file_name()
                .and_then(|name| name.to_str())
                .unwrap_or_default()
        ));
        if let Some(player) = &self.player {
            let resume_pos = self
                .current_key
                .as_deref()
                .and_then(|key| self.resume.position(key));
            let _ = player.send(PlayerCommand::OpenAt {
                path: path.to_string_lossy().into_owned(),
                start: resume_pos,
            });
        }
        self.hud.activity(Instant::now());
        self.mark_video_hud_dirty_or_redraw();
    }

    fn action(&mut self, action: Action) {
        match action {
            Action::TogglePlayback => {
                if let Some(player) = &self.player {
                    let _ = player.send(PlayerCommand::TogglePause);
                }
            }
            Action::SkipBack => {
                self.apply_optimistic_skip(-(self.settings.playback.skip_seconds as f64));
            }
            Action::SkipForward => {
                self.apply_optimistic_skip(self.settings.playback.skip_seconds as f64);
            }
            Action::SeekBack => {
                self.apply_optimistic_skip(-5.0);
            }
            Action::SeekForward => {
                self.apply_optimistic_skip(5.0);
            }
            Action::VolumeUp => {
                self.settings.playback.volume = (self.settings.playback.volume + 0.05).min(1.0);
                if let Some(player) = &self.player {
                    let _ = player.send(PlayerCommand::SetVolume(self.settings.playback.volume));
                }
            }
            Action::VolumeDown => {
                self.settings.playback.volume = (self.settings.playback.volume - 0.05).max(0.0);
                if let Some(player) = &self.player {
                    let _ = player.send(PlayerCommand::SetVolume(self.settings.playback.volume));
                }
            }
            Action::ToggleMute => {
                self.settings.playback.muted = !self.settings.playback.muted;
                if let Some(player) = &self.player {
                    let _ = player.send(PlayerCommand::SetMuted(self.settings.playback.muted));
                }
            }
            Action::ToggleTimeMode => {
                self.settings.playback.time_right_mode =
                    if self.settings.playback.time_right_mode == "total" {
                        "remaining".into()
                    } else {
                        "total".into()
                    };
            }
            Action::ToggleLoop => {
                self.settings.playback.loop_playback = !self.settings.playback.loop_playback;
                if let Some(player) = &self.player {
                    let _ = player.send(PlayerCommand::SetLoop(self.settings.playback.loop_playback));
                }
                self.popup_dirty = true;
            }
            Action::Restart => {
                self.scrub_position = None;
                self.state.position = 0.0;
                self.last_seek_activity = Instant::now();
                self.seek_settle_until = Some(Instant::now() + Duration::from_millis(800));
                if let Some(player) = &self.player {
                    let _ = player.send(PlayerCommand::Restart);
                }
            }
            Action::ToggleFullscreen => {
                if self.is_audio_mode() {
                    return;
                }
                self.window_state.toggle_fullscreen(&self.window);
                let size = self.window.inner_size();
                self.resize(size.width, size.height);
            }
            Action::TogglePip => {
                if self.is_audio_mode() {
                    return;
                }
                self.window_state
                    .toggle_pip(&self.window, self.state.dimensions.aspect());
                let size = self.window.inner_size();
                self.resize(size.width, size.height);
                if self.window_state.pip {
                    // Window jumped to the corner away from the cursor; clear
                    // stale pointer so PiP controls auto-hide cleanly.
                    self.pointer = (-1.0, -1.0);
                    self.active_menu = None;
                }
            }
            Action::ToggleHud => self.hud.toggle(Instant::now()),
            Action::OpenFile => {
                self.spawn_media_dialog();
            }
            Action::Close => self.close_requested = true,
            Action::Escape if self.active_menu.is_some() => {
                self.active_menu = None;
            }
            Action::Escape if self.window_state.fullscreen => {
                self.window_state.toggle_fullscreen(&self.window);
                let size = self.window.inner_size();
                self.resize(size.width, size.height);
            }
            Action::Escape if self.window_state.pip => {
                self.window_state.exit_pip(&self.window);
                let size = self.window.inner_size();
                self.resize(size.width, size.height);
            }
            Action::Escape => {}
            _ => {}
        }
        self.hud.activity(Instant::now());
        self.mark_video_hud_dirty_or_redraw();
    }

    fn keyboard(&mut self, event: KeyEvent) {
        if event.state != ElementState::Pressed || event.repeat {
            return;
        }
        let ctrl = self.modifiers.control_key();
        let shift = self.modifiers.shift_key();
        let alt = self.modifiers.alt_key();
        let key = match event.physical_key {
            PhysicalKey::Code(KeyCode::Space) => "space",
            PhysicalKey::Code(KeyCode::KeyK) => "k",
            PhysicalKey::Code(KeyCode::KeyO) => "o",
            PhysicalKey::Code(KeyCode::KeyL) => "l",
            PhysicalKey::Code(KeyCode::KeyW) => "w",
            PhysicalKey::Code(KeyCode::Comma) => ",",
            PhysicalKey::Code(KeyCode::KeyF) => "f",
            PhysicalKey::Code(KeyCode::Enter) => "enter",
            PhysicalKey::Code(KeyCode::KeyH) => "h",
            PhysicalKey::Code(KeyCode::KeyM) => "m",
            PhysicalKey::Code(KeyCode::KeyP) => "p",
            PhysicalKey::Code(KeyCode::ArrowLeft) => "left",
            PhysicalKey::Code(KeyCode::ArrowRight) => "right",
            PhysicalKey::Code(KeyCode::ArrowUp) => "up",
            PhysicalKey::Code(KeyCode::ArrowDown) => "down",
            PhysicalKey::Code(KeyCode::Escape) => "escape",
            PhysicalKey::Code(KeyCode::Digit1) => "1",
            PhysicalKey::Code(KeyCode::Digit2) => "2",
            PhysicalKey::Code(KeyCode::Digit3) => "3",
            _ => return,
        };
        if let Some(action) = shortcut_action(key, ctrl, shift, alt) {
            self.action(action);
        }
    }

    fn set_volume_from_pointer(&mut self, x: f64) {
        let size = self.window.inner_size();
        let scale = self.window.scale_factor() as f32;
        let layout = HudLayout::new_with_mode(
            size.width as f32,
            size.height as f32,
            scale,
            self.tokens,
            self.is_audio_mode(),
        );
        let thumb_half = (self.tokens.volume_thumb_size * 1.20 * 0.5 * scale) as f64;
        let start = layout.volume.x as f64 + thumb_half;
        let travel = (layout.volume.width as f64 - 2.0 * thumb_half).max(1.0);
        self.settings.playback.volume = ((x - start) / travel).clamp(0.0, 1.0);
        if self.settings.playback.muted && self.settings.playback.volume > 0.0 {
            self.settings.playback.muted = false;
            if let Some(player) = &self.player {
                let _ = player.send(PlayerCommand::SetMuted(false));
            }
        }
        if let Some(player) = &self.player {
            let _ = player.send(PlayerCommand::SetVolume(self.settings.playback.volume));
        }
        self.hud.activity(Instant::now());
        self.mark_video_hud_dirty_or_redraw();
    }

    fn scrubber_position_for_x(&self, x: f64) -> Option<f64> {
        let duration = self.state.duration?;
        let size = self.window.inner_size();
        let scale = self.window.scale_factor() as f32;
        let layout = HudLayout::new_with_mode(
            size.width as f32,
            size.height as f32,
            scale,
            self.tokens,
            self.is_audio_mode(),
        );
        let thumb_half = (self.tokens.scrubber_thumb_size * 1.20 * 0.5 * scale) as f64;
        let start = layout.scrubber.x as f64 + thumb_half;
        let travel = (layout.scrubber.width as f64 - 2.0 * thumb_half).max(1.0);
        Some(((x - start) / travel).clamp(0.0, 1.0) * duration)
    }

    fn seek_from_pointer(&mut self, x: f64, initial_press: bool) {
        let Some(position) = self.scrubber_position_for_x(x) else {
            return;
        };
        let now = Instant::now();
        self.scrub_position = Some(position);
        self.state.position = position;
        if initial_press {
            // Send exact seek immediately for instant single-click accuracy; if the
            // user begins dragging past the threshold, `SeekFast` preempts cleanly.
            self.last_seek_activity = now;
            self.scrub_initial_exact = true;
            self.seek_settle_until = Some(now + Duration::from_millis(2000));
            if let Some(player) = &self.player {
                let _ = player.send(PlayerCommand::Seek(position));
                self.last_scrub_seek = now;
                self.last_sent_seek_pos = Some(position);
            }
            self.hud.activity(now);
            return;
        }
        let drag_threshold = 2.5 * self.window.scale_factor();
        if !self.scrub_dragged
            && self
                .scrub_press_x
                .is_some_and(|origin_x| (x - origin_x).abs() >= drag_threshold)
        {
            self.scrub_dragged = true;
            self.scrub_initial_exact = false;
        }
        if !self.scrub_dragged {
            self.hud.activity(now);
            return;
        }
        let moved_enough = self
            .last_sent_seek_pos
            .is_none_or(|prev| (position - prev).abs() >= 0.05);
        if moved_enough && now.duration_since(self.last_scrub_seek) >= Duration::from_millis(16) {
            self.last_seek_activity = now;
            if let Some(player) = &self.player {
                let cmd = if self.is_audio_mode() || self.state.playback == Playback::Ended {
                    PlayerCommand::Seek(position)
                } else {
                    PlayerCommand::SeekFast(position)
                };
                let _ = player.send(cmd);
                self.last_scrub_seek = now;
                self.last_sent_seek_pos = Some(position);
            }
        }
        self.hud.activity(now);
    }

    fn finish_scrubber_drag(&mut self) {
        self.scrub_press_x = None;
        let was_dragged = self.scrub_dragged;
        let initial_exact = self.scrub_initial_exact;
        self.scrub_dragged = false;
        self.scrub_initial_exact = false;
        let prev_sent = self.last_sent_seek_pos.take();
        if let Some(position) = self.scrub_position.take() {
            let now = Instant::now();
            self.state.position = position;
            self.last_seek_activity = now;
            self.seek_settle_until = Some(now + Duration::from_millis(2000));
            let already_sent_exact = !was_dragged
                && initial_exact
                && prev_sent.is_some_and(|p| (position - p).abs() < 0.05);
            if !already_sent_exact {
                if let Some(player) = &self.player {
                    let _ = player.send(PlayerCommand::Seek(position));
                }
            }
            self.hud.activity(now);
            self.request_full_redraw();
        }
    }

    fn mouse_down(&mut self, x: f64, y: f64) {
        let now = Instant::now();
        let size = self.window.inner_size();
        let scale = self.window.scale_factor() as f32;
        let audio_mode = self.is_audio_mode();
        let layout = HudLayout::new_with_mode(
            size.width as f32,
            size.height as f32,
            scale,
            self.tokens,
            audio_mode,
        );
        self.hud.activity(now);

        // Unified dismiss for the floating macOS popover when clicking anywhere
        // on the main audio bar (smoothly fades out or switches Share <-> More).
        if audio_mode && self.active_menu.is_some() {
            let prev_page = self.active_menu.map(|(page, _, _)| page);
            self.dismiss_menu();
            if layout.share.contains(x as f32, y as f32) && prev_page != Some(MenuPage::Share) {
                self.open_menu_at_rect(MenuPage::Share, layout.share, layout.hud.y, scale);
            } else if layout.more.contains(x as f32, y as f32)
                && !matches!(
                    prev_page,
                    Some(MenuPage::More | MenuPage::Speed | MenuPage::Audio)
                )
            {
                self.open_menu_at_rect(MenuPage::More, layout.more, layout.hud.y, scale);
            }
            self.window.request_redraw();
            self.force_full_redraw = true;
            return;
        }

        // If our in-window macOS frosted-glass popover menu is open (video mode),
        // handle menu clicks first; clicking ANYWHERE outside dismisses it cleanly.
        if !audio_mode {
            if let Some(menu) = self.build_active_menu() {
                let popup_layout = menu.layout(
                    size.width as f32,
                    size.height as f32,
                    scale,
                    self.tokens.title_bar_height,
                );
                if popup_layout.bounds.contains(x as f32, y as f32) {
                    if let Some(row_idx) = menu.hit_row(&popup_layout, x as f32, y as f32) {
                        if let Some(PopupRowKind::Action { id, .. }) = menu.rows.get(row_idx) {
                            self.handle_menu_action(*id);
                        }
                    }
                    self.window.request_redraw();
                    return;
                }
                let prev_page = self.active_menu.map(|(page, _, _)| page);
                self.active_menu = None;
                // Allow smoothly switching directly between Share and More buttons.
                if layout.share.contains(x as f32, y as f32) && prev_page != Some(MenuPage::Share) {
                    self.open_menu_at_rect(MenuPage::Share, layout.share, layout.hud.y, scale);
                } else if layout.more.contains(x as f32, y as f32)
                    && !matches!(
                        prev_page,
                        Some(
                            MenuPage::More
                                | MenuPage::Speed
                                | MenuPage::Audio
                                | MenuPage::Subtitles
                                | MenuPage::Display
                        )
                    )
                {
                    self.open_menu_at_rect(MenuPage::More, layout.more, layout.hud.y, scale);
                }
                self.window.request_redraw();
                return;
            }
        }

        self.pressed_button = UiMotion::hovered_button(layout, x as f32, y as f32);
        if let Some(index) = layout
            .traffic_lights
            .iter()
            .position(|control| control.contains(x as f32, y as f32))
        {
            match index {
                0 => self.close_requested = true,
                1 => self.window.set_minimized(true),
                2 => {
                    if !audio_mode {
                        self.action(Action::ToggleFullscreen);
                    }
                }
                _ => unreachable!(),
            }
        } else if layout.volume.contains(x as f32, y as f32) {
            self.dragging = Some(DragControl::Volume);
            self.set_volume_from_pointer(x);
        } else if layout.volume_icon.contains(x as f32, y as f32) {
            self.action(Action::ToggleMute);
        } else if layout.scrubber.contains(x as f32, y as f32) {
            self.dragging = Some(DragControl::Scrubber);
            self.scrub_press_x = Some(x);
            self.scrub_dragged = false;
            self.seek_from_pointer(x, true);
        } else if layout.right_time.contains(x as f32, y as f32) {
            self.action(Action::ToggleTimeMode);
        } else if layout.play_pause.contains(x as f32, y as f32) {
            self.action(Action::TogglePlayback);
        } else if layout.back.contains(x as f32, y as f32) {
            self.begin_scan(Direction::Backward, now);
        } else if layout.forward.contains(x as f32, y as f32) {
            self.begin_scan(Direction::Forward, now);
        } else if !audio_mode && layout.picture_in_picture.contains(x as f32, y as f32) {
            self.action(Action::TogglePip);
        } else if layout.share.contains(x as f32, y as f32) {
            self.open_menu_at_rect(MenuPage::Share, layout.share, layout.hud.y, scale);
        } else if layout.more.contains(x as f32, y as f32) {
            self.open_menu_at_rect(MenuPage::More, layout.more, layout.hud.y, scale);
        } else if layout.hud.contains(x as f32, y as f32) {
            if audio_mode {
                let _ = self.window.drag_window();
            } else {
                self.hud.activity(now);
            }
        } else if layout.title.contains(x as f32, y as f32) {
            let _ = self.window.drag_window();
        } else if !audio_mode {
            if now.duration_since(self.last_click) <= Duration::from_millis(300) {
                self.pending_video_click = None;
                self.action(Action::ToggleFullscreen);
                self.last_click = now - Duration::from_secs(1);
            } else {
                self.last_click = now;
                self.pending_video_click = Some(now);
                self.video_press_origin = Some((x, y));
            }
        }
        self.request_full_redraw();
    }

    fn mouse_move(&mut self, x: f64, y: f64) {
        self.pointer = (x, y);
        let now = Instant::now();
        if let Some(origin) = self.video_press_origin {
            let threshold = 4.0 * self.window.scale_factor();
            if drag_threshold_crossed(origin, (x, y), threshold) {
                self.video_press_origin = None;
                self.pending_video_click = None;
                self.last_click = now - Duration::from_secs(1);
                let _ = self.window.drag_window();
            }
        }
        self.last_pointer = now;
        self.hud.activity(now);
        self.window.set_cursor_visible(true);
        let size = self.window.inner_size();
        let scale = self.window.scale_factor() as f32;
        let audio_mode = self.is_audio_mode();
        let layout = HudLayout::new_with_mode(
            size.width as f32,
            size.height as f32,
            scale,
            self.tokens,
            audio_mode,
        );
        let over_menu_item = self.build_active_menu().is_some_and(|menu| {
            let pl = menu.layout(
                size.width as f32,
                size.height as f32,
                scale,
                self.tokens.title_bar_height,
            );
            menu.hit_row(&pl, x as f32, y as f32).is_some()
        });
        let over_interactive_hud = if audio_mode {
            UiMotion::hovered_button(layout, x as f32, y as f32).is_some()
                || layout.volume.contains(x as f32, y as f32)
                || layout.scrubber.contains(x as f32, y as f32)
                || layout.right_time.contains(x as f32, y as f32)
        } else {
            layout.hud.contains(x as f32, y as f32)
        };
        let over_traffic = layout
            .traffic_lights
            .iter()
            .enumerate()
            .any(|(idx, control)| !(audio_mode && idx == 2) && control.contains(x as f32, y as f32));
        let over_control = over_menu_item || over_interactive_hud || over_traffic;
        self.window.set_cursor(if over_control {
            winit::window::CursorIcon::Pointer
        } else {
            winit::window::CursorIcon::Default
        });
        let hover_sig = (
            over_control,
            UiMotion::hovered_button(layout, x as f32, y as f32),
            over_traffic,
            layout.scrubber.contains(x as f32, y as f32),
            layout.volume.contains(x as f32, y as f32),
        );
        let hover_changed = hover_sig != self.last_hover_sig;
        self.last_hover_sig = hover_sig;
        let volume_dragging = matches!(self.dragging, Some(DragControl::Volume));
        match self.dragging {
            Some(DragControl::Volume) => self.set_volume_from_pointer(x),
            Some(DragControl::Scrubber) => self.seek_from_pointer(x, false),
            None => {}
        }
        if !volume_dragging {
            if self.is_zero_copy_video() {
                let needs_hud_update = self.dragging.is_some()
                    || hover_changed
                    || self.active_menu.is_some()
                    || self.motion.hud_opacity < 0.995
                    || self.motion.chrome_opacity < 0.995;
                if needs_hud_update {
                    self.mark_video_hud_dirty_or_redraw();
                }
            } else {
                self.request_full_redraw();
            }
        }
    }

    fn begin_scan(&mut self, direction: Direction, now: Instant) {
        self.scanning = Some(ScanControl {
            hold: ScanHold::begin(direction),
            active: false,
            last_step: now,
            was_playing: self.state.playback == Playback::Playing,
            original_muted: self.settings.playback.muted,
            original_speed: self.settings.playback.default_speed,
        });
    }

    fn end_scan(&mut self) {
        let Some(scan) = self.scanning.take() else {
            return;
        };
        if scan.active {
            if matches!(scan.hold.direction(), Direction::Backward) {
                let now = Instant::now();
                self.last_seek_activity = now;
                self.seek_settle_until = Some(now + Duration::from_millis(2000));
                if let Some(player) = &self.player {
                    let _ = player.send(PlayerCommand::Seek(self.state.position));
                }
            }
            if let Some(player) = &self.player {
                let _ = player.send(PlayerCommand::SetSpeed(scan.original_speed));
                let _ = player.send(PlayerCommand::SetMuted(scan.original_muted));
                let _ = player.send(PlayerCommand::SetPaused(!scan.was_playing));
            }
        } else {
            let direction = match scan.hold.direction() {
                Direction::Backward => -1.0,
                Direction::Forward => 1.0,
            };
            self.apply_optimistic_skip(direction * self.settings.playback.skip_seconds as f64);
        }
    }

    fn scroll(&mut self, delta: MouseScrollDelta) {
        // When an in-window popover menu is open on a compact/PiP video window,
        // mouse wheel scrolls the popover smoothly instead of changing volume.
        if !self.is_audio_mode() {
            if let Some(menu) = self.build_active_menu() {
                let size = self.window.inner_size();
                let scale = self.window.scale_factor().max(0.25) as f32;
                let pl = menu.layout(
                    size.width as f32,
                    size.height as f32,
                    scale,
                    self.tokens.title_bar_height,
                );
                let over_menu = pl.bounds.contains(self.pointer.0 as f32, self.pointer.1 as f32);
                if pl.max_scroll_dp > 0.5 || over_menu {
                    let step_dp = match delta {
                        MouseScrollDelta::LineDelta(_, vertical) => -vertical * 28.0,
                        MouseScrollDelta::PixelDelta(position) => -(position.y as f32) / scale,
                    };
                    if step_dp.abs() > 0.01 && pl.max_scroll_dp > 0.5 {
                        self.menu_scroll_target_dp =
                            (self.menu_scroll_target_dp + step_dp).clamp(0.0, pl.max_scroll_dp);
                        if !self.animating {
                            self.last_motion_tick = Instant::now();
                        }
                        self.animating = true;
                        self.hud.activity(Instant::now());
                        self.window.request_redraw();
                    }
                    return;
                }
            }
        }
        match delta {
            MouseScrollDelta::LineDelta(_, vertical) if vertical != 0.0 => {
                let amount = if vertical > 0.0 {
                    Action::VolumeUp
                } else {
                    Action::VolumeDown
                };
                self.action(amount);
            }
            MouseScrollDelta::LineDelta(horizontal, _) if horizontal != 0.0 => {
                let amount = if horizontal > 0.0 {
                    Action::SkipForward
                } else {
                    Action::SkipBack
                };
                self.action(amount);
            }
            MouseScrollDelta::PixelDelta(position) if position.y != 0.0 => {
                let amount = if position.y > 0.0 {
                    Action::VolumeUp
                } else {
                    Action::VolumeDown
                };
                self.action(amount);
            }
            _ => {}
        }
    }

    fn tick(&mut self) {
        let old_position = self.state.position;
        let old_playback = self.state.playback.clone();
        let now = Instant::now();
        if let Some(mut scan) = self.scanning.take() {
            if let (Some(player), Some(speed)) = (&self.player, scan.hold.speed(now)) {
                if !scan.active {
                    scan.active = true;
                    let _ = player.send(PlayerCommand::SetMuted(true));
                    let _ = player.send(PlayerCommand::SetPaused(matches!(
                        scan.hold.direction(),
                        Direction::Backward
                    )));
                }
                match scan.hold.direction() {
                    Direction::Forward => {
                        let _ = player.send(PlayerCommand::SetSpeed(speed));
                    }
                    Direction::Backward
                        if scan.last_step.elapsed() >= Duration::from_millis(32) =>
                    {
                        let distance = speed * scan.last_step.elapsed().as_secs_f64();
                        let target = (self.state.position - distance).max(0.0);
                        self.state.position = target;
                        self.last_seek_activity = now;
                        self.seek_settle_until = Some(now + Duration::from_millis(2000));
                        let _ = player.send(PlayerCommand::SeekFast(target));
                        scan.last_step = now;
                    }
                    Direction::Backward => {}
                }
            }
            self.scanning = Some(scan);
        }
        if self.video_press_origin.is_none()
            && self
                .pending_video_click
                .is_some_and(|at| now.duration_since(at) >= Duration::from_millis(300))
        {
            self.pending_video_click = None;
            self.action(Action::TogglePlayback);
        }
        if let Some(rx) = &self.file_dialog_rx {
            match rx.try_recv() {
                Ok(DialogResult::Media(path)) => {
                    self.file_dialog_rx = None;
                    if let Some(path) = path {
                        self.open(path);
                    } else {
                        self.pending_ws_trim_at = Some(now + Duration::from_millis(250));
                    }
                    self.window.request_redraw();
                }
                Ok(DialogResult::Subtitle(path)) => {
                    self.file_dialog_rx = None;
                    if let (Some(path), Some(player)) = (path, &self.player) {
                        let _ = player.send(PlayerCommand::AddSubtitle(
                            path.to_string_lossy().into_owned(),
                        ));
                    }
                    self.pending_ws_trim_at = Some(now + Duration::from_millis(350));
                    self.window.request_redraw();
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    self.file_dialog_rx = None;
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {}
            }
        }
        let audio_or_idle = self.is_audio_mode() || self.state.playback == Playback::Idle;
        let seeking_recently = self.dragging.is_some()
            || self.scanning.is_some()
            || self.seek_settle_until.is_some()
            || self.last_seek_activity.elapsed() < Duration::from_secs(3);
        let trim_interval = if audio_or_idle {
            Duration::from_millis(3000)
        } else {
            Duration::from_millis(5000)
        };
        let trim_threshold = if audio_or_idle {
            8 * 1024 * 1024
        } else {
            48 * 1024 * 1024
        };
        if self.pending_ws_trim_at.is_some_and(|at| now >= at)
            && self.state.playback != Playback::Loading
        {
            if seeking_recently {
                self.pending_ws_trim_at = Some(now + Duration::from_secs(3));
            } else {
                self.pending_ws_trim_at = None;
                self.last_periodic_trim = now;
                if let Some(renderer) = &mut self.renderer {
                    renderer.trim_memory();
                }
                trim_process_working_set();
            }
        } else if self.pending_ws_trim_at.is_none()
            && self.state.playback != Playback::Loading
            && !seeking_recently
            && self.last_periodic_trim.elapsed() >= trim_interval
        {
            self.last_periodic_trim = now;
            if process_working_set_bytes() > trim_threshold {
                if let Some(renderer) = &mut self.renderer {
                    renderer.trim_memory();
                }
                trim_process_working_set();
            }
        }
        let mut unsupported_fallback: Option<(String, Option<f64>, String)> = None;
        while let Some(event) = self.player.as_ref().and_then(ActivePlayer::try_event) {
            match event {
                PlayerEvent::State(mut state) => {
                    if let Some(scrub) = self.scrub_position {
                        state.position = scrub;
                    } else if self.seek_settle_until.is_some_and(|until| now < until) {
                        // Release the settle hold only once the engine finishes seeking
                        // and reports the requested target (never releasing on a stale
                        // keyframe or synthetic in-flight state).
                        let near_eof = state
                            .duration
                            .filter(|d| d.is_finite() && *d > 0.0)
                            .is_some_and(|dur| {
                                self.state.position >= (dur - 0.6).max(0.0)
                                    && state.position >= (dur - 0.8).max(0.0)
                            });
                        let landed = !state.seeking
                            && (state.playback == Playback::Ended
                                || near_eof
                                || (state.position >= self.state.position - 0.08
                                    && (state.position - self.state.position).abs() <= 0.60));
                        if landed {
                            self.seek_settle_until = None;
                        } else {
                            state.position = self.state.position;
                        }
                    } else {
                        self.seek_settle_until = None;
                        if let Some(key) = self.current_key.as_ref() {
                            self.resume
                                .update(key.clone(), state.position, state.duration);
                        }
                    }
                    self.state = state;
                    self.sync_audio_window_mode();
                    self.awake.set(
                        self.state.playback == Playback::Playing
                            && self.settings.playback.keep_screen_awake,
                    );
                }
                PlayerEvent::TrimHint => {
                    if !seeking_recently {
                        self.pending_ws_trim_at = Some(
                            now + Duration::from_millis(if audio_or_idle { 200 } else { 500 }),
                        );
                    }
                }
                PlayerEvent::UnsupportedAudio {
                    path,
                    start,
                    reason,
                } => {
                    unsupported_fallback = Some((path, start, reason));
                }
                PlayerEvent::Error(error) => eprintln!("{error}"),
            }
        }
        if let Some((path, start, reason)) = unsupported_fallback {
            eprintln!("Rust audio fallback to libmpv: {reason}");
            if let Ok(()) = self.ensure_player(PlayerKind::MpvAudio) {
                if let Some(player) = &self.player {
                    let _ = player.send(PlayerCommand::OpenAt { path, start });
                }
            }
        }
        let mut frame_updated = false;
        if let Ok(mut latest_frame) = self.latest_frame.lock() {
            if let Some(frame) = latest_frame.take() {
                if let Some(old) = self.current_frame.replace(frame) {
                    if let Some(player) = &self.player {
                        player.recycle_frame(old);
                    }
                }
                frame_updated = true;
            }
        }
        let was_visible = self.hud.visible;
        if self.active_menu.is_some()
            && self.popup_visible
            && self
                .popup_opened_at
                .is_some_and(|at| at.elapsed() >= Duration::from_millis(120))
        {
            if let Some(ps) = &self.popup_surface {
                if !is_app_or_popup_foreground(&self.window, ps.window()) {
                    self.dismiss_menu();
                    self.window.request_redraw();
                }
            }
        }
        let size = self.window.inner_size();
        let audio_mode = self.is_audio_mode();
        let layout = HudLayout::new_with_mode(
            size.width as f32,
            size.height as f32,
            self.window.scale_factor() as f32,
            self.tokens,
            audio_mode,
        );
        let mouse_over_controls = if self.window_state.pip {
            // On macOS PiP, resting the cursor still lets controls auto-hide
            // unless actively dragging a slider or interacting with a menu.
            self.dragging.is_some()
        } else {
            layout
                .hud
                .contains(self.pointer.0 as f32, self.pointer.1 as f32)
                || layout
                    .title
                    .contains(self.pointer.0 as f32, self.pointer.1 as f32)
        };
        let hide_delay = if self.window_state.pip {
            Duration::from_millis(1500)
        } else {
            Duration::from_secs_f32(self.tokens.hud_hide_delay)
        };
        let visible = self.hud.update(
            now,
            &self.state.playback,
            mouse_over_controls,
            self.active_menu.is_some(),
            audio_mode,
            hide_delay,
        );
        if was_visible != visible && !self.window_state.pip && self.pointer.0 >= 0.0 {
            self.window.set_cursor_visible(visible);
        }

        let dt = now.duration_since(self.last_motion_tick).as_secs_f32();
        self.last_motion_tick = now;
        let px = self.pointer.0 as f32;
        let py = self.pointer.1 as f32;
        let hud_target_visible = self.state.playback != Playback::Idle
            && (visible || self.state.playback != Playback::Playing || audio_mode);
        let chrome_target_visible =
            visible || self.state.playback != Playback::Playing || audio_mode;
        if self.state.title != self.last_title {
            self.last_title.clone_from(&self.state.title);
            self.motion.reset_title_marquee();
        }
        let scale = self.window.scale_factor() as f32;
        let title_text = if self.state.title.is_empty() {
            APP_NAME
        } else {
            self.state.title.as_str()
        };
        let cycle_dp = if chrome_target_visible && size.width > 0 && size.height > 0 {
            self.renderer
                .as_mut()
                .and_then(|r| r.title_marquee_cycle_dp(title_text, size.width, scale))
        } else {
            None
        };
        let (marquee_state, marquee_moved) = self.motion.step_title_marquee(
            dt,
            cycle_dp,
            chrome_target_visible,
            self.settings.appearance.reduce_motion,
        );
        self.marquee_state = marquee_state;
        let traffic_hovered = layout
            .traffic_lights
            .iter()
            .enumerate()
            .any(|(idx, r)| !(audio_mode && idx == 2) && r.contains(px, py));
        let scrubber_active = matches!(self.dragging, Some(DragControl::Scrubber))
            || layout.scrubber.contains(px, py);
        let volume_active = matches!(self.dragging, Some(DragControl::Volume))
            || layout.volume.contains(px, py);
        let hovered_button = UiMotion::hovered_button(layout, px, py);
        let target_volume = if self.settings.playback.muted {
            0.0
        } else {
            self.settings.playback.volume as f32
        };
        let target_menu_height_dp = self.build_active_menu().map(|menu| {
            if audio_mode {
                menu.content_height_dp()
            } else {
                let pl = menu.layout(
                    size.width as f32,
                    size.height as f32,
                    self.window.scale_factor() as f32,
                    self.tokens.title_bar_height,
                );
                self.menu_scroll_target_dp = self.menu_scroll_target_dp.clamp(0.0, pl.max_scroll_dp);
                pl.bounds.height / (self.window.scale_factor() as f32).max(0.25)
            }
        });
        let mut scroll_animating = false;
        if !audio_mode && self.active_menu.is_some() {
            let diff = self.menu_scroll_target_dp - self.menu_scroll_dp;
            if diff.abs() <= 0.15 {
                self.menu_scroll_dp = self.menu_scroll_target_dp;
            } else {
                let factor = 1.0 - (-24.0 * dt.clamp(0.0, 0.05)).exp();
                self.menu_scroll_dp += diff * factor;
                scroll_animating = true;
            }
        } else if self.active_menu.is_none() && self.motion.menu_opacity <= 0.005 {
            self.menu_scroll_dp = 0.0;
            self.menu_scroll_target_dp = 0.0;
        }
        let was_animating = self.animating;
        let old_hud_opacity = self.motion.hud_opacity;
        let old_chrome_opacity = self.motion.chrome_opacity;
        let old_menu_opacity = self.motion.menu_opacity;
        self.animating = self.motion.step(
            dt,
            self.tokens,
            MotionTargets {
                hud_visible: hud_target_visible,
                chrome_visible: chrome_target_visible,
                traffic_hovered,
                scrubber_active,
                volume_active,
                hovered_button,
                pressed_button: self.pressed_button,
                pip_active: self.window_state.pip,
                menu_open: self.active_menu.is_some(),
                menu_nav_seq: self.menu_nav_seq,
                menu_nav_dir: self.menu_nav_dir,
                menu_target_height_dp: target_menu_height_dp,
                target_volume,
                instant_volume: matches!(self.dragging, Some(DragControl::Volume)),
                reduce_motion: self.settings.appearance.reduce_motion,
            },
        ) || scroll_animating;
        let opacity_changed = (old_hud_opacity - self.motion.hud_opacity).abs() > 0.0001
            || (old_chrome_opacity - self.motion.chrome_opacity).abs() > 0.0001
            || (old_menu_opacity - self.motion.menu_opacity).abs() > 0.0001;
        self.high_res_timer.set_active(
            self.animating
                || self.dragging.is_some()
                || self.scanning.is_some()
                || self.marquee_state == MarqueeState::Scrolling,
        );

        if old_playback == Playback::Loading
            && matches!(self.state.playback, Playback::Playing | Playback::Paused)
        {
            if self.dragging.is_none()
                && self.scanning.is_none()
                && self.seek_settle_until.is_none()
                && self.last_seek_activity.elapsed() >= Duration::from_secs(3)
            {
                self.pending_ws_trim_at = Some(
                    now + Duration::from_millis(if audio_mode { 700 } else { 600 }),
                );
            }
            self.last_periodic_trim = now;
            self.force_full_redraw = true;
        }

        const MARQUEE_FRAME: Duration = Duration::from_micros(16_667);
        let marquee_due = if self.marquee_state == MarqueeState::Scrolling {
            let due_at = *self.next_marquee_at.get_or_insert(now);
            if now + Duration::from_millis(1) >= due_at {
                self.next_marquee_at =
                    if now.saturating_duration_since(due_at) > Duration::from_millis(50) {
                        Some(now + MARQUEE_FRAME)
                    } else {
                        Some(due_at + MARQUEE_FRAME)
                    };
                true
            } else {
                false
            }
        } else {
            self.next_marquee_at = None;
            marquee_moved
                && self.motion.title_marquee_offset_dp == 0.0
                && self.last_drawn_marquee_px > 0.5
        };

        let gdi_audio = audio_mode
            && self
                .renderer
                .as_ref()
                .is_some_and(|r| !r.is_gpu());
        if gdi_audio {
            let (left_time, right_time, scrubber_x) = self.displayed_times_and_scrubber_x();
            let need_full = self.force_full_redraw
                || self.animating
                || was_animating
                || opacity_changed
                || self.state.playback != old_playback
                || was_visible != visible
                || self.dragging.is_some()
                || self.scanning.is_some()
                || left_time != self.last_drawn_left_time
                || right_time != self.last_drawn_right_time
                || (scrubber_x - self.last_drawn_scrubber_x).abs() >= 0.5;
            if need_full {
                self.force_full_redraw = true;
                self.title_only_redraw = false;
                self.window.request_redraw();
            } else if marquee_due {
                self.title_only_redraw = true;
                self.window.request_redraw();
            }
        } else if self.is_zero_copy_video() {
            let overlay_visible = self.motion.hud_opacity > 0.005
                || self.motion.chrome_opacity > 0.005
                || self.active_menu.is_some()
                || self.motion.menu_opacity > 0.005;
            let (left_time, right_time, scrubber_x) = self.displayed_times_and_scrubber_x();
            let time_or_scrubber_changed = overlay_visible
                && (left_time != self.last_drawn_left_time
                    || right_time != self.last_drawn_right_time
                    || (scrubber_x - self.last_drawn_scrubber_x).abs() >= 0.5);
            let anim_changed = self.animating || was_animating || opacity_changed;
            if time_or_scrubber_changed || anim_changed {
                self.video_hud_dirty = true;
            }
            let hud_frame_ready = self.last_video_hud_draw.elapsed() >= Duration::from_millis(15);
            let urgent = self.force_full_redraw
                || self.state.playback != old_playback
                || was_visible != visible
                || (overlay_visible && marquee_due);
            if urgent || (self.video_hud_dirty && hud_frame_ready) {
                self.force_full_redraw = true;
                self.window.request_redraw();
            }
        } else {
            if frame_updated
                || self.animating
                || was_animating
                || opacity_changed
                || marquee_due
                || self.state.position != old_position
                || self.state.playback != old_playback
                || was_visible != visible
            {
                self.force_full_redraw = true;
                self.window.request_redraw();
            }
        }
    }

    fn displayed_times_and_scrubber_x(&self) -> (String, String, f32) {
        let size = self.window.inner_size();
        let scale = self.window.scale_factor().max(0.25) as f32;
        let layout = HudLayout::new_with_mode(
            size.width as f32,
            size.height as f32,
            scale,
            self.tokens,
            self.is_audio_mode(),
        );
        let left = masuzu_core::time_label(
            self.state.position,
            self.state.duration.unwrap_or_default(),
        );
        let right = self
            .state
            .duration
            .map(|duration| {
                if self.settings.playback.time_right_mode == "remaining" {
                    format!(
                        "-{}",
                        masuzu_core::time_label(
                            (duration - self.state.position).max(0.0),
                            duration
                        )
                    )
                } else {
                    masuzu_core::time_label(duration, duration)
                }
            })
            .unwrap_or_else(|| {
                if self.settings.general.language == "vi" {
                    "TRỰC TIẾP".into()
                } else {
                    "LIVE".into()
                }
            });
        let progress = self
            .state
            .duration
            .filter(|&d| d > 0.0)
            .map_or(0.0, |d| (self.state.position / d).clamp(0.0, 1.0) as f32);
        let thumb_h = self.tokens.scrubber_thumb_size * scale;
        let thumb_w = thumb_h * 1.20;
        let travel = (layout.scrubber.width - thumb_w).max(0.0);
        let scrubber_x = layout.scrubber.x + thumb_w * 0.5 + travel * progress;
        (left, right, scrubber_x)
    }

    fn draw(&mut self) {
        if let Some(menu) = self.build_active_menu() {
            self.last_menu_view = Some(menu);
        } else if self.motion.menu_opacity <= 0.005 {
            self.last_menu_view = None;
        }
        let audio_mode = self.is_audio_mode();
        let popup_ref = (!audio_mode).then_some(self.last_menu_view.as_ref()).flatten();
        let pending_frame = self.current_frame.take();
        let (left_time, right_time, scrubber_x) = self.displayed_times_and_scrubber_x();
        let title_only = self.title_only_redraw && !self.force_full_redraw;
        self.title_only_redraw = false;
        self.force_full_redraw = false;
        self.video_hud_dirty = false;

        let zero_copy_video = self.is_zero_copy_video();
        if zero_copy_video {
            self.last_video_hud_draw = Instant::now();
            let topmost = self.window_state.always_on_top || self.window_state.pip;
            if let (Some(ActiveRenderer::Gpu(renderer)), Some(host)) =
                (&mut self.renderer, &self.video_host)
            {
                renderer.update_settings(self.settings.clone());
                match renderer.render_video_overlay(
                    host.hud_hwnd_raw(),
                    &self.state,
                    self.motion,
                    popup_ref,
                ) {
                    Ok(visible_hud) => {
                        host.set_hud_visible(&self.window, visible_hud, topmost);
                    }
                    Err(error) => {
                        eprintln!("Unable to render Masuzu Player HUD overlay: {error:#}");
                    }
                }
            }
        } else {
            if let Some(host) = &self.video_host {
                host.set_hud_visible(&self.window, false, false);
                host.set_video_visible(&self.window, false);
            }
            if let Some(renderer) = &mut self.renderer {
                renderer.release_hud_overlay();
                renderer.update_settings(self.settings.clone());
                let res = match renderer {
                    ActiveRenderer::Gdi(r) => {
                        r.render(&self.state, self.motion, popup_ref, audio_mode, title_only)
                    }
                    ActiveRenderer::Gpu(r) => r.render(
                        &self.state,
                        self.motion,
                        popup_ref,
                        pending_frame.as_ref(),
                        audio_mode,
                    ),
                };
                if let Err(error) = res {
                    eprintln!("Unable to render Masuzu Player controls: {error:#}");
                }
            }
        }
        self.last_drawn_left_time = left_time;
        self.last_drawn_right_time = right_time;
        self.last_drawn_scrubber_x = scrubber_x;
        self.last_marquee_draw = Instant::now();
        self.last_drawn_marquee_px =
            self.motion.title_marquee_offset_dp * self.window.scale_factor().max(0.25) as f32;
        // Return any unused CPU pixel buffer cleanly if queued before switching modes.
        if let Some(frame) = pending_frame {
            if !audio_mode {
                if let Some(player) = &self.player {
                    player.recycle_frame(frame);
                }
            }
        }
    }

    fn popup_render_metrics(&self, menu: &PopupMenu, fresh_open: bool) -> ((u32, u32), u32, bool) {
        let scale = self.window.scale_factor().max(1.0) as f32;
        let target_h_dp = menu.content_height_dp();
        let animated_h_dp = if self.motion.menu_height_dp > 1.0 && !fresh_open {
            self.motion.menu_height_dp
        } else {
            target_h_dp
        };
        let w = (menu.width_dp * scale).round().max(16.0) as u32;
        let h = (animated_h_dp * scale).round().max(16.0) as u32;
        let target_h_px = (target_h_dp * scale).round().max(16.0) as u32;
        let morphing = !fresh_open && (animated_h_dp - target_h_dp).abs() > 0.35;
        ((w, h), target_h_px.max(h), morphing)
    }

    fn draw_external_popup(&mut self) {
        if let Some(menu) = self.build_active_menu() {
            self.last_menu_view = Some(menu);
        }
        let Some(menu) = self.last_menu_view.clone() else {
            return;
        };
        let (virt_size, min_tex_h, morphing) = self.popup_render_metrics(&menu, false);
        if let (Some(renderer), Some(ps)) = (self.renderer.as_mut(), self.popup_surface.as_mut()) {
            renderer.update_settings(self.settings.clone());
            match renderer.render_popup_surface(
                ps,
                &menu,
                self.motion,
                virt_size,
                min_tex_h,
                !morphing,
            ) {
                Ok(true) => {
                    self.popup_presented_current = true;
                    self.popup_dirty = false;
                }
                Ok(false) => {
                    // Swapchain temporarily timed out / outdated under rapid
                    // spam-toggling; keep dirty so the very next tick retries.
                    self.popup_dirty = true;
                    ps.window().request_redraw();
                }
                Err(error) => {
                    self.popup_dirty = true;
                    eprintln!("Unable to render Masuzu Player popover menu: {error:#}");
                }
            }
        }
    }

    /// Unified menu dismissal: clears `active_menu` so both video and audio
    /// modes run the exact same Apple ease-out fade & glide animation.
    fn dismiss_menu(&mut self) {
        if self.active_menu.is_some() && !self.animating {
            self.last_motion_tick = Instant::now();
        }
        self.active_menu = None;
        self.popup_pointer = (-1.0, -1.0);
        self.popup_last_hovered = None;
        if self.motion.menu_opacity > 0.005 {
            self.animating = true;
        }
    }

    fn close_external_popup(&mut self) {
        self.active_menu = None;
        self.last_menu_view = None;
        self.popup_pointer = (-1.0, -1.0);
        self.popup_last_rect = None;
        self.popup_last_alpha = Some(0);
        self.popup_last_hovered = None;
        self.popup_last_slide_t = 1.0;
        self.popup_was_morphing = false;
        self.popup_dirty = false;
        self.popup_zorder_dirty = true;
        self.popup_needs_focus = false;
        self.popup_presented_current = false;
        self.popup_opened_at = None;
        if let Some(ps) = &self.popup_surface {
            set_popup_opacity(ps.window(), 0.0);
            ps.window().set_visible(false);
        }
        self.popup_visible = false;
    }

    fn ensure_popup_surface(&mut self, event_loop: &ActiveEventLoop) {
        if self.popup_surface.is_some() {
            return;
        }
        let attrs = {
            #[cfg(windows)]
            use winit::platform::windows::WindowAttributesExtWindows;
            let a = WindowAttributes::default()
                .with_title("")
                // Pre-size to the default audio More popover (224x226dp) so the
                // very first click opens with zero resize.
                .with_inner_size(winit::dpi::LogicalSize::new(224.0, 226.0))
                .with_decorations(false)
                .with_resizable(false)
                .with_visible(false);
            #[cfg(windows)]
            let a = a.with_skip_taskbar(true);
            a
        };
        if let Ok(popup_win) = event_loop.create_window(attrs) {
            let popup_win = Arc::new(popup_win);
            configure_popup_window(&popup_win, &self.window);
            if let Some(renderer) = &self.renderer {
                if let Ok(ps) = renderer.create_popup_surface(popup_win) {
                    self.popup_surface = Some(ps);
                    self.popup_last_alpha = Some(0);
                    self.popup_zorder_dirty = true;
                }
            }
        }
    }

    fn sync_external_popup(&mut self, event_loop: Option<&ActiveEventLoop>) {
        if let Some(menu) = self.build_active_menu() {
            self.last_menu_view = Some(menu);
        } else if self.motion.menu_opacity <= 0.005 {
            self.last_menu_view = None;
        }
        let keep_showing = self.is_audio_mode()
            && self.last_menu_view.is_some()
            && (self.active_menu.is_some() || self.motion.menu_opacity > 0.005);
        if !keep_showing {
            if self.popup_visible {
                if let Some(ps) = &self.popup_surface {
                    set_popup_opacity(ps.window(), 0.0);
                    ps.window().set_visible(false);
                }
                self.popup_visible = false;
                self.popup_pointer = (-1.0, -1.0);
                self.popup_last_rect = None;
                self.popup_last_alpha = Some(0);
                self.popup_last_hovered = None;
                self.popup_last_slide_t = 1.0;
                self.popup_was_morphing = false;
                self.popup_dirty = false;
                self.popup_zorder_dirty = true;
                self.popup_needs_focus = false;
                self.popup_presented_current = false;
                self.popup_opened_at = None;
            }
            return;
        }
        if self.popup_surface.is_none() {
            if let Some(el) = event_loop {
                self.ensure_popup_surface(el);
            }
        }
        let Some(menu) = self.last_menu_view.clone() else {
            return;
        };
        let was_visible = self.popup_visible;
        let fresh_open = !was_visible || self.popup_needs_focus;
        let scale = self.window.scale_factor().max(1.0) as f32;
        let ((w_u32, h_u32), min_tex_h, height_morphing) =
            self.popup_render_metrics(&menu, fresh_open);
        let w = w_u32 as i32;
        let h = h_u32 as i32;
        let lift_px = (self.motion.menu_offset_y * scale).round() as i32;
        let main_pos = self
            .window
            .outer_position()
            .unwrap_or(winit::dpi::PhysicalPosition::new(100, 100));
        let main_size = self.window.inner_size();
        let (ax, ay) = self
            .popup_anchor_screen
            .unwrap_or((main_pos.x + main_size.width as i32 - w, main_pos.y + main_size.height as i32));
        let mut px = ax - w + (18.0 * scale).round() as i32;
        let mut py = ay - lift_px;
        if let Some(monitor) = self.window.current_monitor() {
            let mpos = monitor.position();
            let msize = monitor.size();
            let margin = (8.0 * scale).round() as i32;
            px = px.clamp(
                mpos.x + margin,
                (mpos.x + msize.width as i32 - w - margin).max(mpos.x + margin),
            );
            let target_h = (menu.content_height_dp() * scale).round() as i32;
            if ay + target_h > mpos.y + msize.height as i32 - (48.0 * scale).round() as i32 {
                // Flip cleanly above the audio bar if near the bottom of the screen,
                // keeping the bottom edge anchored during smooth height morphs.
                py = (main_pos.y - h - (6.0 * scale).round() as i32 + lift_px).max(mpos.y + margin);
            }
        }
        let rect = (px, py, w, h);
        let prev = self.popup_last_rect;
        let rect_changed = prev != Some(rect);
        let size_changed = prev.map(|(_, _, pw, ph)| (pw, ph)) != Some((w, h));
        let zorder_changed = fresh_open || self.popup_zorder_dirty;
        let just_settled = self.popup_was_morphing && !height_morphing;
        self.popup_was_morphing = height_morphing;
        let alpha_byte = (self.motion.menu_opacity.clamp(0.0, 1.0) * 255.0).round() as u8;
        let slide_moved = (self.motion.menu_slide_t - self.popup_last_slide_t).abs() > 0.0001;
        if let Some(ps) = self.popup_surface.as_mut() {
            // Drop opacity to 0 BEFORE moving, resizing, or showing so neither
            // a blank swapchain buffer nor a stale page can ever flash visibly.
            if fresh_open && self.popup_last_alpha != Some(0) {
                set_popup_opacity(ps.window(), 0.0);
                self.popup_last_alpha = Some(0);
            }
            if fresh_open || rect_changed || zorder_changed {
                position_popup_window(
                    ps.window(),
                    rect,
                    self.window_state.always_on_top,
                    fresh_open || size_changed,
                    zorder_changed,
                );
                self.popup_last_rect = Some(rect);
                self.popup_zorder_dirty = false;
            }
            if fresh_open && !was_visible {
                // Show the HWND at LWA_ALPHA = 0 BEFORE presenting to the DXGI
                // FlipModel/Mailbox swapchain so Windows DWM has already
                // attached the visual surface and never discards the first frame
                // into a stuck #000000 black buffer during rapid spam-clicks.
                ps.window().set_visible(true);
            }
            if fresh_open {
                self.popup_presented_current = false;
                let presented = if let Some(renderer) = self.renderer.as_mut() {
                    renderer.update_settings(self.settings.clone());
                    matches!(
                        renderer.render_popup_surface(
                            ps,
                            &menu,
                            self.motion,
                            (w_u32, h_u32),
                            min_tex_h,
                            true,
                        ),
                        Ok(true)
                    )
                } else {
                    false
                };
                self.popup_presented_current = presented;
                self.popup_dirty = !presented;
                self.popup_last_slide_t = self.motion.menu_slide_t;
            } else if height_morphing
                || just_settled
                || size_changed
                || self.popup_dirty
                || slide_moved
                || !self.popup_presented_current
            {
                self.popup_dirty = false;
                self.popup_last_slide_t = self.motion.menu_slide_t;
                ps.window().request_redraw();
            }
            // Never reveal the popup above alpha=0 until at least one valid
            // frame has been presented to the visible swapchain.
            let target_alpha = if self.popup_presented_current {
                alpha_byte
            } else {
                0
            };
            if self.popup_last_alpha != Some(target_alpha) {
                set_popup_opacity(
                    ps.window(),
                    if self.popup_presented_current {
                        self.motion.menu_opacity
                    } else {
                        0.0
                    },
                );
                self.popup_last_alpha = Some(target_alpha);
            }
            if fresh_open {
                focus_popup_window(ps.window());
                // Schedule one non-blocking Mailbox confirmation redraw after
                // ShowWindow/SetForegroundWindow so any WM_SHOWWINDOW/WM_SIZE
                // swapchain invalidation is repainted on the very next tick.
                ps.window().request_redraw();
                let now = Instant::now();
                self.popup_opened_at = Some(now);
                self.popup_needs_focus = false;
                // Reset motion clock right after ShowWindow + SetForegroundWindow
                // so Frame 1 starts smoothly at ~0% instead of jumping straight
                // to 73% opacity from a stale dt spike.
                self.last_motion_tick = now;
                self.animating = true;
                self.window.request_redraw();
            } else if !self.popup_presented_current {
                // Hold animation at t=0 until the retry paint succeeds.
                self.last_motion_tick = Instant::now();
                self.animating = true;
                ps.window().request_redraw();
                self.window.request_redraw();
            }
            self.popup_visible = true;
        }
    }

    fn resize(&mut self, width: u32, height: u32) {
        self.render_size.store(
            pack_size(width, height),
            std::sync::atomic::Ordering::Relaxed,
        );
        if let Some(host) = &self.video_host {
            host.sync_bounds(
                &self.window,
                self.window_state.always_on_top || self.window_state.pip,
            );
        }
        if let Some(renderer) = &mut self.renderer {
            renderer.resize(width, height, self.window.scale_factor());
        }
        self.force_full_redraw = true;
        self.title_only_redraw = false;
        self.window.request_redraw();
    }

    fn shutdown(&mut self) {
        self.high_res_timer.set_active(false);
        self.close_external_popup();
        self.popup_surface = None;
        self.player = None;
        if let Some(renderer) = &mut self.renderer {
            renderer.release_hud_overlay();
        }
        self.video_host = None;
        self.save();
    }

    fn save(&self) {
        if let Some(path) = &self.settings_path {
            let _ = self.settings.save(path);
        }
        if let Some(path) = &self.resume_path {
            let _ = self.resume.write(path);
        }
    }

    fn open_menu_at_rect(
        &mut self,
        page: MenuPage,
        control: masuzu_ui::controls::Rect,
        hud_top: f32,
        scale: f32,
    ) {
        if self.is_audio_mode() {
            // If clicking the same button that just dismissed the floating popover
            // via Focused(false), treat it as a clean toggle-close.
            if let Some((prev_page, at)) = self.popup_dismissed.take() {
                let same_group = (page == MenuPage::Share && prev_page == MenuPage::Share)
                    || (page == MenuPage::More
                        && matches!(
                            prev_page,
                            MenuPage::More | MenuPage::Speed | MenuPage::Audio
                        ));
                if same_group && at.elapsed() < Duration::from_millis(260) {
                    return;
                }
            }
            let main_pos = self
                .window
                .outer_position()
                .unwrap_or(winit::dpi::PhysicalPosition::new(0, 0));
            let anchor_x = main_pos.x + (control.x + control.width * 0.5).round() as i32;
            let anchor_y =
                main_pos.y + (control.y + control.height + 6.0 * scale).round() as i32;
            self.popup_anchor_screen = Some((anchor_x, anchor_y));
            self.popup_pointer = (-1.0, -1.0);
            self.popup_last_hovered = None;
            self.popup_dirty = true;
            self.popup_needs_focus = true;
            // Always start a newly clicked audio popover cleanly from 0% + 6dp
            // glide (including switching directly between Share <-> More).
            self.motion
                .reset_menu_open(self.settings.appearance.reduce_motion);
            self.popup_last_slide_t = self.motion.menu_slide_t;
            self.active_menu = Some((page, 0.0, 0.0));
            if !self.animating {
                self.last_motion_tick = Instant::now();
            }
            self.animating = true;
            self.hud.activity(Instant::now());
            return;
        }
        let scale = scale.max(0.25);
        let anchor_x_dp = (control.x + control.width * 0.5) / scale;
        let anchor_y_dp = hud_top / scale - 8.0;
        if self.active_menu.is_none() && self.motion.menu_opacity <= 0.01 {
            self.motion
                .reset_menu_open(self.settings.appearance.reduce_motion);
        }
        if !self.animating {
            self.last_motion_tick = Instant::now();
        }
        self.animating = true;
        self.menu_scroll_dp = 0.0;
        self.menu_scroll_target_dp = 0.0;
        self.active_menu = Some((page, anchor_x_dp, anchor_y_dp));
        self.hud.activity(Instant::now());
        self.window.request_redraw();
    }

    fn build_active_menu(&self) -> Option<PopupMenu> {
        let (page, anchor_x_dp, anchor_y_dp) = self.active_menu?;
        let vi = self.settings.general.language == "vi";
        let has_file = self.current_file.is_some();
        let action = |id: u32,
                      label: &str,
                      detail: &str,
                      checked: bool,
                      enabled: bool,
                      has_submenu: bool,
                      is_back: bool| PopupRowKind::Action {
            id,
            label: label.to_owned(),
            detail: detail.to_owned(),
            checked,
            enabled,
            has_submenu,
            is_back,
        };

        let (width_dp, rows) = match page {
            MenuPage::Share => (
                224.0,
                vec![
                    action(
                        101,
                        if vi { "Sao chép tệp" } else { "Copy File" },
                        "",
                        false,
                        has_file,
                        false,
                        false,
                    ),
                    action(
                        102,
                        if vi {
                            "Sao chép đường dẫn"
                        } else {
                            "Copy File Path"
                        },
                        "",
                        false,
                        has_file,
                        false,
                        false,
                    ),
                    PopupRowKind::Separator,
                    action(
                        103,
                        if vi {
                            "Hiển thị trong Explorer"
                        } else {
                            "Show in Explorer"
                        },
                        "",
                        false,
                        has_file,
                        false,
                        false,
                    ),
                    action(
                        104,
                        if vi {
                            "Mở bằng ứng dụng khác"
                        } else {
                            "Open with Default App"
                        },
                        "",
                        false,
                        has_file,
                        false,
                        false,
                    ),
                ],
            ),
            MenuPage::More => {
                let speed_label = format!("{}×", self.settings.playback.default_speed);
                if self.is_audio_mode() {
                    (
                        224.0,
                        vec![
                            action(
                                201,
                                if vi { "Mở tệp…" } else { "Open File…" },
                                "Ctrl+O",
                                false,
                                true,
                                false,
                                false,
                            ),
                            PopupRowKind::Separator,
                            action(
                                209,
                                if vi { "Lặp lại" } else { "Loop" },
                                "L",
                                self.settings.playback.loop_playback,
                                true,
                                false,
                                false,
                            ),
                            action(
                                214,
                                if vi {
                                    "Phát lại từ đầu"
                                } else {
                                    "Replay from Start"
                                },
                                "",
                                false,
                                has_file,
                                false,
                                false,
                            ),
                            action(
                                210,
                                if vi {
                                    "Tốc độ phát"
                                } else {
                                    "Playback Speed"
                                },
                                &speed_label,
                                false,
                                true,
                                true,
                                false,
                            ),
                            action(
                                211,
                                if vi { "Âm thanh" } else { "Audio Track" },
                                "",
                                false,
                                true,
                                true,
                                false,
                            ),
                            PopupRowKind::Separator,
                            action(
                                203,
                                if vi {
                                    "Thời gian còn lại"
                                } else {
                                    "Remaining Time"
                                },
                                "",
                                self.settings.playback.time_right_mode == "remaining",
                                true,
                                false,
                                false,
                            ),
                            action(
                                204,
                                if vi {
                                    "Luôn nổi trên cùng"
                                } else {
                                    "Always on Top"
                                },
                                "",
                                self.window_state.always_on_top,
                                true,
                                false,
                                false,
                            ),
                            PopupRowKind::Separator,
                            action(
                                208,
                                if vi { "Ngôn ngữ" } else { "Language" },
                                if vi { "VI" } else { "EN" },
                                false,
                                true,
                                false,
                                false,
                            ),
                        ],
                    )
                } else {
                    (
                        224.0,
                        vec![
                            action(
                                201,
                                if vi { "Mở tệp…" } else { "Open File…" },
                                "Ctrl+O",
                                false,
                                true,
                                false,
                                false,
                            ),
                            action(
                                202,
                                if vi {
                                    "Nạp tệp phụ đề…"
                                } else {
                                    "Add Subtitle…"
                                },
                                "",
                                false,
                                has_file,
                                false,
                                false,
                            ),
                            PopupRowKind::Separator,
                            action(
                                209,
                                if vi { "Lặp lại" } else { "Loop" },
                                "L",
                                self.settings.playback.loop_playback,
                                true,
                                false,
                                false,
                            ),
                            action(
                                214,
                                if vi {
                                    "Phát lại từ đầu"
                                } else {
                                    "Replay from Start"
                                },
                                "",
                                false,
                                has_file,
                                false,
                                false,
                            ),
                            action(
                                210,
                                if vi {
                                    "Tốc độ phát"
                                } else {
                                    "Playback Speed"
                                },
                                &speed_label,
                                false,
                                true,
                                true,
                                false,
                            ),
                            action(
                                211,
                                if vi { "Âm thanh" } else { "Audio Track" },
                                "",
                                false,
                                true,
                                true,
                                false,
                            ),
                            action(
                                212,
                                if vi { "Phụ đề" } else { "Subtitles" },
                                "",
                                false,
                                true,
                                true,
                                false,
                            ),
                            PopupRowKind::Separator,
                            action(
                                204,
                                if vi {
                                    "Luôn nổi trên cùng"
                                } else {
                                    "Always on Top"
                                },
                                "",
                                self.window_state.always_on_top,
                                true,
                                false,
                                false,
                            ),
                            action(
                                213,
                                if vi {
                                    "Hiển thị & Cài đặt"
                                } else {
                                    "Display & Settings"
                                },
                                "",
                                false,
                                true,
                                true,
                                false,
                            ),
                        ],
                    )
                }
            }
            MenuPage::Display => (
                224.0,
                vec![
                    action(
                        299,
                        if vi {
                            "Hiển thị & Cài đặt"
                        } else {
                            "Display & Settings"
                        },
                        "",
                        false,
                        true,
                        false,
                        true,
                    ),
                    PopupRowKind::Separator,
                    action(
                        203,
                        if vi {
                            "Thời gian còn lại"
                        } else {
                            "Remaining Time"
                        },
                        "",
                        self.settings.playback.time_right_mode == "remaining",
                        true,
                        false,
                        false,
                    ),
                    action(
                        205,
                        if vi {
                            "Hình trong hình"
                        } else {
                            "Picture-in-Picture"
                        },
                        "P",
                        self.window_state.pip,
                        true,
                        false,
                        false,
                    ),
                    action(
                        206,
                        if vi {
                            "Toàn màn hình"
                        } else {
                            "Fullscreen"
                        },
                        "F",
                        self.window_state.fullscreen,
                        true,
                        false,
                        false,
                    ),
                    PopupRowKind::Separator,
                    action(
                        207,
                        if vi {
                            "Hiệu ứng kính mờ"
                        } else {
                            "Frosted Glass"
                        },
                        "",
                        self.settings.appearance.glass_quality != "L3",
                        true,
                        false,
                        false,
                    ),
                    action(
                        208,
                        if vi { "Ngôn ngữ" } else { "Language" },
                        if vi { "VI" } else { "EN" },
                        false,
                        true,
                        false,
                        false,
                    ),
                ],
            ),
            MenuPage::Speed => {
                let mut rows = vec![
                    action(
                        299,
                        if vi {
                            "Tốc độ phát"
                        } else {
                            "Playback Speed"
                        },
                        "",
                        false,
                        true,
                        false,
                        true,
                    ),
                    PopupRowKind::Separator,
                ];
                for (idx, &speed) in masuzu_core::SPEEDS.iter().enumerate() {
                    let label = if (speed - 1.0).abs() < f32::EPSILON {
                        if vi {
                            "1.0× (Bình thường)".to_owned()
                        } else {
                            "1.0× (Normal)".to_owned()
                        }
                    } else {
                        format!("{speed}×")
                    };
                    rows.push(action(
                        300 + idx as u32,
                        &label,
                        "",
                        (self.settings.playback.default_speed - f64::from(speed)).abs() < 0.01,
                        true,
                        false,
                        false,
                    ));
                }
                let width = if self.is_audio_mode() { 224.0 } else { 210.0 };
                (width, rows)
            }
            MenuPage::Audio => {
                let mut rows = vec![
                    action(
                        299,
                        if vi { "Âm thanh" } else { "Audio Track" },
                        "",
                        false,
                        true,
                        false,
                        true,
                    ),
                    PopupRowKind::Separator,
                ];
                let audio_tracks: Vec<_> = self
                    .state
                    .tracks
                    .iter()
                    .filter(|t| t.kind == "audio")
                    .collect();
                if audio_tracks.is_empty() {
                    rows.push(action(
                        400,
                        if vi { "Không có" } else { "None" },
                        "",
                        false,
                        false,
                        false,
                        false,
                    ));
                } else {
                    for (idx, track) in audio_tracks.iter().enumerate() {
                        let label = if !track.title.is_empty() {
                            track.title.clone()
                        } else if !track.lang.is_empty() {
                            track.lang.to_uppercase()
                        } else {
                            format!("Track {}", track.id)
                        };
                        rows.push(action(
                            400 + idx as u32,
                            &label,
                            &track.lang.to_uppercase(),
                            track.selected,
                            true,
                            false,
                            false,
                        ));
                    }
                }
                let width = if self.is_audio_mode() { 224.0 } else { 220.0 };
                (width, rows)
            }
            MenuPage::Subtitles => {
                let mut rows = vec![
                    action(
                        299,
                        if vi { "Phụ đề" } else { "Subtitles" },
                        "",
                        false,
                        true,
                        false,
                        true,
                    ),
                    PopupRowKind::Separator,
                ];
                let sub_tracks: Vec<_> = self
                    .state
                    .tracks
                    .iter()
                    .filter(|t| t.kind == "sub")
                    .collect();
                let any_sub = sub_tracks.iter().any(|t| t.selected);
                rows.push(action(
                    500,
                    if vi { "Tắt phụ đề" } else { "Off" },
                    "",
                    !any_sub,
                    true,
                    false,
                    false,
                ));
                for (idx, track) in sub_tracks.iter().enumerate() {
                    let label = if !track.title.is_empty() {
                        track.title.clone()
                    } else if !track.lang.is_empty() {
                        track.lang.to_uppercase()
                    } else {
                        format!("Subtitle {}", track.id)
                    };
                    rows.push(action(
                        501 + idx as u32,
                        &label,
                        &track.lang.to_uppercase(),
                        track.selected,
                        true,
                        false,
                        false,
                    ));
                }
                (220.0, rows)
            }
        };

        let mut menu = PopupMenu {
            anchor_x_dp,
            anchor_y_dp,
            width_dp,
            rows,
            hovered_row: None,
            scroll_offset_dp: self.menu_scroll_dp,
        };
        if self.is_audio_mode() {
            let scale = self.window.scale_factor().max(1.0) as f32;
            let pw = (menu.width_dp * scale).round();
            let ph = (menu.content_height_dp() * scale).round();
            let layout = menu.layout_standalone(pw, ph, scale);
            menu.hovered_row =
                menu.hit_row(&layout, self.popup_pointer.0 as f32, self.popup_pointer.1 as f32);
        } else {
            let size = self.window.inner_size();
            let scale = self.window.scale_factor() as f32;
            let layout = menu.layout(
                size.width as f32,
                size.height as f32,
                scale,
                self.tokens.title_bar_height,
            );
            menu.hovered_row = menu.hit_row(&layout, self.pointer.0 as f32, self.pointer.1 as f32);
        }
        Some(menu)
    }

    fn handle_menu_action(&mut self, id: u32) {
        self.force_full_redraw = true;
        self.title_only_redraw = false;
        let anchor = self.active_menu.map(|(_, x, y)| (x, y)).unwrap_or((0.0, 0.0));
        let navigate = |this: &mut Self, page: MenuPage, dir: f32| {
            this.menu_nav_dir = dir;
            this.menu_nav_seq = this.menu_nav_seq.wrapping_add(1);
            // Prime the slide immediately so Frame 0 of the new page renders at
            // the slide origin instead of flashing at x=0 and teleporting back.
            this.motion.start_menu_slide(
                this.menu_nav_seq,
                dir,
                this.settings.appearance.reduce_motion,
            );
            this.popup_last_slide_t = this.motion.menu_slide_t;
            this.popup_dirty = true;
            this.popup_last_hovered = None;
            this.menu_scroll_dp = 0.0;
            this.menu_scroll_target_dp = 0.0;
            this.active_menu = Some((page, anchor.0, anchor.1));
            if !this.animating {
                this.last_motion_tick = Instant::now();
            }
            this.animating = true;
        };
        match id {
            // Submenu navigation stays open inside the frosted-glass popover
            // with Apple-style horizontal push/pop slide.
            210 => {
                navigate(self, MenuPage::Speed, 1.0);
                return;
            }
            211 => {
                navigate(self, MenuPage::Audio, 1.0);
                return;
            }
            212 => {
                navigate(self, MenuPage::Subtitles, 1.0);
                return;
            }
            213 => {
                navigate(self, MenuPage::Display, 1.0);
                return;
            }
            299 => {
                navigate(self, MenuPage::More, -1.0);
                return;
            }
            // Share actions.
            101 => {
                if let Some(path) = self.current_file.clone() {
                    let _ = copy_file_to_clipboard(&path);
                }
            }
            102 => {
                if let Some(path) = self.current_file.clone() {
                    let _ = copy_text_to_clipboard(&path.to_string_lossy());
                }
            }
            103 => {
                if let Some(path) = self.current_file.clone() {
                    reveal_in_explorer(&path);
                }
            }
            104 => {
                if let Some(path) = self.current_file.clone() {
                    open_with_default_app(&path);
                }
            }
            // More actions.
            201 => self.action(Action::OpenFile),
            202 => {
                self.spawn_subtitle_dialog();
            }
            209 => {
                self.action(Action::ToggleLoop);
                self.popup_dirty = true;
                return;
            }
            214 => self.action(Action::Restart),
            203 => {
                self.action(Action::ToggleTimeMode);
                self.popup_dirty = true;
                return;
            }
            204 => {
                let next = !self.window_state.always_on_top;
                self.window_state.set_always_on_top(&self.window, next);
                if let Some(host) = &self.video_host {
                    host.sync_bounds(&self.window, next || self.window_state.pip);
                }
                // Re-sync floating popover Z-order so it stays above the player
                // when Always on Top is toggled while the menu remains open.
                self.popup_zorder_dirty = true;
                self.popup_dirty = true;
                self.hud.activity(Instant::now());
                return;
            }
            205 => self.action(Action::TogglePip),
            206 => self.action(Action::ToggleFullscreen),
            207 => {
                self.settings.appearance.glass_quality =
                    if self.settings.appearance.glass_quality == "L3" {
                        "auto".into()
                    } else {
                        "L3".into()
                    };
                self.popup_dirty = true;
                self.hud.activity(Instant::now());
                return;
            }
            208 => {
                self.settings.general.language = if self.settings.general.language == "vi" {
                    "en".into()
                } else {
                    "vi".into()
                };
                self.popup_dirty = true;
                self.hud.activity(Instant::now());
                return;
            }
            id if (300..300 + masuzu_core::SPEEDS.len() as u32).contains(&id) => {
                let speed = f64::from(masuzu_core::SPEEDS[(id - 300) as usize]);
                self.settings.playback.default_speed = speed;
                if let Some(player) = &self.player {
                    let _ = player.send(PlayerCommand::SetSpeed(speed));
                }
                self.popup_dirty = true;
                self.hud.activity(Instant::now());
                return;
            }
            id if (400..500).contains(&id) => {
                let target_id = self
                    .state
                    .tracks
                    .iter()
                    .filter(|t| t.kind == "audio")
                    .nth((id - 400) as usize)
                    .map(|t| t.id);
                if let Some(track_id) = target_id {
                    for track in self.state.tracks.iter_mut().filter(|t| t.kind == "audio") {
                        track.selected = track.id == track_id;
                    }
                    if let Some(player) = &self.player {
                        let _ = player.send(PlayerCommand::SelectAudioTrack(track_id));
                    }
                }
                self.popup_dirty = true;
                self.hud.activity(Instant::now());
                return;
            }
            500 => {
                for track in self.state.tracks.iter_mut().filter(|t| t.kind == "sub") {
                    track.selected = false;
                }
                if let Some(player) = &self.player {
                    let _ = player.send(PlayerCommand::SelectSubtitleTrack(0));
                }
                self.popup_dirty = true;
                self.hud.activity(Instant::now());
                return;
            }
            id if id >= 501 => {
                let target_id = self
                    .state
                    .tracks
                    .iter()
                    .filter(|t| t.kind == "sub")
                    .nth((id - 501) as usize)
                    .map(|t| t.id);
                if let Some(track_id) = target_id {
                    for track in self.state.tracks.iter_mut().filter(|t| t.kind == "sub") {
                        track.selected = track.id == track_id;
                    }
                    if let Some(player) = &self.player {
                        let _ = player.send(PlayerCommand::SelectSubtitleTrack(track_id));
                    }
                }
                self.popup_dirty = true;
                self.hud.activity(Instant::now());
                return;
            }
            _ => {}
        }
        self.active_menu = None;
        self.hud.activity(Instant::now());
        self.mark_video_hud_dirty_or_redraw();
    }

    fn raw_owner_handle(&self) -> Option<RawOwnerWindow> {
        #[cfg(windows)]
        {
            use raw_window_handle::{HasWindowHandle, RawWindowHandle};
            let handle = self.window.window_handle().ok()?;
            if let RawWindowHandle::Win32(win32) = handle.as_raw() {
                return Some(RawOwnerWindow(win32.hwnd));
            }
        }
        None
    }

    fn spawn_media_dialog(&mut self) {
        if self.file_dialog_rx.is_some() {
            return;
        }
        self.active_menu = None;
        let owner = self.raw_owner_handle();
        let (tx, rx) = std::sync::mpsc::channel();
        self.file_dialog_rx = Some(rx);
        std::thread::spawn(move || {
            let mut dialog = FileDialog::new().add_filter("Media", FILE_EXTENSIONS);
            if let Some(owner) = owner.as_ref() {
                dialog = dialog.set_parent(owner);
            }
            let picked = dialog.pick_file();
            let _ = tx.send(DialogResult::Media(picked));
        });
        self.window.request_redraw();
    }

    fn spawn_subtitle_dialog(&mut self) {
        if self.file_dialog_rx.is_some() {
            return;
        }
        self.active_menu = None;
        let owner = self.raw_owner_handle();
        let (tx, rx) = std::sync::mpsc::channel();
        self.file_dialog_rx = Some(rx);
        std::thread::spawn(move || {
            let mut dialog = FileDialog::new().add_filter("Subtitles", SUBTITLE_EXTENSIONS);
            if let Some(owner) = owner.as_ref() {
                dialog = dialog.set_parent(owner);
            }
            let picked = dialog.pick_file();
            let _ = tx.send(DialogResult::Subtitle(picked));
        });
        self.window.request_redraw();
    }

    fn wait_interval(&self) -> Duration {
        if self.is_audio_mode() {
            return if self.animating {
                Duration::from_millis(8)
            } else if self.dragging.is_some()
                || self.scanning.is_some()
                || self.seek_settle_until.is_some()
            {
                Duration::from_millis(12)
            } else if self.marquee_state == MarqueeState::Scrolling {
                self.next_marquee_at
                    .map(|at| {
                        at.saturating_duration_since(Instant::now())
                            .max(Duration::from_millis(1))
                    })
                    .unwrap_or(Duration::from_millis(16))
            } else {
                Duration::from_millis(100)
            };
        }
        let zero_copy = self.is_zero_copy_video();
        if zero_copy && self.video_hud_dirty {
            return Duration::from_millis(16)
                .saturating_sub(self.last_video_hud_draw.elapsed())
                .max(Duration::from_millis(1));
        }
        if self.animating {
            if zero_copy {
                Duration::from_millis(16)
                    .saturating_sub(self.last_video_hud_draw.elapsed())
                    .max(Duration::from_millis(1))
            } else {
                // Keep high-refresh displays (120Hz/144Hz/165Hz/240Hz) fed cleanly
                // alongside VSync without artificially capping below monitor Hz.
                Duration::from_millis(4)
            }
        } else if self.dragging.is_some()
            || self.scanning.is_some()
            || self.pending_video_click.is_some()
            || self.seek_settle_until.is_some()
        {
            Duration::from_millis(8)
        } else if self.marquee_state == MarqueeState::Scrolling {
            self.next_marquee_at
                .map(|at| {
                    at.saturating_duration_since(Instant::now())
                        .max(Duration::from_millis(1))
                })
                .unwrap_or(Duration::from_millis(16))
        } else if self.state.playback == Playback::Playing {
            let zero_copy_idle_hud = zero_copy
                && self.motion.chrome_opacity <= 0.005
                && self.motion.hud_opacity <= 0.005
                && self.active_menu.is_none();
            if zero_copy_idle_hud {
                Duration::from_millis(100)
            } else if zero_copy {
                Duration::from_millis(32)
            } else {
                Duration::from_millis(8)
            }
        } else if self.file_dialog_rx.is_some() {
            Duration::from_millis(16)
        } else {
            Duration::from_millis(32)
        }
    }
}

fn pack_size(width: u32, height: u32) -> u64 {
    (u64::from(width.min(4096)) << 32) | u64::from(height.min(4096))
}

struct Application {
    app: Option<App>,
    arguments: Vec<PathBuf>,
    startup_error: Option<anyhow::Error>,
}

impl Application {
    fn initialize(&mut self, event_loop: &ActiveEventLoop) -> anyhow::Result<()> {
        if self.app.is_some() {
            return Ok(());
        }
        let startup_file = self.arguments.iter().find(|path| path.exists()).cloned();
        let startup_audio = startup_file.as_deref().is_some_and(is_audio_file);
        let initial_logical = if startup_audio {
            winit::dpi::LogicalSize::new(
                f64::from(AUDIO_WINDOW_WIDTH_DP),
                f64::from(AUDIO_WINDOW_HEIGHT_DP),
            )
        } else {
            winit::dpi::LogicalSize::new(640.0_f64, 360.0_f64)
        };
        let initial_min = if startup_audio {
            winit::dpi::LogicalSize::new(340.0_f64, f64::from(AUDIO_WINDOW_HEIGHT_DP))
        } else {
            winit::dpi::LogicalSize::new(320.0_f64, 180.0_f64)
        };
        let initial_position = event_loop
            .primary_monitor()
            .or_else(|| event_loop.available_monitors().next())
            .map(|monitor| {
                let scale = monitor.scale_factor().max(1.0);
                let mpos = monitor.position();
                let msize = monitor.size();
                let win_w = (initial_logical.width * scale).round() as i32;
                let win_h = (initial_logical.height * scale).round() as i32;
                winit::dpi::PhysicalPosition::new(
                    mpos.x + (msize.width as i32 - win_w) / 2,
                    mpos.y + (msize.height as i32 - win_h) / 2,
                )
            });
        let window = Arc::new(event_loop.create_window({
            #[cfg(windows)]
            use winit::platform::windows::WindowAttributesExtWindows;
            let icon = winit::window::Icon::from_rgba(
                include_bytes!("../../../assets/icons/masuzu-player-64.rgba").to_vec(),
                64,
                64,
            )
            .ok();
            let mut attrs = WindowAttributes::default()
                .with_title(APP_NAME)
                .with_inner_size(initial_logical)
                .with_min_inner_size(initial_min)
                .with_decorations(false)
                .with_visible(false)
                .with_window_icon(icon.clone());
            if let Some(pos) = initial_position {
                attrs = attrs.with_position(pos);
            }
            #[cfg(windows)]
            let attrs = attrs.with_taskbar_icon(icon);
            attrs
        })?);
        let mut app = App::new(window)?;
        if let Some(path) = startup_file {
            if startup_audio {
                app.window_state
                    .init_audio_mode(&app.window, AUDIO_WINDOW_HEIGHT_DP);
            }
            app.open(path);
        }
        app.draw();
        app.window.set_visible(true);
        trim_process_working_set();
        self.app = Some(app);
        Ok(())
    }
}

impl ApplicationHandler for Application {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if let Err(error) = self.initialize(event_loop) {
            self.startup_error = Some(error.context("starting Masuzu Player"));
            event_loop.exit();
        }
    }

    fn window_event(
        &mut self,
        event_loop: &ActiveEventLoop,
        window_id: WindowId,
        event: WindowEvent,
    ) {
        let Some(app) = self.app.as_mut() else {
            return;
        };
        if app
            .popup_surface
            .as_ref()
            .is_some_and(|ps| ps.id() == window_id)
        {
            match event {
                WindowEvent::CursorMoved { position, .. } => {
                    app.popup_pointer = (position.x, position.y);
                    let hovered = app.build_active_menu().and_then(|m| m.hovered_row);
                    if hovered != app.popup_last_hovered {
                        app.popup_last_hovered = hovered;
                        if let Some(ps) = &app.popup_surface {
                            ps.window().set_cursor(if hovered.is_some() {
                                winit::window::CursorIcon::Pointer
                            } else {
                                winit::window::CursorIcon::Default
                            });
                            ps.window().request_redraw();
                        }
                    }
                }
                WindowEvent::CursorLeft { .. } => {
                    app.popup_pointer = (-1.0, -1.0);
                    if app.popup_last_hovered.take().is_some() {
                        if let Some(ps) = &app.popup_surface {
                            ps.window().set_cursor(winit::window::CursorIcon::Default);
                            ps.window().request_redraw();
                        }
                    }
                }
                WindowEvent::MouseInput {
                    state: ElementState::Pressed,
                    button: MouseButton::Left,
                    ..
                } => {
                    if let Some(menu) = app.build_active_menu() {
                        if let Some(row_idx) = menu.hovered_row {
                            if let Some(PopupRowKind::Action { id, .. }) = menu.rows.get(row_idx) {
                                app.handle_menu_action(*id);
                                app.sync_external_popup(Some(event_loop));
                                app.window.request_redraw();
                            }
                        }
                    }
                }
                WindowEvent::KeyboardInput { event, .. }
                    if event.state == ElementState::Pressed
                        && matches!(event.physical_key, PhysicalKey::Code(KeyCode::Escape)) =>
                {
                    app.dismiss_menu();
                    app.window.request_redraw();
                }
                WindowEvent::Focused(false) => {
                    if app.active_menu.is_some() {
                        app.popup_dismissed =
                            app.active_menu.map(|(page, _, _)| (page, Instant::now()));
                        app.dismiss_menu();
                        app.window.request_redraw();
                    }
                }
                WindowEvent::Resized(_) | WindowEvent::Occluded(false) => {
                    if app.popup_visible {
                        app.popup_dirty = true;
                        if let Some(ps) = &app.popup_surface {
                            ps.window().request_redraw();
                        }
                    }
                }
                WindowEvent::RedrawRequested => app.draw_external_popup(),
                _ => {}
            }
            return;
        }
        if app.window.id() != window_id {
            return;
        }
        match event {
            WindowEvent::CloseRequested => {
                app.shutdown();
                event_loop.exit();
            }
            WindowEvent::Moved(_) => {
                if app.popup_visible {
                    app.close_external_popup();
                }
            }
            WindowEvent::KeyboardInput { event, .. } => app.keyboard(event),
            WindowEvent::ModifiersChanged(modifiers) => app.modifiers = modifiers.state(),
            WindowEvent::Resized(size) => app.resize(size.width, size.height),
            WindowEvent::ScaleFactorChanged { .. } => {
                app.window_state
                    .refresh_audio_height_lock(&app.window, AUDIO_WINDOW_HEIGHT_DP);
                let size = app.window.inner_size();
                app.resize(size.width, size.height);
            }
            WindowEvent::RedrawRequested => app.draw(),
            WindowEvent::Occluded(false) => app.request_full_redraw(),
            WindowEvent::DroppedFile(path) => app.open(path),
            WindowEvent::CursorMoved { position, .. } => app.mouse_move(position.x, position.y),
            WindowEvent::CursorLeft { .. } => {
                app.pointer = (-1.0, -1.0);
                if app.window_state.pip
                    && app.state.playback == Playback::Playing
                    && app.dragging.is_none()
                    && app.active_menu.is_none()
                {
                    // macOS PiP: fade controls out immediately when the cursor
                    // leaves the floating video window.
                    app.hud.hide_now();
                }
                app.request_full_redraw();
            }
            WindowEvent::MouseInput {
                state: ElementState::Pressed,
                button: MouseButton::Left,
                ..
            } => {
                app.mouse_down(app.pointer.0, app.pointer.1);
                app.sync_external_popup(Some(event_loop));
            }
            WindowEvent::MouseInput {
                state: ElementState::Released,
                button: MouseButton::Left,
                ..
            } => {
                app.end_scan();
                if matches!(app.dragging, Some(DragControl::Scrubber)) {
                    app.finish_scrubber_drag();
                }
                app.dragging = None;
                app.pressed_button = None;
                app.video_press_origin = None;
            }
            WindowEvent::Focused(false) => {
                if app.popup_visible {
                    if let Some(ps) = &app.popup_surface {
                        if !is_app_or_popup_foreground(&app.window, ps.window()) {
                            app.dismiss_menu();
                            app.window.request_redraw();
                        }
                    }
                } else if app.active_menu.is_some() {
                    app.dismiss_menu();
                    app.window.request_redraw();
                }
                if app.window_state.pip
                    && app.state.playback == Playback::Playing
                    && app.active_menu.is_none()
                {
                    app.pointer = (-1.0, -1.0);
                    app.hud.hide_now();
                    app.window.request_redraw();
                }
            }
            WindowEvent::MouseInput {
                state: ElementState::Released,
                button: MouseButton::Right,
                ..
            } => {
                if app.is_audio_mode() {
                    let main_pos = app
                        .window
                        .outer_position()
                        .unwrap_or(winit::dpi::PhysicalPosition::new(0, 0));
                    app.popup_anchor_screen = Some((
                        main_pos.x + app.pointer.0.round() as i32,
                        main_pos.y + app.pointer.1.round() as i32,
                    ));
                    app.popup_pointer = (-1.0, -1.0);
                    app.popup_last_hovered = None;
                    app.popup_dirty = true;
                    app.popup_needs_focus = true;
                    app.motion
                        .reset_menu_open(app.settings.appearance.reduce_motion);
                    app.popup_last_slide_t = app.motion.menu_slide_t;
                    app.active_menu = Some((MenuPage::More, 0.0, 0.0));
                    if !app.animating {
                        app.last_motion_tick = Instant::now();
                    }
                    app.animating = true;
                    app.sync_external_popup(Some(event_loop));
                } else {
                    let scale = app.window.scale_factor().max(0.25) as f32;
                    app.menu_scroll_dp = 0.0;
                    app.menu_scroll_target_dp = 0.0;
                    app.active_menu = Some((
                        MenuPage::More,
                        app.pointer.0 as f32 / scale,
                        app.pointer.1 as f32 / scale,
                    ));
                    app.hud.activity(Instant::now());
                    app.window.request_redraw();
                }
            }
            WindowEvent::MouseWheel { delta, .. } => app.scroll(delta),
            _ => {}
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        if let Some(app) = self.app.as_mut() {
            app.tick();
            app.sync_external_popup(Some(event_loop));
            if app.close_requested {
                app.shutdown();
                event_loop.exit();
                return;
            }
        }
        let interval = self
            .app
            .as_ref()
            .map(App::wait_interval)
            .unwrap_or(Duration::from_millis(100));
        event_loop.set_control_flow(ControlFlow::WaitUntil(Instant::now() + interval));
    }
}

fn install_panic_logger() {
    std::panic::set_hook(Box::new(|info| {
        if let Some(dir) = env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .map(|base| base.join("MasuzuPlayer"))
        {
            let _ = std::fs::create_dir_all(&dir);
            if let Ok(mut file) = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(dir.join("crash.log"))
            {
                use std::io::Write;
                let secs = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_secs())
                    .unwrap_or(0);
                let bt = std::backtrace::Backtrace::force_capture();
                let _ = writeln!(file, "[{secs}] PANIC: {info}\n{bt}");
            }
        }
    }));
}

fn main() -> anyhow::Result<()> {
    install_panic_logger();
    let arguments = env::args().skip(1).collect::<Vec<_>>();
    if !ensure_single_instance(&arguments)? {
        return Ok(());
    }
    let event_loop = EventLoop::new()?;
    let mut app = Application {
        app: None,
        arguments: arguments.into_iter().map(PathBuf::from).collect(),
        startup_error: None,
    };
    event_loop.run_app(&mut app)?;
    if let Some(error) = app.startup_error {
        return Err(error);
    }
    Ok(())
}
