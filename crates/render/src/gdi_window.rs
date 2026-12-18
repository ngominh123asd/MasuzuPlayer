//! Ultra-lean Win32 GDI + CPU SDF renderer for compact audio and idle windows.
//!
//! Avoids loading DXGI / D3D11 / WARP / Direct2D / DirectWrite (~16 worker threads
//! and ~3 MB of graphics DLL private working set) when rendering audio playback or
//! empty idle chrome, while reusing the exact layout geometry and primitive builders
//! from `player_window` for visual parity with macOS QuickTime.

use std::{ffi::c_void, ptr::null_mut, sync::Arc};

use anyhow::{anyhow, Context};
use masuzu_core::{settings::AppSettings, Playback, State};
use masuzu_ui::{
    controls::{HudLayout, PopupLayout, PopupMenu, PopupRowKind, UiMotion, TITLE_MARQUEE_GAP_DP},
    theme::Tokens,
};
use windows::{
    core::PCWSTR,
    Win32::{
        Foundation::{COLORREF, HANDLE, HWND, RECT, SIZE},
        Graphics::Gdi::{
            AddFontMemResourceEx, BitBlt, CreateCompatibleDC, CreateDIBSection, CreateFontW,
            DeleteDC, DeleteObject, ExtTextOutW, GdiFlush, GetDC, GetTextExtentPoint32W,
            IntersectClipRect, ReleaseDC, RemoveFontMemResourceEx, RestoreDC, SaveDC, SelectObject,
            SetBkMode, SetTextColor, ANTIALIASED_QUALITY, BITMAPINFO, BITMAPINFOHEADER, BI_RGB,
            CLIP_DEFAULT_PRECIS, DEFAULT_CHARSET, DEFAULT_PITCH, DIB_RGB_COLORS, ETO_CLIPPED,
            FF_DONTCARE, FW_NORMAL, HBITMAP, HDC, HFONT, HGDIOBJ, OUT_TT_PRECIS, SRCCOPY,
            TRANSPARENT,
        },
    },
};
use winit::window::Window;

use crate::player_window::{
    draw_controls, draw_popup_menu, title_band_dp, win32_hwnd, Vertex, INTER_FONT_DATA,
    MODE_ARC_RIGHT, MODE_GLASS, MODE_ISO_TRIANGLE, MODE_ROUND_RECT, MODE_SEGMENT, MODE_SHADOW,
    MODE_STROKE_RECT, TITLE_SIDE_INSET_DP,
};

struct FontSet {
    scale: f32,
    title: HFONT,
    empty: HFONT,
    time: HFONT,
    menu_label: HFONT,
    menu_detail: HFONT,
}

impl Drop for FontSet {
    fn drop(&mut self) {
        unsafe {
            for font in [
                self.title,
                self.empty,
                self.time,
                self.menu_label,
                self.menu_detail,
            ] {
                if !font.is_invalid() {
                    let _ = DeleteObject(HGDIOBJ(font.0));
                }
            }
        }
    }
}

struct DibBuffer {
    mem_dc: HDC,
    bitmap: HBITMAP,
    old_obj: HGDIOBJ,
    bits: *mut u8,
    width: u32,
    height: u32,
}

impl DibBuffer {
    fn new(width: u32, height: u32) -> anyhow::Result<Self> {
        let width = width.clamp(1, 8192);
        let height = height.clamp(1, 8192);
        let mem_dc = unsafe { CreateCompatibleDC(HDC(null_mut())) };
        if mem_dc.is_invalid() {
            return Err(anyhow!("CreateCompatibleDC failed"));
        }
        let mut bmi = BITMAPINFO::default();
        bmi.bmiHeader = BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width as i32,
            biHeight: -(height as i32), // Top-down BGRA32.
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        };
        let mut bits: *mut c_void = null_mut();
        let bitmap = unsafe { CreateDIBSection(mem_dc, &bmi, DIB_RGB_COLORS, &mut bits, None, 0) }
            .context("CreateDIBSection failed")?;
        if bits.is_null() {
            unsafe {
                let _ = DeleteObject(HGDIOBJ(bitmap.0));
                let _ = DeleteDC(mem_dc);
            }
            return Err(anyhow!("CreateDIBSection returned null bits"));
        }
        let old_obj = unsafe { SelectObject(mem_dc, HGDIOBJ(bitmap.0)) };
        Ok(Self {
            mem_dc,
            bitmap,
            old_obj,
            bits: bits.cast::<u8>(),
            width,
            height,
        })
    }

    fn pixels_u32_mut(&mut self) -> &mut [u32] {
        let count = self.width as usize * self.height as usize;
        unsafe { std::slice::from_raw_parts_mut(self.bits.cast::<u32>(), count) }
    }

    fn bytes_mut(&mut self) -> &mut [u8] {
        let count = self.width as usize * self.height as usize * 4;
        unsafe { std::slice::from_raw_parts_mut(self.bits, count) }
    }

    #[cfg(test)]
    fn bytes(&self) -> &[u8] {
        let count = self.width as usize * self.height as usize * 4;
        unsafe { std::slice::from_raw_parts(self.bits, count) }
    }
}

impl Drop for DibBuffer {
    fn drop(&mut self) {
        unsafe {
            if !self.mem_dc.is_invalid() {
                if !self.old_obj.is_invalid() {
                    let _ = SelectObject(self.mem_dc, self.old_obj);
                }
                if !self.bitmap.is_invalid() {
                    let _ = DeleteObject(HGDIOBJ(self.bitmap.0));
                }
                let _ = DeleteDC(self.mem_dc);
            }
        }
    }
}

pub struct GdiPopupSurface {
    window: Arc<Window>,
    hwnd: HWND,
    dib: Option<DibBuffer>,
    width: u32,
    height: u32,
}

impl GdiPopupSurface {
    pub fn window(&self) -> &Arc<Window> {
        &self.window
    }

    pub fn id(&self) -> winit::window::WindowId {
        self.window.id()
    }
}

pub struct GdiRenderer {
    window: Arc<Window>,
    hwnd: HWND,
    dib: Option<DibBuffer>,
    font_resource: HANDLE,
    font_face_wide: Vec<u16>,
    fonts: Option<FontSet>,
    cached_title: String,
    cached_title_scale: f32,
    cached_title_w_px: f32,
    cached_title_h_px: f32,
    title_mask: Vec<u8>,
    title_mask_w: u32,
    title_mask_h: u32,
    title_mask_valid: bool,
    utf16_scratch: Vec<u16>,
    vertices_scratch: Vec<Vertex>,
    width: u32,
    height: u32,
    has_full_frame: bool,
    last_audio_mode: bool,
    tokens: Tokens,
    settings: AppSettings,
}

impl Drop for GdiRenderer {
    fn drop(&mut self) {
        self.fonts = None;
        self.dib = None;
        if !self.font_resource.is_invalid() {
            unsafe {
                let _ = RemoveFontMemResourceEx(self.font_resource);
            }
            self.font_resource = HANDLE::default();
        }
    }
}

impl GdiRenderer {
    pub fn new(
        window: Arc<Window>,
        settings: AppSettings,
        tokens: Tokens,
    ) -> anyhow::Result<Self> {
        let hwnd = win32_hwnd(&window)?;
        let size = window.inner_size();
        let mut installed = 0u32;
        let font_resource = unsafe {
            AddFontMemResourceEx(
                INTER_FONT_DATA.as_ptr().cast(),
                INTER_FONT_DATA.len() as u32,
                None,
                &mut installed,
            )
        };
        let family = if !font_resource.is_invalid() && installed > 0 {
            "Inter"
        } else {
            "Segoe UI"
        };
        let font_face_wide: Vec<u16> = family.encode_utf16().chain(std::iter::once(0)).collect();
        Ok(Self {
            window,
            hwnd,
            dib: None,
            font_resource,
            font_face_wide,
            fonts: None,
            cached_title: String::new(),
            cached_title_scale: 0.0,
            cached_title_w_px: 0.0,
            cached_title_h_px: 0.0,
            title_mask: Vec::new(),
            title_mask_w: 0,
            title_mask_h: 0,
            title_mask_valid: false,
            utf16_scratch: Vec::with_capacity(128),
            vertices_scratch: Vec::with_capacity(192),
            width: size.width.max(1),
            height: size.height.max(1),
            has_full_frame: false,
            last_audio_mode: false,
            tokens,
            settings: settings.sanitized(),
        })
    }

