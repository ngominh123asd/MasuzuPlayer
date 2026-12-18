//! Windows integration boundary. Platform calls stay here so the player core
//! remains testable on every host.

use raw_window_handle::HasWindowHandle;
use std::path::Path;
use winit::window::Window;

pub const PRODUCT_NAME: &str = "Masuzu Player";

/// Compacts the C runtime heap and trims cold one-time initialization / shader
/// compiler pages (e.g. `igc64.dll`, `D3DCompiler_47.dll`, `naga`, or Shell
/// `IFileOpenDialog` DLLs) from the process working set so Task Manager only
/// reflects the active playback working set.
pub fn trim_process_working_set() {
    #[cfg(windows)]
    {
        use windows::Win32::System::Threading::GetCurrentProcess;
        #[link(name = "kernel32")]
        extern "system" {
            fn K32EmptyWorkingSet(process: *mut core::ffi::c_void) -> i32;
        }
        extern "C" {
            fn _heapmin() -> i32;
        }
        unsafe {
            let _ = _heapmin();
            let handle = GetCurrentProcess();
            let _ = K32EmptyWorkingSet(handle.0);
        }
    }
}

/// Returns the process's current working set in bytes (`0` on non-Windows).
pub fn process_working_set_bytes() -> u64 {
    #[cfg(windows)]
    {
        use windows::Win32::System::Threading::GetCurrentProcess;
        #[repr(C)]
        #[derive(Default)]
        struct ProcessMemoryCounters {
            cb: u32,
            page_fault_count: u32,
            peak_working_set_size: usize,
            working_set_size: usize,
            quota_peak_paged_pool_usage: usize,
            quota_paged_pool_usage: usize,
            quota_peak_non_paged_pool_usage: usize,
            quota_non_paged_pool_usage: usize,
            pagefile_usage: usize,
            peak_pagefile_usage: usize,
        }
        #[link(name = "kernel32")]
        extern "system" {
            fn K32GetProcessMemoryInfo(
                process: *mut core::ffi::c_void,
                ppsmem_counters: *mut ProcessMemoryCounters,
                cb: u32,
            ) -> i32;
        }
        let mut counters = ProcessMemoryCounters {
            cb: std::mem::size_of::<ProcessMemoryCounters>() as u32,
            ..Default::default()
        };
        unsafe {
            let handle = GetCurrentProcess();
            if K32GetProcessMemoryInfo(handle.0, &mut counters, counters.cb) != 0 {
                return counters.working_set_size as u64;
            }
        }
    }
    0
}

/// Scoped `timeBeginPeriod(1)` / `timeEndPeriod(1)` guard so 60 FPS animations
/// and scrolling marquees wake at exact 16.67 ms cadence instead of quantizing
/// to Windows' 15.6 ms default timer tick, while releasing immediately when idle.
#[derive(Default)]
pub struct HighResTimerGuard {
    active: bool,
}

impl HighResTimerGuard {
    pub fn set_active(&mut self, active: bool) {
        if self.active == active {
            return;
        }
        #[cfg(windows)]
        {
            #[link(name = "winmm")]
            extern "system" {
                fn timeBeginPeriod(uperiod: u32) -> u32;
                fn timeEndPeriod(uperiod: u32) -> u32;
            }
            unsafe {
                if active {
                    if timeBeginPeriod(1) == 0 {
                        self.active = true;
                    }
                    return;
                }
                let _ = timeEndPeriod(1);
            }
        }
        self.active = active;
    }
}

impl Drop for HighResTimerGuard {
    fn drop(&mut self) {
        self.set_active(false);
    }
}

pub const FILE_EXTENSIONS: &[&str] = &[
    "mp4", "mov", "mkv", "webm", "avi", "ts", "m4v", "mp3", "aac", "m4a", "flac", "wav", "ogg",
    "opus",
];
pub const AUDIO_EXTENSIONS: &[&str] = &["mp3", "aac", "m4a", "flac", "wav", "ogg", "opus"];
pub const SUBTITLE_EXTENSIONS: &[&str] = &["srt", "ass", "ssa", "vtt", "sub"];

#[derive(Debug, Clone)]
pub enum MenuItem {
    Action {
        id: u32,
        label: String,
        checked: bool,
        enabled: bool,
    },
    Submenu {
        label: String,
        items: Vec<MenuItem>,
    },
    Separator,
}

#[cfg(windows)]
static ORIG_WNDPROC: std::sync::atomic::AtomicIsize = std::sync::atomic::AtomicIsize::new(0);
#[cfg(windows)]
static POPUP_ORIG_WNDPROC: std::sync::atomic::AtomicIsize = std::sync::atomic::AtomicIsize::new(0);
#[cfg(windows)]
static CACHED_BIG_ICON: std::sync::atomic::AtomicIsize = std::sync::atomic::AtomicIsize::new(0);
#[cfg(windows)]
static CACHED_SMALL_ICON: std::sync::atomic::AtomicIsize = std::sync::atomic::AtomicIsize::new(0);
#[cfg(windows)]
static IS_FULLSCREEN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
#[cfg(windows)]
static LOCK_VERTICAL_RESIZE: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);
#[cfg(windows)]
static LOCKED_HEIGHT_PX: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(0);
#[cfg(windows)]
static VIDEO_HOST_HWND: std::sync::atomic::AtomicIsize = std::sync::atomic::AtomicIsize::new(0);
#[cfg(windows)]
static HUD_OVERLAY_HWND: std::sync::atomic::AtomicIsize = std::sync::atomic::AtomicIsize::new(0);
#[cfg(windows)]
static HUD_OVERLAY_WANT_VISIBLE: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);
#[cfg(windows)]
static ATTACHED_TOPMOST: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

