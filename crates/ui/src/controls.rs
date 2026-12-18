use std::time::{Duration, Instant};

use crate::theme::Tokens;
use masuzu_core::{scan_speed, Dimensions, Playback, SCAN_DELAY};

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

pub fn drag_threshold_crossed(start: (f64, f64), current: (f64, f64), threshold: f64) -> bool {
    let dx = current.0 - start.0;
    let dy = current.1 - start.1;
    dx.mul_add(dx, dy * dy) >= threshold * threshold
}

impl Rect {
    pub fn contains(self, x: f32, y: f32) -> bool {
        x >= self.x && y >= self.y && x <= self.x + self.width && y <= self.y + self.height
    }
}

pub const AUDIO_WINDOW_WIDTH_DP: f32 = 480.0;
pub const AUDIO_WINDOW_HEIGHT_DP: f32 = 108.0;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HudLayout {
    pub audio_mode: bool,
    pub title: Rect,
    pub traffic_lights: [Rect; 3],
    pub hud: Rect,
    pub volume_icon: Rect,
    pub volume: Rect,
    pub back: Rect,
    pub play_pause: Rect,
    pub forward: Rect,
    pub picture_in_picture: Rect,
    pub share: Rect,
    pub more: Rect,
    pub scrubber: Rect,
    pub left_time: Rect,
    pub right_time: Rect,
}

impl HudLayout {
    pub fn new(width: f32, height: f32, scale: f32, tokens: Tokens) -> Self {
        Self::new_with_mode(width, height, scale, tokens, false)
    }