    pub fn resize(&mut self, width: u32, height: u32, _scale_factor: f64) {
        if width == 0 || height == 0 {
            return;
        }
        let width = width.clamp(1, 8192);
        let height = height.clamp(1, 8192);
        if width != self.width || height != self.height {
            self.width = width;
            self.height = height;
            self.dib = None;
            self.has_full_frame = false;
        }
    }

    pub fn update_settings(&mut self, settings: AppSettings) {
        self.settings = settings.sanitized();
    }

    pub fn trim_memory(&mut self) {
        self.vertices_scratch.shrink_to(192);
        self.utf16_scratch.shrink_to(128);
        if !self.title_mask_valid {
            self.title_mask.clear();
            self.title_mask.shrink_to_fit();
            self.title_mask_w = 0;
            self.title_mask_h = 0;
        }
    }

    pub fn title_marquee_cycle_dp(
        &mut self,
        title: &str,
        window_width_px: u32,
        scale: f32,
    ) -> Option<f32> {
        if title.is_empty() || window_width_px == 0 {
            return None;
        }
        let scale = scale.max(0.25);
        self.ensure_fonts(scale);
        let (title_w_px, _) = self.measure_title_cached(title, scale);
        let title_w_dp = title_w_px / scale;
        let width_dp = window_width_px as f32 / scale;
        let (band_left_dp, band_right_dp) = title_band_dp(width_dp);
        let available_dp = (band_right_dp - band_left_dp - 18.0).max(20.0);
        (title_w_dp > available_dp + 1.0).then_some(title_w_dp + TITLE_MARQUEE_GAP_DP)
    }

    pub fn render(
        &mut self,
        state: &State,
        motion: UiMotion,
        popup_menu: Option<&PopupMenu>,
        audio_mode: bool,
        title_only: bool,
    ) -> anyhow::Result<()> {
        let win_size = self.window.inner_size();
        if win_size.width == 0 || win_size.height == 0 {
            return Ok(());
        }
        let w = win_size.width.clamp(1, 8192);
        let h = win_size.height.clamp(1, 8192);
        if w != self.width || h != self.height || self.dib.is_none() {
            self.width = w;
            self.height = h;
            self.dib = Some(DibBuffer::new(w, h)?);
            self.has_full_frame = false;
        }
        if audio_mode != self.last_audio_mode {
            self.has_full_frame = false;
            self.last_audio_mode = audio_mode;
        }

        let scale = self.window.scale_factor().max(0.25) as f32;
        self.ensure_fonts(scale);

        let dirty_title_only = title_only && self.has_full_frame && audio_mode;
        let mut dib = self.dib.take().unwrap();
        let title_h_px_i32 = render_main_into_dib(
            self,
            &mut dib,
            w,
            h,
            scale,
            state,
            motion,
            popup_menu,
            audio_mode,
            dirty_title_only,
        );
        self.dib = Some(dib);
        if !dirty_title_only {
            self.has_full_frame = true;
        }

        if let Some(dib) = self.dib.as_ref() {
            let blit_h = if dirty_title_only {
                title_h_px_i32.clamp(1, h as i32)
            } else {
                h as i32
            };
            unsafe {
                let hdc = GetDC(self.hwnd);
                if !hdc.is_invalid() {
                    let _ = BitBlt(
                        hdc,
                        0,
                        0,
                        w as i32,
                        blit_h,
                        dib.mem_dc,
                        0,
                        0,
                        SRCCOPY,
                    );
                    let _ = ReleaseDC(self.hwnd, hdc);
                }
            }
        }
        Ok(())
    }

    pub fn create_popup_surface(&self, window: Arc<Window>) -> anyhow::Result<GdiPopupSurface> {
        let hwnd = win32_hwnd(&window)?;
        let size = window.inner_size();
        Ok(GdiPopupSurface {
            window,
            hwnd,
            dib: None,
            width: size.width.max(1),
            height: size.height.max(1),
        })
    }

    pub fn render_popup_surface(
        &mut self,
        popup_surface: &mut GdiPopupSurface,
        menu: &PopupMenu,
        motion: UiMotion,
        virtual_size: (u32, u32),
        min_tex_height: u32,
        settle_exact: bool,
    ) -> anyhow::Result<bool> {
        let win_size = popup_surface.window.inner_size();
        if win_size.width == 0 || win_size.height == 0 {
            return Ok(false);
        }
        let virt_w = virtual_size.0.clamp(1, 8192);
        let virt_h = virtual_size.1.clamp(1, 8192);
        let cap_h = if settle_exact {
            virt_h
        } else {
            popup_surface.height.max(min_tex_height.max(virt_h)).min(8192)
        };
        if popup_surface.dib.is_none()
            || virt_w != popup_surface.width
            || (settle_exact && cap_h != popup_surface.height)
            || cap_h > popup_surface.height
        {
            popup_surface.dib = Some(DibBuffer::new(virt_w, cap_h)?);
            popup_surface.width = virt_w;
            popup_surface.height = cap_h;
        }
        let scale = popup_surface.window.scale_factor().max(0.25) as f32;
        self.ensure_fonts(scale);
        let pl = menu.layout_standalone(virt_w as f32, virt_h as f32, scale);

        let standalone_motion = UiMotion {
            menu_opacity: 1.0,
            menu_offset_y: 0.0,
            menu_height_dp: 0.0,
            ..motion
        };
        self.vertices_scratch.clear();
        let mut vertices = std::mem::take(&mut self.vertices_scratch);
        draw_popup_menu(
            &mut vertices,
            virt_w as f32,
            virt_h as f32,
            scale,
            self.tokens,
            &self.settings,
            menu,
            &pl,
            standalone_motion,
            true,
            1.0,
            true,
        );

        let Some(dib) = popup_surface.dib.as_mut() else {
            self.vertices_scratch = vertices;
            return Ok(false);
        };
        clear_dib_region(dib, 0, virt_h, rgb_clear_popup());
        rasterize_vertices(dib, &vertices, virt_w, virt_h, 0, virt_h as i32);
        self.vertices_scratch = vertices;

        if let Some(fonts) = self.fonts.as_ref() {
            draw_popup_text_gdi(
                dib,
                fonts,
                menu,
                &pl,
                scale,
                motion,
                virt_h,
                &mut self.utf16_scratch,
            );
        }

        unsafe {
            let _ = GdiFlush();
            let hdc = GetDC(popup_surface.hwnd);
            if !hdc.is_invalid() {
                let _ = BitBlt(
                    hdc,
                    0,
                    0,
                    virt_w as i32,
                    virt_h as i32,
                    dib.mem_dc,
                    0,
                    0,
                    SRCCOPY,
                );
                let _ = ReleaseDC(popup_surface.hwnd, hdc);
            }
        }
        Ok(true)
    }

    fn ensure_fonts(&mut self, scale: f32) {
        let scale = scale.max(0.25);
        if self
            .fonts
            .as_ref()
            .is_some_and(|f| (f.scale - scale).abs() < 0.001)
        {
            return;
        }
        let make = |dp: f32| -> HFONT {
            let px = -((dp * scale).round().max(8.0) as i32);
            unsafe {
                CreateFontW(
                    px,
                    0,
                    0,
                    0,
                    FW_NORMAL.0 as i32,
                    0,
                    0,
                    0,
                    DEFAULT_CHARSET.0 as u32,
                    OUT_TT_PRECIS.0 as u32,
                    CLIP_DEFAULT_PRECIS.0 as u32,
                    ANTIALIASED_QUALITY.0 as u32,
                    (DEFAULT_PITCH.0 | FF_DONTCARE.0) as u32,
                    PCWSTR(self.font_face_wide.as_ptr()),
                )
            }
        };
        self.fonts = Some(FontSet {
            scale,
            title: make(13.0),
            empty: make(14.0),
            time: make(self.tokens.time_font_size),
            menu_label: make(12.0),
            menu_detail: make(11.0),
        });
        self.cached_title_scale = 0.0;
        self.title_mask_valid = false;
    }