#[cfg(windows)]
unsafe fn sync_attached_surfaces(main_hwnd: windows::Win32::Foundation::HWND) {
    use std::sync::atomic::Ordering;
    use windows::Win32::Foundation::{HWND, POINT, RECT};
    use windows::Win32::Graphics::Gdi::ClientToScreen;
    use windows::Win32::UI::WindowsAndMessaging::{
        GetClientRect, GetWindow, GetWindowLongW, GetWindowRect, IsIconic, IsWindowVisible,
        SetWindowPos, ShowWindow, GWL_EXSTYLE, GW_HWNDPREV, HWND_NOTOPMOST, HWND_TOP,
        HWND_TOPMOST, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOOWNERZORDER, SWP_NOSIZE, SWP_NOZORDER,
        SWP_SHOWWINDOW, SW_HIDE, WS_EX_TOPMOST,
    };

    let mut client = RECT::default();
    if GetClientRect(main_hwnd, &mut client).is_err() {
        return;
    }
    let cw = (client.right - client.left).max(1);
    let ch = (client.bottom - client.top).max(1);
    let mut origin = POINT { x: 0, y: 0 };
    let _ = ClientToScreen(main_hwnd, &mut origin);
    let iconic = IsIconic(main_hwnd).as_bool();
    let main_visible = IsWindowVisible(main_hwnd).as_bool();

    let video_raw = VIDEO_HOST_HWND.load(Ordering::Relaxed);
    if video_raw != 0 {
        let video_hwnd = HWND(video_raw as *mut _);
        let mut vrect = RECT::default();
        let size_differs = GetClientRect(video_hwnd, &mut vrect).is_err()
            || (vrect.right - vrect.left) != cw
            || (vrect.bottom - vrect.top) != ch;
        if size_differs {
            let _ = SetWindowPos(
                video_hwnd,
                None,
                0,
                0,
                cw,
                ch,
                SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
    }

    let hud_raw = HUD_OVERLAY_HWND.load(Ordering::Relaxed);
    if hud_raw != 0 {
        let hud_hwnd = HWND(hud_raw as *mut _);
        let want = !iconic && main_visible && HUD_OVERLAY_WANT_VISIBLE.load(Ordering::Relaxed);
        let currently_visible = IsWindowVisible(hud_hwnd).as_bool();
        let mut hrect = RECT::default();
        let same_rect = GetWindowRect(hud_hwnd, &mut hrect).is_ok()
            && hrect.left == origin.x
            && hrect.top == origin.y
            && (hrect.right - hrect.left) == cw
            && (hrect.bottom - hrect.top) == ch;

        if !want {
            if currently_visible {
                let _ = ShowWindow(hud_hwnd, SW_HIDE);
            }
            if !iconic && !same_rect {
                let _ = SetWindowPos(
                    hud_hwnd,
                    None,
                    origin.x,
                    origin.y,
                    cw,
                    ch,
                    SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOOWNERZORDER,
                );
            }
            return;
        }

        let main_topmost = (GetWindowLongW(main_hwnd, GWL_EXSTYLE) & (WS_EX_TOPMOST.0 as i32)) != 0;
        let want_topmost = main_topmost || ATTACHED_TOPMOST.load(Ordering::Relaxed);
        let hud_topmost = (GetWindowLongW(hud_hwnd, GWL_EXSTYLE) & (WS_EX_TOPMOST.0 as i32)) != 0;
        if want_topmost != hud_topmost {
            let _ = SetWindowPos(
                hud_hwnd,
                if want_topmost { HWND_TOPMOST } else { HWND_NOTOPMOST },
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOOWNERZORDER,
            );
        }

        let prev = GetWindow(main_hwnd, GW_HWNDPREV).unwrap_or_default();
        let need_zorder = prev != hud_hwnd;
        if !same_rect || need_zorder || !currently_visible {
            let mut flags = SWP_NOACTIVATE | SWP_NOOWNERZORDER;
            if !currently_visible {
                flags |= SWP_SHOWWINDOW;
            }
            let insert_after = if !need_zorder {
                flags |= SWP_NOZORDER;
                HWND::default()
            } else if prev.0.is_null() {
                if want_topmost { HWND_TOPMOST } else { HWND_TOP }
            } else {
                let prev_topmost =
                    (GetWindowLongW(prev, GWL_EXSTYLE) & (WS_EX_TOPMOST.0 as i32)) != 0;
                if prev_topmost && !want_topmost {
                    HWND_TOP
                } else {
                    prev
                }
            };
            let _ = SetWindowPos(hud_hwnd, insert_after, origin.x, origin.y, cw, ch, flags);
        }
    }
}

#[cfg(windows)]
const CLASSIC_FRAME_MASK: u32 = windows::Win32::UI::WindowsAndMessaging::WS_CAPTION.0
    | windows::Win32::UI::WindowsAndMessaging::WS_DLGFRAME.0
    | windows::Win32::UI::WindowsAndMessaging::WS_BORDER.0;

#[cfg(windows)]
unsafe extern "system" fn borderless_wndproc(
    hwnd: windows::Win32::Foundation::HWND,
    msg: u32,
    wparam: windows::Win32::Foundation::WPARAM,
    lparam: windows::Win32::Foundation::LPARAM,
) -> windows::Win32::Foundation::LRESULT {
    use std::sync::atomic::Ordering;
    use windows::Win32::Foundation::{LPARAM, LRESULT, RECT};
    use windows::Win32::Graphics::Gdi::{
        GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        CallWindowProcW, DefWindowProcW, GetWindowRect, IsZoomed, GWL_STYLE, HTBOTTOM,
        HTBOTTOMLEFT, HTBOTTOMRIGHT, HTCLIENT, HTLEFT, HTRIGHT, HTTOP, HTTOPLEFT, HTTOPRIGHT,
        ICON_SMALL, ICON_SMALL2, MINMAXINFO, NCCALCSIZE_PARAMS, SC_MAXIMIZE, STYLESTRUCT,
        WM_ACTIVATE, WM_ERASEBKGND, WM_GETICON, WM_GETMINMAXINFO, WM_NCACTIVATE, WM_NCCALCSIZE,
        WM_NCHITTEST, WM_NCLBUTTONDBLCLK, WM_NCPAINT, WM_SIZE, WM_STYLECHANGING, WM_SYSCOMMAND,
        WM_WINDOWPOSCHANGED, WNDPROC, WS_MAXIMIZEBOX,
    };

    let orig = ORIG_WNDPROC.load(Ordering::Relaxed);
    let orig_fn: WNDPROC = if orig != 0 {
        Some(std::mem::transmute::<
            isize,
            unsafe extern "system" fn(
                windows::Win32::Foundation::HWND,
                u32,
                windows::Win32::Foundation::WPARAM,
                LPARAM,
            ) -> LRESULT,
        >(orig))
    } else {
        None
    };

    let call_orig = || {
        if orig_fn.is_some() {
            CallWindowProcW(orig_fn, hwnd, msg, wparam, lparam)
        } else {
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
    };

    match msg {
        // Permanently block Windows or winit from ever re-attaching WS_CAPTION,
        // WS_DLGFRAME, or WS_BORDER to the HWND. Without WS_CAPTION, Windows is
        // structurally incapable of ever painting a Vista/Aero Basic title bar.
        WM_STYLECHANGING => {
            if wparam.0 as i32 == GWL_STYLE.0 && lparam.0 != 0 {
                let styles = &mut *(lparam.0 as *mut STYLESTRUCT);
                styles.styleNew &= !CLASSIC_FRAME_MASK;
                if LOCK_VERTICAL_RESIZE.load(Ordering::Relaxed) {
                    // Never allow winit or Windows (e.g. during Always-on-Top
                    // style refreshes) to re-attach WS_MAXIMIZEBOX in audio mode.
                    styles.styleNew &= !WS_MAXIMIZEBOX.0;
                }
            }
            call_orig()
        }
        // Strictly enforce height lock in audio-only mode against Aero Snap,
        // manual vertical resize, Win+Up, and Windows style updates.
        WM_GETMINMAXINFO => {
            let res = call_orig();
            if LOCK_VERTICAL_RESIZE.load(Ordering::Relaxed) && lparam.0 != 0 {
                let locked_h = LOCKED_HEIGHT_PX.load(Ordering::Relaxed);
                if locked_h > 0 {
                    let mmi = &mut *(lparam.0 as *mut MINMAXINFO);
                    mmi.ptMinTrackSize.y = locked_h;
                    mmi.ptMaxTrackSize.y = locked_h;
                    mmi.ptMaxSize.y = locked_h;
                }
            }
            res
        }
        WM_SYSCOMMAND => {
            if LOCK_VERTICAL_RESIZE.load(Ordering::Relaxed)
                && ((wparam.0 as u32) & 0xFFF0) == SC_MAXIMIZE
            {
                return LRESULT(0);
            }
            call_orig()
        }
        WM_NCLBUTTONDBLCLK => {
            if LOCK_VERTICAL_RESIZE.load(Ordering::Relaxed) {
                return LRESULT(0);
            }
            call_orig()
        }
        // Keep 100% of the window rectangle as DX12 client area (zero white
        // non-client border). When maximized via Aero Snap, clamp to the monitor
        // work area so edges do not clip off-screen.
        WM_NCCALCSIZE => {
            if wparam.0 != 0 && lparam.0 != 0 && IsZoomed(hwnd).as_bool() {
                let monitor = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
                let mut info = MONITORINFO {
                    cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                    ..Default::default()
                };
                if GetMonitorInfoW(monitor, &mut info).as_bool() {
                    let params = &mut *(lparam.0 as *mut NCCALCSIZE_PARAMS);
                    params.rgrc[0] = info.rcWork;
                }
            }
            LRESULT(0)
        }
        WM_NCPAINT => LRESULT(0),
        // Prevent GDI from ever flashing a white/gray background brush during
        // resize, focus transitions, or file-picker overlap.
        WM_ERASEBKGND => LRESULT(1),
        // Accept activation changes without invoking DefWindowProcW so Windows
        // never repaints a non-client frame when dialogs open or focus changes.
        WM_NCACTIVATE => LRESULT(1),
        // Provide smooth border/corner resizing directly because WM_NCCALCSIZE
        // exposes the full window rectangle as client area.
        WM_NCHITTEST => {
            if !IS_FULLSCREEN.load(Ordering::Relaxed) && !IsZoomed(hwnd).as_bool() {
                let mut rect = RECT::default();
                if GetWindowRect(hwnd, &mut rect).is_ok() {
                    let x = (lparam.0 as i32 & 0xFFFF) as i16 as i32;
                    let y = ((lparam.0 as i32 >> 16) & 0xFFFF) as i16 as i32;
                    let edge = 7;
                    let top_edge = 4;
                    let left = x < rect.left + edge;
                    let right = x >= rect.right - edge;
                    let lock_v = LOCK_VERTICAL_RESIZE.load(Ordering::Relaxed);
                    let top = !lock_v && y < rect.top + top_edge;
                    let bottom = !lock_v && y >= rect.bottom - edge;
                    let hit = match (left, right, top, bottom) {
                        (true, _, true, _) => HTTOPLEFT,
                        (_, true, true, _) => HTTOPRIGHT,
                        (true, _, _, true) => HTBOTTOMLEFT,
                        (_, true, _, true) => HTBOTTOMRIGHT,
                        (true, _, _, _) => HTLEFT,
                        (_, true, _, _) => HTRIGHT,
                        (_, _, true, _) => HTTOP,
                        (_, _, _, true) => HTBOTTOM,
                        _ => HTCLIENT,
                    };
                    return LRESULT(hit as isize);
                }
            }
            LRESULT(HTCLIENT as isize)
        }
        WM_GETICON => {
            let kind = wparam.0 as u32;
            let cached = if kind == ICON_SMALL || kind == ICON_SMALL2 {
                CACHED_SMALL_ICON.load(Ordering::Relaxed)
            } else {
                CACHED_BIG_ICON.load(Ordering::Relaxed)
            };
            if cached != 0 {
                return LRESULT(cached);
            }
            call_orig()
        }
        WM_ACTIVATE => {
            let res = call_orig();
            if (wparam.0 & 0xFFFF) != 0 {
                sync_attached_surfaces(hwnd);
            }
            res
        }
        WM_WINDOWPOSCHANGED | WM_SIZE => {
            let res = call_orig();
            sync_attached_surfaces(hwnd);
            res
        }
        _ => call_orig(),
    }
}

#[cfg(windows)]
unsafe extern "system" fn popup_wndproc(
    hwnd: windows::Win32::Foundation::HWND,
    msg: u32,
    wparam: windows::Win32::Foundation::WPARAM,
    lparam: windows::Win32::Foundation::LPARAM,
) -> windows::Win32::Foundation::LRESULT {
    use std::sync::atomic::Ordering;
    use windows::Win32::Foundation::{LPARAM, LRESULT};
    use windows::Win32::UI::WindowsAndMessaging::{
        CallWindowProcW, DefWindowProcW, GWL_STYLE, HTCLIENT, STYLESTRUCT, WM_ERASEBKGND,
        WM_NCACTIVATE, WM_NCCALCSIZE, WM_NCHITTEST, WM_NCPAINT, WM_STYLECHANGING, WNDPROC,
        WS_THICKFRAME,
    };

    let orig = POPUP_ORIG_WNDPROC.load(Ordering::Relaxed);
    let orig_fn: WNDPROC = if orig != 0 {
        Some(std::mem::transmute::<
            isize,
            unsafe extern "system" fn(
                windows::Win32::Foundation::HWND,
                u32,
                windows::Win32::Foundation::WPARAM,
                LPARAM,
            ) -> LRESULT,
        >(orig))
    } else {
        None
    };
    let call_orig = || {
        if orig_fn.is_some() {
            CallWindowProcW(orig_fn, hwnd, msg, wparam, lparam)
        } else {
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
    };

    match msg {
        WM_STYLECHANGING => {
            if wparam.0 as i32 == GWL_STYLE.0 && lparam.0 != 0 {
                let styles = &mut *(lparam.0 as *mut STYLESTRUCT);
                styles.styleNew &= !(CLASSIC_FRAME_MASK | WS_THICKFRAME.0);
            }
            call_orig()
        }
        WM_NCCALCSIZE => LRESULT(0),
        WM_NCPAINT => LRESULT(0),
        WM_ERASEBKGND => LRESULT(1),
        WM_NCACTIVATE => LRESULT(1),
        WM_NCHITTEST => LRESULT(HTCLIENT as isize),
        _ => call_orig(),
    }
}

/// Configures a secondary borderless floating window used to render the custom
/// macOS frosted-glass popover menu outside compact audio-only player windows.
pub fn configure_popup_window(popup: &Window, owner: &Window) {
    popup.set_decorations(false);
    popup.set_resizable(false);
    #[cfg(windows)]
    {
        use std::sync::atomic::Ordering;
        use windows::Win32::Foundation::{COLORREF, HWND};
        use windows::Win32::Graphics::Dwm::{
            DwmExtendFrameIntoClientArea, DwmSetWindowAttribute, DWMWA_TRANSITIONS_FORCEDISABLED,
            DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND,
        };
        use windows::Win32::UI::Controls::MARGINS;
        use windows::Win32::UI::WindowsAndMessaging::{
            GetWindowLongW, SetLayeredWindowAttributes, SetWindowLongPtrW, SetWindowLongW,
            SetWindowPos, GWLP_HWNDPARENT, GWLP_WNDPROC, GWL_EXSTYLE, GWL_STYLE, LWA_ALPHA,
            SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER,
            WS_CLIPCHILDREN, WS_CLIPSIBLINGS, WS_EX_APPWINDOW, WS_EX_LAYERED, WS_EX_TOOLWINDOW,
            WS_MAXIMIZEBOX, WS_MINIMIZEBOX, WS_POPUP, WS_SYSMENU, WS_THICKFRAME,
        };

        let Ok(popup_handle) = popup.window_handle() else {
            return;
        };
        let raw_window_handle::RawWindowHandle::Win32(p_win32) = popup_handle.as_raw() else {
            return;
        };
        let hwnd = HWND(p_win32.hwnd.get() as *mut _);
        let owner_hwnd = owner.window_handle().ok().and_then(|h| {
            if let raw_window_handle::RawWindowHandle::Win32(o) = h.as_raw() {
                Some(o.hwnd.get())
            } else {
                None
            }
        });
        let pref = DWMWCP_ROUND;
        let dark_mode: i32 = 1;
        let disable_transitions: i32 = 1;
        let shadow_margins = MARGINS {
            cxLeftWidth: 0,
            cxRightWidth: 0,
            cyTopHeight: 0,
            cyBottomHeight: 1,
        };
        unsafe {
            let prev = SetWindowLongPtrW(
                hwnd,
                GWLP_WNDPROC,
                popup_wndproc as *const () as usize as isize,
            );
            if prev != 0 && prev != (popup_wndproc as *const () as usize as isize) {
                POPUP_ORIG_WNDPROC.store(prev, Ordering::Relaxed);
            }
            if let Some(owner_raw) = owner_hwnd {
                let _ = SetWindowLongPtrW(hwnd, GWLP_HWNDPARENT, owner_raw);
            }
            let style = GetWindowLongW(hwnd, GWL_STYLE);
            let strip = (CLASSIC_FRAME_MASK
                | WS_THICKFRAME.0
                | WS_SYSMENU.0
                | WS_MINIMIZEBOX.0
                | WS_MAXIMIZEBOX.0) as i32;
            let clean_style =
                (style & !strip) | (WS_POPUP.0 | WS_CLIPCHILDREN.0 | WS_CLIPSIBLINGS.0) as i32;
            let _ = SetWindowLongW(hwnd, GWL_STYLE, clean_style);
            let ex = GetWindowLongW(hwnd, GWL_EXSTYLE);
            let clean_ex = (ex & !(WS_EX_APPWINDOW.0 as i32))
                | (WS_EX_TOOLWINDOW.0 | WS_EX_LAYERED.0) as i32;
            let _ = SetWindowLongW(hwnd, GWL_EXSTYLE, clean_ex);
            let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), 0, LWA_ALPHA);
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_WINDOW_CORNER_PREFERENCE,
                &pref as *const _ as *const _,
                std::mem::size_of_val(&pref) as u32,
            );
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_USE_IMMERSIVE_DARK_MODE,
                &dark_mode as *const _ as *const _,
                std::mem::size_of_val(&dark_mode) as u32,
            );
            // Disable Windows 11's built-in DWM ShowWindow/HideWindow transition
            // so it never collides with our 120Hz Apple ease-out open/close glide.
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_TRANSITIONS_FORCEDISABLED,
                &disable_transitions as *const _ as *const _,
                std::mem::size_of_val(&disable_transitions) as u32,
            );
            let _ = DwmExtendFrameIntoClientArea(hwnd, &shadow_margins);
            let _ = SetWindowPos(
                hwnd,
                None,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
            );
        }
    }
}