    pub fn new_with_mode(
        width: f32,
        height: f32,
        scale: f32,
        tokens: Tokens,
        audio_mode: bool,
    ) -> Self {
        let scale = scale.max(0.25);
        let width_dp = width / scale;
        let height_dp = height / scale;
        let title_height = tokens.title_bar_height;
        let (left, top, hud_width, hud_height) = if audio_mode {
            // macOS QuickTime compact audio strip: controls dock edge-to-edge
            // directly underneath the title bar with no empty video canvas.
            let h = (height_dp - title_height).max(tokens.hud_height);
            (0.0, title_height, width_dp.max(200.0), h)
        } else {
            let side_margin = if width_dp < 280.0 {
                8.0
            } else {
                tokens.hud_side_margin
            };
            let hud_width = tokens
                .hud_width(width_dp)
                .min((width_dp - 2.0 * side_margin).max(180.0));
            // Compact macOS PiP capsule height on tiny floating video windows
            // so the controls look refined and leave maximum video visible.
            let hud_height = if width_dp < 280.0 || height_dp < 175.0 {
                64.0
            } else {
                tokens.hud_height
            };
            let left = (width_dp - hud_width) / 2.0;
            let bottom_margin = if height_dp < 175.0 {
                8.0
            } else {
                tokens.hud_bottom_margin
            };
            let top = (height_dp - bottom_margin - hud_height).max(title_height + 6.0);
            (left, top, hud_width, hud_height)
        };
        let ultra_compact_pip = !audio_mode && hud_width < 260.0;
        let pad_x = if audio_mode {
            18.0
        } else if ultra_compact_pip {
            12.0
        } else {
            (hud_width * 0.044).clamp(14.0, 22.0)
        };
        // Responsive macOS QuickTime / PiP HUD tiers so icons NEVER collide or
        // crowd against each other even at the 220x140dp PiP minimum:
        //  - Full (>= 360dp): speaker + volume slider + back/play/fwd + PiP/share/more
        //  - Compact (285..360dp): speaker + back/play/fwd + PiP/more (hides volume slider & share)
        //  - Ultra-compact (< 285dp): speaker + play/pause + PiP/more with generous >=8dp pill gaps
        let show_volume_slider = audio_mode || hud_width >= 360.0;
        let show_skip_buttons = audio_mode || hud_width >= 285.0;
        let show_share = audio_mode || hud_width >= 360.0;
        let show_times = audio_mode || hud_width >= 245.0;

        let volume_width = tokens.volume_slider_width.min((hud_width * 0.175).max(48.0));
        // QuickTime Player macOS two-row layout:
        // balanced top transport row (34%) and bottom timeline row (71–72%).
        let top_row_center = top + hud_height * if ultra_compact_pip { 0.36 } else { 0.34 };
        let timeline_center = top
            + hud_height
                * if audio_mode {
                    0.72
                } else if ultra_compact_pip {
                    0.74
                } else {
                    0.71
                };
        let hud_center_x = left + hud_width * 0.5;
        let transport_gap = (hud_width * 0.084).clamp(30.0, 42.0);
        let action_pill = if ultra_compact_pip { 26.0 } else { 28.0 };
        let action_gap = if audio_mode {
            (hud_width * 0.072).clamp(34.0, 38.0)
        } else if ultra_compact_pip {
            // 26dp pills + 34dp center spacing = crisp 8dp Apple HIG gap between PiP & More.
            34.0
        } else if !show_share {
            (hud_width * 0.11).clamp(35.0, 38.0)
        } else {
            (hud_width * 0.078).clamp(34.0, 38.0)
        };
        // Align the rightmost button's pill right edge symmetrically with `pad_x`.
        let more_center_x = left + hud_width - pad_x - action_pill * 0.5;
        let time_slot = if show_times {
            (hud_width * 0.088).clamp(36.0, 44.0)
        } else {
            0.0
        };
        let time_gap = if show_times { 8.0 } else { 0.0 };
        let scrubber_inset = pad_x + time_slot + time_gap;
        let scrubber_width = (hud_width - 2.0 * scrubber_inset).max(40.0);

        let rect_dp = |x: f32, y: f32, w: f32, h: f32| Rect {
            x: x * scale,
            y: y * scale,
            width: w * scale,
            height: h * scale,
        };
        let centered_dp = |cx: f32, cy: f32, w: f32, h: f32| {
            rect_dp(cx - w * 0.5, cy - h * 0.5, w, h)
        };
        let hidden = Rect {
            x: -1000.0,
            y: -1000.0,
            width: 0.0,
            height: 0.0,
        };
        let traffic_lights = std::array::from_fn(|index| {
            let cx = tokens.tl_left + tokens.tl_diameter * 0.5 + index as f32 * tokens.tl_spacing;
            centered_dp(cx, title_height * 0.5, 18.0, 18.0)
        });
        let picture_in_picture = if audio_mode {
            hidden
        } else if show_share {
            centered_dp(
                more_center_x - 2.0 * action_gap,
                top_row_center,
                action_pill,
                action_pill,
            )
        } else {
            centered_dp(
                more_center_x - action_gap,
                top_row_center,
                action_pill,
                action_pill,
            )
        };
        let share = if show_share {
            centered_dp(
                more_center_x - action_gap,
                top_row_center,
                action_pill,
                action_pill,
            )
        } else {
            hidden
        };
        let volume_icon = if ultra_compact_pip {
            centered_dp(
                left + pad_x + action_pill * 0.5,
                top_row_center,
                action_pill,
                action_pill,
            )
        } else {
            rect_dp(left + pad_x - 2.0, top_row_center - 11.0, 22.0, 22.0)
        };
        let volume = if show_volume_slider {
            rect_dp(
                left + pad_x + 25.0,
                top_row_center - 12.0,
                volume_width,
                24.0,
            )
        } else {
            hidden
        };
        let back = if show_skip_buttons {
            centered_dp(hud_center_x - transport_gap, top_row_center, 32.0, 28.0)
        } else {
            hidden
        };
        let play_pause = if ultra_compact_pip {
            centered_dp(hud_center_x, top_row_center, 28.0, 26.0)
        } else {
            centered_dp(hud_center_x, top_row_center, 32.0, 28.0)
        };
        let forward = if show_skip_buttons {
            centered_dp(hud_center_x + transport_gap, top_row_center, 32.0, 28.0)
        } else {
            hidden
        };
        let left_time = if show_times {
            rect_dp(left + pad_x, timeline_center - 9.0, time_slot, 18.0)
        } else {
            hidden
        };
        let right_time = if show_times {
            rect_dp(
                left + hud_width - pad_x - time_slot,
                timeline_center - 9.0,
                time_slot,
                18.0,
            )
        } else {
            hidden
        };
        Self {
            audio_mode,
            title: Rect {
                x: 0.0,
                y: 0.0,
                width,
                height: title_height * scale,
            },
            traffic_lights,
            hud: rect_dp(left, top, hud_width, hud_height),
            volume_icon,
            volume,
            back,
            play_pause,
            forward,
            picture_in_picture,
            share,
            more: centered_dp(more_center_x, top_row_center, action_pill, action_pill),
            scrubber: rect_dp(
                left + scrubber_inset,
                timeline_center - 10.0,
                scrubber_width,
                20.0,
            ),
            left_time,
            right_time,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    TogglePlayback,
    SkipBack,
    SkipForward,
    ToggleSettings,
    TogglePlaylist,
    ToggleFullscreen,
    TogglePip,
    OpenFile,
    OpenLocation,
    Close,
    ToggleHud,
    ToggleMute,
    ToggleTimeMode,
    ToggleLoop,
    Restart,
    VolumeUp,
    VolumeDown,
    SeekBack,
    SeekForward,
    FitScreen,
    FillScreen,
    ActualSize,
    Escape,
}

pub fn shortcut_action(key: &str, ctrl: bool, shift: bool, alt: bool) -> Option<Action> {
    let key = key.to_ascii_lowercase();
    Some(match (key.as_str(), ctrl, shift, alt) {
        ("space" | "k", false, false, false) => Action::TogglePlayback,
        ("o", true, false, false) => Action::OpenFile,
        ("l", true, false, false) => Action::OpenLocation,
        ("l", false, false, false) => Action::ToggleLoop,
        ("w", true, false, false) => Action::Close,
        (",", true, false, false) => Action::ToggleSettings,
        ("f", false, false, false)
        | ("enter", false, false, true)
        | ("f", true, true, false)
        | ("f", true, false, false) => Action::ToggleFullscreen,
        ("h", false, false, false) => Action::ToggleHud,
        ("m", false, false, false) => Action::ToggleMute,
        ("p", false, false, false) | ("p", true, false, false) => Action::TogglePip,
        ("left", true, false, false) => Action::SkipBack,
        ("right", true, false, false) => Action::SkipForward,
        ("left", false, true, false) | ("left", false, false, false) => Action::SeekBack,
        ("right", false, true, false) | ("right", false, false, false) => Action::SeekForward,
        ("up", false, false, false) => Action::VolumeUp,
        ("down", false, false, false) => Action::VolumeDown,
        ("escape", false, false, false) => Action::Escape,
        ("1", true, false, false) => Action::ActualSize,
        ("2", true, false, false) => Action::FitScreen,
        ("3", true, false, false) => Action::FillScreen,
        _ => return None,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    Backward,
    Forward,
}

pub struct ScanHold {
    started: Instant,
    active: bool,
    direction: Direction,
}
impl ScanHold {
    pub fn begin(direction: Direction) -> Self {
        Self {
            started: Instant::now(),
            active: false,
            direction,
        }
    }
    pub fn speed(&mut self, now: Instant) -> Option<f64> {
        self.active = now.duration_since(self.started) >= SCAN_DELAY;
        scan_speed(now.duration_since(self.started))
    }
    pub fn direction(&self) -> Direction {
        self.direction
    }
    pub fn is_scanning(&self) -> bool {
        self.active
    }
    pub fn elapsed(&self, now: Instant) -> Duration {
        now.duration_since(self.started)
    }
}

pub struct HudVisibility {
    pub visible: bool,
    pub last_activity: Instant,
    pub forced: bool,
}
impl Default for HudVisibility {
    fn default() -> Self {
        Self {
            visible: true,
            last_activity: Instant::now(),
            forced: false,
        }
    }
}
impl HudVisibility {
    pub fn activity(&mut self, now: Instant) {
        self.visible = true;
        self.last_activity = now;
    }
    pub fn hide_now(&mut self) {
        if !self.forced {
            self.visible = false;
        }
    }
    pub fn toggle(&mut self, now: Instant) {
        self.forced = !self.forced;
        self.activity(now);
    }
    pub fn update(
        &mut self,
        now: Instant,
        playback: &Playback,
        mouse_over_hud: bool,
        menu_open: bool,
        audio_only: bool,
        delay: Duration,
    ) -> bool {
        if *playback != Playback::Playing
            || mouse_over_hud
            || menu_open
            || audio_only
            || self.forced
        {
            self.visible = true;
        } else if now.duration_since(self.last_activity) >= delay {
            self.visible = false;
        }
        self.visible
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum PopupRowKind {
    Action {
        id: u32,
        label: String,
        detail: String,
        checked: bool,
        enabled: bool,
        has_submenu: bool,
        is_back: bool,
    },
    Separator,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PopupMenu {
    pub anchor_x_dp: f32,
    pub anchor_y_dp: f32,
    pub width_dp: f32,
    pub rows: Vec<PopupRowKind>,
    pub hovered_row: Option<usize>,
    pub scroll_offset_dp: f32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PopupLayout {
    pub bounds: Rect,
    pub row_rects: Vec<Rect>,
    pub content_height: f32,
    pub max_scroll_dp: f32,
}

impl PopupMenu {
    pub fn content_height_dp(&self) -> f32 {
        let pad_v = 5.0_f32;
        let row_h = 24.0_f32;
        let sep_h = 8.0_f32;
        let mut total_h = pad_v * 2.0;
        for row in &self.rows {
            total_h += match row {
                PopupRowKind::Action { .. } => row_h,
                PopupRowKind::Separator => sep_h,
            };
        }
        total_h
    }

    /// Layout for a standalone floating popup window where the entire client
    /// rectangle is the macOS popover panel.
    pub fn layout_standalone(&self, width: f32, height: f32, scale: f32) -> PopupLayout {
        let scale = scale.max(0.25);
        let win_w_dp = width / scale;
        let pad_v = 5.0_f32;
        let pad_h = 5.0_f32;
        let row_h = 24.0_f32;
        let sep_h = 8.0_f32;
        let mut row_rects = Vec::with_capacity(self.rows.len());
        let mut cursor_y = pad_v;
        for row in &self.rows {
            let h = match row {
                PopupRowKind::Action { .. } => row_h,
                PopupRowKind::Separator => sep_h,
            };
            row_rects.push(Rect {
                x: pad_h * scale,
                y: cursor_y * scale,
                width: (win_w_dp - pad_h * 2.0).max(40.0) * scale,
                height: h * scale,
            });
            cursor_y += h;
        }
        PopupLayout {
            bounds: Rect {
                x: 0.0,
                y: 0.0,
                width,
                height,
            },
            row_rects,
            content_height: self.content_height_dp() * scale,
            max_scroll_dp: 0.0,
        }
    }

    pub fn layout(&self, window_w: f32, window_h: f32, scale: f32, title_bar_dp: f32) -> PopupLayout {
        let scale = scale.max(0.25);
        let win_w_dp = window_w / scale;
        let win_h_dp = window_h / scale;
        let pad_v = 5.0_f32;
        let pad_h = 5.0_f32;
        let row_h = 24.0_f32;
        let sep_h = 8.0_f32;
        let width_dp = self.width_dp.min((win_w_dp - 16.0).max(160.0));

        let mut total_h = pad_v * 2.0;
        for row in &self.rows {
            total_h += match row {
                PopupRowKind::Action { .. } => row_h,
                PopupRowKind::Separator => sep_h,
            };
        }
        let margin = 8.0_f32;
        let min_y = title_bar_dp + 6.0;
        // Clamp visible panel height cleanly to the available video viewport on
        // compact/PiP windows and enable smooth vertical scrolling instead of
        // clipping unreachable items off-screen.
        let max_avail_h = (win_h_dp - min_y - margin).max(56.0);
        let visible_h = total_h.min(max_avail_h);
        let max_scroll_dp = (total_h - visible_h).max(0.0);
        let scroll_dp = self.scroll_offset_dp.clamp(0.0, max_scroll_dp);
        let scrollbar_reserve = if max_scroll_dp > 0.5 { 6.0 } else { 0.0 };

        let x_dp = (self.anchor_x_dp - width_dp * 0.5)
            .clamp(margin, (win_w_dp - width_dp - margin).max(margin));
        let y_dp = (self.anchor_y_dp - visible_h)
            .clamp(min_y, (win_h_dp - visible_h - margin).max(min_y));

        let mut row_rects = Vec::with_capacity(self.rows.len());
        let mut cursor_y = y_dp + pad_v - scroll_dp;
        for row in &self.rows {
            let h = match row {
                PopupRowKind::Action { .. } => row_h,
                PopupRowKind::Separator => sep_h,
            };
            row_rects.push(Rect {
                x: (x_dp + pad_h) * scale,
                y: cursor_y * scale,
                width: (width_dp - pad_h * 2.0 - scrollbar_reserve).max(40.0) * scale,
                height: h * scale,
            });
            cursor_y += h;
        }
        PopupLayout {
            bounds: Rect {
                x: x_dp * scale,
                y: y_dp * scale,
                width: width_dp * scale,
                height: visible_h * scale,
            },
            row_rects,
            content_height: total_h * scale,
            max_scroll_dp,
        }
    }

    pub fn hit_row(&self, layout: &PopupLayout, x: f32, y: f32) -> Option<usize> {
        if !layout.bounds.contains(x, y) {
            return None;
        }
        layout.row_rects.iter().enumerate().find_map(|(idx, rect)| {
            if rect.contains(x, y) {
                match self.rows.get(idx) {
                    Some(PopupRowKind::Action { enabled: true, .. }) => Some(idx),
                    _ => None,
                }
            } else {
                None
            }
        })
    }
}

pub const BTN_VOLUME_ICON: usize = 0;
pub const BTN_BACK: usize = 1;
pub const BTN_PLAY_PAUSE: usize = 2;
pub const BTN_FORWARD: usize = 3;
pub const BTN_PIP: usize = 4;
pub const BTN_SHARE: usize = 5;
pub const BTN_MORE: usize = 6;

pub const TITLE_MARQUEE_PAUSE_SECS: f32 = 1.8;
pub const TITLE_MARQUEE_SPEED_DP: f32 = 30.0;
pub const TITLE_MARQUEE_GAP_DP: f32 = 48.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MarqueeState {
    Inactive,
    Holding,
    Scrolling,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct UiMotion {
    pub hud_t: f32,
    pub hud_opacity: f32,
    pub hud_offset_y: f32,
    pub chrome_t: f32,
    pub chrome_opacity: f32,
    pub chrome_offset_y: f32,
    pub traffic_hover: f32,
    pub scrubber_hover: f32,
    pub volume_hover: f32,
    pub button_hover: [f32; 7],
    pub button_press: [f32; 7],
    pub pip_active: f32,
    pub display_volume: f32,
    pub menu_t: f32,
    pub menu_opacity: f32,
    pub menu_offset_y: f32,
    pub menu_slide_t: f32,
    pub menu_slide_dir: f32,
    pub menu_slide_offset_x: f32,
    pub menu_content_opacity: f32,
    pub menu_height_dp: f32,
    pub last_menu_seq: u32,
    pub title_marquee_offset_dp: f32,
    pub title_marquee_elapsed: f32,
}

impl Default for UiMotion {
    fn default() -> Self {
        Self {
            hud_t: 1.0,
            hud_opacity: 1.0,
            hud_offset_y: 0.0,
            chrome_t: 1.0,
            chrome_opacity: 1.0,
            chrome_offset_y: 0.0,
            traffic_hover: 0.0,
            scrubber_hover: 0.0,
            volume_hover: 0.0,
            button_hover: [0.0; 7],
            button_press: [0.0; 7],
            pip_active: 0.0,
            display_volume: 0.8,
            menu_t: 0.0,
            menu_opacity: 0.0,
            menu_offset_y: 0.0,
            menu_slide_t: 1.0,
            menu_slide_dir: 0.0,
            menu_slide_offset_x: 0.0,
            menu_content_opacity: 1.0,
            menu_height_dp: 0.0,
            last_menu_seq: 0,
            title_marquee_offset_dp: 0.0,
            title_marquee_elapsed: 0.0,
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct MotionTargets {
    pub hud_visible: bool,
    pub chrome_visible: bool,
    pub traffic_hovered: bool,
    pub scrubber_active: bool,
    pub volume_active: bool,
    pub hovered_button: Option<usize>,
    pub pressed_button: Option<usize>,
    pub pip_active: bool,
    pub menu_open: bool,
    pub menu_nav_seq: u32,
    pub menu_nav_dir: f32,
    pub menu_target_height_dp: Option<f32>,
    pub target_volume: f32,
    pub instant_volume: bool,
    pub reduce_motion: bool,
}

impl UiMotion {
    /// Advances all Apple-style CoreAnimation easings and spring transitions.
    /// Returns `true` while any animation is still in flight.
    pub fn step(&mut self, dt_secs: f32, tokens: Tokens, targets: MotionTargets) -> bool {
        let dt = dt_secs.clamp(0.0, 0.05);
        let mut active = false;

        let enter_dur = if targets.reduce_motion {
            tokens.reduced_motion
        } else {
            tokens.hud_enter
        }
        .max(0.02);
        let exit_dur = if targets.reduce_motion {
            tokens.reduced_motion
        } else {
            tokens.hud_exit
        }
        .max(0.02);

        // HUD capsule show/hide with Apple ease-out cubic & subtle floating lift.
        let hud_target = if targets.hud_visible { 1.0 } else { 0.0 };
        if (self.hud_t - hud_target).abs() > 0.001 {
            let delta = if targets.hud_visible {
                dt / enter_dur
            } else {
                -dt / exit_dur
            };
            self.hud_t = (self.hud_t + delta).clamp(0.0, 1.0);
            if (self.hud_t - hud_target).abs() <= 0.001 {
                self.hud_t = hud_target;
            } else {
                active = true;
            }
        }
        let hud_eased = ease_out_cubic(self.hud_t);
        self.hud_opacity = hud_eased;
        self.hud_offset_y = if targets.reduce_motion {
            0.0
        } else {
            (1.0 - hud_eased) * 6.0
        };

        // Title bar show/hide with gentle slide.
        let chrome_target = if targets.chrome_visible { 1.0 } else { 0.0 };
        if (self.chrome_t - chrome_target).abs() > 0.001 {
            let delta = if targets.chrome_visible {
                dt / enter_dur
            } else {
                -dt / exit_dur
            };
            self.chrome_t = (self.chrome_t + delta).clamp(0.0, 1.0);
            if (self.chrome_t - chrome_target).abs() <= 0.001 {
                self.chrome_t = chrome_target;
            } else {
                active = true;
            }
        }
        let chrome_eased = ease_out_cubic(self.chrome_t);
        self.chrome_opacity = chrome_eased;
        self.chrome_offset_y = if targets.reduce_motion {
            0.0
        } else {
            -(1.0 - chrome_eased) * 4.0
        };

        let hover_speed = if targets.reduce_motion { 40.0 } else { 18.0 };
        let press_speed = if targets.reduce_motion { 45.0 } else { 28.0 };

        active |= approach_exp(
            &mut self.traffic_hover,
            if targets.traffic_hovered { 1.0 } else { 0.0 },
            hover_speed,
            dt,
        );
        active |= approach_exp(
            &mut self.scrubber_hover,
            if targets.scrubber_active { 1.0 } else { 0.0 },
            hover_speed,
            dt,
        );
        active |= approach_exp(
            &mut self.volume_hover,
            if targets.volume_active { 1.0 } else { 0.0 },
            hover_speed,
            dt,
        );
        active |= approach_exp(
            &mut self.pip_active,
            if targets.pip_active { 1.0 } else { 0.0 },
            14.0,
            dt,
        );

        for i in 0..7 {
            let h_target = if targets.hovered_button == Some(i) {
                1.0
            } else {
                0.0
            };
            let p_target = if targets.pressed_button == Some(i) {
                1.0
            } else {
                0.0
            };
            active |= approach_exp(
                &mut self.button_hover[i],
                h_target,
                if h_target > 0.5 { hover_speed } else { hover_speed * 0.72 },
                dt,
            );
            active |= approach_exp(&mut self.button_press[i], p_target, press_speed, dt);
        }

        if targets.instant_volume || targets.reduce_motion {
            self.display_volume = targets.target_volume;
        } else {
            active |= approach_exp(&mut self.display_volume, targets.target_volume, 22.0, dt);
        }

        // Apple popover menu smooth pop-in (140ms) / fade-out (120ms).
        let menu_target = if targets.menu_open { 1.0 } else { 0.0 };
        let menu_dur = if targets.reduce_motion { 0.06 } else { 0.14 };
        if (self.menu_t - menu_target).abs() > 0.001 {
            let delta = if targets.menu_open {
                dt / menu_dur
            } else {
                -dt / (menu_dur * 0.85)
            };
            self.menu_t = (self.menu_t + delta).clamp(0.0, 1.0);
            if (self.menu_t - menu_target).abs() <= 0.001 {
                self.menu_t = menu_target;
            } else {
                active = true;
            }
        }
        let menu_eased = ease_out_cubic(self.menu_t);
        self.menu_opacity = menu_eased;
        self.menu_offset_y = if targets.reduce_motion {
            0.0
        } else {
            (1.0 - menu_eased) * 6.0
        };

        // Apple-style horizontal push/pop slide & height morph on submenu navigation.
        if targets.menu_nav_seq != self.last_menu_seq {
            self.last_menu_seq = targets.menu_nav_seq;
            self.menu_slide_t = 0.0;
            self.menu_slide_dir = targets.menu_nav_dir;
            active = true;
        }
        let slide_dur = if targets.reduce_motion { 0.06 } else { 0.20 };
        if self.menu_slide_t < 1.0 {
            self.menu_slide_t = (self.menu_slide_t + dt / slide_dur).min(1.0);
            if self.menu_slide_t < 1.0 {
                active = true;
            }
        }
        let slide_eased = ease_out_cubic(self.menu_slide_t);
        self.menu_slide_offset_x = if targets.reduce_motion {
            0.0
        } else {
            self.menu_slide_dir * (1.0 - slide_eased) * 26.0
        };
        self.menu_content_opacity = if targets.reduce_motion {
            1.0
        } else {
            (slide_eased * 1.18).clamp(0.0, 1.0)
        };
        if let Some(target_h) = targets.menu_target_height_dp {
            if self.menu_height_dp <= 1.0 || targets.reduce_motion {
                self.menu_height_dp = target_h;
            } else {
                active |= approach_exp(&mut self.menu_height_dp, target_h, 24.0, dt);
            }
        } else if !targets.menu_open && self.menu_opacity <= 0.001 {
            self.menu_height_dp = 0.0;
        }

        active
    }

    /// Resets menu open motion cleanly to `t = 0` so both in-window video menus
    /// and floating audio-mode popovers always start from 0% opacity and full
    /// glide distance with zero first-frame jump.
    pub fn reset_menu_open(&mut self, reduce_motion: bool) {
        self.menu_t = if reduce_motion { 1.0 } else { 0.0 };
        self.menu_opacity = if reduce_motion { 1.0 } else { 0.0 };
        self.menu_offset_y = if reduce_motion { 0.0 } else { 6.0 };
        self.menu_slide_t = 1.0;
        self.menu_slide_dir = 0.0;
        self.menu_slide_offset_x = 0.0;
        self.menu_content_opacity = 1.0;
        self.menu_height_dp = 0.0;
    }

    /// Primes a submenu horizontal push/pop slide immediately on click so the
    /// very first frame rendered for the target page starts cleanly at the
    /// slide origin (preventing a 1-frame flash & backward teleport).
    pub fn start_menu_slide(&mut self, nav_seq: u32, dir: f32, reduce_motion: bool) {
        self.last_menu_seq = nav_seq;
        self.menu_slide_t = if reduce_motion { 1.0 } else { 0.0 };
        self.menu_slide_dir = dir;
        self.menu_slide_offset_x = if reduce_motion { 0.0 } else { dir * 26.0 };
        self.menu_content_opacity = if reduce_motion { 1.0 } else { 0.0 };
    }

    pub fn reset_title_marquee(&mut self) {
        self.title_marquee_offset_dp = 0.0;
        self.title_marquee_elapsed = 0.0;
    }

    pub fn step_title_marquee(
        &mut self,
        dt_secs: f32,
        cycle_dp: Option<f32>,
        chrome_visible: bool,
        reduce_motion: bool,
    ) -> (MarqueeState, bool) {
        let dt = dt_secs.clamp(0.0, 0.1);
        let Some(cycle_dp) = cycle_dp.filter(|_| chrome_visible && !reduce_motion) else {
            let changed = self.title_marquee_offset_dp.abs() > 0.001;
            self.reset_title_marquee();
            return (MarqueeState::Inactive, changed);
        };
        let cycle_dp = cycle_dp.max(1.0);
        let scroll_dur = cycle_dp / TITLE_MARQUEE_SPEED_DP;
        let total_cycle = TITLE_MARQUEE_PAUSE_SECS + scroll_dur;
        self.title_marquee_elapsed += dt;
        if self.title_marquee_elapsed >= total_cycle {
            self.title_marquee_elapsed %= total_cycle;
        }
        let prev = self.title_marquee_offset_dp;
        if self.title_marquee_elapsed <= TITLE_MARQUEE_PAUSE_SECS {
            self.title_marquee_offset_dp = 0.0;
            (
                MarqueeState::Holding,
                (self.title_marquee_offset_dp - prev).abs() > 0.001,
            )
        } else {
            self.title_marquee_offset_dp =
                (self.title_marquee_elapsed - TITLE_MARQUEE_PAUSE_SECS) * TITLE_MARQUEE_SPEED_DP;
            (
                MarqueeState::Scrolling,
                (self.title_marquee_offset_dp - prev).abs() > 0.001,
            )
        }
    }

    pub fn hovered_button(layout: HudLayout, x: f32, y: f32) -> Option<usize> {
        let controls = [
            layout.volume_icon,
            layout.back,
            layout.play_pause,
            layout.forward,
            layout.picture_in_picture,
            layout.share,
            layout.more,
        ];
        controls.iter().position(|r| r.contains(x, y))
    }
}

fn ease_out_cubic(t: f32) -> f32 {
    let inv = 1.0 - t.clamp(0.0, 1.0);
    1.0 - inv * inv * inv
}

fn approach_exp(value: &mut f32, target: f32, speed: f32, dt: f32) -> bool {
    if (*value - target).abs() <= 0.002 {
        *value = target;
        return false;
    }
    let factor = 1.0 - (-speed * dt).exp();
    *value += (target - *value) * factor;
    if (*value - target).abs() <= 0.002 {
        *value = target;
        false
    } else {
        true
    }
}

pub fn native_video_size(dimensions: Dimensions, max_width: f32, max_height: f32) -> (f32, f32) {
    let (width, height) = dimensions.fitted(max_width as f64, max_height as f64);
    (width as f32, height as f32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hud_is_centered_and_uses_specified_geometry() {
        let layout = HudLayout::new(640.0, 360.0, 1.0, Tokens::default());
        assert_eq!(layout.title.height, 28.0);
        assert_eq!(layout.hud.height, 76.0);
        assert!((layout.hud.width - 480.0).abs() < 0.01);
        assert!((layout.hud.x - 80.0).abs() < 0.01);
        assert_eq!(layout.hud.y, 260.0);
        assert!(layout.traffic_lights[0].contains(18.0, 14.0));
        assert!(layout.traffic_lights[1].contains(38.0, 14.0));
        assert!(layout.traffic_lights[2].contains(58.0, 14.0));
        // Volume sits cleanly to the right of the speaker icon with no overlap.
        assert!(layout.volume.x > layout.volume_icon.x + layout.volume_icon.width);
        assert!(layout.volume.x + layout.volume.width < layout.back.x);
        // Transport controls are symmetrically centered in the HUD.
        let hud_cx = layout.hud.x + layout.hud.width * 0.5;
        let play_cx = layout.play_pause.x + layout.play_pause.width * 0.5;
        let back_cx = layout.back.x + layout.back.width * 0.5;
        let fwd_cx = layout.forward.x + layout.forward.width * 0.5;
        assert!((play_cx - hud_cx).abs() < 0.01);
        assert!(((play_cx - back_cx) - (fwd_cx - play_cx)).abs() < 0.01);
        // Right action icons are evenly spaced without overlapping forward.
        let pip_cx = layout.picture_in_picture.x + layout.picture_in_picture.width * 0.5;
        let share_cx = layout.share.x + layout.share.width * 0.5;
        let more_cx = layout.more.x + layout.more.width * 0.5;
        assert!(layout.picture_in_picture.x > layout.forward.x + layout.forward.width);
        assert!(((share_cx - pip_cx) - (more_cx - share_cx)).abs() < 0.01);
        // Timeline row is vertically aligned and symmetrically centered.
        let scrubber_cy = layout.scrubber.y + layout.scrubber.height * 0.5;
        let left_time_cy = layout.left_time.y + layout.left_time.height * 0.5;
        let right_time_cy = layout.right_time.y + layout.right_time.height * 0.5;
        assert!((left_time_cy - scrubber_cy).abs() < 0.01);
        assert!((right_time_cy - scrubber_cy).abs() < 0.01);
        let scrubber_cx = layout.scrubber.x + layout.scrubber.width * 0.5;
        assert!((scrubber_cx - hud_cx).abs() < 0.01);
        assert!(layout.scrubber.y > layout.play_pause.y);
        assert!(layout.scrubber.x > layout.left_time.x + layout.left_time.width);
        assert!(layout.right_time.x > layout.scrubber.x + layout.scrubber.width);
        // Minimum window width also avoids control overlaps.
        let compact = HudLayout::new(360.0, 240.0, 1.0, Tokens::default());
        assert!(compact.volume.x + compact.volume.width < compact.back.x);
        assert!(compact.forward.x + compact.forward.width < compact.picture_in_picture.x);
    }

    #[test]
    fn reference_layout_scales_from_dp_to_physical_pixels() {
        let normal = HudLayout::new(640.0, 360.0, 1.0, Tokens::default());
        let high_dpi = HudLayout::new(1280.0, 720.0, 2.0, Tokens::default());
        assert_eq!(high_dpi.hud.x, normal.hud.x * 2.0);
        assert_eq!(high_dpi.hud.y, normal.hud.y * 2.0);
        assert_eq!(high_dpi.hud.width, normal.hud.width * 2.0);
        assert_eq!(high_dpi.play_pause.x, normal.play_pause.x * 2.0);
        assert_eq!(high_dpi.volume.width, normal.volume.width * 2.0);
        assert_eq!(high_dpi.scrubber.y, normal.scrubber.y * 2.0);
        assert_eq!(high_dpi.scrubber.width, normal.scrubber.width * 2.0);
        assert_eq!(high_dpi.right_time.y, normal.right_time.y * 2.0);
    }

    #[test]
    fn hud_is_hidden_only_after_playback_idle_timeout() {
        let now = Instant::now();
        let mut hud = HudVisibility::default();
        hud.activity(now);
        assert!(hud.update(
            now + Duration::from_secs(4),
            &Playback::Paused,
            false,
            false,
            false,
            Duration::from_secs(3)
        ));
        assert!(!hud.update(
            now + Duration::from_secs(4),
            &Playback::Playing,
            false,
            false,
            false,
            Duration::from_secs(3)
        ));
        assert!(hud.update(
            now + Duration::from_secs(5),
            &Playback::Playing,
            true,
            false,
            false,
            Duration::from_secs(3)
        ));
    }

    #[test]
    fn documented_keyboard_commands_are_mapped() {
        assert_eq!(
            shortcut_action("o", true, false, false),
            Some(Action::OpenFile)
        );
        assert_eq!(
            shortcut_action("space", false, false, false),
            Some(Action::TogglePlayback)
        );
        assert_eq!(
            shortcut_action("right", true, false, false),
            Some(Action::SkipForward)
        );
        assert_eq!(
            shortcut_action("l", false, false, false),
            Some(Action::ToggleLoop)
        );
        assert_eq!(
            shortcut_action("l", true, false, false),
            Some(Action::OpenLocation)
        );
        assert_eq!(shortcut_action("z", false, false, false), None);
    }

    #[test]
    fn window_drag_requires_four_pixels_of_motion() {
        assert!(!drag_threshold_crossed((20.0, 40.0), (22.0, 41.0), 4.0));
        assert!(drag_threshold_crossed((20.0, 40.0), (24.0, 40.0), 4.0));
        assert!(drag_threshold_crossed((20.0, 40.0), (20.0, 44.0), 4.0));
    }

    #[test]
    fn apple_motion_eases_hud_fade_and_respects_reduced_motion() {
        let tokens = Tokens::default();
        let mut motion = UiMotion::default();
        let hide = MotionTargets {
            hud_visible: false,
            chrome_visible: false,
            traffic_hovered: false,
            scrubber_active: false,
            volume_active: false,
            hovered_button: None,
            pressed_button: None,
            pip_active: false,
            menu_open: false,
            menu_nav_seq: 0,
            menu_nav_dir: 0.0,
            menu_target_height_dp: None,
            target_volume: 0.8,
            instant_volume: true,
            reduce_motion: false,
        };
        assert!(motion.step(0.05, tokens, hide));
        assert!(motion.hud_opacity > 0.0 && motion.hud_opacity < 1.0);
        assert!(motion.hud_offset_y > 0.0);

        for _ in 0..20 {
            motion.step(0.05, tokens, hide);
        }
        assert_eq!(motion.hud_opacity, 0.0);

        let show_reduced = MotionTargets {
            hud_visible: true,
            chrome_visible: true,
            reduce_motion: true,
            ..hide
        };
        motion.step(0.05, tokens, show_reduced);
        assert!(motion.hud_opacity > 0.5);
        assert_eq!(motion.hud_offset_y, 0.0);
    }

    #[test]
    fn audio_mode_layout_docks_under_title_bar_without_pip() {
        let tokens = Tokens::default();
        let layout = HudLayout::new_with_mode(
            AUDIO_WINDOW_WIDTH_DP,
            AUDIO_WINDOW_HEIGHT_DP,
            1.0,
            tokens,
            true,
        );
        assert!(layout.audio_mode);
        assert_eq!(layout.hud.x, 0.0);
        assert_eq!(layout.hud.y, tokens.title_bar_height);
        assert_eq!(layout.hud.width, AUDIO_WINDOW_WIDTH_DP);
        assert_eq!(
            layout.hud.height,
            AUDIO_WINDOW_HEIGHT_DP - tokens.title_bar_height
        );
        assert_eq!(layout.picture_in_picture.width, 0.0);
        assert!(!layout.picture_in_picture.contains(400.0, 50.0));
    }

    #[test]
    fn compact_pip_hud_never_overlaps_icons() {
        let tokens = Tokens::default();
        // Ultra-compact 220x140dp PiP: hides volume slider, skip buttons, share, and timestamps,
        // and keeps a crisp >= 8dp macOS HIG gap between every pill & capsule edge.
        let tiny = HudLayout::new(220.0, 140.0, 1.0, tokens);
        assert_eq!(tiny.volume.width, 0.0);
        assert_eq!(tiny.back.width, 0.0);
        assert_eq!(tiny.forward.width, 0.0);
        assert_eq!(tiny.share.width, 0.0);
        assert!(tiny.volume_icon.x + tiny.volume_icon.width + 12.0 <= tiny.play_pause.x);
        assert!(tiny.play_pause.x + tiny.play_pause.width + 12.0 <= tiny.picture_in_picture.x);
        assert!(tiny.picture_in_picture.x + tiny.picture_in_picture.width + 8.0 <= tiny.more.x);
        assert!(tiny.more.x + tiny.more.width + 10.0 <= tiny.hud.x + tiny.hud.width);

        // Medium compact 320x180dp PiP: keeps skip buttons, hides volume slider & share,
        // and preserves >= 7dp gap between PiP and More pills.
        let med = HudLayout::new(320.0, 180.0, 1.0, tokens);
        assert_eq!(med.volume.width, 0.0);
        assert_eq!(med.share.width, 0.0);
        assert!(med.back.width > 0.0);
        assert!(med.volume_icon.x + med.volume_icon.width < med.back.x);
        assert!(med.forward.x + med.forward.width + 12.0 <= med.picture_in_picture.x);
        assert!(med.picture_in_picture.x + med.picture_in_picture.width + 6.0 <= med.more.x);
    }

    #[test]
    fn menu_open_and_submenu_slide_start_at_zero_without_flash() {
        let tokens = Tokens::default();
        let mut motion = UiMotion::default();
        motion.reset_menu_open(false);
        assert_eq!(motion.menu_opacity, 0.0);
        assert_eq!(motion.menu_offset_y, 6.0);

        // One 120Hz tick (8.33ms) should ease gently from 0%, never jumping >25%.
        let open = MotionTargets {
            hud_visible: true,
            chrome_visible: true,
            traffic_hovered: false,
            scrubber_active: false,
            volume_active: false,
            hovered_button: None,
            pressed_button: None,
            pip_active: false,
            menu_open: true,
            menu_nav_seq: 0,
            menu_nav_dir: 0.0,
            menu_target_height_dp: Some(178.0),
            target_volume: 0.8,
            instant_volume: true,
            reduce_motion: false,
        };
        assert!(motion.step(1.0 / 120.0, tokens, open));
        assert!(motion.menu_opacity > 0.10 && motion.menu_opacity < 0.25);

        // Submenu push immediately primes Frame 0 at +26dp and 0% content opacity.
        motion.start_menu_slide(1, 1.0, false);
        assert_eq!(motion.menu_slide_t, 0.0);
        assert_eq!(motion.menu_slide_offset_x, 26.0);
        assert_eq!(motion.menu_content_opacity, 0.0);
        assert!(motion.step(
            1.0 / 120.0,
            tokens,
            MotionTargets {
                menu_nav_seq: 1,
                menu_nav_dir: 1.0,
                ..open
            }
        ));
        assert!(motion.menu_slide_offset_x > 0.0 && motion.menu_slide_offset_x < 26.0);
        assert!(motion.menu_content_opacity > 0.0 && motion.menu_content_opacity < 0.30);
    }

    #[test]
    fn tiny_pip_popover_menu_enables_scrolling_and_clips_hit_testing() {
        let rows: Vec<_> = (0..7)
            .map(|i| PopupRowKind::Action {
                id: 200 + i,
                label: format!("Item {i}"),
                detail: String::new(),
                checked: false,
                enabled: true,
                has_submenu: false,
                is_back: false,
            })
            .collect();
        let mut menu = PopupMenu {
            anchor_x_dp: 180.0,
            anchor_y_dp: 90.0,
            width_dp: 224.0,
            rows,
            hovered_row: None,
            scroll_offset_dp: 0.0,
        };
        // 220x140dp PiP window: available viewport below 28dp title bar is 98dp;
        // 7 items = 178dp -> must clamp panel height to 98dp with 80dp scrollable range.
        let top_layout = menu.layout(220.0, 140.0, 1.0, 28.0);
        assert!(top_layout.bounds.height <= 98.1);
        assert!(top_layout.max_scroll_dp > 70.0);
        // Row 6 (bottom item) is scrolled off-screen and must NOT be hit-testable at scroll=0.
        let r6 = top_layout.row_rects[6];
        assert!(menu
            .hit_row(&top_layout, r6.x + 10.0, r6.y + 10.0)
            .is_none());
        // Scrolling to bottom makes row 6 visible and clickable.
        menu.scroll_offset_dp = top_layout.max_scroll_dp;
        let bot_layout = menu.layout(220.0, 140.0, 1.0, 28.0);
        let r6_vis = bot_layout.row_rects[6];
        assert_eq!(
            menu.hit_row(&bot_layout, r6_vis.x + 10.0, r6_vis.y + 10.0),
            Some(6)
        );
    }

    #[test]
    fn title_marquee_pauses_scrolls_wraps_and_respects_reduce_motion() {
        let mut motion = UiMotion::default();
        // Initial pause holds at 0.0 dp for 1.8 seconds.
        let (state, changed) = motion.step_title_marquee(0.05, Some(120.0), true, false);
        assert_eq!(state, MarqueeState::Holding);
        assert!(!changed);
        assert_eq!(motion.title_marquee_offset_dp, 0.0);

        for _ in 0..17 {
            let (s, _) = motion.step_title_marquee(0.1, Some(120.0), true, false);
            assert_eq!(s, MarqueeState::Holding);
        }
        assert_eq!(motion.title_marquee_offset_dp, 0.0);

        // Next tick crosses 1.8s pause and starts scrolling at 30 dp/s.
        let (state, changed) = motion.step_title_marquee(0.1, Some(120.0), true, false);
        assert_eq!(state, MarqueeState::Scrolling);
        assert!(changed);
        assert!((motion.title_marquee_offset_dp - 1.5).abs() < 0.01);

        // Advance near end of 4.0s scroll duration, then wrap cleanly back to Holding.
        for _ in 0..39 {
            motion.step_title_marquee(0.1, Some(120.0), true, false);
        }
        assert!(motion.title_marquee_offset_dp > 100.0);
        let (state, changed) = motion.step_title_marquee(0.1, Some(120.0), true, false);
        assert_eq!(state, MarqueeState::Holding);
        assert!(changed);
        assert_eq!(motion.title_marquee_offset_dp, 0.0);

        // Scrolling again, then disabling chrome or enabling reduce_motion resets cleanly.
        for _ in 0..20 {
            motion.step_title_marquee(0.1, Some(120.0), true, false);
        }
        assert!(motion.title_marquee_offset_dp > 0.0);
        let (state, changed) = motion.step_title_marquee(0.05, Some(120.0), true, true);
        assert_eq!(state, MarqueeState::Inactive);
        assert!(changed);
        assert_eq!(motion.title_marquee_offset_dp, 0.0);

        motion.step_title_marquee(0.1, Some(120.0), true, false);
        let (state, _) = motion.step_title_marquee(0.05, Some(120.0), false, false);
        assert_eq!(state, MarqueeState::Inactive);
        assert_eq!(motion.title_marquee_offset_dp, 0.0);
    }
}