    fn measure_title_cached(&mut self, title: &str, scale: f32) -> (f32, f32) {
        if self.cached_title == title && (self.cached_title_scale - scale).abs() < 0.001 {
            return (self.cached_title_w_px, self.cached_title_h_px);
        }
        self.title_mask_valid = false;
        let title_font = self.fonts.as_ref().map(|f| f.title).unwrap_or_default();
        let (w, h) = if let Some(dib) = self.dib.as_ref() {
            measure_text(dib.mem_dc, title_font, title, &mut self.utf16_scratch)
        } else {
            let tmp_dc = unsafe { CreateCompatibleDC(HDC(null_mut())) };
            let res = if !tmp_dc.is_invalid() {
                let m = measure_text(tmp_dc, title_font, title, &mut self.utf16_scratch);
                unsafe {
                    let _ = DeleteDC(tmp_dc);
                }
                m
            } else {
                (title.len() as f32 * 7.0 * scale, 16.0 * scale)
            };
            res
        };
        self.cached_title.clear();
        self.cached_title.push_str(title);
        self.cached_title_scale = scale;
        self.cached_title_w_px = w;
        self.cached_title_h_px = h;
        (w, h)
    }
}

#[allow(clippy::too_many_arguments)]
fn render_main_into_dib(
    renderer: &mut GdiRenderer,
    dib: &mut DibBuffer,
    width_u32: u32,
    height_u32: u32,
    scale: f32,
    state: &State,
    motion: UiMotion,
    popup_menu: Option<&PopupMenu>,
    audio_mode: bool,
    dirty_title_only: bool,
) -> i32 {
    let width_px = width_u32 as f32;
    let height_px = height_u32 as f32;
    let width_dp = width_px / scale;
    let height_dp = height_px / scale;

    let title_text = if state.title.is_empty() {
        "Masuzu Player"
    } else {
        state.title.as_str()
    };
    let title_font = renderer.fonts.as_ref().unwrap().title;
    let time_font = renderer.fonts.as_ref().unwrap().time;
    let empty_font = renderer.fonts.as_ref().unwrap().empty;

    let (title_w_px, title_h_px) = {
        if renderer.cached_title == title_text && (renderer.cached_title_scale - scale).abs() < 0.001
        {
            (renderer.cached_title_w_px, renderer.cached_title_h_px)
        } else {
            renderer.title_mask_valid = false;
            let (mw, mh) = measure_text(
                dib.mem_dc,
                title_font,
                title_text,
                &mut renderer.utf16_scratch,
            );
            renderer.cached_title.clear();
            renderer.cached_title.push_str(title_text);
            renderer.cached_title_scale = scale;
            renderer.cached_title_w_px = mw;
            renderer.cached_title_h_px = mh;
            (mw, mh)
        }
    };

    let hud_visible = state.playback != Playback::Idle && motion.hud_opacity > 0.005;
    let chrome_visible = motion.chrome_opacity > 0.005;

    let title_text_width_dp = title_w_px / scale;
    let title_icon_slot_dp = if state.title.is_empty() { 0.0 } else { 18.0 };
    let (band_left_dp, band_right_dp) = title_band_dp(width_dp);
    let available_title_dp = (band_right_dp - band_left_dp - title_icon_slot_dp).max(20.0);
    let title_overflows = !state.title.is_empty() && title_text_width_dp > available_title_dp + 1.0;
    let title_group_left_dp = if title_overflows {
        band_left_dp
    } else {
        ((width_dp - (title_text_width_dp + title_icon_slot_dp)) * 0.5).max(band_left_dp)
    };

    let layout = HudLayout::new_with_mode(width_px, height_px, scale, renderer.tokens, audio_mode);
    let title_h_px_i32 = (layout.title.height.ceil() as i32).clamp(1, height_u32 as i32);
    let (y_min, y_max) = if dirty_title_only {
        (0i32, title_h_px_i32)
    } else {
        (0i32, height_u32 as i32)
    };

    renderer.vertices_scratch.clear();
    let mut vertices = std::mem::take(&mut renderer.vertices_scratch);
    draw_controls(
        &mut vertices,
        layout,
        width_px,
        height_px,
        scale,
        renderer.tokens,
        &renderer.settings,
        state,
        chrome_visible,
        hud_visible,
        motion,
        if state.title.is_empty() {
            -100.0 * scale
        } else {
            title_group_left_dp * scale
        },
        true,
    );
    if !dirty_title_only {
        let popup_visible = popup_menu.is_some() && motion.menu_opacity > 0.005;
        if let Some(menu) = popup_menu.filter(|_| popup_visible) {
            let pl = menu.layout(width_px, height_px, scale, renderer.tokens.title_bar_height);
            draw_popup_menu(
                &mut vertices,
                width_px,
                height_px,
                scale,
                renderer.tokens,
                &renderer.settings,
                menu,
                &pl,
                motion,
                false,
                1.0,
                true,
            );
        }
    }

    clear_dib_region(dib, y_min as u32, y_max as u32, rgb_clear_main());
    rasterize_vertices(dib, &vertices, width_u32, height_u32, y_min, y_max);
    renderer.vertices_scratch = vertices;

    let sep_h = (scale.ceil() as i32).max(1);
    let title_bg_srgb = sample_dib_pixel(
        dib,
        (width_u32 / 2).min(width_u32 - 1),
        ((title_h_px_i32 / 2).max(1) as u32).min(height_u32 - 1),
    );

    let chrome_dy = if audio_mode {
        0.0
    } else {
        motion.chrome_offset_y * scale
    };
    let hud_dy = if audio_mode {
        0.0
    } else {
        motion.hud_offset_y * scale
    };

    if chrome_visible {
        let text_top = ((layout.title.height - title_h_px) * 0.5 + chrome_dy).round() as i32;
        let clip_left = (title_group_left_dp + title_icon_slot_dp) * scale;
        let clip_right = (band_right_dp * scale).max(clip_left + 4.0 * scale);
        let clip_bottom = (layout.title.height + chrome_dy.max(0.0)).max(1.0);
        let alpha = (238.0 / 255.0) * motion.chrome_opacity.clamp(0.0, 1.0);
        let text_color = blend_colorref(title_bg_srgb, [242, 244, 248], alpha);

        let clip_x0 = if title_overflows && !renderer.settings.appearance.reduce_motion {
            clip_left.floor() as i32
        } else {
            ((TITLE_SIDE_INSET_DP - 2.0) * scale).floor() as i32
        };
        let clip_x1 = clip_right.ceil() as i32;
        let clip_y1 = (clip_bottom.ceil() as i32).min(title_h_px_i32 - sep_h);

        if title_overflows && !renderer.settings.appearance.reduce_motion {
            if !renderer.title_mask_valid {
                let (mask, mw, mh) = build_title_alpha_mask(
                    title_font,
                    title_text,
                    title_w_px,
                    title_h_px,
                    &mut renderer.utf16_scratch,
                );
                renderer.title_mask = mask;
                renderer.title_mask_w = mw;
                renderer.title_mask_h = mh;
                renderer.title_mask_valid = true;
            }
            let offset_px = motion.title_marquee_offset_dp * scale;
            let cycle_px = (title_text_width_dp + TITLE_MARQUEE_GAP_DP) * scale;
            let x1 = clip_left - offset_px;
            blit_marquee_mask_subpixel(
                dib,
                &renderer.title_mask,
                renderer.title_mask_w,
                renderer.title_mask_h,
                x1,
                cycle_px,
                text_top,
                clip_left,
                clip_right,
                1,
                clip_y1.max(2),
                offset_px,
                scale,
                [242, 244, 248],
                alpha,
            );
        } else {
            draw_text_clipped(
                dib.mem_dc,
                title_font,
                text_color,
                clip_left.round() as i32,
                text_top,
                [clip_x0, 1, clip_x1, clip_y1.max(2)],
                title_text,
                &mut renderer.utf16_scratch,
            );
        }
    }

    if !dirty_title_only && hud_visible && layout.left_time.width > 0.0 && layout.right_time.width > 0.0
    {
        let dock_bg = sample_dib_pixel(
            dib,
            (layout.left_time.x.max(2.0) as u32).min(width_u32 - 1),
            ((layout.scrubber.y + layout.scrubber.height * 0.5) as u32).min(height_u32 - 1),
        );
        let time_alpha = (218.0 / 255.0) * motion.hud_opacity.clamp(0.0, 1.0);
        let time_color = blend_colorref(dock_bg, [235, 238, 245], time_alpha);
        let timeline_center_y = layout.scrubber.y + layout.scrubber.height * 0.5 + hud_dy;

        let elapsed = masuzu_core::time_label(state.position, state.duration.unwrap_or_default());
        let (_, left_h) =
            measure_text(dib.mem_dc, time_font, &elapsed, &mut renderer.utf16_scratch);
        draw_text_clipped(
            dib.mem_dc,
            time_font,
            time_color,
            layout.left_time.x.round() as i32,
            (timeline_center_y - left_h * 0.5).round() as i32,
            [
                layout.hud.x.floor() as i32,
                (layout.hud.y + hud_dy).floor() as i32,
                layout.scrubber.x.ceil() as i32,
                (layout.hud.y + layout.hud.height + hud_dy).ceil() as i32,
            ],
            &elapsed,
            &mut renderer.utf16_scratch,
        );

        let right = state
            .duration
            .map(|duration| {
                if renderer.settings.playback.time_right_mode == "remaining" {
                    format!(
                        "-{}",
                        masuzu_core::time_label((duration - state.position).max(0.0), duration)
                    )
                } else {
                    masuzu_core::time_label(duration, duration)
                }
            })
            .unwrap_or_else(|| {
                if renderer.settings.general.language == "vi" {
                    "TRỰC TIẾP".into()
                } else {
                    "LIVE".into()
                }
            });
        let (right_w, right_h) =
            measure_text(dib.mem_dc, time_font, &right, &mut renderer.utf16_scratch);
        let right_time_left =
            (layout.right_time.x + layout.right_time.width - right_w).max(layout.right_time.x);
        draw_text_clipped(
            dib.mem_dc,
            time_font,
            time_color,
            right_time_left.round() as i32,
            (timeline_center_y - right_h * 0.5).round() as i32,
            [
                (layout.scrubber.x + layout.scrubber.width).floor() as i32,
                (layout.hud.y + hud_dy).floor() as i32,
                (layout.hud.x + layout.hud.width).ceil() as i32,
                (layout.hud.y + layout.hud.height + hud_dy).ceil() as i32,
            ],
            &right,
            &mut renderer.utf16_scratch,
        );
    }

    if !dirty_title_only && state.playback == Playback::Idle {
        let empty_msg = if renderer.settings.general.language == "vi" {
            "Kéo thả tệp vào đây hoặc nhấn Ctrl+O"
        } else {
            "Drop a file here or press Ctrl+O"
        };
        let (ew, eh) = measure_text(dib.mem_dc, empty_font, empty_msg, &mut renderer.utf16_scratch);
        let idle_bg = sample_dib_pixel(dib, width_u32 / 2, height_u32 / 2);
        let empty_color = blend_colorref(idle_bg, [224, 228, 237], 230.0 / 255.0);
        draw_text_clipped(
            dib.mem_dc,
            empty_font,
            empty_color,
            ((width_dp * scale - ew) * 0.5).max(0.0).round() as i32,
            ((height_dp * scale - eh) * 0.5).round() as i32,
            [0, title_h_px_i32, width_u32 as i32, height_u32 as i32],
            empty_msg,
            &mut renderer.utf16_scratch,
        );
    }

    let subpixel_marquee_only = dirty_title_only
        && (!chrome_visible || (title_overflows && !renderer.settings.appearance.reduce_motion));
    if !subpixel_marquee_only {
        unsafe {
            let _ = GdiFlush();
        }
    }
    title_h_px_i32
}