pub fn position_popup_window(
    popup: &Window,
    rect: (i32, i32, i32, i32),
    topmost: bool,
    size_changed: bool,
    zorder_changed: bool,
) {
    let (x, y, w, h) = rect;
    #[cfg(windows)]
    {
        use windows::Win32::Foundation::HWND;
        use windows::Win32::UI::WindowsAndMessaging::{
            SetWindowPos, HWND_TOP, HWND_TOPMOST, SWP_NOACTIVATE, SWP_NOOWNERZORDER, SWP_NOSIZE,
            SWP_NOZORDER,
        };
        if let Ok(handle) = popup.window_handle() {
            if let raw_window_handle::RawWindowHandle::Win32(win32) = handle.as_raw() {
                let hwnd = HWND(win32.hwnd.get() as *mut _);
                let mut flags = SWP_NOACTIVATE | SWP_NOOWNERZORDER;
                if !size_changed {
                    flags |= SWP_NOSIZE;
                }
                if !zorder_changed {
                    flags |= SWP_NOZORDER;
                }
                unsafe {
                    let _ = SetWindowPos(
                        hwnd,
                        if topmost { HWND_TOPMOST } else { HWND_TOP },
                        x,
                        y,
                        w.max(1),
                        h.max(1),
                        flags,
                    );
                }
            }
        }
    }
    #[cfg(not(windows))]
    {
        let _ = (topmost, zorder_changed);
        if size_changed {
            let _ = popup.request_inner_size(winit::dpi::PhysicalSize::new(
                w.max(1) as u32,
                h.max(1) as u32,
            ));
        }
        popup.set_outer_position(winit::dpi::PhysicalPosition::new(x, y));
    }
}

/// Smoothly updates the whole-window opacity of the floating macOS popover
/// using DWM GPU-composited LWA_ALPHA so fade-in and fade-out match video mode.
pub fn set_popup_opacity(popup: &Window, opacity: f32) {
    #[cfg(windows)]
    {
        use windows::Win32::Foundation::{COLORREF, HWND};
        use windows::Win32::UI::WindowsAndMessaging::{SetLayeredWindowAttributes, LWA_ALPHA};
        if let Ok(handle) = popup.window_handle() {
            if let raw_window_handle::RawWindowHandle::Win32(win32) = handle.as_raw() {
                let hwnd = HWND(win32.hwnd.get() as *mut _);
                let alpha = (opacity.clamp(0.0, 1.0) * 255.0).round() as u8;
                unsafe {
                    let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), alpha, LWA_ALPHA);
                }
            }
        }
    }
    #[cfg(not(windows))]
    let _ = (popup, opacity);
}

/// Returns true if the current OS foreground window is either the main player
/// window or its floating macOS popover window.
pub fn is_app_or_popup_foreground(main: &Window, popup: &Window) -> bool {
    #[cfg(windows)]
    {
        use windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow;
        let fg = unsafe { GetForegroundWindow() };
        if fg.0.is_null() {
            return false;
        }
        let matches = |w: &Window| {
            w.window_handle().ok().is_some_and(|h| {
                if let raw_window_handle::RawWindowHandle::Win32(win32) = h.as_raw() {
                    win32.hwnd.get() == fg.0 as isize
                } else {
                    false
                }
            })
        };
        matches(main) || matches(popup)
    }
    #[cfg(not(windows))]
    {
        main.has_focus() || popup.has_focus()
    }
}