#[allow(clippy::too_many_arguments)]
fn draw_popup_text_gdi(
    dib: &mut DibBuffer,
    fonts: &FontSet,
    menu: &PopupMenu,
    pl: &PopupLayout,
    scale: f32,
    motion: UiMotion,
    virt_h: u32,
    utf16_scratch: &mut Vec<u16>,
) {
    let menu_dx = motion.menu_slide_offset_x * scale;
    let content_alpha = motion.menu_content_opacity.clamp(0.0, 1.0);
    let clip_pad = (4.0 * scale).round() as i32;
    let clip_top = clip_pad;
    let clip_bot = (virt_h as i32 - clip_pad).max(clip_top + 1);
    let hovered_bg = [34u8, 108, 240];
    let normal_bg = [34u8, 35, 39];

    for (idx, row) in menu.rows.iter().enumerate() {
        let PopupRowKind::Action {
            label,
            detail,
            enabled,
            has_submenu,
            ..
        } = row
        else {
            continue;
        };
        let rect = pl.row_rects[idx];
        if rect.y + rect.height < clip_top as f32 || rect.y > clip_bot as f32 {
            continue;
        }
        let hovered = menu.hovered_row == Some(idx) && *enabled;
        let bg = if hovered { hovered_bg } else { normal_bg };
        let fg_alpha = if !enabled {
            (115.0 / 255.0) * content_alpha
        } else if hovered {
            content_alpha
        } else {
            (240.0 / 255.0) * content_alpha
        };
        let label_color = blend_colorref(bg, [246, 247, 250], fg_alpha);
        let (_, lh) = measure_text(dib.mem_dc, fonts.menu_label, label, utf16_scratch);
        let lx = (rect.x + menu_dx + 22.0 * scale).round() as i32;
        let ly = (rect.y + (rect.height - lh) * 0.5).round() as i32;
        draw_text_clipped(
            dib.mem_dc,
            fonts.menu_label,
            label_color,
            lx,
            ly,
            [
                pl.bounds.x.floor() as i32,
                clip_top,
                (pl.bounds.x + pl.bounds.width).ceil() as i32,
                clip_bot,
            ],
            label,
            utf16_scratch,
        );

        if !detail.is_empty() {
            let (dw, dh) = measure_text(dib.mem_dc, fonts.menu_detail, detail, utf16_scratch);
            let right_pad = if *has_submenu { 20.0 } else { 10.0 } * scale;
            let d_alpha = if hovered {
                (235.0 / 255.0) * content_alpha
            } else {
                (155.0 / 255.0) * content_alpha
            };
            let detail_color = blend_colorref(bg, [225, 228, 236], d_alpha);
            let dx = (rect.x + menu_dx + rect.width - right_pad - dw).round() as i32;
            let dy = (rect.y + (rect.height - dh) * 0.5).round() as i32;
            draw_text_clipped(
                dib.mem_dc,
                fonts.menu_detail,
                detail_color,
                dx,
                dy,
                [
                    pl.bounds.x.floor() as i32,
                    clip_top,
                    (pl.bounds.x + pl.bounds.width).ceil() as i32,
                    clip_bot,
                ],
                detail,
                utf16_scratch,
            );
        }
    }
}

fn measure_text(hdc: HDC, font: HFONT, text: &str, utf16: &mut Vec<u16>) -> (f32, f32) {
    if text.is_empty() {
        return (0.0, 0.0);
    }
    utf16.clear();
    utf16.extend(text.encode_utf16());
    let mut size = SIZE::default();
    unsafe {
        let old = SelectObject(hdc, HGDIOBJ(font.0));
        let _ = GetTextExtentPoint32W(hdc, utf16, &mut size);
        let _ = SelectObject(hdc, old);
    }
    (size.cx as f32, size.cy as f32)
}