pub fn focus_popup_window(popup: &Window) {
    #[cfg(windows)]
    {
        use windows::Win32::Foundation::HWND;
        use windows::Win32::UI::Input::KeyboardAndMouse::SetFocus;
        use windows::Win32::UI::WindowsAndMessaging::SetForegroundWindow;
        if let Ok(handle) = popup.window_handle() {
            if let raw_window_handle::RawWindowHandle::Win32(win32) = handle.as_raw() {
                let hwnd = HWND(win32.hwnd.get() as *mut _);
                unsafe {
                    let _ = SetForegroundWindow(hwnd);
                    let _ = SetFocus(hwnd);
                }
            }
        }
    }
    #[cfg(not(windows))]
    {
        popup.focus_window();
    }
}

pub fn configure_window(window: &Window) {
    window.set_title(PRODUCT_NAME);
    window.set_decorations(false);
    window.set_resizable(true);
    #[cfg(windows)]
    {
        use std::sync::atomic::Ordering;
        use windows::core::PCWSTR;
        use windows::Win32::Graphics::Dwm::{
            DwmExtendFrameIntoClientArea, DwmSetWindowAttribute, DWMWA_USE_IMMERSIVE_DARK_MODE,
            DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND,
        };
        use windows::Win32::System::LibraryLoader::{
            GetModuleHandleW, GetProcAddress, LoadLibraryW,
        };
        use windows::Win32::UI::Controls::MARGINS;
        use windows::Win32::UI::Shell::SetCurrentProcessExplicitAppUserModelID;
        use windows::Win32::UI::WindowsAndMessaging::{
            GetWindowLongW, LoadImageW, SendMessageW, SetClassLongPtrW, SetWindowLongPtrW,
            SetWindowLongW, SetWindowPos, GCLP_HICON, GCLP_HICONSM, GWLP_WNDPROC, GWL_EXSTYLE,
            GWL_STYLE, ICON_BIG, ICON_SMALL, IMAGE_ICON, LR_DEFAULTSIZE, LR_SHARED, SWP_FRAMECHANGED,
            SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, WM_SETICON, WS_CLIPCHILDREN,
            WS_CLIPSIBLINGS, WS_EX_APPWINDOW, WS_MAXIMIZEBOX, WS_MINIMIZEBOX, WS_POPUP, WS_SYSMENU,
            WS_THICKFRAME,
        };
        unsafe {
            let app_id: Vec<u16> = "com.masuzu.player\0".encode_utf16().collect();
            let _ = SetCurrentProcessExplicitAppUserModelID(PCWSTR(app_id.as_ptr()));
        }

        // Enable Windows 11 dark-mode native dialogs so Open File dialogs
        // match the dark macOS QuickTime chrome.
        unsafe {
            let uxtheme_name: Vec<u16> = "uxtheme.dll\0".encode_utf16().collect();
            if let Ok(module) = LoadLibraryW(PCWSTR(uxtheme_name.as_ptr())) {
                if let Some(set_mode) = GetProcAddress(module, windows::core::PCSTR(135 as *const u8))
                {
                    let func: unsafe extern "system" fn(i32) -> i32 = std::mem::transmute(set_mode);
                    let _ = func(2); // ForceDark
                }
                if let Some(flush) = GetProcAddress(module, windows::core::PCSTR(136 as *const u8)) {
                    let func: unsafe extern "system" fn() = std::mem::transmute(flush);
                    func();
                }
            }
        }

        if let Ok(hwnd) = window.window_handle() {
            if let raw_window_handle::RawWindowHandle::Win32(handle) = hwnd.as_raw() {
                let hwnd = windows::Win32::Foundation::HWND(handle.hwnd.get() as *mut _);
                let preference = DWMWCP_ROUND;
                let dark_mode: i32 = 1;
                let shadow_margins = MARGINS {
                    cxLeftWidth: 0,
                    cxRightWidth: 0,
                    cyTopHeight: 0,
                    cyBottomHeight: 1,
                };
                unsafe {
                    let prev = SetWindowLongPtrW(
                        hwnd,
                        GWLP_WNDPROC,
                        borderless_wndproc as *const () as usize as isize,
                    );
                    if prev != 0 && prev != (borderless_wndproc as *const () as usize as isize) {
                        ORIG_WNDPROC.store(prev, Ordering::Relaxed);
                    }
                    // Strip WS_CAPTION | WS_DLGFRAME | WS_BORDER permanently while
                    // keeping WS_THICKFRAME + WS_MINIMIZEBOX + WS_MAXIMIZEBOX + WS_SYSMENU
                    // for native Win11 shadow, Aero Snap, and taskbar minimize/restore.
                    let style = GetWindowLongW(hwnd, GWL_STYLE);
                    let borderless_style = (style & !(CLASSIC_FRAME_MASK as i32))
                        | (WS_POPUP.0
                            | WS_THICKFRAME.0
                            | WS_MINIMIZEBOX.0
                            | WS_MAXIMIZEBOX.0
                            | WS_SYSMENU.0
                            | WS_CLIPCHILDREN.0
                            | WS_CLIPSIBLINGS.0) as i32;
                    let _ = SetWindowLongW(hwnd, GWL_STYLE, borderless_style);
                    let ex_style = GetWindowLongW(hwnd, GWL_EXSTYLE);
                    let _ = SetWindowLongW(
                        hwnd,
                        GWL_EXSTYLE,
                        ex_style | (WS_EX_APPWINDOW.0 as i32),
                    );
                    let _ = DwmSetWindowAttribute(
                        hwnd,
                        DWMWA_WINDOW_CORNER_PREFERENCE,
                        &preference as *const _ as *const _,
                        std::mem::size_of_val(&preference) as u32,
                    );
                    let _ = DwmSetWindowAttribute(
                        hwnd,
                        DWMWA_USE_IMMERSIVE_DARK_MODE,
                        &dark_mode as *const _ as *const _,
                        std::mem::size_of_val(&dark_mode) as u32,
                    );
                    let _ = DwmExtendFrameIntoClientArea(hwnd, &shadow_margins);
                    let _ = SetWindowPos(
                        hwnd,
                        None,
                        0,
                        0,
                        0,
                        0,
                        SWP_NOMOVE
                            | SWP_NOSIZE
                            | SWP_NOZORDER
                            | SWP_NOACTIVATE
                            | SWP_FRAMECHANGED,
                    );
                    // Apply the embedded multi-resolution ICO resource (ID 1) to both
                    // ICON_BIG (taskbar / Alt+Tab) and ICON_SMALL.
                    if let Ok(instance) = GetModuleHandleW(None) {
                        let hinst = windows::Win32::Foundation::HINSTANCE::from(instance);
                        let icon_res = PCWSTR(std::ptr::without_provenance::<u16>(1));
                        if let Ok(big_icon) = LoadImageW(
                            hinst,
                            icon_res,
                            IMAGE_ICON,
                            0,
                            0,
                            LR_DEFAULTSIZE | LR_SHARED,
                        ) {
                            CACHED_BIG_ICON.store(big_icon.0 as isize, Ordering::Relaxed);
                            let _ = SetClassLongPtrW(hwnd, GCLP_HICON, big_icon.0 as isize);
                            let _ = SendMessageW(
                                hwnd,
                                WM_SETICON,
                                windows::Win32::Foundation::WPARAM(ICON_BIG as usize),
                                windows::Win32::Foundation::LPARAM(big_icon.0 as isize),
                            );
                        }
                        if let Ok(small_icon) = LoadImageW(
                            hinst,
                            icon_res,
                            IMAGE_ICON,
                            16,
                            16,
                            LR_SHARED,
                        ) {
                            CACHED_SMALL_ICON.store(small_icon.0 as isize, Ordering::Relaxed);
                            let _ = SetClassLongPtrW(hwnd, GCLP_HICONSM, small_icon.0 as isize);
                            let _ = SendMessageW(
                                hwnd,
                                WM_SETICON,
                                windows::Win32::Foundation::WPARAM(ICON_SMALL as usize),
                                windows::Win32::Foundation::LPARAM(small_icon.0 as isize),
                            );
                        }
                    }
                }
            }
        }
    }
}