#[allow(clippy::too_many_arguments)]
fn draw_text_clipped(
    hdc: HDC,
    font: HFONT,
    color: COLORREF,
    x: i32,
    y: i32,
    clip: [i32; 4],
    text: &str,
    utf16: &mut Vec<u16>,
) {
    if text.is_empty() || clip[2] <= clip[0] || clip[3] <= clip[1] {
        return;
    }
    utf16.clear();
    utf16.extend(text.encode_utf16());
    let rect = RECT {
        left: clip[0],
        top: clip[1],
        right: clip[2],
        bottom: clip[3],
    };
    unsafe {
        let saved = SaveDC(hdc);
        let _ = SelectObject(hdc, HGDIOBJ(font.0));
        let _ = SetBkMode(hdc, TRANSPARENT);
        let _ = SetTextColor(hdc, color);
        let _ = IntersectClipRect(hdc, clip[0], clip[1], clip[2], clip[3]);
        let _ = ExtTextOutW(
            hdc,
            x,
            y,
            ETO_CLIPPED,
            Some(&rect),
            PCWSTR::from_raw(utf16.as_ptr()),
            utf16.len() as u32,
            None,
        );
        let _ = RestoreDC(hdc, saved);
    }
}

const TITLE_MASK_PAD_X: i32 = 2;

/// Rasterizes the full marquee title text once to an 8-bit grayscale alpha strip
/// (white on pure black via `ExtTextOutW`) so per-frame scrolling needs zero GDI calls
/// and can composite with smooth subpixel horizontal interpolation.
fn build_title_alpha_mask(
    font: HFONT,
    text: &str,
    text_w_px: f32,
    text_h_px: f32,
    utf16: &mut Vec<u16>,
) -> (Vec<u8>, u32, u32) {
    let mask_w = (text_w_px.ceil().max(1.0) as u32).min(8192) + (TITLE_MASK_PAD_X as u32 * 2);
    let mask_h = (text_h_px.ceil().max(1.0) as u32).clamp(1, 256);
    let Ok(mut tmp) = DibBuffer::new(mask_w, mask_h) else {
        return (Vec::new(), 0, 0);
    };
    clear_dib_region(&mut tmp, 0, mask_h, 0xFF00_0000);
    draw_text_clipped(
        tmp.mem_dc,
        font,
        COLORREF(0x00FF_FFFF),
        TITLE_MASK_PAD_X,
        0,
        [0, 0, mask_w as i32, mask_h as i32],
        text,
        utf16,
    );
    unsafe {
        let _ = GdiFlush();
    }
    let count = mask_w as usize * mask_h as usize;
    let src = unsafe { std::slice::from_raw_parts(tmp.bits, count * 4) };
    let mut mask = Vec::with_capacity(count);
    for px in src.chunks_exact(4) {
        mask.push(px[1]);
    }
    (mask, mask_w, mask_h)
}

#[allow(clippy::too_many_arguments)]
fn blit_marquee_mask_subpixel(
    dib: &mut DibBuffer,
    mask: &[u8],
    mask_w: u32,
    mask_h: u32,
    x1: f32,
    cycle_px: f32,
    text_top: i32,
    clip_left: f32,
    clip_right: f32,
    clip_y0: i32,
    clip_y1: i32,
    offset_px: f32,
    scale: f32,
    fg_rgb: [u8; 3],
    text_alpha: f32,
) {
    if mask.is_empty() || mask_w == 0 || mask_h == 0 || text_alpha <= 0.002 {
        return;
    }
    let dib_w = dib.width as i32;
    let dib_h = dib.height as i32;
    let x_start = (clip_left.floor() as i32).clamp(0, dib_w);
    let x_end = (clip_right.ceil() as i32).clamp(x_start, dib_w);
    let y_start = text_top.max(clip_y0).clamp(0, dib_h);
    let y_end = (text_top + mask_h as i32).min(clip_y1).clamp(y_start, dib_h);
    if x_start >= x_end || y_start >= y_end || clip_right <= clip_left + 1.0 {
        return;
    }

    let clip_w = (clip_right - clip_left).max(1.0);
    let fade_right_px = (14.0 * scale).min(clip_w * 0.25).max(1.0);
    let has_left_fade = offset_px > 0.5;
    let fade_left_px = (10.0 * scale).min(clip_w * 0.20).max(1.0);

    let mw = mask_w as usize;
    let mw_f = mw as f32;
    let pad = TITLE_MASK_PAD_X as f32;
    let row_stride = dib.width as usize * 4;
    let bytes = dib.bytes_mut();
    let fr = fg_rgb[0];
    let fg = fg_rgb[1];
    let fb = fg_rgb[2];

    for y in y_start..y_end {
        let my = (y - text_top) as usize;
        let mask_row = &mask[my * mw..(my + 1) * mw];
        let row_base = y as usize * row_stride;
        for x in x_start..x_end {
            let xf = x as f32;
            let mut cov = 0.0f32;
            let u1 = xf - x1 + pad;
            if u1 > -1.0 && u1 < mw_f {
                cov += sample_mask_row(mask_row, mw, u1);
            }
            if cycle_px > 0.0 {
                let u2 = xf - (x1 + cycle_px) + pad;
                if u2 > -1.0 && u2 < mw_f {
                    cov += sample_mask_row(mask_row, mw, u2);
                }
            }
            if cov <= 0.002 {
                continue;
            }
            let cov = cov.min(1.0);
            let mut edge_fade = ((clip_right - (xf + 0.5)) / fade_right_px).clamp(0.0, 1.0);
            if has_left_fade {
                edge_fade = edge_fade.min(((xf + 0.5 - clip_left) / fade_left_px).clamp(0.0, 1.0));
            }
            let a = (cov * text_alpha * edge_fade).clamp(0.0, 1.0);
            if a > 0.002 {
                let i = row_base + x as usize * 4;
                bytes[i] = lerp_u8(bytes[i], fb, a);
                bytes[i + 1] = lerp_u8(bytes[i + 1], fg, a);
                bytes[i + 2] = lerp_u8(bytes[i + 2], fr, a);
            }
        }
    }
}

#[inline]
fn sample_mask_row(mask_row: &[u8], mw: usize, u: f32) -> f32 {
    let f = u.floor();
    let i0 = f as i32;
    let frac = u - f;
    let a0 = if i0 >= 0 && (i0 as usize) < mw {
        f32::from(mask_row[i0 as usize])
    } else {
        0.0
    };
    let i1 = i0 + 1;
    let a1 = if i1 >= 0 && (i1 as usize) < mw {
        f32::from(mask_row[i1 as usize])
    } else {
        0.0
    };
    (a0 * (1.0 - frac) + a1 * frac) * (1.0 / 255.0)
}

#[inline]
fn rgb_clear_main() -> u32 {
    let r = linear_to_srgb_byte(0.006);
    let g = linear_to_srgb_byte(0.009);
    let b = linear_to_srgb_byte(0.015);
    pack_bgra(r, g, b)
}

#[inline]
fn rgb_clear_popup() -> u32 {
    let r = linear_to_srgb_byte(0.017);
    let g = linear_to_srgb_byte(0.017);
    let b = linear_to_srgb_byte(0.021);
    pack_bgra(r, g, b)
}

#[inline]
fn pack_bgra(r: u8, g: u8, b: u8) -> u32 {
    0xFF00_0000 | (u32::from(r) << 16) | (u32::from(g) << 8) | u32::from(b)
}

fn clear_dib_region(dib: &mut DibBuffer, y0: u32, y1: u32, pixel: u32) {
    let w = dib.width as usize;
    let y0 = y0.min(dib.height) as usize;
    let y1 = y1.min(dib.height) as usize;
    if y0 < y1 {
        let pixels = dib.pixels_u32_mut();
        pixels[y0 * w..y1 * w].fill(pixel);
    }
}

fn sample_dib_pixel(dib: &DibBuffer, x: u32, y: u32) -> [u8; 3] {
    let x = x.min(dib.width.saturating_sub(1)) as usize;
    let y = y.min(dib.height.saturating_sub(1)) as usize;
    let idx = (y * dib.width as usize + x) * 4;
    unsafe {
        [
            *dib.bits.add(idx + 2),
            *dib.bits.add(idx + 1),
            *dib.bits.add(idx),
        ]
    }
}

#[inline]
fn blend_colorref(bg: [u8; 3], fg: [u8; 3], alpha: f32) -> COLORREF {
    let a = alpha.clamp(0.0, 1.0);
    let r = lerp_u8(bg[0], fg[0], a);
    let g = lerp_u8(bg[1], fg[1], a);
    let b = lerp_u8(bg[2], fg[2], a);
    COLORREF(u32::from(r) | (u32::from(g) << 8) | (u32::from(b) << 16))
}

#[inline]
fn lerp_u8(a: u8, b: u8, t: f32) -> u8 {
    (f32::from(a) + (f32::from(b) - f32::from(a)) * t)
        .round()
        .clamp(0.0, 255.0) as u8
}

#[inline]
fn linear_to_srgb_byte(c: f32) -> u8 {
    (c.clamp(0.0, 1.0).powf(1.0 / 2.2) * 255.0)
        .round()
        .clamp(0.0, 255.0) as u8
}

#[inline]
fn linear_rgba_to_srgb_u8(c: [f32; 4]) -> [u8; 3] {
    [
        linear_to_srgb_byte(c[0]),
        linear_to_srgb_byte(c[1]),
        linear_to_srgb_byte(c[2]),
    ]
}

#[inline]
fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[inline]
fn sd_round_rect(px: f32, py: f32, bx: f32, by: f32, r: f32) -> f32 {
    let cr = r.min(bx.min(by));
    let qx = px.abs() - bx + cr;
    let qy = py.abs() - by + cr;
    let ox = qx.max(0.0);
    let oy = qy.max(0.0);
    (ox * ox + oy * oy).sqrt() + qx.max(qy).min(0.0) - cr
}

#[inline]
fn sd_segment(px: f32, py: f32, ax: f32, ay: f32, bx: f32, by: f32) -> f32 {
    let pax = px - ax;
    let pay = py - ay;
    let bax = bx - ax;
    let bay = by - ay;
    let denom = (bax * bax + bay * bay).max(0.0001);
    let h = ((pax * bax + pay * bay) / denom).clamp(0.0, 1.0);
    let dx = pax - bax * h;
    let dy = pay - bay * h;
    (dx * dx + dy * dy).sqrt()
}

#[inline]
fn sd_triangle(px: f32, py: f32, p0: [f32; 2], p1: [f32; 2], p2: [f32; 2]) -> f32 {
    let e0 = [p1[0] - p0[0], p1[1] - p0[1]];
    let e1 = [p2[0] - p1[0], p2[1] - p1[1]];
    let e2 = [p0[0] - p2[0], p0[1] - p2[1]];
    let v0 = [px - p0[0], py - p0[1]];
    let v1 = [px - p1[0], py - p1[1]];
    let v2 = [px - p2[0], py - p2[1]];
    let k0 = ((v0[0] * e0[0] + v0[1] * e0[1]) / (e0[0] * e0[0] + e0[1] * e0[1]).max(0.0001))
        .clamp(0.0, 1.0);
    let k1 = ((v1[0] * e1[0] + v1[1] * e1[1]) / (e1[0] * e1[0] + e1[1] * e1[1]).max(0.0001))
        .clamp(0.0, 1.0);
    let k2 = ((v2[0] * e2[0] + v2[1] * e2[1]) / (e2[0] * e2[0] + e2[1] * e2[1]).max(0.0001))
        .clamp(0.0, 1.0);
    let pq0 = [v0[0] - e0[0] * k0, v0[1] - e0[1] * k0];
    let pq1 = [v1[0] - e1[0] * k1, v1[1] - e1[1] * k1];
    let pq2 = [v2[0] - e2[0] * k2, v2[1] - e2[1] * k2];
    let s = if e0[0] * e2[1] - e0[1] * e2[0] >= 0.0 {
        1.0
    } else {
        -1.0
    };
    let d0x = pq0[0] * pq0[0] + pq0[1] * pq0[1];
    let d0y = s * (v0[0] * e0[1] - v0[1] * e0[0]);
    let d1x = pq1[0] * pq1[0] + pq1[1] * pq1[1];
    let d1y = s * (v1[0] * e1[1] - v1[1] * e1[0]);
    let d2x = pq2[0] * pq2[0] + pq2[1] * pq2[1];
    let d2y = s * (v2[0] * e2[1] - v2[1] * e2[0]);
    let dx = d0x.min(d1x).min(d2x);
    let dy = d0y.min(d1y).min(d2y);
    let sign = if dy > 0.0 {
        1.0
    } else if dy < 0.0 {
        -1.0
    } else {
        0.0
    };
    -dx.sqrt() * sign
}

#[inline]
fn sd_arc_right(px: f32, py: f32, radius: f32, half_angle: f32) -> f32 {
    let qy = py.abs();
    let scx = half_angle.cos();
    let scy = half_angle.sin();
    if scx * qy > scy * px {
        let dx = px - scx * radius;
        let dy = qy - scy * radius;
        (dx * dx + dy * dy).sqrt()
    } else {
        ((px * px + qy * qy).sqrt() - radius).abs()
    }
}

#[inline]
fn blend_srgb_pixel(dst: &mut [u8], sr: u8, sg: u8, sb: u8, alpha: f32) {
    if alpha <= 0.002 {
        return;
    }
    if alpha >= 0.998 {
        dst[0] = sb;
        dst[1] = sg;
        dst[2] = sr;
        dst[3] = 255;
        return;
    }
    let inv = 1.0 - alpha;
    dst[0] = (f32::from(dst[0]) * inv + f32::from(sb) * alpha + 0.5) as u8;
    dst[1] = (f32::from(dst[1]) * inv + f32::from(sg) * alpha + 0.5) as u8;
    dst[2] = (f32::from(dst[2]) * inv + f32::from(sr) * alpha + 0.5) as u8;
    dst[3] = 255;
}