#[cfg(windows)]
pub fn show_popup_menu(
    window: &Window,
    client_x: i32,
    client_y: i32,
    items: &[MenuItem],
) -> Option<u32> {
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::{HWND, LPARAM, POINT, WPARAM};
    use windows::Win32::Graphics::Gdi::ClientToScreen;
    use windows::Win32::UI::Input::KeyboardAndMouse::ReleaseCapture;
    use windows::Win32::UI::WindowsAndMessaging::{
        AppendMenuW, CreatePopupMenu, DestroyMenu, PostMessageW, SetForegroundWindow,
        TrackPopupMenuEx, HMENU, MF_CHECKED, MF_GRAYED, MF_POPUP, MF_SEPARATOR, MF_STRING,
        MF_UNCHECKED, TPM_LEFTALIGN, TPM_NONOTIFY, TPM_RETURNCMD, TPM_RIGHTBUTTON, TPM_TOPALIGN,
        WM_NULL,
    };

    fn populate(menu: HMENU, items: &[MenuItem], submenus: &mut Vec<HMENU>) {
        for item in items {
            match item {
                MenuItem::Separator => unsafe {
                    let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
                },
                MenuItem::Action {
                    id,
                    label,
                    checked,
                    enabled,
                } => {
                    let wide: Vec<u16> = label.encode_utf16().chain(std::iter::once(0)).collect();
                    let mut flags = MF_STRING | if *checked { MF_CHECKED } else { MF_UNCHECKED };
                    if !enabled {
                        flags |= MF_GRAYED;
                    }
                    unsafe {
                        let _ = AppendMenuW(menu, flags, *id as usize, PCWSTR(wide.as_ptr()));
                    }
                }
                MenuItem::Submenu { label, items } => unsafe {
                    if let Ok(sub) = CreatePopupMenu() {
                        populate(sub, items, submenus);
                        let wide: Vec<u16> =
                            label.encode_utf16().chain(std::iter::once(0)).collect();
                        let _ = AppendMenuW(menu, MF_POPUP, sub.0 as usize, PCWSTR(wide.as_ptr()));
                        submenus.push(sub);
                    }
                },
            }
        }
    }

    let handle = window.window_handle().ok()?;
    let raw_window_handle::RawWindowHandle::Win32(win32) = handle.as_raw() else {
        return None;
    };
    let hwnd = HWND(win32.hwnd.get() as *mut _);
    let mut pt = POINT {
        x: client_x,
        y: client_y,
    };
    unsafe {
        let _ = ReleaseCapture();
        let _ = ClientToScreen(hwnd, &mut pt);
        let menu = CreatePopupMenu().ok()?;
        let mut submenus = Vec::new();
        populate(menu, items, &mut submenus);
        let _ = SetForegroundWindow(hwnd);
        let flags =
            (TPM_LEFTALIGN | TPM_TOPALIGN | TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON).0;
        let selected = TrackPopupMenuEx(menu, flags, pt.x, pt.y, hwnd, None);
        // Win32 requirement: post a benign WM_NULL after TrackPopupMenuEx so
        // clicking outside always dismisses the menu cleanly.
        let _ = PostMessageW(hwnd, WM_NULL, WPARAM(0), LPARAM(0));
        let _ = DestroyMenu(menu);
        if selected.0 > 0 {
            Some(selected.0 as u32)
        } else {
            None
        }
    }
}

#[cfg(not(windows))]
pub fn show_popup_menu(
    _window: &Window,
    _client_x: i32,
    _client_y: i32,
    _items: &[MenuItem],
) -> Option<u32> {
    None
}

pub fn reveal_in_explorer(path: &Path) {
    #[cfg(windows)]
    {
        let arg = format!("/select,\"{}\"", path.display());
        let _ = std::process::Command::new("explorer.exe")
            .arg(arg)
            .spawn();
    }
    #[cfg(not(windows))]
    let _ = path;
}

pub fn open_with_default_app(path: &Path) {
    #[cfg(windows)]
    {
        use windows::core::PCWSTR;
        use windows::Win32::UI::Shell::ShellExecuteW;
        use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
        let verb: Vec<u16> = "open\0".encode_utf16().collect();
        let file: Vec<u16> = path
            .as_os_str()
            .to_string_lossy()
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        unsafe {
            let _ = ShellExecuteW(
                None,
                PCWSTR(verb.as_ptr()),
                PCWSTR(file.as_ptr()),
                None,
                None,
                SW_SHOWNORMAL,
            );
        }
    }
    #[cfg(not(windows))]
    let _ = path;
}

pub fn copy_text_to_clipboard(text: &str) -> bool {
    #[cfg(windows)]
    {
        use windows::Win32::Foundation::HANDLE;
        use windows::Win32::System::DataExchange::{
            CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData,
        };
        use windows::Win32::System::Memory::{
            GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE,
        };
        const CF_UNICODETEXT: u32 = 13;
        let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
        let bytes = wide.len() * std::mem::size_of::<u16>();
        unsafe {
            if OpenClipboard(None).is_err() {
                return false;
            }
            let _ = EmptyClipboard();
            let result = if let Ok(hmem) = GlobalAlloc(GMEM_MOVEABLE, bytes) {
                let ptr = GlobalLock(hmem);
                if !ptr.is_null() {
                    std::ptr::copy_nonoverlapping(wide.as_ptr(), ptr.cast::<u16>(), wide.len());
                    let _ = GlobalUnlock(hmem);
                    SetClipboardData(CF_UNICODETEXT, HANDLE(hmem.0)).is_ok()
                } else {
                    false
                }
            } else {
                false
            };
            let _ = CloseClipboard();
            result
        }
    }
    #[cfg(not(windows))]
    {
        let _ = text;
        false
    }
}

pub fn copy_file_to_clipboard(path: &Path) -> bool {
    #[cfg(windows)]
    {
        use windows::Win32::Foundation::{HANDLE, POINT};
        use windows::Win32::System::DataExchange::{
            CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData,
        };
        use windows::Win32::System::Memory::{
            GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE, GMEM_ZEROINIT,
        };
        use windows::Win32::UI::Shell::DROPFILES;
        const CF_HDROP: u32 = 15;
        let canonical = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        let path_str = canonical.to_string_lossy();
        let clean = path_str.strip_prefix(r"\\?\").unwrap_or(&path_str);
        // Double NUL-terminated UTF-16 file list required by CF_HDROP.
        let wide: Vec<u16> = clean.encode_utf16().chain([0u16, 0u16]).collect();
        let header_size = std::mem::size_of::<DROPFILES>();
        let total_bytes = header_size + wide.len() * std::mem::size_of::<u16>();
        unsafe {
            if OpenClipboard(None).is_err() {
                return false;
            }
            let _ = EmptyClipboard();
            let result = if let Ok(hmem) = GlobalAlloc(GMEM_MOVEABLE | GMEM_ZEROINIT, total_bytes) {
                let ptr = GlobalLock(hmem);
                if !ptr.is_null() {
                    let header = DROPFILES {
                        pFiles: header_size as u32,
                        pt: POINT { x: 0, y: 0 },
                        fNC: false.into(),
                        fWide: true.into(),
                    };
                    std::ptr::write(ptr.cast::<DROPFILES>(), header);
                    let dst = ptr.cast::<u8>().add(header_size).cast::<u16>();
                    std::ptr::copy_nonoverlapping(wide.as_ptr(), dst, wide.len());
                    let _ = GlobalUnlock(hmem);
                    SetClipboardData(CF_HDROP, HANDLE(hmem.0)).is_ok()
                } else {
                    false
                }
            } else {
                false
            };
            let _ = CloseClipboard();
            result
        }
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        false
    }
}

#[derive(Debug, Default)]
pub struct WindowState {
    pub fullscreen: bool,
    pub always_on_top: bool,
    pub pip: bool,
    pub audio_mode: bool,
    saved_fullscreen_rect:
        Option<(winit::dpi::PhysicalPosition<i32>, winit::dpi::PhysicalSize<u32>)>,
    saved_fullscreen_style: Option<i32>,
    saved_pip_rect: Option<(winit::dpi::PhysicalPosition<i32>, winit::dpi::PhysicalSize<u32>)>,
    saved_video_rect: Option<(winit::dpi::PhysicalPosition<i32>, winit::dpi::PhysicalSize<u32>)>,
    saved_always_on_top: bool,
}

impl WindowState {
    pub fn toggle_fullscreen(&mut self, window: &Window) {
        if self.pip {
            self.exit_pip(window);
        }
        self.fullscreen = !self.fullscreen;
        #[cfg(windows)]
        {
            use std::sync::atomic::Ordering;
            use windows::Win32::Foundation::HWND;
            use windows::Win32::Graphics::Dwm::{
                DwmExtendFrameIntoClientArea, DwmSetWindowAttribute,
                DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_DONOTROUND, DWMWCP_ROUND,
            };
            use windows::Win32::UI::Controls::MARGINS;
            use windows::Win32::UI::WindowsAndMessaging::{
                GetWindowLongW, SetWindowLongW, SetWindowPos, GWL_STYLE, HWND_TOP, HWND_TOPMOST,
                SWP_FRAMECHANGED, SWP_NOOWNERZORDER, SWP_SHOWWINDOW, WS_MAXIMIZEBOX,
                WS_MINIMIZEBOX, WS_SYSMENU, WS_THICKFRAME,
            };

            IS_FULLSCREEN.store(self.fullscreen, Ordering::Relaxed);
            let z_target = if self.always_on_top || self.pip {
                HWND_TOPMOST
            } else {
                HWND_TOP
            };
            if self.fullscreen {
                let pos = window.outer_position().ok();
                let size = window.inner_size();
                self.saved_fullscreen_rect = pos.map(|p| (p, size));
                if let (Ok(handle), Some(monitor)) =
                    (window.window_handle(), window.current_monitor())
                {
                    if let raw_window_handle::RawWindowHandle::Win32(win32) = handle.as_raw() {
                        let hwnd = HWND(win32.hwnd.get() as *mut _);
                        let mpos = monitor.position();
                        let msize = monitor.size();
                        let pref = DWMWCP_DONOTROUND;
                        // Extend fullscreen height by +1px below the bottom edge
                        // whenever no monitor is stacked underneath. This keeps
                        // Windows Shell fullscreen taskbar hiding active while
                        // preventing DXGI/DWM DirectFlip (iFlip/MPO) promotion,
                        // eliminating the brief black/sync flicker when opening
                        // File Dialogs or system overlays on Windows 11.
                        let has_monitor_below = window.available_monitors().any(|other| {
                            let opos = other.position();
                            let osize = other.size();
                            let horiz_overlap = opos.x < mpos.x + msize.width as i32
                                && opos.x + osize.width as i32 > mpos.x;
                            horiz_overlap && opos.y == mpos.y + msize.height as i32
                        });
                        let fs_height = if has_monitor_below {
                            msize.height as i32
                        } else {
                            msize.height as i32 + 1
                        };
                        unsafe {
                            let style = GetWindowLongW(hwnd, GWL_STYLE);
                            self.saved_fullscreen_style = Some(style & !(CLASSIC_FRAME_MASK as i32));
                            let strip = (CLASSIC_FRAME_MASK
                                | WS_THICKFRAME.0
                                | WS_SYSMENU.0
                                | WS_MINIMIZEBOX.0
                                | WS_MAXIMIZEBOX.0) as i32;
                            let _ = SetWindowLongW(hwnd, GWL_STYLE, style & !strip);
                            let _ = DwmSetWindowAttribute(
                                hwnd,
                                DWMWA_WINDOW_CORNER_PREFERENCE,
                                &pref as *const _ as *const _,
                                std::mem::size_of_val(&pref) as u32,
                            );
                            let _ = SetWindowPos(
                                hwnd,
                                z_target,
                                mpos.x,
                                mpos.y,
                                msize.width as i32,
                                fs_height,
                                SWP_FRAMECHANGED | SWP_NOOWNERZORDER | SWP_SHOWWINDOW,
                            );
                            sync_attached_surfaces(hwnd);
                        }
                    }
                }
            } else if let Ok(handle) = window.window_handle() {
                if let raw_window_handle::RawWindowHandle::Win32(win32) = handle.as_raw() {
                    let hwnd = HWND(win32.hwnd.get() as *mut _);
                    let pref = DWMWCP_ROUND;
                    let shadow_margins = MARGINS {
                        cxLeftWidth: 0,
                        cxRightWidth: 0,
                        cyTopHeight: 0,
                        cyBottomHeight: 1,
                    };
                    unsafe {
                        if let Some(style) = self.saved_fullscreen_style.take() {
                            let _ = SetWindowLongW(
                                hwnd,
                                GWL_STYLE,
                                style & !(CLASSIC_FRAME_MASK as i32),
                            );
                        }
                        let _ = DwmSetWindowAttribute(
                            hwnd,
                            DWMWA_WINDOW_CORNER_PREFERENCE,
                            &pref as *const _ as *const _,
                            std::mem::size_of_val(&pref) as u32,
                        );
                        let _ = DwmExtendFrameIntoClientArea(hwnd, &shadow_margins);
                        if let Some((pos, size)) = self.saved_fullscreen_rect.take() {
                            let _ = SetWindowPos(
                                hwnd,
                                z_target,
                                pos.x,
                                pos.y,
                                size.width as i32,
                                size.height as i32,
                                SWP_FRAMECHANGED | SWP_NOOWNERZORDER | SWP_SHOWWINDOW,
                            );
                            sync_attached_surfaces(hwnd);
                        }
                    }
                }
            }
        }
        #[cfg(not(windows))]
        {
            window.set_fullscreen(
                self.fullscreen
                    .then_some(winit::window::Fullscreen::Borderless(None)),
            );
        }
    }

    pub fn set_always_on_top(&mut self, window: &Window, value: bool) {
        self.always_on_top = value;
        #[cfg(windows)]
        {
            // Toggle topmost Z-order directly via SetWindowPos instead of
            // winit's `set_window_level` (which rewrites GWL_STYLE from its
            // internal WindowFlags and would re-attach WS_MAXIMIZEBOX in
            // height-locked audio mode).
            use windows::Win32::Foundation::HWND;
            use windows::Win32::UI::WindowsAndMessaging::{
                SetWindowPos, HWND_NOTOPMOST, HWND_TOPMOST, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
            };
            ATTACHED_TOPMOST.store(value, std::sync::atomic::Ordering::Relaxed);
            if let Ok(handle) = window.window_handle() {
                if let raw_window_handle::RawWindowHandle::Win32(win32) = handle.as_raw() {
                    let hwnd = HWND(win32.hwnd.get() as *mut _);
                    unsafe {
                        let _ = SetWindowPos(
                            hwnd,
                            if value { HWND_TOPMOST } else { HWND_NOTOPMOST },
                            0,
                            0,
                            0,
                            0,
                            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                        );
                        sync_attached_surfaces(hwnd);
                    }
                    return;
                }
            }
        }
        window.set_window_level(if value {
            winit::window::WindowLevel::AlwaysOnTop
        } else {
            winit::window::WindowLevel::Normal
        });
    }

    pub fn toggle_pip(&mut self, window: &Window, video_aspect: Option<f64>) {
        if self.pip {
            self.exit_pip(window);
        } else {
            self.enter_pip(window, video_aspect);
        }
    }

    fn enter_pip(&mut self, window: &Window, video_aspect: Option<f64>) {
        if self.fullscreen {
            self.toggle_fullscreen(window);
        }
        let pos = window.outer_position().ok();
        let size = window.inner_size();
        self.saved_pip_rect = pos.map(|p| (p, size));
        self.saved_always_on_top = self.always_on_top;
        self.pip = true;
        self.set_always_on_top(window, true);

        let scale = window.scale_factor().max(1.0);
        let aspect = video_aspect.unwrap_or(16.0 / 9.0).clamp(0.45, 2.5);
        let (logical_w, logical_h) = if aspect >= 1.0 {
            let w = 420.0_f64;
            (w, (w / aspect).clamp(180.0, 320.0))
        } else {
            let h = 340.0_f64;
            ((h * aspect).clamp(220.0, 420.0), h)
        };
        let pip_w = (logical_w * scale).round() as u32;
        let pip_h = (logical_h * scale).round() as u32;
        window.set_min_inner_size(Some(winit::dpi::LogicalSize::new(220.0, 140.0)));
        let _ = window.request_inner_size(winit::dpi::PhysicalSize::new(pip_w, pip_h));

        if let Some(monitor) = window.current_monitor() {
            let mpos = monitor.position();
            let msize = monitor.size();
            let margin = (24.0 * scale).round() as i32;
            let taskbar_clearance = (56.0 * scale).round() as i32;
            let x = mpos.x + (msize.width as i32 - pip_w as i32 - margin).max(margin);
            let y = mpos.y + (msize.height as i32 - pip_h as i32 - taskbar_clearance).max(margin);
            window.set_outer_position(winit::dpi::PhysicalPosition::new(x, y));
        }
    }

    pub fn exit_pip(&mut self, window: &Window) {
        if !self.pip {
            return;
        }
        self.pip = false;
        self.set_always_on_top(window, self.saved_always_on_top);
        window.set_min_inner_size(Some(winit::dpi::LogicalSize::new(320.0, 180.0)));
        if let Some((pos, size)) = self.saved_pip_rect.take() {
            let _ = window.request_inner_size(size);
            window.set_outer_position(pos);
        }
    }

    /// Keeps the OS-level audio-mode vertical height lock synced after DPI moves.
    pub fn refresh_audio_height_lock(&self, window: &Window, audio_h_dp: f32) {
        if !self.audio_mode {
            return;
        }
        #[cfg(windows)]
        {
            let h_px = (f64::from(audio_h_dp) * window.scale_factor().max(1.0)).round() as i32;
            LOCKED_HEIGHT_PX.store(h_px, std::sync::atomic::Ordering::Relaxed);
        }
        #[cfg(not(windows))]
        let _ = (window, audio_h_dp);
    }

    /// Locks the window into compact macOS QuickTime horizontal audio-only mode
    /// when the application is launched directly with an audio file.
    pub fn init_audio_mode(&mut self, window: &Window, audio_h_dp: f32) {
        self.audio_mode = true;
        window.set_min_inner_size(Some(winit::dpi::LogicalSize::new(
            340.0,
            f64::from(audio_h_dp),
        )));
        window.set_max_inner_size(Some(winit::dpi::LogicalSize::new(
            16384.0,
            f64::from(audio_h_dp),
        )));
        #[cfg(windows)]
        {
            let h_px = (f64::from(audio_h_dp) * window.scale_factor().max(1.0)).round() as i32;
            LOCKED_HEIGHT_PX.store(h_px, std::sync::atomic::Ordering::Relaxed);
            LOCK_VERTICAL_RESIZE.store(true, std::sync::atomic::Ordering::Relaxed);
            self.set_maximize_box(window, false);
        }
    }

    /// Transitions smoothly between normal video window geometry and the compact
    /// height-locked macOS QuickTime audio strip.
    pub fn set_audio_mode(
        &mut self,
        window: &Window,
        enabled: bool,
        audio_w_dp: f32,
        audio_h_dp: f32,
    ) {
        if self.audio_mode == enabled {
            return;
        }
        let scale = window.scale_factor().max(1.0);
        if enabled {
            if self.fullscreen {
                self.toggle_fullscreen(window);
            }
            if self.pip {
                self.exit_pip(window);
            }
            let cur_pos = window.outer_position().ok();
            let cur_size = window.inner_size();
            if self.saved_video_rect.is_none() {
                self.saved_video_rect = cur_pos.map(|p| (p, cur_size));
            }
            self.audio_mode = true;
            let target_w = (f64::from(audio_w_dp) * scale).round() as i32;
            let target_h = (f64::from(audio_h_dp) * scale).round() as i32;
            let (mut target_x, mut target_y) = if let Some(p) = cur_pos {
                (
                    p.x + (cur_size.width as i32 - target_w) / 2,
                    p.y + (cur_size.height as i32 - target_h) / 2,
                )
            } else {
                (100, 100)
            };
            if let Some(monitor) = window.current_monitor() {
                let mpos = monitor.position();
                let msize = monitor.size();
                target_x = target_x.clamp(
                    mpos.x + 16,
                    (mpos.x + msize.width as i32 - target_w - 16).max(mpos.x + 16),
                );
                target_y = target_y.clamp(
                    mpos.y + 16,
                    (mpos.y + msize.height as i32 - target_h - 48).max(mpos.y + 16),
                );
            }
            window.set_min_inner_size(Some(winit::dpi::LogicalSize::new(
                340.0,
                f64::from(audio_h_dp),
            )));
            window.set_max_inner_size(Some(winit::dpi::LogicalSize::new(
                16384.0,
                f64::from(audio_h_dp),
            )));
            #[cfg(windows)]
            {
                LOCKED_HEIGHT_PX.store(target_h, std::sync::atomic::Ordering::Relaxed);
                LOCK_VERTICAL_RESIZE.store(true, std::sync::atomic::Ordering::Relaxed);
                self.set_maximize_box(window, false);
                self.apply_window_rect(window, target_x, target_y, target_w, target_h);
            }
            #[cfg(not(windows))]
            {
                let _ = window.request_inner_size(winit::dpi::PhysicalSize::new(
                    target_w as u32,
                    target_h as u32,
                ));
                window.set_outer_position(winit::dpi::PhysicalPosition::new(target_x, target_y));
            }
        } else {
            self.audio_mode = false;
            window.set_min_inner_size(Some(winit::dpi::LogicalSize::new(320.0, 180.0)));
            window.set_max_inner_size::<winit::dpi::LogicalSize<f64>>(None);
            #[cfg(windows)]
            {
                LOCKED_HEIGHT_PX.store(0, std::sync::atomic::Ordering::Relaxed);
                LOCK_VERTICAL_RESIZE.store(false, std::sync::atomic::Ordering::Relaxed);
                self.set_maximize_box(window, true);
            }
            let (tx, ty, tw, th) = if let Some((pos, size)) = self.saved_video_rect.take() {
                (pos.x, pos.y, size.width as i32, size.height as i32)
            } else {
                let w = (640.0 * scale).round() as i32;
                let h = (360.0 * scale).round() as i32;
                if let Some(monitor) = window.current_monitor() {
                    let mpos = monitor.position();
                    let msize = monitor.size();
                    (
                        mpos.x + (msize.width as i32 - w) / 2,
                        mpos.y + (msize.height as i32 - h) / 2,
                        w,
                        h,
                    )
                } else {
                    (200, 140, w, h)
                }
            };
            #[cfg(windows)]
            self.apply_window_rect(window, tx, ty, tw, th);
            #[cfg(not(windows))]
            {
                let _ = window
                    .request_inner_size(winit::dpi::PhysicalSize::new(tw as u32, th as u32));
                window.set_outer_position(winit::dpi::PhysicalPosition::new(tx, ty));
            }
        }
    }

    #[cfg(windows)]
    fn set_maximize_box(&self, window: &Window, enabled: bool) {
        use windows::Win32::Foundation::HWND;
        use windows::Win32::UI::WindowsAndMessaging::{
            GetWindowLongW, SetWindowLongW, GWL_STYLE, WS_MAXIMIZEBOX,
        };
        if let Ok(handle) = window.window_handle() {
            if let raw_window_handle::RawWindowHandle::Win32(win32) = handle.as_raw() {
                let hwnd = HWND(win32.hwnd.get() as *mut _);
                unsafe {
                    let style = GetWindowLongW(hwnd, GWL_STYLE);
                    let next = if enabled {
                        style | (WS_MAXIMIZEBOX.0 as i32)
                    } else {
                        style & !(WS_MAXIMIZEBOX.0 as i32)
                    };
                    let _ = SetWindowLongW(hwnd, GWL_STYLE, next & !(CLASSIC_FRAME_MASK as i32));
                }
            }
        }
    }

    #[cfg(windows)]
    fn apply_window_rect(&self, window: &Window, x: i32, y: i32, w: i32, h: i32) {
        use windows::Win32::Foundation::HWND;
        use windows::Win32::UI::WindowsAndMessaging::{
            SetWindowPos, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOZORDER,
        };
        if let Ok(handle) = window.window_handle() {
            if let raw_window_handle::RawWindowHandle::Win32(win32) = handle.as_raw() {
                let hwnd = HWND(win32.hwnd.get() as *mut _);
                unsafe {
                    let _ = SetWindowPos(
                        hwnd,
                        None,
                        x,
                        y,
                        w,
                        h,
                        SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
                    );
                }
            }
        }
    }
}

#[derive(Debug, Default)]
pub struct DisplayAwake {
    active: bool,
}

impl DisplayAwake {
    pub fn set(&mut self, active: bool) {
        if self.active == active {
            return;
        }
        self.active = active;
        #[cfg(windows)]
        set_execution_state(active);
    }
}

impl Drop for DisplayAwake {
    fn drop(&mut self) {
        if self.active {
            #[cfg(windows)]
            set_execution_state(false);
            self.active = false;
        }
    }
}

#[cfg(windows)]
fn set_execution_state(active: bool) {
    use windows::Win32::System::Power::{
        SetThreadExecutionState, ES_CONTINUOUS, ES_DISPLAY_REQUIRED, ES_SYSTEM_REQUIRED,
        EXECUTION_STATE,
    };
    let flags: EXECUTION_STATE = if active {
        ES_CONTINUOUS | ES_DISPLAY_REQUIRED | ES_SYSTEM_REQUIRED
    } else {
        ES_CONTINUOUS
    };
    unsafe {
        let _ = SetThreadExecutionState(flags);
    }
}

pub fn is_supported_media_file(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .map(|extension| {
            FILE_EXTENSIONS
                .iter()
                .any(|known| extension.eq_ignore_ascii_case(known))
        })
        .unwrap_or(false)
}

pub fn is_audio_file(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .map(|extension| {
            AUDIO_EXTENSIONS
                .iter()
                .any(|known| extension.eq_ignore_ascii_case(known))
        })
        .unwrap_or(false)
}

pub fn register_file_associations(_executable: &Path) -> anyhow::Result<()> {
    anyhow::bail!(
        "file association registration requires the Windows MSIX or installer integration"
    )
}

pub fn notify_media_session(_title: &str, _artist: &str, _album: &str, _playing: bool) {
    // SMTC is wired by the Windows release integration; the portable player
    // remains functional when WinRT is unavailable.
}

pub fn ensure_single_instance(_arguments: &[String]) -> anyhow::Result<bool> {
    // This permits normal startup only. The current skeleton does not yet
    // forward subsequent invocations or enforce single-instance behavior.
    Ok(true)
}

#[cfg(windows)]
unsafe extern "system" fn video_host_wndproc(
    hwnd: windows::Win32::Foundation::HWND,
    msg: u32,
    wparam: windows::Win32::Foundation::WPARAM,
    lparam: windows::Win32::Foundation::LPARAM,
) -> windows::Win32::Foundation::LRESULT {
    use windows::Win32::Foundation::{LRESULT, RECT};
    use windows::Win32::Graphics::Gdi::{
        BeginPaint, EndPaint, FillRect, GetStockObject, BLACK_BRUSH, HBRUSH, PAINTSTRUCT,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        DefWindowProcW, GetClientRect, HTTRANSPARENT, WM_ERASEBKGND, WM_NCHITTEST, WM_PAINT,
    };
    match msg {
        WM_NCHITTEST => LRESULT(HTTRANSPARENT as isize),
        WM_ERASEBKGND => {
            let hdc = windows::Win32::Graphics::Gdi::HDC(wparam.0 as *mut _);
            let mut rect = RECT::default();
            if GetClientRect(hwnd, &mut rect).is_ok() {
                let brush = HBRUSH(GetStockObject(BLACK_BRUSH).0);
                let _ = FillRect(hdc, &rect, brush);
            }
            LRESULT(1)
        }
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let hdc = BeginPaint(hwnd, &mut ps);
            if !hdc.0.is_null() {
                let brush = HBRUSH(GetStockObject(BLACK_BRUSH).0);
                let _ = FillRect(hdc, &ps.rcPaint, brush);
                let _ = EndPaint(hwnd, &ps);
            }
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

#[cfg(windows)]
unsafe extern "system" fn hud_overlay_wndproc(
    hwnd: windows::Win32::Foundation::HWND,
    msg: u32,
    wparam: windows::Win32::Foundation::WPARAM,
    lparam: windows::Win32::Foundation::LPARAM,
) -> windows::Win32::Foundation::LRESULT {
    use windows::Win32::Foundation::LRESULT;
    use windows::Win32::UI::WindowsAndMessaging::{
        DefWindowProcW, HTTRANSPARENT, MA_NOACTIVATE, WM_ERASEBKGND, WM_MOUSEACTIVATE, WM_NCHITTEST,
    };
    match msg {
        WM_NCHITTEST => LRESULT(HTTRANSPARENT as isize),
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        WM_ERASEBKGND => LRESULT(1),
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

/// Manages the click-through native video child HWND (`libmpv` `wid` target)
/// and the owned transparent DirectComposition HUD overlay HWND aligned to the
/// main player window.
pub struct VideoSurfaceHost {
    #[cfg(windows)]
    video_hwnd: windows::Win32::Foundation::HWND,
    #[cfg(windows)]
    hud_hwnd: windows::Win32::Foundation::HWND,
}

impl VideoSurfaceHost {
    pub fn new(main_window: &Window) -> anyhow::Result<Self> {
        #[cfg(windows)]
        {
            use std::sync::{atomic::Ordering, Once};
            use windows::core::PCWSTR;
            use windows::Win32::Foundation::{HINSTANCE, HWND, POINT, RECT};
            use windows::Win32::Graphics::Dwm::{
                DwmSetWindowAttribute, DWMWA_TRANSITIONS_FORCEDISABLED,
            };
            use windows::Win32::Graphics::Gdi::ClientToScreen;
            use windows::Win32::System::LibraryLoader::GetModuleHandleW;
            use windows::Win32::UI::WindowsAndMessaging::{
                CreateWindowExW, GetClientRect, RegisterClassExW, WINDOW_EX_STYLE, WNDCLASSEXW,
                WS_CHILD, WS_CLIPSIBLINGS, WS_EX_NOACTIVATE, WS_EX_NOPARENTNOTIFY,
                WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW, WS_EX_TRANSPARENT, WS_POPUP,
            };

            let handle = main_window
                .window_handle()
                .map_err(|e| anyhow::anyhow!("reading main window handle: {e}"))?;
            let raw_window_handle::RawWindowHandle::Win32(win32) = handle.as_raw() else {
                anyhow::bail!("expected a Win32 window handle");
            };
            let main_hwnd = HWND(win32.hwnd.get() as *mut _);
            let hmod = unsafe { GetModuleHandleW(None) }?;
            let hinst = HINSTANCE::from(hmod);

            static REGISTER: Once = Once::new();
            let video_cls: Vec<u16> = "MasuzuVideoHost\0".encode_utf16().collect();
            let hud_cls: Vec<u16> = "MasuzuHudOverlay\0".encode_utf16().collect();
            REGISTER.call_once(|| unsafe {
                let wc_video = WNDCLASSEXW {
                    cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                    lpfnWndProc: Some(video_host_wndproc),
                    hInstance: hinst,
                    lpszClassName: PCWSTR(video_cls.as_ptr()),
                    ..Default::default()
                };
                let _ = RegisterClassExW(&wc_video);
                let wc_hud = WNDCLASSEXW {
                    cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                    lpfnWndProc: Some(hud_overlay_wndproc),
                    hInstance: hinst,
                    lpszClassName: PCWSTR(hud_cls.as_ptr()),
                    ..Default::default()
                };
                let _ = RegisterClassExW(&wc_hud);
            });

            let mut client = RECT::default();
            unsafe {
                let _ = GetClientRect(main_hwnd, &mut client);
            }
            let cw = (client.right - client.left).max(1);
            let ch = (client.bottom - client.top).max(1);
            let mut origin = POINT { x: 0, y: 0 };
            unsafe {
                let _ = ClientToScreen(main_hwnd, &mut origin);
            }

            let video_hwnd = unsafe {
                CreateWindowExW(
                    WS_EX_NOPARENTNOTIFY,
                    PCWSTR(video_cls.as_ptr()),
                    PCWSTR::null(),
                    WS_CHILD | WS_CLIPSIBLINGS,
                    0,
                    0,
                    cw,
                    ch,
                    main_hwnd,
                    None,
                    hinst,
                    None,
                )
            }
            .map_err(|e| anyhow::anyhow!("creating video host child window: {e}"))?;

            let hud_hwnd = unsafe {
                CreateWindowExW(
                    WINDOW_EX_STYLE(
                        WS_EX_NOREDIRECTIONBITMAP.0
                            | WS_EX_TRANSPARENT.0
                            | WS_EX_TOOLWINDOW.0
                            | WS_EX_NOACTIVATE.0,
                    ),
                    PCWSTR(hud_cls.as_ptr()),
                    PCWSTR::null(),
                    WS_POPUP,
                    origin.x,
                    origin.y,
                    cw,
                    ch,
                    main_hwnd,
                    None,
                    hinst,
                    None,
                )
            }
            .map_err(|e| anyhow::anyhow!("creating HUD overlay window: {e}"))?;

            let disable_transitions: i32 = 1;
            unsafe {
                let _ = DwmSetWindowAttribute(
                    hud_hwnd,
                    DWMWA_TRANSITIONS_FORCEDISABLED,
                    &disable_transitions as *const _ as *const _,
                    std::mem::size_of_val(&disable_transitions) as u32,
                );
            }

            VIDEO_HOST_HWND.store(video_hwnd.0 as isize, Ordering::Relaxed);
            HUD_OVERLAY_HWND.store(hud_hwnd.0 as isize, Ordering::Relaxed);
            HUD_OVERLAY_WANT_VISIBLE.store(false, Ordering::Relaxed);

            Ok(Self {
                video_hwnd,
                hud_hwnd,
            })
        }
        #[cfg(not(windows))]
        {
            let _ = main_window;
            anyhow::bail!("VideoSurfaceHost requires Windows")
        }
    }

    pub fn video_hwnd_raw(&self) -> isize {
        #[cfg(windows)]
        {
            self.video_hwnd.0 as isize
        }
        #[cfg(not(windows))]
        0
    }

    pub fn hud_hwnd_raw(&self) -> isize {
        #[cfg(windows)]
        {
            self.hud_hwnd.0 as isize
        }
        #[cfg(not(windows))]
        0
    }

    pub fn set_video_visible(&self, main_window: &Window, visible: bool) {
        #[cfg(windows)]
        {
            use windows::Win32::Foundation::HWND;
            use windows::Win32::UI::WindowsAndMessaging::{
                IsWindowVisible, ShowWindow, SW_HIDE, SW_SHOWNOACTIVATE,
            };
            if let Ok(handle) = main_window.window_handle() {
                if let raw_window_handle::RawWindowHandle::Win32(win32) = handle.as_raw() {
                    let main_hwnd = HWND(win32.hwnd.get() as *mut _);
                    unsafe {
                        sync_attached_surfaces(main_hwnd);
                    }
                }
            }
            unsafe {
                let shown = IsWindowVisible(self.video_hwnd).as_bool();
                if visible && !shown {
                    let _ = ShowWindow(self.video_hwnd, SW_SHOWNOACTIVATE);
                } else if !visible && shown {
                    let _ = ShowWindow(self.video_hwnd, SW_HIDE);
                }
            }
        }
        #[cfg(not(windows))]
        let _ = (main_window, visible);
    }

    pub fn set_hud_visible(&self, main_window: &Window, visible: bool, topmost: bool) {
        #[cfg(windows)]
        {
            use std::sync::atomic::Ordering;
            use windows::Win32::Foundation::HWND;
            HUD_OVERLAY_WANT_VISIBLE.store(visible, Ordering::Relaxed);
            ATTACHED_TOPMOST.store(topmost, Ordering::Relaxed);
            if let Ok(handle) = main_window.window_handle() {
                if let raw_window_handle::RawWindowHandle::Win32(win32) = handle.as_raw() {
                    let main_hwnd = HWND(win32.hwnd.get() as *mut _);
                    unsafe {
                        sync_attached_surfaces(main_hwnd);
                    }
                }
            }
        }
        #[cfg(not(windows))]
        let _ = (main_window, visible, topmost);
    }

    pub fn sync_bounds(&self, main_window: &Window, topmost: bool) {
        #[cfg(windows)]
        {
            use std::sync::atomic::Ordering;
            use windows::Win32::Foundation::HWND;
            ATTACHED_TOPMOST.store(topmost, Ordering::Relaxed);
            if let Ok(handle) = main_window.window_handle() {
                if let raw_window_handle::RawWindowHandle::Win32(win32) = handle.as_raw() {
                    let main_hwnd = HWND(win32.hwnd.get() as *mut _);
                    unsafe {
                        sync_attached_surfaces(main_hwnd);
                    }
                }
            }
        }
        #[cfg(not(windows))]
        let _ = (main_window, topmost);
    }
}

#[cfg(windows)]
impl Drop for VideoSurfaceHost {
    fn drop(&mut self) {
        use std::sync::atomic::Ordering;
        use windows::Win32::UI::WindowsAndMessaging::DestroyWindow;
        VIDEO_HOST_HWND.store(0, Ordering::Relaxed);
        HUD_OVERLAY_HWND.store(0, Ordering::Relaxed);
        HUD_OVERLAY_WANT_VISIBLE.store(false, Ordering::Relaxed);
        ATTACHED_TOPMOST.store(false, Ordering::Relaxed);
        unsafe {
            let _ = DestroyWindow(self.hud_hwnd);
            let _ = DestroyWindow(self.video_hwnd);
        }
    }
}