fn rasterize_vertices(
    dib: &mut DibBuffer,
    vertices: &[Vertex],
    width_u32: u32,
    height_u32: u32,
    clip_y_min: i32,
    clip_y_max: i32,
) {
    let w = width_u32 as f32;
    let h = height_u32 as f32;
    let max_x_bound = width_u32 as i32;
    let y_min_bound = clip_y_min.clamp(0, height_u32 as i32);
    let y_max_bound = clip_y_max.clamp(y_min_bound, height_u32 as i32);
    let row_stride = dib.width as usize * 4;
    let bytes = dib.bytes_mut();

    for quad in vertices.chunks_exact(6) {
        let v0 = quad[0];
        let v2 = quad[2];
        let x0_f = (v0.position[0] + 1.0) * 0.5 * w;
        let x1_f = (v2.position[0] + 1.0) * 0.5 * w;
        let y0_f = (1.0 - v0.position[1]) * 0.5 * h;
        let y1_f = (1.0 - v2.position[1]) * 0.5 * h;

        let ix0 = (x0_f.min(x1_f).floor() as i32).clamp(0, max_x_bound);
        let ix1 = (x0_f.max(x1_f).ceil() as i32).clamp(ix0, max_x_bound);
        let iy0 = (y0_f.min(y1_f).floor() as i32).clamp(y_min_bound, y_max_bound);
        let iy1 = (y0_f.max(y1_f).ceil() as i32).clamp(iy0, y_max_bound);
        if ix0 >= ix1 || iy0 >= iy1 {
            continue;
        }

        let mode = v0.params[0].round() as i32;
        if mode == MODE_GLASS as i32 {
            let radius = v0.params[1];
            let rim_alpha = v0.params[2];
            let panel_opacity = v0.params[3].abs().clamp(0.0, 1.0);
            if panel_opacity <= 0.001 {
                continue;
            }
            let tint_alpha = v0.color[3].clamp(0.0, 1.0);
            let sr = (v0.color[0].clamp(0.0, 1.0) * 255.0).round() as u8;
            let sg = (v0.color[1].clamp(0.0, 1.0) * 255.0).round() as u8;
            let sb = (v0.color[2].clamp(0.0, 1.0) * 255.0).round() as u8;
            let solid_a = panel_opacity * tint_alpha;

            // Fast path for unrounded, rimless title & audio dock background panels.
            if radius <= 0.0 && rim_alpha <= 0.001 {
                for y in iy0..iy1 {
                    let row_off = y as usize * row_stride;
                    for x in ix0..ix1 {
                        let i = row_off + x as usize * 4;
                        blend_srgb_pixel(&mut bytes[i..i + 4], sr, sg, sb, solid_a);
                    }
                }
                continue;
            }

            let half_w = v0.p1[0];
            let half_h = v0.p1[1];
            for y in iy0..iy1 {
                let py = y as f32 + 0.5;
                let local_y = py - v0.p0[1];
                let row_off = y as usize * row_stride;
                for x in ix0..ix1 {
                    let local_x = (x as f32 + 0.5) - v0.p0[0];
                    let dist = sd_round_rect(local_x, local_y, half_w, half_h, radius);
                    let coverage = 1.0 - smoothstep(-0.425, 0.425, dist);
                    if coverage <= 0.002 {
                        continue;
                    }
                    let (pr, pg, pb) = if rim_alpha > 0.001 {
                        let inner_rim = 1.0 - smoothstep(0.0, 1.35, -dist);
                        let top_weight = smoothstep(0.3, -1.0, local_y / half_h.max(1.0));
                        let rim = rim_alpha * (0.72 + 0.55 * top_weight) * inner_rim;
                        (
                            ((v0.color[0] + rim).min(1.0) * 255.0).round() as u8,
                            ((v0.color[1] + rim).min(1.0) * 255.0).round() as u8,
                            ((v0.color[2] + rim).min(1.0) * 255.0).round() as u8,
                        )
                    } else {
                        (sr, sg, sb)
                    };
                    let i = row_off + x as usize * 4;
                    blend_srgb_pixel(&mut bytes[i..i + 4], pr, pg, pb, coverage * solid_a);
                }
            }
            continue;
        }

        let [sr, sg, sb] = linear_rgba_to_srgb_u8(v0.color);
        let base_a = v0.color[3].clamp(0.0, 1.0);
        if base_a <= 0.002 {
            continue;
        }

        if mode == MODE_SHADOW as i32 {
            let radius = v0.params[1];
            let sigma = v0.params[2].max(1.0);
            let inv_2s2 = -1.0 / (2.0 * sigma * sigma);
            for y in iy0..iy1 {
                let ly = (y as f32 + 0.5) - v0.p0[1];
                let row_off = y as usize * row_stride;
                for x in ix0..ix1 {
                    let lx = (x as f32 + 0.5) - v0.p0[0];
                    let dist = sd_round_rect(lx, ly, v0.p1[0], v0.p1[1], radius);
                    let outside = dist.max(0.0);
                    let falloff = (outside * outside * inv_2s2).exp();
                    let a = base_a * falloff;
                    if a > 0.002 {
                        let i = row_off + x as usize * 4;
                        blend_srgb_pixel(&mut bytes[i..i + 4], sr, sg, sb, a);
                    }
                }
            }
            continue;
        }

        if mode == MODE_ROUND_RECT as i32 {
            let radius = v0.params[1];
            for y in iy0..iy1 {
                let ly = (y as f32 + 0.5) - v0.p0[1];
                let row_off = y as usize * row_stride;
                for x in ix0..ix1 {
                    let lx = (x as f32 + 0.5) - v0.p0[0];
                    let dist = sd_round_rect(lx, ly, v0.p1[0], v0.p1[1], radius);
                    let cov = 1.0 - smoothstep(-0.68, 0.68, dist);
                    if cov > 0.002 {
                        let i = row_off + x as usize * 4;
                        blend_srgb_pixel(&mut bytes[i..i + 4], sr, sg, sb, base_a * cov);
                    }
                }
            }
            continue;
        }

        if mode == MODE_STROKE_RECT as i32 {
            let radius = v0.params[1];
            let half_stroke = v0.params[2] * 0.5;
            let top_gap = v0.params[3];
            for y in iy0..iy1 {
                let ly = (y as f32 + 0.5) - v0.p0[1];
                let row_off = y as usize * row_stride;
                for x in ix0..ix1 {
                    let lx = (x as f32 + 0.5) - v0.p0[0];
                    let base_d = sd_round_rect(lx, ly, v0.p1[0], v0.p1[1], radius).abs() - half_stroke;
                    let dist = if top_gap > 0.0 && ly < 0.0 {
                        base_d.max(top_gap - lx.abs())
                    } else {
                        base_d
                    };
                    let raw = 1.0 - smoothstep(-0.68, 0.68, dist);
                    if raw > 0.002 {
                        let cov = raw.powf(1.55);
                        let i = row_off + x as usize * 4;
                        blend_srgb_pixel(&mut bytes[i..i + 4], sr, sg, sb, base_a * cov);
                    }
                }
            }
            continue;
        }

        if mode == MODE_ISO_TRIANGLE as i32 {
            let r = v0.params[1];
            let dir = if v0.params[2] >= 0.0 { 1.0 } else { -1.0 };
            let hw = (v0.p1[0] - r).max(0.5);
            let hh = (v0.p1[1] - r).max(0.5);
            let tri0 = [-hw, -hh];
            let tri1 = [-hw, hh];
            let tri2 = [hw, 0.0];
            for y in iy0..iy1 {
                let ly = (y as f32 + 0.5) - v0.p0[1];
                let row_off = y as usize * row_stride;
                for x in ix0..ix1 {
                    let lx = ((x as f32 + 0.5) - v0.p0[0]) * dir;
                    let dist = sd_triangle(lx, ly, tri0, tri1, tri2) - r;
                    let raw = 1.0 - smoothstep(-0.68, 0.68, dist);
                    if raw > 0.002 {
                        let cov = raw.powf(1.55);
                        let i = row_off + x as usize * 4;
                        blend_srgb_pixel(&mut bytes[i..i + 4], sr, sg, sb, base_a * cov);
                    }
                }
            }
            continue;
        }

        if mode == MODE_SEGMENT as i32 {
            let half_t = v0.params[1];
            for y in iy0..iy1 {
                let py = y as f32 + 0.5;
                let row_off = y as usize * row_stride;
                for x in ix0..ix1 {
                    let px = x as f32 + 0.5;
                    let dist = sd_segment(px, py, v0.p0[0], v0.p0[1], v0.p1[0], v0.p1[1]) - half_t;
                    let raw = 1.0 - smoothstep(-0.68, 0.68, dist);
                    if raw > 0.002 {
                        let cov = raw.powf(1.55);
                        let i = row_off + x as usize * 4;
                        blend_srgb_pixel(&mut bytes[i..i + 4], sr, sg, sb, base_a * cov);
                    }
                }
            }
            continue;
        }

        if mode == MODE_ARC_RIGHT as i32 {
            let half_t = v0.params[1];
            let radius = v0.p1[0];
            let half_angle = v0.p1[1];
            for y in iy0..iy1 {
                let ly = (y as f32 + 0.5) - v0.p0[1];
                let row_off = y as usize * row_stride;
                for x in ix0..ix1 {
                    let lx = (x as f32 + 0.5) - v0.p0[0];
                    let dist = sd_arc_right(lx, ly, radius, half_angle) - half_t;
                    let raw = 1.0 - smoothstep(-0.68, 0.68, dist);
                    if raw > 0.002 {
                        let cov = raw.powf(1.55);
                        let i = row_off + x as usize * 4;
                        blend_srgb_pixel(&mut bytes[i..i + 4], sr, sg, sb, base_a * cov);
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write_bmp_bgra(path: &str, width: u32, height: u32, bgra: &[u8]) {
        let stride = width * 4;
        let row_bytes = width * 3;
        let pad = (4 - (row_bytes % 4)) % 4;
        let pixel_bytes = (row_bytes + pad) * height;
        let file_size = 54 + pixel_bytes;
        let mut out = Vec::with_capacity(file_size as usize);
        out.extend_from_slice(b"BM");
        out.extend_from_slice(&file_size.to_le_bytes());
        out.extend_from_slice(&[0u8; 4]);
        out.extend_from_slice(&54u32.to_le_bytes());
        out.extend_from_slice(&40u32.to_le_bytes());
        out.extend_from_slice(&(width as i32).to_le_bytes());
        out.extend_from_slice(&(height as i32).to_le_bytes());
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&24u16.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&pixel_bytes.to_le_bytes());
        out.extend_from_slice(&2835u32.to_le_bytes());
        out.extend_from_slice(&2835u32.to_le_bytes());
        out.extend_from_slice(&[0u8; 8]);
        for y in (0..height).rev() {
            let row = &bgra[(y * stride) as usize..];
            for x in 0..width {
                let i = (x * 4) as usize;
                out.push(row[i]);
                out.push(row[i + 1]);
                out.push(row[i + 2]);
            }
            out.resize(out.len() + pad as usize, 0);
        }
        std::fs::write(path, out).expect("write GDI BMP snapshot");
    }

    #[test]
    fn gdi_audio_snapshot() {
        let Ok(out_path) = std::env::var("MASUZU_GDI_SNAPSHOT_OUT") else {
            return;
        };
        let long_title = std::env::var("MASUZU_GDI_SNAPSHOT_LONG_TITLE").as_deref() == Ok("1");
        let width = 960u32;
        let height = 216u32;
        let scale = 2.0f32;

        let mut installed = 0u32;
        let font_resource = unsafe {
            AddFontMemResourceEx(
                INTER_FONT_DATA.as_ptr().cast(),
                INTER_FONT_DATA.len() as u32,
                None,
                &mut installed,
            )
        };
        assert!(!font_resource.is_invalid() && installed > 0);
        let font_face_wide: Vec<u16> = "Inter\0".encode_utf16().collect();
        let make = |dp: f32| -> HFONT {
            let px = -((dp * scale).round() as i32);
            unsafe {
                CreateFontW(
                    px,
                    0,
                    0,
                    0,
                    FW_NORMAL.0 as i32,
                    0,
                    0,
                    0,
                    DEFAULT_CHARSET.0 as u32,
                    OUT_TT_PRECIS.0 as u32,
                    CLIP_DEFAULT_PRECIS.0 as u32,
                    ANTIALIASED_QUALITY.0 as u32,
                    (DEFAULT_PITCH.0 | FF_DONTCARE.0) as u32,
                    PCWSTR(font_face_wide.as_ptr()),
                )
            }
        };
        let tokens = Tokens::default();
        let fonts = FontSet {
            scale,
            title: make(13.0),
            empty: make(14.0),
            time: make(tokens.time_font_size),
            menu_label: make(12.0),
            menu_detail: make(11.0),
        };

        let mut dib = DibBuffer::new(width, height).expect("offscreen GDI DIB");
        let mut settings = AppSettings::default();
        settings.playback.volume = 0.78;
        let state = State {
            playback: Playback::Playing,
            position: 14.0,
            duration: Some(194.0),
            title: if long_title {
                "Lost Frequencies - Tomorrowland Thailand 2026 (Full Set) - 320.MP3"
            } else {
                "seredris - Daylight - 128.MP3"
            }
            .into(),
            ..Default::default()
        };

        let mut utf16 = Vec::new();
        let (title_w_px, title_h_px) =
            measure_text(dib.mem_dc, fonts.title, &state.title, &mut utf16);
        let width_dp = width as f32 / scale;
        let title_w_dp = title_w_px / scale;
        let (band_left_dp, band_right_dp) = title_band_dp(width_dp);
        let overflows = title_w_dp > (band_right_dp - band_left_dp - 18.0).max(20.0) + 1.0;
        let title_group_left_dp = if overflows {
            band_left_dp
        } else {
            ((width_dp - (title_w_dp + 18.0)) * 0.5).max(band_left_dp)
        };
        let motion = UiMotion {
            display_volume: settings.playback.volume as f32,
            title_marquee_offset_dp: if overflows { 48.0 } else { 0.0 },
            ..UiMotion::default()
        };
        let layout =
            HudLayout::new_with_mode(width as f32, height as f32, scale, tokens, true);
        let mut vertices = Vec::new();
        draw_controls(
            &mut vertices,
            layout,
            width as f32,
            height as f32,
            scale,
            tokens,
            &settings,
            &state,
            true,
            true,
            motion,
            title_group_left_dp * scale,
            true,
        );
        clear_dib_region(&mut dib, 0, height, rgb_clear_main());
        rasterize_vertices(&mut dib, &vertices, width, height, 0, height as i32);

        let title_h_i = layout.title.height.ceil() as i32;
        let sep_h = scale.ceil() as i32;
        let title_bg = sample_dib_pixel(&dib, width / 2, (title_h_i / 2) as u32);
        let text_top = ((layout.title.height - title_h_px) * 0.5).round() as i32;
        let clip_left = (title_group_left_dp + 18.0) * scale;
        let clip_right = (band_right_dp * scale).max(clip_left + 4.0 * scale);
        let title_color = blend_colorref(title_bg, [242, 244, 248], 238.0 / 255.0);
        if overflows {
            let off_px = motion.title_marquee_offset_dp * scale;
            let cycle_px = (title_w_dp + TITLE_MARQUEE_GAP_DP) * scale;
            let x1 = clip_left - off_px;
            let (mask, mw, mh) = build_title_alpha_mask(
                fonts.title,
                &state.title,
                title_w_px,
                title_h_px,
                &mut utf16,
            );
            blit_marquee_mask_subpixel(
                &mut dib,
                &mask,
                mw,
                mh,
                x1,
                cycle_px,
                text_top,
                clip_left,
                clip_right,
                1,
                title_h_i - sep_h,
                off_px,
                scale,
                [242, 244, 248],
                238.0 / 255.0,
            );
        } else {
            draw_text_clipped(
                dib.mem_dc,
                fonts.title,
                title_color,
                clip_left.round() as i32,
                text_top,
                [
                    ((TITLE_SIDE_INSET_DP - 2.0) * scale).floor() as i32,
                    1,
                    clip_right.ceil() as i32,
                    title_h_i - sep_h,
                ],
                &state.title,
                &mut utf16,
            );
        }

        let dock_bg = sample_dib_pixel(
            &dib,
            layout.left_time.x as u32,
            (layout.scrubber.y + layout.scrubber.height * 0.5) as u32,
        );
        let time_color = blend_colorref(dock_bg, [235, 238, 245], 218.0 / 255.0);
        let timeline_cy = layout.scrubber.y + layout.scrubber.height * 0.5;
        let (_, lh) = measure_text(dib.mem_dc, fonts.time, "00:14", &mut utf16);
        draw_text_clipped(
            dib.mem_dc,
            fonts.time,
            time_color,
            layout.left_time.x.round() as i32,
            (timeline_cy - lh * 0.5).round() as i32,
            [0, title_h_i, width as i32, height as i32],
            "00:14",
            &mut utf16,
        );
        let (rw, rh) = measure_text(dib.mem_dc, fonts.time, "03:14", &mut utf16);
        let right_x = (layout.right_time.x + layout.right_time.width - rw).max(layout.right_time.x);
        draw_text_clipped(
            dib.mem_dc,
            fonts.time,
            time_color,
            right_x.round() as i32,
            (timeline_cy - rh * 0.5).round() as i32,
            [0, title_h_i, width as i32, height as i32],
            "03:14",
            &mut utf16,
        );

        unsafe {
            let _ = GdiFlush();
        }
        write_bmp_bgra(&out_path, width, height, dib.bytes());
        drop(fonts);
        unsafe {
            let _ = RemoveFontMemResourceEx(font_resource);
        }
    }

    #[test]
    fn subpixel_marquee_interpolates_smoothly() {
        let mask = [0u8, 0, 255, 0, 0, 0];
        let mut intensities = Vec::new();
        for frac in [0.0f32, 0.25, 0.5, 0.75] {
            let mut dib = DibBuffer::new(32, 8).expect("test DIB");
            clear_dib_region(&mut dib, 0, 8, 0xFF00_0000);
            // Stroke sits at mask index 2 (pad_x = 2 -> screen x = x1).
            // Shifting x1 left by `frac` shifts part of mask[2] onto screen x = 7 -> 8 fades.
            blit_marquee_mask_subpixel(
                &mut dib,
                &mask,
                6,
                1,
                10.0 - frac,
                100.0,
                3,
                0.0,
                32.0,
                0,
                8,
                0.0,
                1.0,
                [255, 255, 255],
                1.0,
            );
            let px_left = sample_dib_pixel(&dib, 9, 3)[0];
            intensities.push(px_left);
        }
        assert!(
            intensities[0] < intensities[1]
                && intensities[1] < intensities[2]
                && intensities[2] < intensities[3],
            "expected strictly monotonic subpixel ramp, got {intensities:?}"
        );
    }
}
