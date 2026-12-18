use std::mem::ManuallyDrop;
use std::sync::Arc;

use anyhow::{anyhow, Context};
use bytemuck::{Pod, Zeroable};
use masuzu_core::mpv::VideoFrame;
use masuzu_core::{settings::AppSettings, State};
use masuzu_ui::{
    controls::{
        HudLayout, PopupLayout, PopupMenu, PopupRowKind, Rect, UiMotion, BTN_BACK, BTN_FORWARD,
        BTN_MORE, BTN_PIP, BTN_PLAY_PAUSE, BTN_SHARE, BTN_VOLUME_ICON, TITLE_MARQUEE_GAP_DP,
    },
    theme::Tokens,
};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use windows::{
    core::{Interface, Type as WinType, GUID, HRESULT, PCSTR, PCWSTR},
    Foundation::Numerics::Matrix3x2,
    Win32::{
        Foundation::HWND,
        Graphics::{
            Direct2D::{
                Common::{
                    D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_GRADIENT_STOP,
                    D2D1_PIXEL_FORMAT, D2D_POINT_2F, D2D_RECT_F,
                },
                ID2D1Bitmap1, ID2D1Device, ID2D1DeviceContext, ID2D1Factory1,
                ID2D1GradientStopCollection, ID2D1LinearGradientBrush, ID2D1SolidColorBrush,
                D2D1_ANTIALIAS_MODE_PER_PRIMITIVE, D2D1_BITMAP_OPTIONS_CANNOT_DRAW,
                D2D1_BITMAP_OPTIONS_TARGET, D2D1_BITMAP_PROPERTIES1,
                D2D1_BUFFER_PRECISION_8BPC_UNORM, D2D1_COLOR_INTERPOLATION_MODE_PREMULTIPLIED,
                D2D1_COLOR_SPACE_SRGB, D2D1_DEVICE_CONTEXT_OPTIONS_NONE,
                D2D1_DRAW_TEXT_OPTIONS_NONE, D2D1_EXTEND_MODE_CLAMP, D2D1_FACTORY_OPTIONS,
                D2D1_FACTORY_TYPE, D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_LAYER_OPTIONS1_NONE,
                D2D1_LAYER_PARAMETERS1, D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES,
                D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE,
            },
            Direct3D::{
                D3D_DRIVER_TYPE, D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP,
                D3D_FEATURE_LEVEL, D3D_FEATURE_LEVEL_10_1, D3D_FEATURE_LEVEL_11_0,
                D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST, D3D_SRV_DIMENSION_TEXTURE2D,
            },
            Direct3D11::{
                ID3D11BlendState, ID3D11Buffer, ID3D11ClassLinkage, ID3D11Device,
                ID3D11DeviceContext, ID3D11InputLayout, ID3D11PixelShader, ID3D11RasterizerState,
                ID3D11RenderTargetView, ID3D11SamplerState, ID3D11ShaderResourceView,
                ID3D11Texture2D, ID3D11VertexShader, D3D11_BIND_CONSTANT_BUFFER,
                D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE, D3D11_BIND_VERTEX_BUFFER,
                D3D11_BLEND_DESC, D3D11_BLEND_INV_SRC_ALPHA, D3D11_BLEND_ONE, D3D11_BLEND_OP_ADD,
                D3D11_BLEND_SRC_ALPHA, D3D11_BUFFER_DESC, D3D11_COLOR_WRITE_ENABLE_ALL,
                D3D11_COMPARISON_NEVER, D3D11_CPU_ACCESS_WRITE, D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                D3D11_CREATE_DEVICE_FLAG, D3D11_CULL_NONE, D3D11_FILL_SOLID,
                D3D11_FILTER_MIN_MAG_LINEAR_MIP_POINT, D3D11_INPUT_ELEMENT_DESC,
                D3D11_INPUT_PER_VERTEX_DATA, D3D11_MAPPED_SUBRESOURCE, D3D11_MAP_WRITE_DISCARD,
                D3D11_RASTERIZER_DESC, D3D11_RENDER_TARGET_BLEND_DESC,
                D3D11_RENDER_TARGET_VIEW_DESC, D3D11_RTV_DIMENSION_TEXTURE2D, D3D11_SAMPLER_DESC,
                D3D11_SDK_VERSION, D3D11_SHADER_RESOURCE_VIEW_DESC, D3D11_SUBRESOURCE_DATA,
                D3D11_TEX2D_RTV, D3D11_TEX2D_SRV, D3D11_TEXTURE2D_DESC,
                D3D11_TEXTURE_ADDRESS_CLAMP, D3D11_USAGE_DEFAULT, D3D11_USAGE_DYNAMIC,
                D3D11_USAGE_IMMUTABLE, D3D11_VIEWPORT,
            },
            DirectComposition::{IDCompositionDevice, IDCompositionTarget, IDCompositionVisual},
            DirectWrite::{
                IDWriteFactory, IDWriteFactory5, IDWriteFontCollection, IDWriteFontFileLoader,
                IDWriteInMemoryFontFileLoader, IDWriteTextFormat, IDWriteTextLayout,
                DWRITE_FACTORY_TYPE, DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_STRETCH_NORMAL,
                DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT_NORMAL,
                DWRITE_PARAGRAPH_ALIGNMENT_NEAR, DWRITE_TEXT_METRICS,
                DWRITE_WORD_WRAPPING_NO_WRAP,
            },
            Dxgi::{
                Common::{
                    DXGI_ALPHA_MODE_PREMULTIPLIED, DXGI_FORMAT_B8G8R8A8_UNORM,
                    DXGI_FORMAT_B8G8R8A8_UNORM_SRGB, DXGI_FORMAT_R32G32B32A32_FLOAT,
                    DXGI_FORMAT_R32G32_FLOAT, DXGI_FORMAT_R8G8B8A8_UNORM_SRGB, DXGI_SAMPLE_DESC,
                },
                IDXGIDevice, IDXGIDevice1, IDXGIDevice3, IDXGIFactory2, IDXGISurface,
                IDXGISwapChain1, DXGI_MWA_NO_ALT_ENTER, DXGI_PRESENT, DXGI_SCALING_STRETCH,
                DXGI_SWAP_CHAIN_DESC1, DXGI_SWAP_CHAIN_FLAG, DXGI_SWAP_EFFECT_FLIP_DISCARD,
                DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL, DXGI_USAGE_RENDER_TARGET_OUTPUT,
            },
        },
        System::LibraryLoader::{GetProcAddress, LoadLibraryW},
    },
};

mod dyn_gfx {
    use super::*;
    use std::ffi::c_void;
    use std::sync::OnceLock;
    use windows::Win32::Foundation::HMODULE;

    fn load_proc(dll: &str, cached: &OnceLock<usize>, symbol: PCSTR) -> anyhow::Result<*const ()> {
        let raw_mod = *cached.get_or_init(|| {
            let wide: Vec<u16> = dll.encode_utf16().chain(std::iter::once(0)).collect();
            unsafe { LoadLibraryW(PCWSTR(wide.as_ptr())) }
                .map(|m| m.0 as usize)
                .unwrap_or(0)
        });
        if raw_mod == 0 {
            return Err(anyhow!("failed to load {dll}"));
        }
        let proc = unsafe { GetProcAddress(HMODULE(raw_mod as *mut c_void), symbol) }
            .ok_or_else(|| anyhow!("missing export in {dll}"))?;
        Ok(proc as *const ())
    }

    pub unsafe fn create_dxgi_factory2() -> anyhow::Result<IDXGIFactory2> {
        static MOD: OnceLock<usize> = OnceLock::new();
        type FnType = unsafe extern "system" fn(*const GUID, *mut *mut c_void) -> HRESULT;
        let ptr = load_proc("dxgi.dll", &MOD, windows::core::s!("CreateDXGIFactory1"))?;
        let func: FnType = std::mem::transmute(ptr);
        let mut out = std::ptr::null_mut();
        func(&IDXGIFactory2::IID, &mut out).ok()?;
        <IDXGIFactory2 as WinType<IDXGIFactory2>>::from_abi(out).map_err(Into::into)
    }

    pub unsafe fn d3d11_create_device(
        driver_type: D3D_DRIVER_TYPE,
        flags: D3D11_CREATE_DEVICE_FLAG,
        feature_levels: &[D3D_FEATURE_LEVEL],
    ) -> windows::core::Result<(ID3D11Device, ID3D11DeviceContext)> {
        static MOD: OnceLock<usize> = OnceLock::new();
        type FnType = unsafe extern "system" fn(
            *mut c_void,
            D3D_DRIVER_TYPE,
            HMODULE,
            D3D11_CREATE_DEVICE_FLAG,
            *const D3D_FEATURE_LEVEL,
            u32,
            u32,
            *mut *mut c_void,
            *mut D3D_FEATURE_LEVEL,
            *mut *mut c_void,
        ) -> HRESULT;
        let Ok(ptr) = load_proc("d3d11.dll", &MOD, windows::core::s!("D3D11CreateDevice")) else {
            return Err(windows::core::Error::from_win32());
        };
        let func: FnType = std::mem::transmute(ptr);
        let mut dev_raw = std::ptr::null_mut();
        let mut ctx_raw = std::ptr::null_mut();
        func(
            std::ptr::null_mut(),
            driver_type,
            HMODULE::default(),
            flags,
            feature_levels.as_ptr(),
            feature_levels.len() as u32,
            D3D11_SDK_VERSION,
            &mut dev_raw,
            std::ptr::null_mut(),
            &mut ctx_raw,
        )
        .ok()?;
        let dev: ID3D11Device = <ID3D11Device as WinType<ID3D11Device>>::from_abi(dev_raw)?;
        let ctx: ID3D11DeviceContext =
            <ID3D11DeviceContext as WinType<ID3D11DeviceContext>>::from_abi(ctx_raw)?;
        Ok((dev, ctx))
    }

    pub unsafe fn d2d1_create_factory(
        factory_type: D2D1_FACTORY_TYPE,
    ) -> anyhow::Result<ID2D1Factory1> {
        static MOD: OnceLock<usize> = OnceLock::new();
        type FnType = unsafe extern "system" fn(
            D2D1_FACTORY_TYPE,
            *const GUID,
            *const D2D1_FACTORY_OPTIONS,
            *mut *mut c_void,
        ) -> HRESULT;
        let ptr = load_proc("d2d1.dll", &MOD, windows::core::s!("D2D1CreateFactory"))?;
        let func: FnType = std::mem::transmute(ptr);
        let mut out = std::ptr::null_mut();
        func(factory_type, &ID2D1Factory1::IID, std::ptr::null(), &mut out).ok()?;
        <ID2D1Factory1 as WinType<ID2D1Factory1>>::from_abi(out).map_err(Into::into)
    }

    pub unsafe fn dwrite_create_factory(
        factory_type: DWRITE_FACTORY_TYPE,
    ) -> anyhow::Result<IDWriteFactory> {
        static MOD: OnceLock<usize> = OnceLock::new();
        type FnType =
            unsafe extern "system" fn(DWRITE_FACTORY_TYPE, *const GUID, *mut *mut c_void) -> HRESULT;
        let ptr = load_proc("dwrite.dll", &MOD, windows::core::s!("DWriteCreateFactory"))?;
        let func: FnType = std::mem::transmute(ptr);
        let mut out = std::ptr::null_mut();
        func(factory_type, &IDWriteFactory::IID, &mut out).ok()?;
        <IDWriteFactory as WinType<IDWriteFactory>>::from_abi(out).map_err(Into::into)
    }

    pub unsafe fn dcomp_create_device(
        dxgi_device: &IDXGIDevice,
    ) -> anyhow::Result<IDCompositionDevice> {
        static MOD: OnceLock<usize> = OnceLock::new();
        type FnType =
            unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT;
        let ptr = load_proc("dcomp.dll", &MOD, windows::core::s!("DCompositionCreateDevice"))?;
        let func: FnType = std::mem::transmute(ptr);
        let mut out = std::ptr::null_mut();
        func(
            dxgi_device.as_raw(),
            &IDCompositionDevice::IID,
            &mut out,
        )
        .ok()?;
        <IDCompositionDevice as WinType<IDCompositionDevice>>::from_abi(out).map_err(Into::into)
    }
}
use winit::window::Window;

// Precompiled DXBC shaders generated at build time by fxc.exe.
const VIDEO_VS_BYTES: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/video_vs.cso"));
const VIDEO_PS_BYTES: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/video_ps.cso"));
const BLUR_VS_BYTES: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/blur_vs.cso"));
const BLUR_H_PS_BYTES: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/blur_h_ps.cso"));
const BLUR_V_PS_BYTES: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/blur_v_ps.cso"));
const HUD_VS_BYTES: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/hud_vs.cso"));
const HUD_PS_BYTES: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/hud_ps.cso"));

// Embedded Inter font kept static so DirectWrite/GDI references it directly with zero copies.
pub(crate) static INTER_FONT_DATA: &[u8] = include_bytes!("../../../assets/fonts/Inter-Regular.ttf");

// Quarter-resolution frosted glass blur targets (256x144 RGBA8 = ~147 KB each).
const BLUR_WIDTH: u32 = 256;
const BLUR_HEIGHT: u32 = 144;
pub(crate) const TITLE_SIDE_INSET_DP: f32 = 74.0;

pub(crate) fn title_band_dp(width_dp: f32) -> (f32, f32) {
    let left_dp = TITLE_SIDE_INSET_DP;
    let right_inset_dp = if width_dp >= 260.0 {
        TITLE_SIDE_INSET_DP
    } else {
        (width_dp - left_dp - 110.0).clamp(12.0, TITLE_SIDE_INSET_DP)
    };
    let right_dp = (width_dp - right_inset_dp).max(left_dp + 24.0);
    (left_dp, right_dp)
}

// Shape modes matching hud.hlsl / hud.wgsl / gdi_window.rs.
pub(crate) const MODE_ROUND_RECT: f32 = 0.0;
pub(crate) const MODE_GLASS: f32 = 1.0;
pub(crate) const MODE_STROKE_RECT: f32 = 2.0;
pub(crate) const MODE_ISO_TRIANGLE: f32 = 3.0;
pub(crate) const MODE_SEGMENT: f32 = 4.0;
pub(crate) const MODE_ARC_RIGHT: f32 = 5.0;
pub(crate) const MODE_SHADOW: f32 = 6.0;

// Clean Apple QuickTime HUD whites (linear RGBA for sRGB RTV).
const WHITE: [f32; 4] = [0.96, 0.96, 0.98, 1.0];
const ICON_SECONDARY: [f32; 4] = [0.80, 0.81, 0.85, 0.94];
const ACCENT_BLUE: [f32; 4] = [0.06, 0.42, 1.0, 1.0];
const HOVER_PILL: [f32; 4] = [1.0, 1.0, 1.0, 0.032];
const ACTIVE_PILL: [f32; 4] = [0.06, 0.42, 1.0, 0.14];
const TITLE_TINT_SRGB: [f32; 4] = [0.105, 0.105, 0.12, 0.78];

// Linear RGBA values that produce the macOS red, amber, and green sRGB traffic lights.
const TRAFFIC_LIGHT_COLORS: [[f32; 4]; 3] = [
    [1.0, 0.114, 0.095, 1.0],
    [0.991, 0.503, 0.027, 1.0],
    [0.022, 0.578, 0.051, 1.0],
];
const TRAFFIC_LIGHT_DISABLED: [f32; 4] = [0.06, 0.06, 0.07, 0.92];
const AUDIO_DOCK_TINT_SRGB: [f32; 4] = [0.112, 0.114, 0.128, 0.96];

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(crate) struct Vertex {
    pub(crate) position: [f32; 2],
    pub(crate) p0: [f32; 2],
    pub(crate) p1: [f32; 2],
    pub(crate) color: [f32; 4],
    pub(crate) params: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct VideoViewport {
    size: [f32; 2],
    _pad: [f32; 2],
}

struct BlurTargets {
    _tex_a: ID3D11Texture2D,
    _tex_b: ID3D11Texture2D,
    rtv_a: ID3D11RenderTargetView,
    rtv_b: ID3D11RenderTargetView,
    srv_a: ID3D11ShaderResourceView,
    srv_b: ID3D11ShaderResourceView,
}

struct TextFormats {
    scale: f32,
    title: IDWriteTextFormat,
    empty: IDWriteTextFormat,
    time: IDWriteTextFormat,
    menu_label: IDWriteTextFormat,
    menu_detail: IDWriteTextFormat,
}

struct CachedLayout {
    text: String,
    layout: IDWriteTextLayout,
    width_px: f32,
    height_px: f32,
}

struct HudOverlaySurface {
    hwnd_raw: isize,
    dcomp_device: IDCompositionDevice,
    _dcomp_target: IDCompositionTarget,
    dcomp_visual: IDCompositionVisual,
    swap_chain: IDXGISwapChain1,
    rtv: Option<ID3D11RenderTargetView>,
    d2d_target: Option<ID2D1Bitmap1>,
    width: u32,
    height: u32,
}

struct PreparedHud {
    scale: f32,
    width_px: f32,
    height_px: f32,
    width_dp: f32,
    height_dp: f32,
    hud_visible: bool,
    chrome_visible: bool,
    popup_visible: bool,
    title_group_left_dp: f32,
    band_right_dp: f32,
    title_icon_slot_dp: f32,
    title_text_width_dp: f32,
    title_overflows: bool,
    layout: HudLayout,
    popup_layout: Option<PopupLayout>,
}

pub struct PopupSurface {
    window: Arc<Window>,
    swap_chain: IDXGISwapChain1,
    rtv: Option<ID3D11RenderTargetView>,
    d2d_target: Option<ID2D1Bitmap1>,
    width: u32,
    height: u32,
}

impl PopupSurface {
    pub fn window(&self) -> &Arc<Window> {
        &self.window
    }

    pub fn id(&self) -> winit::window::WindowId {
        self.window.id()
    }
}

pub struct PlayerWindow {
    factory: IDXGIFactory2,
    d3d_device: ID3D11Device,
    d3d_context: ID3D11DeviceContext,
    swap_chain: IDXGISwapChain1,
    rtv: Option<ID3D11RenderTargetView>,
    d2d_target: Option<ID2D1Bitmap1>,
    _d2d_factory: ID2D1Factory1,
    _d2d_device: ID2D1Device,
    d2d_context: ID2D1DeviceContext,
    d2d_brush: ID2D1SolidColorBrush,
    dwrite_factory: IDWriteFactory,
    font_loader: Option<IDWriteInMemoryFontFileLoader>,
    font_collection: Option<IDWriteFontCollection>,
    font_family_wide: Vec<u16>,
    locale_wide: Vec<u16>,
    formats: Option<TextFormats>,
    title_cache: Option<CachedLayout>,
    empty_cache: Option<CachedLayout>,
    left_time_cache: Option<CachedLayout>,
    right_time_cache: Option<CachedLayout>,
    utf16_scratch: Vec<u16>,

    video_vs: ID3D11VertexShader,
    video_ps: ID3D11PixelShader,
    blur_vs: ID3D11VertexShader,
    blur_h_ps: ID3D11PixelShader,
    blur_v_ps: ID3D11PixelShader,
    hud_vs: ID3D11VertexShader,
    hud_ps: ID3D11PixelShader,
    hud_input_layout: ID3D11InputLayout,
    rasterizer_state: ID3D11RasterizerState,
    blend_state: ID3D11BlendState,
    sampler: ID3D11SamplerState,
    viewport_cb: ID3D11Buffer,
    vertex_buffer: ID3D11Buffer,
    vertex_capacity: usize,

    placeholder_srv: ID3D11ShaderResourceView,
    video_tex: Option<ID3D11Texture2D>,
    video_srv: Option<ID3D11ShaderResourceView>,
    video_size: Option<(u32, u32)>,
    last_frame_id: Option<u64>,
    video_ready: bool,
    blur_targets: Option<BlurTargets>,
    blur_dirty: bool,
    hud_overlay: Option<HudOverlaySurface>,

    width: u32,
    height: u32,
    tokens: Tokens,
    settings: AppSettings,
    vertices_scratch: Vec<Vertex>,
    menu_vertices_scratch: Vec<Vertex>,
    window: Arc<Window>,
}

impl Drop for PlayerWindow {
    fn drop(&mut self) {
        unsafe {
            self.d2d_context.SetTarget(None);
            self.d2d_target = None;
            if let Some(mut overlay) = self.hud_overlay.take() {
                overlay.d2d_target = None;
                overlay.rtv = None;
            }
            self.d3d_context.OMSetRenderTargets(None, None);
            self.rtv = None;
            if let Some(loader) = self.font_loader.take() {
                let loader_base: IDWriteFontFileLoader = loader.into();
                let _ = self.dwrite_factory.UnregisterFontFileLoader(&loader_base);
            }
        }
    }
}

impl PlayerWindow {
    pub fn new(
        window: Arc<Window>,
        settings: AppSettings,
        tokens: Tokens,
    ) -> anyhow::Result<Self> {
        let size = window.inner_size();
        let width = size.width.max(1);
        let height = size.height.max(1);

        let factory = unsafe { dyn_gfx::create_dxgi_factory2() }.context("creating DXGI factory")?;
        let (d3d_device, d3d_context) = create_d3d11_device()?;

        let dxgi_device: IDXGIDevice = d3d_device.cast().context("querying IDXGIDevice")?;
        if let Ok(dxgi1) = d3d_device.cast::<IDXGIDevice1>() {
            unsafe {
                let _ = dxgi1.SetMaximumFrameLatency(1);
            }
        }

        let hwnd = win32_hwnd(&window)?;
        unsafe {
            let _ = factory.MakeWindowAssociation(hwnd, DXGI_MWA_NO_ALT_ENTER);
        }
        let swap_chain = create_hwnd_swap_chain(&factory, &d3d_device, hwnd, width, height)?;

        let d2d_factory = unsafe { dyn_gfx::d2d1_create_factory(D2D1_FACTORY_TYPE_SINGLE_THREADED) }
            .context("creating Direct2D factory")?;
        let d2d_device = unsafe { d2d_factory.CreateDevice(&dxgi_device) }
            .context("creating Direct2D device")?;
        let d2d_context = unsafe { d2d_device.CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE) }
            .context("creating Direct2D device context")?;
        unsafe {
            d2d_context.SetDpi(96.0, 96.0);
            d2d_context.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
        }
        let d2d_brush = unsafe {
            d2d_context.CreateSolidColorBrush(
                &D2D1_COLOR_F {
                    r: 1.0,
                    g: 1.0,
                    b: 1.0,
                    a: 1.0,
                },
                None,
            )
        }
        .context("creating Direct2D solid brush")?;

        let (rtv, d2d_target) =
            create_swap_chain_targets(&d3d_device, &d2d_context, &swap_chain)?;

        let dwrite_factory = unsafe { dyn_gfx::dwrite_create_factory(DWRITE_FACTORY_TYPE_SHARED) }
            .context("creating DirectWrite factory")?;
        let (font_loader, font_collection, font_family_name) =
            load_embedded_inter_font(&dwrite_factory);
        let font_family_wide: Vec<u16> = font_family_name
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        let locale_wide: Vec<u16> = "en-US".encode_utf16().chain(std::iter::once(0)).collect();

        let video_vs =
            create_vertex_shader(&d3d_device, VIDEO_VS_BYTES).context("creating video vertex shader")?;
        let video_ps =
            create_pixel_shader(&d3d_device, VIDEO_PS_BYTES).context("creating video pixel shader")?;
        let blur_vs =
            create_vertex_shader(&d3d_device, BLUR_VS_BYTES).context("creating blur vertex shader")?;
        let blur_h_ps = create_pixel_shader(&d3d_device, BLUR_H_PS_BYTES)
            .context("creating horizontal blur pixel shader")?;
        let blur_v_ps = create_pixel_shader(&d3d_device, BLUR_V_PS_BYTES)
            .context("creating vertical blur pixel shader")?;
        let hud_vs =
            create_vertex_shader(&d3d_device, HUD_VS_BYTES).context("creating HUD vertex shader")?;
        let hud_ps =
            create_pixel_shader(&d3d_device, HUD_PS_BYTES).context("creating HUD pixel shader")?;

        let input_descs = [
            D3D11_INPUT_ELEMENT_DESC {
                SemanticName: windows::core::s!("TEXCOORD"),
                SemanticIndex: 0,
                Format: DXGI_FORMAT_R32G32_FLOAT,
                InputSlot: 0,
                AlignedByteOffset: 0,
                InputSlotClass: D3D11_INPUT_PER_VERTEX_DATA,
                InstanceDataStepRate: 0,
            },
            D3D11_INPUT_ELEMENT_DESC {
                SemanticName: windows::core::s!("TEXCOORD"),
                SemanticIndex: 1,
                Format: DXGI_FORMAT_R32G32_FLOAT,
                InputSlot: 0,
                AlignedByteOffset: 8,
                InputSlotClass: D3D11_INPUT_PER_VERTEX_DATA,
                InstanceDataStepRate: 0,
            },
            D3D11_INPUT_ELEMENT_DESC {
                SemanticName: windows::core::s!("TEXCOORD"),
                SemanticIndex: 2,
                Format: DXGI_FORMAT_R32G32_FLOAT,
                InputSlot: 0,
                AlignedByteOffset: 16,
                InputSlotClass: D3D11_INPUT_PER_VERTEX_DATA,
                InstanceDataStepRate: 0,
            },
            D3D11_INPUT_ELEMENT_DESC {
                SemanticName: windows::core::s!("TEXCOORD"),
                SemanticIndex: 3,
                Format: DXGI_FORMAT_R32G32B32A32_FLOAT,
                InputSlot: 0,
                AlignedByteOffset: 24,
                InputSlotClass: D3D11_INPUT_PER_VERTEX_DATA,
                InstanceDataStepRate: 0,
            },
            D3D11_INPUT_ELEMENT_DESC {
                SemanticName: windows::core::s!("TEXCOORD"),
                SemanticIndex: 4,
                Format: DXGI_FORMAT_R32G32B32A32_FLOAT,
                InputSlot: 0,
                AlignedByteOffset: 40,
                InputSlotClass: D3D11_INPUT_PER_VERTEX_DATA,
                InstanceDataStepRate: 0,
            },
        ];
        let mut hud_input_layout = None;
        unsafe {
            d3d_device.CreateInputLayout(&input_descs, HUD_VS_BYTES, Some(&mut hud_input_layout))
        }
        .context("creating HUD input layout")?;
        let hud_input_layout =
            hud_input_layout.ok_or_else(|| anyhow!("CreateInputLayout returned null"))?;

        let rasterizer_desc = D3D11_RASTERIZER_DESC {
            FillMode: D3D11_FILL_SOLID,
            CullMode: D3D11_CULL_NONE,
            FrontCounterClockwise: false.into(),
            DepthBias: 0,
            DepthBiasClamp: 0.0,
            SlopeScaledDepthBias: 0.0,
            DepthClipEnable: false.into(),
            ScissorEnable: false.into(),
            MultisampleEnable: false.into(),
            AntialiasedLineEnable: false.into(),
        };
        let mut rasterizer_state = None;
        unsafe { d3d_device.CreateRasterizerState(&rasterizer_desc, Some(&mut rasterizer_state)) }
            .context("creating rasterizer state")?;
        let rasterizer_state =
            rasterizer_state.ok_or_else(|| anyhow!("CreateRasterizerState returned null"))?;

        let blend_desc = D3D11_BLEND_DESC {
            AlphaToCoverageEnable: false.into(),
            IndependentBlendEnable: false.into(),
            RenderTarget: [
                D3D11_RENDER_TARGET_BLEND_DESC {
                    BlendEnable: true.into(),
                    SrcBlend: D3D11_BLEND_SRC_ALPHA,
                    DestBlend: D3D11_BLEND_INV_SRC_ALPHA,
                    BlendOp: D3D11_BLEND_OP_ADD,
                    SrcBlendAlpha: D3D11_BLEND_ONE,
                    DestBlendAlpha: D3D11_BLEND_INV_SRC_ALPHA,
                    BlendOpAlpha: D3D11_BLEND_OP_ADD,
                    RenderTargetWriteMask: D3D11_COLOR_WRITE_ENABLE_ALL.0 as u8,
                },
                Default::default(),
                Default::default(),
                Default::default(),
                Default::default(),
                Default::default(),
                Default::default(),
                Default::default(),
            ],
        };
        let mut blend_state = None;
        unsafe { d3d_device.CreateBlendState(&blend_desc, Some(&mut blend_state)) }
            .context("creating alpha blend state")?;
        let blend_state = blend_state.ok_or_else(|| anyhow!("CreateBlendState returned null"))?;

        let sampler_desc = D3D11_SAMPLER_DESC {
            Filter: D3D11_FILTER_MIN_MAG_LINEAR_MIP_POINT,
            AddressU: D3D11_TEXTURE_ADDRESS_CLAMP,
            AddressV: D3D11_TEXTURE_ADDRESS_CLAMP,
            AddressW: D3D11_TEXTURE_ADDRESS_CLAMP,
            MipLODBias: 0.0,
            MaxAnisotropy: 1,
            ComparisonFunc: D3D11_COMPARISON_NEVER,
            BorderColor: [0.0; 4],
            MinLOD: 0.0,
            MaxLOD: f32::MAX,
        };
        let mut sampler = None;
        unsafe { d3d_device.CreateSamplerState(&sampler_desc, Some(&mut sampler)) }
            .context("creating linear sampler")?;
        let sampler = sampler.ok_or_else(|| anyhow!("CreateSamplerState returned null"))?;

        let init_vp = VideoViewport {
            size: [width as f32, height as f32],
            _pad: [0.0, 0.0],
        };
        let vp_cb_desc = D3D11_BUFFER_DESC {
            ByteWidth: std::mem::size_of::<VideoViewport>() as u32,
            Usage: D3D11_USAGE_DYNAMIC,
            BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32,
            CPUAccessFlags: D3D11_CPU_ACCESS_WRITE.0 as u32,
            MiscFlags: 0,
            StructureByteStride: 0,
        };
        let vp_init = D3D11_SUBRESOURCE_DATA {
            pSysMem: bytemuck::bytes_of(&init_vp).as_ptr().cast(),
            SysMemPitch: 0,
            SysMemSlicePitch: 0,
        };
        let mut viewport_cb = None;
        unsafe { d3d_device.CreateBuffer(&vp_cb_desc, Some(&vp_init), Some(&mut viewport_cb)) }
            .context("creating viewport constant buffer")?;
        let viewport_cb = viewport_cb.ok_or_else(|| anyhow!("CreateBuffer returned null"))?;

        let vertex_capacity = 512;
        let vertex_buffer = create_dynamic_vertex_buffer(&d3d_device, vertex_capacity)?;
        let placeholder_srv = create_placeholder_srv(&d3d_device)?;

        Ok(Self {
            factory,
            d3d_device,
            d3d_context,
            swap_chain,
            rtv: Some(rtv),
            d2d_target: Some(d2d_target),
            _d2d_factory: d2d_factory,
            _d2d_device: d2d_device,
            d2d_context,
            d2d_brush,
            dwrite_factory,
            font_loader,
            font_collection,
            font_family_wide,
            locale_wide,
            formats: None,
            title_cache: None,
            empty_cache: None,
            left_time_cache: None,
            right_time_cache: None,
            utf16_scratch: Vec::with_capacity(128),
            video_vs,
            video_ps,
            blur_vs,
            blur_h_ps,
            blur_v_ps,
            hud_vs,
            hud_ps,
            hud_input_layout,
            rasterizer_state,
            blend_state,
            sampler,
            viewport_cb,
            vertex_buffer,
            vertex_capacity,
            placeholder_srv,
            video_tex: None,
            video_srv: None,
            video_size: None,
            last_frame_id: None,
            video_ready: false,
            blur_targets: None,
            blur_dirty: false,
            hud_overlay: None,
            width,
            height,
            tokens,
            settings,
            vertices_scratch: Vec::with_capacity(256),
            menu_vertices_scratch: Vec::with_capacity(96),
            window,
        })
    }

    pub fn resize(&mut self, width: u32, height: u32, _scale_factor: f64) {
        if width == 0 || height == 0 {
            return;
        }
        let width = width.min(8192);
        let height = height.min(8192);
        if width == self.width && height == self.height && self.rtv.is_some() {
            return;
        }
        unsafe {
            self.d2d_context.SetTarget(None);
            self.d2d_target = None;
            self.d3d_context.OMSetRenderTargets(None, None);
            self.rtv = None;
            self.d3d_context.Flush();
            if self
                .swap_chain
                .ResizeBuffers(2, width, height, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SWAP_CHAIN_FLAG(0))
                .is_ok()
            {
                if let Ok((rtv, d2d_target)) =
                    create_swap_chain_targets(&self.d3d_device, &self.d2d_context, &self.swap_chain)
                {
                    self.rtv = Some(rtv);
                    self.d2d_target = Some(d2d_target);
                    self.width = width;
                    self.height = height;
                    self.blur_dirty = true;
                }
            }
        }
    }

    pub fn update_settings(&mut self, settings: AppSettings) {
        self.settings = settings.sanitized();
    }

    /// Releases decoded video textures and offscreen frosted-blur targets when
    /// switching into idle or compact audio-only playback.
    pub fn release_video_resources(&mut self) {
        self.video_tex = None;
        self.video_srv = None;
        self.video_size = None;
        self.last_frame_id = None;
        self.video_ready = false;
        self.blur_targets = None;
        self.blur_dirty = false;
    }

    /// Releases cached DirectComposition HUD overlay surfaces when leaving
    /// zero-copy hardware video mode for idle or audio-only playback.
    pub fn release_hud_overlay(&mut self) {
        if self.hud_overlay.is_some() {
            unsafe {
                self.d2d_context.SetTarget(None);
                self.d3d_context.OMSetRenderTargets(None, None);
            }
            self.hud_overlay = None;
        }
    }

    /// Reclaims idle driver staging allocations back to the OS.
    pub fn trim_memory(&mut self) {
        if let Ok(dxgi3) = self.d3d_device.cast::<IDXGIDevice3>() {
            unsafe {
                dxgi3.Trim();
            }
        }
        self.vertices_scratch.shrink_to(256);
        self.menu_vertices_scratch.shrink_to(96);
        self.utf16_scratch.shrink_to(128);
    }

    /// Returns `Some(cycle_dp)` when the window title exceeds the available
    /// title-bar span and should smoothly marquee-scroll.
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
        self.ensure_formats(scale).ok()?;
        let fmt = self.formats.as_ref()?.title.clone();
        Self::ensure_cached_layout(
            &self.dwrite_factory,
            &fmt,
            title,
            16384.0 * scale,
            24.0 * scale,
            &mut self.title_cache,
            &mut self.utf16_scratch,
        )
        .ok()?;
        let title_w_dp = self.title_cache.as_ref()?.width_px / scale;
        let width_dp = window_width_px as f32 / scale;
        let (band_left_dp, band_right_dp) = title_band_dp(width_dp);
        let available_dp = (band_right_dp - band_left_dp - 18.0).max(20.0);
        (title_w_dp > available_dp + 1.0).then_some(title_w_dp + TITLE_MARQUEE_GAP_DP)
    }

    fn ensure_formats(&mut self, scale: f32) -> anyhow::Result<()> {
        let scale = scale.max(0.25);
        if self
            .formats
            .as_ref()
            .is_some_and(|f| (f.scale - scale).abs() < 0.001)
        {
            return Ok(());
        }
        let make = |dp: f32| -> anyhow::Result<IDWriteTextFormat> {
            unsafe {
                let fmt = self
                    .dwrite_factory
                    .CreateTextFormat(
                        PCWSTR(self.font_family_wide.as_ptr()),
                        self.font_collection.as_ref(),
                        DWRITE_FONT_WEIGHT_NORMAL,
                        DWRITE_FONT_STYLE_NORMAL,
                        DWRITE_FONT_STRETCH_NORMAL,
                        dp * scale,
                        PCWSTR(self.locale_wide.as_ptr()),
                    )
                    .context("creating DirectWrite text format")?;
                let _ = fmt.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
                let _ = fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_NEAR);
                Ok(fmt)
            }
        };
        let formats = TextFormats {
            scale,
            title: make(13.0)?,
            empty: make(14.0)?,
            time: make(self.tokens.time_font_size)?,
            menu_label: make(12.0)?,
            menu_detail: make(11.0)?,
        };
        self.formats = Some(formats);
        self.title_cache = None;
        self.empty_cache = None;
        self.left_time_cache = None;
        self.right_time_cache = None;
        Ok(())
    }

    fn ensure_cached_layout(
        dwrite: &IDWriteFactory,
        format: &IDWriteTextFormat,
        text: &str,
        max_w: f32,
        max_h: f32,
        slot: &mut Option<CachedLayout>,
        utf16: &mut Vec<u16>,
    ) -> anyhow::Result<()> {
        if slot.as_ref().is_some_and(|cached| cached.text == text) {
            return Ok(());
        }
        utf16.clear();
        utf16.extend(text.encode_utf16());
        let layout = unsafe { dwrite.CreateTextLayout(utf16, format, max_w, max_h) }
            .context("creating DirectWrite text layout")?;
        let mut metrics = DWRITE_TEXT_METRICS::default();
        unsafe { layout.GetMetrics(&mut metrics) }.context("measuring DirectWrite text")?;
        *slot = Some(CachedLayout {
            text: text.to_owned(),
            layout,
            width_px: metrics.width,
            height_px: metrics.height,
        });
        Ok(())
    }

    fn create_text_layout(
        dwrite: &IDWriteFactory,
        format: &IDWriteTextFormat,
        text: &str,
        max_w: f32,
        max_h: f32,
        utf16: &mut Vec<u16>,
    ) -> anyhow::Result<(IDWriteTextLayout, DWRITE_TEXT_METRICS)> {
        utf16.clear();
        utf16.extend(text.encode_utf16());
        let layout = unsafe { dwrite.CreateTextLayout(utf16, format, max_w, max_h) }
            .context("creating popup DirectWrite text layout")?;
        let mut metrics = DWRITE_TEXT_METRICS::default();
        unsafe { layout.GetMetrics(&mut metrics) }.context("measuring popup DirectWrite text")?;
        Ok((layout, metrics))
    }

    fn update_video_texture(&mut self, frame: &VideoFrame) -> anyhow::Result<()> {
        if frame.width == 0
            || frame.height == 0
            || frame.stride < frame.width as usize * 4
            || frame
                .stride
                .checked_mul(frame.height as usize)
                .is_none_or(|needed| frame.pixels.len() < needed)
        {
            return Ok(());
        }
        if frame.id != 0 && self.last_frame_id == Some(frame.id) {
            return Ok(());
        }
        let size = (frame.width, frame.height);
        if self.video_size != Some(size) || self.video_tex.is_none() {
            let desc = D3D11_TEXTURE2D_DESC {
                Width: frame.width,
                Height: frame.height,
                MipLevels: 1,
                ArraySize: 1,
                Format: DXGI_FORMAT_R8G8B8A8_UNORM_SRGB,
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                Usage: D3D11_USAGE_DYNAMIC,
                BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
                CPUAccessFlags: D3D11_CPU_ACCESS_WRITE.0 as u32,
                MiscFlags: 0,
            };
            let mut tex = None;
            unsafe { self.d3d_device.CreateTexture2D(&desc, None, Some(&mut tex)) }
                .context("creating video frame D3D11 texture")?;
            let tex = tex.ok_or_else(|| anyhow!("CreateTexture2D returned null"))?;
            let srv_desc = D3D11_SHADER_RESOURCE_VIEW_DESC {
                Format: DXGI_FORMAT_R8G8B8A8_UNORM_SRGB,
                ViewDimension: D3D_SRV_DIMENSION_TEXTURE2D,
                Anonymous: windows::Win32::Graphics::Direct3D11::D3D11_SHADER_RESOURCE_VIEW_DESC_0 {
                    Texture2D: D3D11_TEX2D_SRV {
                        MostDetailedMip: 0,
                        MipLevels: 1,
                    },
                },
            };
            let mut srv = None;
            unsafe {
                self.d3d_device
                    .CreateShaderResourceView(&tex, Some(&srv_desc), Some(&mut srv))
            }
            .context("creating video frame SRV")?;
            let srv = srv.ok_or_else(|| anyhow!("CreateShaderResourceView returned null"))?;
            self.video_tex = Some(tex);
            self.video_srv = Some(srv);
            self.video_size = Some(size);
        }
        if let Some(tex) = &self.video_tex {
            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            unsafe {
                self.d3d_context
                    .Map(tex, 0, D3D11_MAP_WRITE_DISCARD, 0, Some(&mut mapped))
            }
            .context("mapping video frame texture")?;
            let dst_pitch = mapped.RowPitch as usize;
            let row_bytes = frame.width as usize * 4;
            let dst_base = mapped.pData.cast::<u8>();
            let src_stride = frame.stride;
            unsafe {
                if dst_pitch == src_stride {
                    std::ptr::copy_nonoverlapping(
                        frame.pixels.as_ptr(),
                        dst_base,
                        src_stride * frame.height as usize,
                    );
                } else {
                    for y in 0..frame.height as usize {
                        let src = frame.pixels.as_ptr().add(y * src_stride);
                        let dst = dst_base.add(y * dst_pitch);
                        std::ptr::copy_nonoverlapping(src, dst, row_bytes);
                    }
                }
                self.d3d_context.Unmap(tex, 0);
            }
        }
        self.last_frame_id = (frame.id != 0).then_some(frame.id);
        self.video_ready = true;
        self.blur_dirty = true;
        Ok(())
    }

    fn ensure_blur_targets(&mut self) -> anyhow::Result<&BlurTargets> {
        if self.blur_targets.is_none() {
            let make_rt = || -> anyhow::Result<(
                ID3D11Texture2D,
                ID3D11RenderTargetView,
                ID3D11ShaderResourceView,
            )> {
                let desc = D3D11_TEXTURE2D_DESC {
                    Width: BLUR_WIDTH,
                    Height: BLUR_HEIGHT,
                    MipLevels: 1,
                    ArraySize: 1,
                    Format: DXGI_FORMAT_R8G8B8A8_UNORM_SRGB,
                    SampleDesc: DXGI_SAMPLE_DESC {
                        Count: 1,
                        Quality: 0,
                    },
                    Usage: D3D11_USAGE_DEFAULT,
                    BindFlags: (D3D11_BIND_RENDER_TARGET | D3D11_BIND_SHADER_RESOURCE).0 as u32,
                    CPUAccessFlags: 0,
                    MiscFlags: 0,
                };
                let mut tex = None;
                unsafe { self.d3d_device.CreateTexture2D(&desc, None, Some(&mut tex)) }
                    .context("creating frosted blur texture")?;
                let tex = tex.ok_or_else(|| anyhow!("blur CreateTexture2D returned null"))?;
                let mut rtv = None;
                unsafe { self.d3d_device.CreateRenderTargetView(&tex, None, Some(&mut rtv)) }
                    .context("creating frosted blur RTV")?;
                let rtv = rtv.ok_or_else(|| anyhow!("blur CreateRenderTargetView returned null"))?;
                let mut srv = None;
                unsafe {
                    self.d3d_device
                        .CreateShaderResourceView(&tex, None, Some(&mut srv))
                }
                .context("creating frosted blur SRV")?;
                let srv =
                    srv.ok_or_else(|| anyhow!("blur CreateShaderResourceView returned null"))?;
                Ok((tex, rtv, srv))
            };
            let (tex_a, rtv_a, srv_a) = make_rt()?;
            let (tex_b, rtv_b, srv_b) = make_rt()?;
            self.blur_targets = Some(BlurTargets {
                _tex_a: tex_a,
                _tex_b: tex_b,
                rtv_a,
                rtv_b,
                srv_a,
                srv_b,
            });
            self.blur_dirty = true;
        }
        Ok(self.blur_targets.as_ref().expect("blur targets initialized"))
    }

    fn upload_viewport_cb(&self, w: f32, h: f32) -> anyhow::Result<()> {
        let data = VideoViewport {
            size: [w, h],
            _pad: [0.0, 0.0],
        };
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        unsafe {
            self.d3d_context
                .Map(&self.viewport_cb, 0, D3D11_MAP_WRITE_DISCARD, 0, Some(&mut mapped))
        }
        .context("mapping viewport constant buffer")?;
        unsafe {
            std::ptr::copy_nonoverlapping(
                bytemuck::bytes_of(&data).as_ptr(),
                mapped.pData.cast::<u8>(),
                std::mem::size_of::<VideoViewport>(),
            );
            self.d3d_context.Unmap(&self.viewport_cb, 0);
        }
        Ok(())
    }

    fn upload_vertices(&mut self, vertices: &[Vertex]) -> anyhow::Result<()> {
        if vertices.is_empty() {
            return Ok(());
        }
        if vertices.len() > self.vertex_capacity {
            let new_cap = vertices.len().next_power_of_two().max(512);
            self.vertex_buffer = create_dynamic_vertex_buffer(&self.d3d_device, new_cap)?;
            self.vertex_capacity = new_cap;
        }
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        unsafe {
            self.d3d_context
                .Map(&self.vertex_buffer, 0, D3D11_MAP_WRITE_DISCARD, 0, Some(&mut mapped))
        }
        .context("mapping vertex buffer")?;
        let byte_len = std::mem::size_of_val(vertices);
        unsafe {
            std::ptr::copy_nonoverlapping(
                bytemuck::cast_slice(vertices).as_ptr(),
                mapped.pData.cast::<u8>(),
                byte_len,
            );
            self.d3d_context.Unmap(&self.vertex_buffer, 0);
        }
        Ok(())
    }

    fn draw_hud_vertices(
        &mut self,
        rtv: &ID3D11RenderTargetView,
        backdrop_srv: &ID3D11ShaderResourceView,
        w: f32,
        h: f32,
        vertices: &[Vertex],
    ) -> anyhow::Result<()> {
        if vertices.is_empty() {
            return Ok(());
        }
        self.upload_vertices(vertices)?;
        let stride = std::mem::size_of::<Vertex>() as u32;
        let offset = 0u32;
        let vp = D3D11_VIEWPORT {
            TopLeftX: 0.0,
            TopLeftY: 0.0,
            Width: w,
            Height: h,
            MinDepth: 0.0,
            MaxDepth: 1.0,
        };
        unsafe {
            self.d3d_context
                .OMSetRenderTargets(Some(&[Some(rtv.clone())]), None);
            self.d3d_context.RSSetViewports(Some(&[vp]));
            self.d3d_context.RSSetState(&self.rasterizer_state);
            self.d3d_context.OMSetBlendState(&self.blend_state, None, u32::MAX);
            self.d3d_context.IASetInputLayout(&self.hud_input_layout);
            self.d3d_context
                .IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            self.d3d_context.IASetVertexBuffers(
                0,
                1,
                Some(&Some(self.vertex_buffer.clone())),
                Some(&stride),
                Some(&offset),
            );
            self.d3d_context.VSSetShader(&self.hud_vs, None);
            self.d3d_context.PSSetShader(&self.hud_ps, None);
            self.d3d_context
                .PSSetConstantBuffers(0, Some(&[Some(self.viewport_cb.clone())]));
            self.d3d_context
                .PSSetSamplers(0, Some(&[Some(self.sampler.clone())]));
            self.d3d_context
                .PSSetShaderResources(0, Some(&[Some(backdrop_srv.clone())]));
            self.d3d_context.Draw(vertices.len() as u32, 0);
            self.d3d_context.PSSetShaderResources(0, Some(&[None]));
            self.d3d_context.OMSetRenderTargets(None, None);
        }
        Ok(())
    }

    fn prepare_hud(
        &mut self,
        width_u32: u32,
        height_u32: u32,
        state: &State,
        motion: UiMotion,
        popup_menu: Option<&PopupMenu>,
        audio_mode: bool,
        force_no_blur: bool,
    ) -> anyhow::Result<PreparedHud> {
        let scale = self.window.scale_factor().max(0.25) as f32;
        let width_px = width_u32 as f32;
        let height_px = height_u32 as f32;
        let width_dp = width_px / scale;
        let height_dp = height_px / scale;

        self.ensure_formats(scale)?;

        let title_text = if state.title.is_empty() {
            "Masuzu Player"
        } else {
            state.title.as_str()
        };
        let elapsed = masuzu_core::time_label(state.position, state.duration.unwrap_or_default());
        let right = state
            .duration
            .map(|duration| {
                if self.settings.playback.time_right_mode == "remaining" {
                    format!(
                        "-{}",
                        masuzu_core::time_label((duration - state.position).max(0.0), duration)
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

        let hud_visible =
            state.playback != masuzu_core::Playback::Idle && motion.hud_opacity > 0.005;
        let chrome_visible = motion.chrome_opacity > 0.005;

        if chrome_visible {
            let fmt = self.formats.as_ref().unwrap().title.clone();
            Self::ensure_cached_layout(
                &self.dwrite_factory,
                &fmt,
                title_text,
                16384.0 * scale,
                24.0 * scale,
                &mut self.title_cache,
                &mut self.utf16_scratch,
            )?;
        }
        if state.playback == masuzu_core::Playback::Idle {
            let empty_msg = if self.settings.general.language == "vi" {
                "Kéo thả tệp vào đây hoặc nhấn Ctrl+O"
            } else {
                "Drop a file here or press Ctrl+O"
            };
            let fmt = self.formats.as_ref().unwrap().empty.clone();
            Self::ensure_cached_layout(
                &self.dwrite_factory,
                &fmt,
                empty_msg,
                width_px.max(64.0),
                height_px.max(32.0),
                &mut self.empty_cache,
                &mut self.utf16_scratch,
            )?;
        }
        if hud_visible {
            let fmt = self.formats.as_ref().unwrap().time.clone();
            Self::ensure_cached_layout(
                &self.dwrite_factory,
                &fmt,
                &elapsed,
                160.0 * scale,
                24.0 * scale,
                &mut self.left_time_cache,
                &mut self.utf16_scratch,
            )?;
            Self::ensure_cached_layout(
                &self.dwrite_factory,
                &fmt,
                &right,
                160.0 * scale,
                24.0 * scale,
                &mut self.right_time_cache,
                &mut self.utf16_scratch,
            )?;
        }

        let title_text_width_dp = self
            .title_cache
            .as_ref()
            .map_or(0.0, |c| c.width_px / scale);
        let title_icon_slot_dp = if state.title.is_empty() { 0.0 } else { 18.0 };
        let (band_left_dp, band_right_dp) = title_band_dp(width_dp);
        let available_title_dp = (band_right_dp - band_left_dp - title_icon_slot_dp).max(20.0);
        let title_overflows =
            !state.title.is_empty() && title_text_width_dp > available_title_dp + 1.0;
        let title_group_left_dp = if title_overflows {
            band_left_dp
        } else {
            ((width_dp - (title_text_width_dp + title_icon_slot_dp)) * 0.5).max(band_left_dp)
        };

        let layout = HudLayout::new_with_mode(width_px, height_px, scale, self.tokens, audio_mode);
        let popup_visible = popup_menu.is_some() && motion.menu_opacity > 0.005;
        let popup_layout: Option<PopupLayout> = popup_menu
            .filter(|_| popup_visible)
            .map(|menu| menu.layout(width_px, height_px, scale, self.tokens.title_bar_height));

        self.vertices_scratch.clear();
        let mut vertices = std::mem::take(&mut self.vertices_scratch);
        draw_controls(
            &mut vertices,
            layout,
            width_px,
            height_px,
            scale,
            self.tokens,
            &self.settings,
            state,
            chrome_visible,
            hud_visible,
            motion,
            if state.title.is_empty() {
                -100.0 * scale
            } else {
                title_group_left_dp * scale
            },
            force_no_blur,
        );
        self.vertices_scratch = vertices;

        self.menu_vertices_scratch.clear();
        let mut menu_vertices = std::mem::take(&mut self.menu_vertices_scratch);
        if let (Some(menu), Some(pl)) = (popup_menu.filter(|_| popup_visible), popup_layout.as_ref())
        {
            draw_popup_menu(
                &mut menu_vertices,
                width_px,
                height_px,
                scale,
                self.tokens,
                &self.settings,
                menu,
                pl,
                motion,
                false,
                1.0,
                force_no_blur,
            );
        }
        self.menu_vertices_scratch = menu_vertices;

        Ok(PreparedHud {
            scale,
            width_px,
            height_px,
            width_dp,
            height_dp,
            hud_visible,
            chrome_visible,
            popup_visible,
            title_group_left_dp,
            band_right_dp,
            title_icon_slot_dp,
            title_text_width_dp,
            title_overflows,
            layout,
            popup_layout,
        })
    }

    fn ensure_hud_overlay(
        &mut self,
        hud_hwnd_raw: isize,
        width: u32,
        height: u32,
    ) -> anyhow::Result<()> {
        let width = width.clamp(1, 8192);
        let height = height.clamp(1, 8192);
        if let Some(overlay) = self.hud_overlay.as_mut() {
            if overlay.hwnd_raw == hud_hwnd_raw {
                if overlay.width != width || overlay.height != height || overlay.rtv.is_none() {
                    unsafe {
                        self.d2d_context.SetTarget(None);
                        overlay.d2d_target = None;
                        self.d3d_context.OMSetRenderTargets(None, None);
                        overlay.rtv = None;
                        self.d3d_context.Flush();
                        overlay
                            .swap_chain
                            .ResizeBuffers(
                                2,
                                width,
                                height,
                                DXGI_FORMAT_B8G8R8A8_UNORM,
                                DXGI_SWAP_CHAIN_FLAG(0),
                            )
                            .context("resizing DirectComposition HUD swapchain")?;
                        let (rtv, d2d_target) = create_swap_chain_targets(
                            &self.d3d_device,
                            &self.d2d_context,
                            &overlay.swap_chain,
                        )?;
                        let _ = overlay.dcomp_visual.SetContent(&overlay.swap_chain);
                        let _ = overlay.dcomp_device.Commit();
                        overlay.rtv = Some(rtv);
                        overlay.d2d_target = Some(d2d_target);
                        overlay.width = width;
                        overlay.height = height;
                    }
                }
                return Ok(());
            }
            self.release_hud_overlay();
        }

        let desc = DXGI_SWAP_CHAIN_DESC1 {
            Width: width,
            Height: height,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            Stereo: false.into(),
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
            BufferCount: 2,
            Scaling: DXGI_SCALING_STRETCH,
            SwapEffect: DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL,
            AlphaMode: DXGI_ALPHA_MODE_PREMULTIPLIED,
            Flags: 0,
        };
        let swap_chain = unsafe {
            self.factory
                .CreateSwapChainForComposition(&self.d3d_device, &desc, None)
        }
        .context("creating DirectComposition HUD swapchain")?;
        let dxgi_device: IDXGIDevice = self.d3d_device.cast().context("querying IDXGIDevice")?;
        let dcomp_device = unsafe { dyn_gfx::dcomp_create_device(&dxgi_device) }
            .context("creating DirectComposition device")?;
        let dcomp_target = unsafe {
            dcomp_device.CreateTargetForHwnd(HWND(hud_hwnd_raw as *mut _), true)
        }
        .context("creating DirectComposition target")?;
        let dcomp_visual =
            unsafe { dcomp_device.CreateVisual() }.context("creating DirectComposition visual")?;
        unsafe {
            dcomp_visual
                .SetContent(&swap_chain)
                .context("binding HUD swapchain to DirectComposition visual")?;
            dcomp_target
                .SetRoot(&dcomp_visual)
                .context("setting DirectComposition root visual")?;
            dcomp_device
                .Commit()
                .context("committing DirectComposition tree")?;
        }
        let (rtv, d2d_target) =
            create_swap_chain_targets(&self.d3d_device, &self.d2d_context, &swap_chain)?;
        self.hud_overlay = Some(HudOverlaySurface {
            hwnd_raw: hud_hwnd_raw,
            dcomp_device,
            _dcomp_target: dcomp_target,
            dcomp_visual,
            swap_chain,
            rtv: Some(rtv),
            d2d_target: Some(d2d_target),
            width,
            height,
        });
        Ok(())
    }

    /// Renders only the translucent HUD controls, centered marquee title, and
    /// popover menu into an owned premultiplied DirectComposition overlay HWND
    /// sitting above the zero-copy native `libmpv` video surface. Returns
    /// `Ok(true)` when overlay elements are visible, or `Ok(false)` when all
    /// overlays are hidden so the caller can hide the overlay HWND.
    pub fn render_video_overlay(
        &mut self,
        hud_hwnd_raw: isize,
        state: &State,
        motion: UiMotion,
        popup_menu: Option<&PopupMenu>,
    ) -> anyhow::Result<bool> {
        if hud_hwnd_raw == 0 {
            return Ok(false);
        }
        let win_size = self.window.inner_size();
        if win_size.width == 0 || win_size.height == 0 {
            return Ok(false);
        }
        let hud_visible =
            state.playback != masuzu_core::Playback::Idle && motion.hud_opacity > 0.005;
        let chrome_visible = motion.chrome_opacity > 0.005;
        let popup_visible = popup_menu.is_some() && motion.menu_opacity > 0.005;
        if !hud_visible && !chrome_visible && !popup_visible {
            return Ok(false);
        }

        self.ensure_hud_overlay(hud_hwnd_raw, win_size.width, win_size.height)?;
        let prep = self.prepare_hud(
            win_size.width,
            win_size.height,
            state,
            motion,
            popup_menu,
            false,
            true,
        )?;
        self.upload_viewport_cb(prep.width_px, prep.height_px)?;

        let (rtv, d2d_target) = {
            let overlay = self.hud_overlay.as_ref().unwrap();
            (
                overlay.rtv.clone().unwrap(),
                overlay.d2d_target.clone().unwrap(),
            )
        };
        let backdrop_srv = self.placeholder_srv.clone();
        unsafe {
            self.d3d_context
                .OMSetRenderTargets(Some(&[Some(rtv.clone())]), None);
            self.d3d_context
                .ClearRenderTargetView(&rtv, &[0.0, 0.0, 0.0, 0.0]);
            self.d3d_context.OMSetRenderTargets(None, None);
        }

        let vertices = std::mem::take(&mut self.vertices_scratch);
        let draw_hud_res = self.draw_hud_vertices(
            &rtv,
            &backdrop_srv,
            prep.width_px,
            prep.height_px,
            &vertices,
        );
        self.vertices_scratch = vertices;
        draw_hud_res?;

        if prep.chrome_visible || prep.hud_visible {
            self.draw_base_text(
                &d2d_target,
                state,
                motion,
                prep.layout,
                false,
                prep.scale,
                prep.width_dp,
                prep.height_dp,
                prep.chrome_visible,
                prep.hud_visible,
                prep.title_group_left_dp,
                prep.band_right_dp,
                prep.title_icon_slot_dp,
                prep.title_text_width_dp,
                prep.title_overflows,
            )?;
        }

        let menu_vertices = std::mem::take(&mut self.menu_vertices_scratch);
        if !menu_vertices.is_empty() {
            let res = self.draw_hud_vertices(
                &rtv,
                &backdrop_srv,
                prep.width_px,
                prep.height_px,
                &menu_vertices,
            );
            self.menu_vertices_scratch = menu_vertices;
            res?;
            if let (Some(menu), Some(pl)) = (
                popup_menu.filter(|_| prep.popup_visible),
                prep.popup_layout.as_ref(),
            ) {
                self.draw_popup_text(&d2d_target, menu, pl, prep.scale, motion, false, 1.0)?;
            }
        } else {
            self.menu_vertices_scratch = menu_vertices;
        }

        let hr = unsafe {
            self.hud_overlay
                .as_ref()
                .unwrap()
                .swap_chain
                .Present(0, DXGI_PRESENT(0))
        };
        if hr.is_err() && hr != windows::Win32::Foundation::DXGI_STATUS_OCCLUDED {
            let _ = hr;
        }
        Ok(true)
    }

    pub fn render(
        &mut self,
        state: &State,
        motion: UiMotion,
        popup_menu: Option<&PopupMenu>,
        video_frame: Option<&VideoFrame>,
        audio_mode: bool,
    ) -> anyhow::Result<()> {
        let win_size = self.window.inner_size();
        if win_size.width == 0 || win_size.height == 0 {
            return Ok(());
        }
        if win_size.width != self.width || win_size.height != self.height {
            self.resize(win_size.width, win_size.height, self.window.scale_factor());
        }
        if self.rtv.is_none() || self.d2d_target.is_none() {
            return Ok(());
        }

        if !audio_mode {
            if let Some(frame) = video_frame {
                self.update_video_texture(frame)?;
            } else if (state.playback == masuzu_core::Playback::Idle
                || state.playback == masuzu_core::Playback::Loading
                || state.audio_only())
                && self.video_ready
            {
                self.release_video_resources();
            }
        } else if self.video_ready || self.blur_targets.is_some() {
            self.release_video_resources();
        }

        let prep = self.prepare_hud(
            self.width,
            self.height,
            state,
            motion,
            popup_menu,
            audio_mode,
            false,
        )?;
        self.upload_viewport_cb(prep.width_px, prep.height_px)?;

        // Drop blur targets when disabled or unused to avoid keeping idle render targets in VRAM.
        let use_blur = !audio_mode
            && self.video_ready
            && (prep.chrome_visible || prep.hud_visible || prep.popup_visible)
            && self.settings.appearance.glass_quality != "L3";
        if !use_blur && self.blur_targets.is_some() {
            self.blur_targets = None;
            self.blur_dirty = false;
        }
        if use_blur {
            self.ensure_blur_targets()?;
            if self.blur_dirty {
                if let (Some(video_srv), Some(blur)) =
                    (self.video_srv.as_ref(), self.blur_targets.as_ref())
                {
                    run_blur_passes(
                        &self.d3d_context,
                        &self.blur_vs,
                        &self.blur_h_ps,
                        &self.blur_v_ps,
                        &self.rasterizer_state,
                        &self.sampler,
                        &self.viewport_cb,
                        video_srv,
                        blur,
                    );
                    self.blur_dirty = false;
                }
            }
        }

        let rtv = self.rtv.clone().unwrap();
        let d2d_target = self.d2d_target.clone().unwrap();
        let backdrop_srv = if use_blur {
            self.blur_targets
                .as_ref()
                .map(|b| b.srv_b.clone())
                .unwrap_or_else(|| self.placeholder_srv.clone())
        } else {
            self.placeholder_srv.clone()
        };

        // Pass 1 (D3D11): clear background, draw video frame, and draw HUD SDF primitives.
        let main_vp = D3D11_VIEWPORT {
            TopLeftX: 0.0,
            TopLeftY: 0.0,
            Width: prep.width_px,
            Height: prep.height_px,
            MinDepth: 0.0,
            MaxDepth: 1.0,
        };
        unsafe {
            self.d3d_context.OMSetRenderTargets(Some(&[Some(rtv.clone())]), None);
            self.d3d_context.ClearRenderTargetView(&rtv, &[0.006, 0.009, 0.015, 1.0]);
            self.d3d_context.RSSetViewports(Some(&[main_vp]));
            self.d3d_context.RSSetState(&self.rasterizer_state);
            if self.video_ready && !audio_mode {
                if let Some(vsrv) = self.video_srv.as_ref() {
                    self.d3d_context.OMSetBlendState(None, None, u32::MAX);
                    self.d3d_context.IASetInputLayout(None);
                    self.d3d_context
                        .IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
                    self.d3d_context.VSSetShader(&self.video_vs, None);
                    self.d3d_context.PSSetShader(&self.video_ps, None);
                    self.d3d_context
                        .PSSetConstantBuffers(0, Some(&[Some(self.viewport_cb.clone())]));
                    self.d3d_context
                        .PSSetSamplers(0, Some(&[Some(self.sampler.clone())]));
                    self.d3d_context
                        .PSSetShaderResources(0, Some(&[Some(vsrv.clone())]));
                    self.d3d_context.Draw(3, 0);
                    self.d3d_context.PSSetShaderResources(0, Some(&[None]));
                }
            }
            self.d3d_context.OMSetRenderTargets(None, None);
        }

        let vertices = std::mem::take(&mut self.vertices_scratch);
        let draw_hud_res = self.draw_hud_vertices(
            &rtv,
            &backdrop_srv,
            prep.width_px,
            prep.height_px,
            &vertices,
        );
        self.vertices_scratch = vertices;
        draw_hud_res?;

        // Pass 2 (Direct2D): title bar text (with smooth marquee), timestamps, empty state.
        let need_base_text =
            prep.chrome_visible || prep.hud_visible || state.playback == masuzu_core::Playback::Idle;
        if need_base_text {
            self.draw_base_text(
                &d2d_target,
                state,
                motion,
                prep.layout,
                audio_mode,
                prep.scale,
                prep.width_dp,
                prep.height_dp,
                prep.chrome_visible,
                prep.hud_visible,
                prep.title_group_left_dp,
                prep.band_right_dp,
                prep.title_icon_slot_dp,
                prep.title_text_width_dp,
                prep.title_overflows,
            )?;
        }

        // Pass 3 (D3D11 + Direct2D): in-window video popover menu sits cleanly above base HUD text.
        let menu_vertices = std::mem::take(&mut self.menu_vertices_scratch);
        if !menu_vertices.is_empty() {
            let res = self.draw_hud_vertices(
                &rtv,
                &backdrop_srv,
                prep.width_px,
                prep.height_px,
                &menu_vertices,
            );
            self.menu_vertices_scratch = menu_vertices;
            res?;
            if let (Some(menu), Some(pl)) = (
                popup_menu.filter(|_| prep.popup_visible),
                prep.popup_layout.as_ref(),
            ) {
                self.draw_popup_text(&d2d_target, menu, pl, prep.scale, motion, false, 1.0)?;
            }
        } else {
            self.menu_vertices_scratch = menu_vertices;
        }

        let hr = unsafe { self.swap_chain.Present(1, DXGI_PRESENT(0)) };
        if hr.is_err() && hr != windows::Win32::Foundation::DXGI_STATUS_OCCLUDED {
            // Re-try cleanly on next frame if device lost/reset.
            let _ = hr;
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_base_text(
        &self,
        d2d_target: &ID2D1Bitmap1,
        state: &State,
        motion: UiMotion,
        layout: HudLayout,
        audio_mode: bool,
        scale: f32,
        width_dp: f32,
        height_dp: f32,
        chrome_visible: bool,
        hud_visible: bool,
        title_group_left_dp: f32,
        band_right_dp: f32,
        title_icon_slot_dp: f32,
        title_text_width_dp: f32,
        title_overflows: bool,
    ) -> anyhow::Result<()> {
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

        unsafe {
            self.d2d_context.SetTarget(d2d_target);
            self.d2d_context.SetTransform(&Matrix3x2::identity());
            self.d2d_context.BeginDraw();
        }

        if chrome_visible {
            if let Some(title) = &self.title_cache {
                let alpha = (238.0 / 255.0) * motion.chrome_opacity.clamp(0.0, 1.0);
                let text_top = (layout.title.height - title.height_px) * 0.5 + chrome_dy;
                let clip_left = (title_group_left_dp + title_icon_slot_dp) * scale;
                let clip_right = (band_right_dp * scale).max(clip_left + 4.0 * scale);
                let clip_bottom = (layout.title.height + chrome_dy.max(0.0)).max(1.0);
                unsafe {
                    self.d2d_brush.SetColor(&D2D1_COLOR_F {
                        r: 242.0 / 255.0,
                        g: 244.0 / 255.0,
                        b: 248.0 / 255.0,
                        a: alpha,
                    });
                }
                if title_overflows && !self.settings.appearance.reduce_motion {
                    let offset_px = motion.title_marquee_offset_dp * scale;
                    let cycle_px = (title_text_width_dp + TITLE_MARQUEE_GAP_DP) * scale;
                    let clip_rect = D2D_RECT_F {
                        left: clip_left,
                        top: 0.0,
                        right: clip_right,
                        bottom: clip_bottom,
                    };
                    let mut used_layer = false;
                    if let Ok(fade_brush) =
                        create_marquee_fade_brush(&self.d2d_context, clip_left, clip_right, offset_px, scale)
                    {
                        let mut params = D2D1_LAYER_PARAMETERS1 {
                            contentBounds: clip_rect,
                            geometricMask: ManuallyDrop::new(None),
                            maskAntialiasMode: D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
                            maskTransform: Matrix3x2::identity(),
                            opacity: 1.0,
                            opacityBrush: ManuallyDrop::new(Some(fade_brush.into())),
                            layerOptions: D2D1_LAYER_OPTIONS1_NONE,
                        };
                        unsafe {
                            self.d2d_context.PushLayer(&params, None);
                            ManuallyDrop::drop(&mut params.opacityBrush);
                        }
                        used_layer = true;
                    } else {
                        unsafe {
                            self.d2d_context
                                .PushAxisAlignedClip(&clip_rect, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
                        }
                    }
                    let x1 = clip_left - offset_px;
                    unsafe {
                        self.d2d_context.DrawTextLayout(
                            D2D_POINT_2F { x: x1, y: text_top },
                            &title.layout,
                            &self.d2d_brush,
                            D2D1_DRAW_TEXT_OPTIONS_NONE,
                        );
                    }
                    if x1 + title.width_px < clip_right {
                        unsafe {
                            self.d2d_context.DrawTextLayout(
                                D2D_POINT_2F {
                                    x: x1 + cycle_px,
                                    y: text_top,
                                },
                                &title.layout,
                                &self.d2d_brush,
                                D2D1_DRAW_TEXT_OPTIONS_NONE,
                            );
                        }
                    }
                    unsafe {
                        if used_layer {
                            self.d2d_context.PopLayer();
                        } else {
                            self.d2d_context.PopAxisAlignedClip();
                        }
                    }
                } else {
                    let clip_rect = D2D_RECT_F {
                        left: (TITLE_SIDE_INSET_DP - 2.0) * scale,
                        top: 0.0,
                        right: (band_right_dp * scale).max(TITLE_SIDE_INSET_DP * scale),
                        bottom: clip_bottom,
                    };
                    unsafe {
                        self.d2d_context
                            .PushAxisAlignedClip(&clip_rect, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
                        self.d2d_context.DrawTextLayout(
                            D2D_POINT_2F {
                                x: clip_left,
                                y: text_top,
                            },
                            &title.layout,
                            &self.d2d_brush,
                            D2D1_DRAW_TEXT_OPTIONS_NONE,
                        );
                        self.d2d_context.PopAxisAlignedClip();
                    }
                }
            }
        }

        if hud_visible && layout.left_time.width > 0.0 && layout.right_time.width > 0.0 {
            let time_alpha = (218.0 / 255.0) * motion.hud_opacity.clamp(0.0, 1.0);
            let timeline_center_y = layout.scrubber.y + layout.scrubber.height * 0.5 + hud_dy;
            unsafe {
                self.d2d_brush.SetColor(&D2D1_COLOR_F {
                    r: 235.0 / 255.0,
                    g: 238.0 / 255.0,
                    b: 245.0 / 255.0,
                    a: time_alpha,
                });
            }
            if let Some(left) = &self.left_time_cache {
                let clip_rect = D2D_RECT_F {
                    left: layout.hud.x,
                    top: layout.hud.y + hud_dy,
                    right: layout.scrubber.x,
                    bottom: layout.hud.y + layout.hud.height + hud_dy,
                };
                unsafe {
                    self.d2d_context
                        .PushAxisAlignedClip(&clip_rect, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
                    self.d2d_context.DrawTextLayout(
                        D2D_POINT_2F {
                            x: layout.left_time.x,
                            y: timeline_center_y - left.height_px * 0.5,
                        },
                        &left.layout,
                        &self.d2d_brush,
                        D2D1_DRAW_TEXT_OPTIONS_NONE,
                    );
                    self.d2d_context.PopAxisAlignedClip();
                }
            }
            if let Some(right) = &self.right_time_cache {
                let right_time_left = (layout.right_time.x + layout.right_time.width - right.width_px)
                    .max(layout.right_time.x);
                let clip_rect = D2D_RECT_F {
                    left: layout.scrubber.x + layout.scrubber.width,
                    top: layout.hud.y + hud_dy,
                    right: layout.hud.x + layout.hud.width,
                    bottom: layout.hud.y + layout.hud.height + hud_dy,
                };
                unsafe {
                    self.d2d_context
                        .PushAxisAlignedClip(&clip_rect, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
                    self.d2d_context.DrawTextLayout(
                        D2D_POINT_2F {
                            x: right_time_left,
                            y: timeline_center_y - right.height_px * 0.5,
                        },
                        &right.layout,
                        &self.d2d_brush,
                        D2D1_DRAW_TEXT_OPTIONS_NONE,
                    );
                    self.d2d_context.PopAxisAlignedClip();
                }
            }
        }

        if state.playback == masuzu_core::Playback::Idle {
            if let Some(empty) = &self.empty_cache {
                unsafe {
                    self.d2d_brush.SetColor(&D2D1_COLOR_F {
                        r: 224.0 / 255.0,
                        g: 228.0 / 255.0,
                        b: 237.0 / 255.0,
                        a: 230.0 / 255.0,
                    });
                    self.d2d_context.DrawTextLayout(
                        D2D_POINT_2F {
                            x: ((width_dp * scale - empty.width_px) * 0.5).max(0.0),
                            y: (height_dp * scale - empty.height_px) * 0.5,
                        },
                        &empty.layout,
                        &self.d2d_brush,
                        D2D1_DRAW_TEXT_OPTIONS_NONE,
                    );
                }
            }
        }

        let res = unsafe { self.d2d_context.EndDraw(None, None) };
        unsafe {
            self.d2d_context.SetTarget(None);
        }
        res.context("ending Direct2D HUD draw")
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_popup_text(
        &mut self,
        d2d_target: &ID2D1Bitmap1,
        menu: &PopupMenu,
        pl: &PopupLayout,
        scale: f32,
        motion: UiMotion,
        standalone: bool,
        y_scale: f32,
    ) -> anyhow::Result<()> {
        let Some(formats) = self.formats.as_ref() else {
            return Ok(());
        };
        let label_fmt = formats.menu_label.clone();
        let detail_fmt = formats.menu_detail.clone();

        let menu_dy = if standalone {
            0.0
        } else {
            motion.menu_offset_y * scale
        };
        let menu_dx = motion.menu_slide_offset_x * scale;
        let content_alpha = if standalone {
            motion.menu_content_opacity.clamp(0.0, 1.0)
        } else {
            (motion.menu_opacity * motion.menu_content_opacity).clamp(0.0, 1.0)
        };
        let panel_h = if !standalone && motion.menu_height_dp > 1.0 {
            motion.menu_height_dp * scale
        } else {
            pl.bounds.height
        };
        let panel_top = if standalone {
            0.0
        } else {
            pl.bounds.y + pl.bounds.height - panel_h + menu_dy
        };
        let clip_pad = 4.0 * scale;
        let clip_rect = D2D_RECT_F {
            left: pl.bounds.x,
            top: panel_top + clip_pad,
            right: pl.bounds.x + pl.bounds.width,
            bottom: (panel_top + panel_h - clip_pad).max(panel_top + clip_pad),
        };

        unsafe {
            self.d2d_context.SetTarget(d2d_target);
            self.d2d_context.SetTransform(&Matrix3x2 {
                M11: 1.0,
                M12: 0.0,
                M21: 0.0,
                M22: y_scale.max(0.1),
                M31: 0.0,
                M32: 0.0,
            });
            self.d2d_context.BeginDraw();
            self.d2d_context
                .PushAxisAlignedClip(&clip_rect, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
        }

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
            if rect.y + menu_dy + rect.height < clip_rect.top
                || rect.y + menu_dy > clip_rect.bottom
            {
                continue;
            }
            let hovered = menu.hovered_row == Some(idx);
            let fg_alpha = if !enabled {
                (115.0 / 255.0) * content_alpha
            } else if hovered {
                content_alpha
            } else {
                (240.0 / 255.0) * content_alpha
            };
            let (label_layout, label_metrics) = Self::create_text_layout(
                &self.dwrite_factory,
                &label_fmt,
                label,
                300.0 * scale,
                24.0 * scale,
                &mut self.utf16_scratch,
            )?;
            unsafe {
                self.d2d_brush.SetColor(&D2D1_COLOR_F {
                    r: 246.0 / 255.0,
                    g: 247.0 / 255.0,
                    b: 250.0 / 255.0,
                    a: fg_alpha,
                });
                self.d2d_context.DrawTextLayout(
                    D2D_POINT_2F {
                        x: rect.x + menu_dx + 22.0 * scale,
                        y: rect.y + menu_dy + (rect.height - label_metrics.height) * 0.5,
                    },
                    &label_layout,
                    &self.d2d_brush,
                    D2D1_DRAW_TEXT_OPTIONS_NONE,
                );
            }
            if !detail.is_empty() {
                let (detail_layout, detail_metrics) = Self::create_text_layout(
                    &self.dwrite_factory,
                    &detail_fmt,
                    detail,
                    120.0 * scale,
                    24.0 * scale,
                    &mut self.utf16_scratch,
                )?;
                let right_pad = if *has_submenu { 20.0 } else { 10.0 } * scale;
                let d_alpha = if hovered {
                    (235.0 / 255.0) * content_alpha
                } else {
                    (155.0 / 255.0) * content_alpha
                };
                unsafe {
                    self.d2d_brush.SetColor(&D2D1_COLOR_F {
                        r: 225.0 / 255.0,
                        g: 228.0 / 255.0,
                        b: 236.0 / 255.0,
                        a: d_alpha,
                    });
                    self.d2d_context.DrawTextLayout(
                        D2D_POINT_2F {
                            x: rect.x + menu_dx + rect.width - right_pad - detail_metrics.width,
                            y: rect.y + menu_dy + (rect.height - detail_metrics.height) * 0.5,
                        },
                        &detail_layout,
                        &self.d2d_brush,
                        D2D1_DRAW_TEXT_OPTIONS_NONE,
                    );
                }
            }
        }

        let res = unsafe {
            self.d2d_context.PopAxisAlignedClip();
            self.d2d_context.EndDraw(None, None)
        };
        unsafe {
            self.d2d_context.SetTransform(&Matrix3x2::identity());
            self.d2d_context.SetTarget(None);
        }
        res.context("ending Direct2D popover draw")
    }

    pub fn create_popup_surface(&self, window: Arc<Window>) -> anyhow::Result<PopupSurface> {
        let size = window.inner_size();
        let width = size.width.max(1);
        let height = size.height.max(1);
        let hwnd = win32_hwnd(&window)?;
        let swap_chain = create_hwnd_swap_chain(&self.factory, &self.d3d_device, hwnd, width, height)?;
        let (rtv, d2d_target) =
            create_swap_chain_targets(&self.d3d_device, &self.d2d_context, &swap_chain)?;
        Ok(PopupSurface {
            window,
            swap_chain,
            rtv: Some(rtv),
            d2d_target: Some(d2d_target),
            width,
            height,
        })
    }

    pub fn render_popup_surface(
        &mut self,
        popup_surface: &mut PopupSurface,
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
        let desired_tex_w = virt_w;
        let desired_tex_h = if settle_exact {
            virt_h
        } else {
            popup_surface.height.max(min_tex_height.max(virt_h)).min(8192)
        };
        if desired_tex_w != popup_surface.width
            || desired_tex_h != popup_surface.height
            || popup_surface.rtv.is_none()
        {
            unsafe {
                self.d2d_context.SetTarget(None);
                popup_surface.d2d_target = None;
                self.d3d_context.OMSetRenderTargets(None, None);
                popup_surface.rtv = None;
                self.d3d_context.Flush();
                if popup_surface
                    .swap_chain
                    .ResizeBuffers(
                        2,
                        desired_tex_w,
                        desired_tex_h,
                        DXGI_FORMAT_B8G8R8A8_UNORM,
                        DXGI_SWAP_CHAIN_FLAG(0),
                    )
                    .is_err()
                {
                    return Ok(false);
                }
                let Ok((rtv, d2d_target)) = create_swap_chain_targets(
                    &self.d3d_device,
                    &self.d2d_context,
                    &popup_surface.swap_chain,
                ) else {
                    return Ok(false);
                };
                popup_surface.rtv = Some(rtv);
                popup_surface.d2d_target = Some(d2d_target);
                popup_surface.width = desired_tex_w;
                popup_surface.height = desired_tex_h;
            }
        }
        let tex_w = popup_surface.width as f32;
        let tex_h = popup_surface.height as f32;
        let virtual_w_f = virt_w as f32;
        let virtual_h_f = virt_h as f32;
        let y_scale = tex_h / virtual_h_f.max(1.0);
        let scale = popup_surface.window.scale_factor().max(0.25) as f32;
        self.ensure_formats(scale)?;
        let pl = menu.layout_standalone(virtual_w_f, virtual_h_f, scale);

        self.menu_vertices_scratch.clear();
        let mut vertices = std::mem::take(&mut self.menu_vertices_scratch);
        let standalone_motion = UiMotion {
            menu_opacity: 1.0,
            menu_offset_y: 0.0,
            menu_height_dp: 0.0,
            ..motion
        };
        draw_popup_menu(
            &mut vertices,
            tex_w,
            tex_h,
            scale,
            self.tokens,
            &self.settings,
            menu,
            &pl,
            standalone_motion,
            true,
            y_scale,
            true,
        );

        self.upload_viewport_cb(tex_w, tex_h)?;
        let rtv = popup_surface.rtv.clone().unwrap();
        let d2d_target = popup_surface.d2d_target.clone().unwrap();
        let backdrop_srv = self.placeholder_srv.clone();

        unsafe {
            self.d3d_context
                .OMSetRenderTargets(Some(&[Some(rtv.clone())]), None);
            self.d3d_context
                .ClearRenderTargetView(&rtv, &[0.017, 0.017, 0.021, 1.0]);
            self.d3d_context.OMSetRenderTargets(None, None);
        }
        let draw_res = self.draw_hud_vertices(&rtv, &backdrop_srv, tex_w, tex_h, &vertices);
        self.menu_vertices_scratch = vertices;
        draw_res?;

        self.draw_popup_text(&d2d_target, menu, &pl, scale, motion, true, y_scale)?;

        // Present immediately without VSync blocking so secondary popover animations
        // never stall the main window's refresh pacing.
        let hr = unsafe { popup_surface.swap_chain.Present(0, DXGI_PRESENT(0)) };
        Ok(hr.is_ok() || hr == windows::Win32::Foundation::DXGI_STATUS_OCCLUDED)
    }
}

/// Creates the D3D11 device on Microsoft's WARP rasterizer by default to
/// avoid dual-driver hybrid-GPU commit (~95 MB), with an optional opt-in to
/// hardware rendering via `MASUZU_GPU_RENDERER=1`.
fn create_d3d11_device() -> anyhow::Result<(ID3D11Device, ID3D11DeviceContext)> {
    let feature_levels = [D3D_FEATURE_LEVEL_11_0, D3D_FEATURE_LEVEL_10_1];
    let prefer_hw = std::env::var("MASUZU_GPU_RENDERER").as_deref() == Ok("1");
    let order = if prefer_hw {
        [D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP]
    } else {
        [D3D_DRIVER_TYPE_WARP, D3D_DRIVER_TYPE_HARDWARE]
    };
    let mut last_err = None;
    for driver_type in order {
        let res = unsafe {
            dyn_gfx::d3d11_create_device(
                driver_type,
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                &feature_levels,
            )
        };
        match res {
            Ok(pair) => return Ok(pair),
            Err(err) => last_err = Some(err),
        }
    }
    Err(anyhow!(
        "creating Direct3D 11 device failed: {:?}",
        last_err
    ))
}

pub(crate) fn win32_hwnd(window: &Window) -> anyhow::Result<HWND> {
    let handle = window
        .window_handle()
        .context("reading window handle")?;
    let RawWindowHandle::Win32(win32) = handle.as_raw() else {
        return Err(anyhow!("expected a Win32 window handle"));
    };
    Ok(HWND(win32.hwnd.get() as *mut _))
}

fn create_hwnd_swap_chain(
    factory: &IDXGIFactory2,
    device: &ID3D11Device,
    hwnd: HWND,
    width: u32,
    height: u32,
) -> anyhow::Result<IDXGISwapChain1> {
    let desc = DXGI_SWAP_CHAIN_DESC1 {
        Width: width.max(1),
        Height: height.max(1),
        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
        Stereo: false.into(),
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
        BufferCount: 2,
        Scaling: windows::Win32::Graphics::Dxgi::DXGI_SCALING_STRETCH,
        SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
        AlphaMode: windows::Win32::Graphics::Dxgi::Common::DXGI_ALPHA_MODE_IGNORE,
        Flags: 0,
    };
    unsafe { factory.CreateSwapChainForHwnd(device, hwnd, &desc, None, None) }
        .context("creating DXGI Flip-Model swapchain")
}

fn create_swap_chain_targets(
    device: &ID3D11Device,
    d2d_context: &ID2D1DeviceContext,
    swap_chain: &IDXGISwapChain1,
) -> anyhow::Result<(ID3D11RenderTargetView, ID2D1Bitmap1)> {
    let backbuffer: ID3D11Texture2D =
        unsafe { swap_chain.GetBuffer(0) }.context("getting swapchain backbuffer")?;
    let rtv_desc = D3D11_RENDER_TARGET_VIEW_DESC {
        Format: DXGI_FORMAT_B8G8R8A8_UNORM_SRGB,
        ViewDimension: D3D11_RTV_DIMENSION_TEXTURE2D,
        Anonymous: windows::Win32::Graphics::Direct3D11::D3D11_RENDER_TARGET_VIEW_DESC_0 {
            Texture2D: D3D11_TEX2D_RTV { MipSlice: 0 },
        },
    };
    let mut rtv = None;
    unsafe { device.CreateRenderTargetView(&backbuffer, Some(&rtv_desc), Some(&mut rtv)) }
        .context("creating sRGB swapchain RTV")?;
    let rtv = rtv.ok_or_else(|| anyhow!("CreateRenderTargetView returned null"))?;

    let surface: IDXGISurface = backbuffer.cast().context("casting backbuffer to IDXGISurface")?;
    let bmp_props = D2D1_BITMAP_PROPERTIES1 {
        pixelFormat: D2D1_PIXEL_FORMAT {
            format: DXGI_FORMAT_B8G8R8A8_UNORM,
            alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
        },
        dpiX: 96.0,
        dpiY: 96.0,
        bitmapOptions: D2D1_BITMAP_OPTIONS_TARGET | D2D1_BITMAP_OPTIONS_CANNOT_DRAW,
        colorContext: ManuallyDrop::new(None),
    };
    let d2d_target = unsafe { d2d_context.CreateBitmapFromDxgiSurface(&surface, Some(&bmp_props)) }
        .context("creating Direct2D swapchain bitmap target")?;
    Ok((rtv, d2d_target))
}

fn create_vertex_shader(device: &ID3D11Device, bytes: &[u8]) -> anyhow::Result<ID3D11VertexShader> {
    let mut shader = None;
    unsafe { device.CreateVertexShader(bytes, None::<&ID3D11ClassLinkage>, Some(&mut shader)) }?;
    shader.ok_or_else(|| anyhow!("CreateVertexShader returned null"))
}

fn create_pixel_shader(device: &ID3D11Device, bytes: &[u8]) -> anyhow::Result<ID3D11PixelShader> {
    let mut shader = None;
    unsafe { device.CreatePixelShader(bytes, None::<&ID3D11ClassLinkage>, Some(&mut shader)) }?;
    shader.ok_or_else(|| anyhow!("CreatePixelShader returned null"))
}

fn create_dynamic_vertex_buffer(device: &ID3D11Device, capacity: usize) -> anyhow::Result<ID3D11Buffer> {
    let desc = D3D11_BUFFER_DESC {
        ByteWidth: (capacity * std::mem::size_of::<Vertex>()) as u32,
        Usage: D3D11_USAGE_DYNAMIC,
        BindFlags: D3D11_BIND_VERTEX_BUFFER.0 as u32,
        CPUAccessFlags: D3D11_CPU_ACCESS_WRITE.0 as u32,
        MiscFlags: 0,
        StructureByteStride: 0,
    };
    let mut buf = None;
    unsafe { device.CreateBuffer(&desc, None, Some(&mut buf)) }
        .context("creating dynamic HUD vertex buffer")?;
    buf.ok_or_else(|| anyhow!("CreateBuffer returned null"))
}

fn create_placeholder_srv(device: &ID3D11Device) -> anyhow::Result<ID3D11ShaderResourceView> {
    let pixel: [u8; 4] = [18, 22, 30, 255];
    let desc = D3D11_TEXTURE2D_DESC {
        Width: 1,
        Height: 1,
        MipLevels: 1,
        ArraySize: 1,
        Format: DXGI_FORMAT_R8G8B8A8_UNORM_SRGB,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Usage: D3D11_USAGE_IMMUTABLE,
        BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
        CPUAccessFlags: 0,
        MiscFlags: 0,
    };
    let init = D3D11_SUBRESOURCE_DATA {
        pSysMem: pixel.as_ptr().cast(),
        SysMemPitch: 4,
        SysMemSlicePitch: 4,
    };
    let mut tex = None;
    unsafe { device.CreateTexture2D(&desc, Some(&init), Some(&mut tex)) }
        .context("creating 1x1 placeholder texture")?;
    let tex = tex.ok_or_else(|| anyhow!("placeholder CreateTexture2D returned null"))?;
    let mut srv = None;
    unsafe { device.CreateShaderResourceView(&tex, None, Some(&mut srv)) }
        .context("creating 1x1 placeholder SRV")?;
    srv.ok_or_else(|| anyhow!("placeholder CreateShaderResourceView returned null"))
}

fn load_embedded_inter_font(
    dwrite: &IDWriteFactory,
) -> (
    Option<IDWriteInMemoryFontFileLoader>,
    Option<IDWriteFontCollection>,
    &'static str,
) {
    let Ok(factory5) = dwrite.cast::<IDWriteFactory5>() else {
        return (None, None, "Segoe UI");
    };
    let Ok(loader) = (unsafe { factory5.CreateInMemoryFontFileLoader() }) else {
        return (None, None, "Segoe UI");
    };
    let loader_base: IDWriteFontFileLoader = loader.clone().into();
    if unsafe { factory5.RegisterFontFileLoader(&loader_base) }.is_err() {
        return (None, None, "Segoe UI");
    }
    let font_file = unsafe {
        loader.CreateInMemoryFontFileReference(
            &factory5,
            INTER_FONT_DATA.as_ptr().cast(),
            INTER_FONT_DATA.len() as u32,
            None::<&windows::core::IUnknown>,
        )
    };
    let Ok(font_file) = font_file else {
        unsafe {
            let _ = factory5.UnregisterFontFileLoader(&loader_base);
        }
        return (None, None, "Segoe UI");
    };
    let Ok(builder) = (unsafe { factory5.CreateFontSetBuilder() }) else {
        unsafe {
            let _ = factory5.UnregisterFontFileLoader(&loader_base);
        }
        return (None, None, "Segoe UI");
    };
    if unsafe { builder.AddFontFile(&font_file) }.is_err() {
        unsafe {
            let _ = factory5.UnregisterFontFileLoader(&loader_base);
        }
        return (None, None, "Segoe UI");
    }
    let Ok(font_set) = (unsafe { builder.CreateFontSet() }) else {
        unsafe {
            let _ = factory5.UnregisterFontFileLoader(&loader_base);
        }
        return (None, None, "Segoe UI");
    };
    let Ok(collection1) = (unsafe { factory5.CreateFontCollectionFromFontSet(&font_set) }) else {
        unsafe {
            let _ = factory5.UnregisterFontFileLoader(&loader_base);
        }
        return (None, None, "Segoe UI");
    };
    (Some(loader), Some(collection1.into()), "Inter")
}

#[allow(clippy::too_many_arguments)]
fn run_blur_passes(
    ctx: &ID3D11DeviceContext,
    blur_vs: &ID3D11VertexShader,
    blur_h_ps: &ID3D11PixelShader,
    blur_v_ps: &ID3D11PixelShader,
    rasterizer: &ID3D11RasterizerState,
    sampler: &ID3D11SamplerState,
    viewport_cb: &ID3D11Buffer,
    video_srv: &ID3D11ShaderResourceView,
    blur: &BlurTargets,
) {
    let vp = D3D11_VIEWPORT {
        TopLeftX: 0.0,
        TopLeftY: 0.0,
        Width: BLUR_WIDTH as f32,
        Height: BLUR_HEIGHT as f32,
        MinDepth: 0.0,
        MaxDepth: 1.0,
    };
    unsafe {
        ctx.PSSetShaderResources(0, Some(&[None]));
        ctx.OMSetBlendState(None, None, u32::MAX);
        ctx.IASetInputLayout(None);
        ctx.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
        ctx.RSSetViewports(Some(&[vp]));
        ctx.RSSetState(rasterizer);
        ctx.VSSetShader(blur_vs, None);
        ctx.PSSetConstantBuffers(0, Some(&[Some(viewport_cb.clone())]));
        ctx.PSSetSamplers(0, Some(&[Some(sampler.clone())]));

        // Horizontal pass: video_srv -> blur_a
        ctx.OMSetRenderTargets(Some(&[Some(blur.rtv_a.clone())]), None);
        ctx.PSSetShader(blur_h_ps, None);
        ctx.PSSetShaderResources(0, Some(&[Some(video_srv.clone())]));
        ctx.Draw(3, 0);
        ctx.PSSetShaderResources(0, Some(&[None]));
        ctx.OMSetRenderTargets(None, None);

        // Vertical pass: blur_a -> blur_b
        ctx.OMSetRenderTargets(Some(&[Some(blur.rtv_b.clone())]), None);
        ctx.PSSetShader(blur_v_ps, None);
        ctx.PSSetShaderResources(0, Some(&[Some(blur.srv_a.clone())]));
        ctx.Draw(3, 0);
        ctx.PSSetShaderResources(0, Some(&[None]));
        ctx.OMSetRenderTargets(None, None);
    }
}

fn create_marquee_fade_brush(
    d2d_context: &ID2D1DeviceContext,
    clip_left: f32,
    clip_right: f32,
    offset_px: f32,
    scale: f32,
) -> anyhow::Result<ID2D1LinearGradientBrush> {
    let clip_w = (clip_right - clip_left).max(1.0);
    let fade_right_px = (14.0 * scale).min(clip_w * 0.25);
    let p_right = (1.0 - fade_right_px / clip_w).clamp(0.05, 0.995);
    let opaque = D2D1_COLOR_F {
        r: 1.0,
        g: 1.0,
        b: 1.0,
        a: 1.0,
    };
    let transparent = D2D1_COLOR_F {
        r: 1.0,
        g: 1.0,
        b: 1.0,
        a: 0.0,
    };
    let stops = if offset_px > 0.5 {
        let fade_left_px = (10.0 * scale).min(clip_w * 0.20);
        let p_left = (fade_left_px / clip_w).clamp(0.005, (p_right - 0.01).max(0.01));
        vec![
            D2D1_GRADIENT_STOP {
                position: 0.0,
                color: transparent,
            },
            D2D1_GRADIENT_STOP {
                position: p_left,
                color: opaque,
            },
            D2D1_GRADIENT_STOP {
                position: p_right,
                color: opaque,
            },
            D2D1_GRADIENT_STOP {
                position: 1.0,
                color: transparent,
            },
        ]
    } else {
        vec![
            D2D1_GRADIENT_STOP {
                position: 0.0,
                color: opaque,
            },
            D2D1_GRADIENT_STOP {
                position: p_right,
                color: opaque,
            },
            D2D1_GRADIENT_STOP {
                position: 1.0,
                color: transparent,
            },
        ]
    };
    let stop_collection = unsafe {
        d2d_context.CreateGradientStopCollection(
            &stops,
            D2D1_COLOR_SPACE_SRGB,
            D2D1_COLOR_SPACE_SRGB,
            D2D1_BUFFER_PRECISION_8BPC_UNORM,
            D2D1_EXTEND_MODE_CLAMP,
            D2D1_COLOR_INTERPOLATION_MODE_PREMULTIPLIED,
        )
    }?;
    let stop_base: ID2D1GradientStopCollection = stop_collection.into();
    let props = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
        startPoint: D2D_POINT_2F {
            x: clip_left,
            y: 0.0,
        },
        endPoint: D2D_POINT_2F {
            x: clip_right,
            y: 0.0,
        },
    };
    let brush = unsafe { d2d_context.CreateLinearGradientBrush(&props, None, &stop_base) }?;
    Ok(brush)
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn draw_controls(
    vertices: &mut Vec<Vertex>,
    layout: HudLayout,
    width: f32,
    height: f32,
    scale: f32,
    tokens: Tokens,
    settings: &AppSettings,
    state: &State,
    chrome_visible: bool,
    hud_visible: bool,
    motion: UiMotion,
    title_icon_left: f32,
    force_no_blur: bool,
) {
    let blur_sign = if force_no_blur || settings.appearance.glass_quality == "L3" {
        -1.0
    } else {
        1.0
    };

    if chrome_visible {
        let ca = motion.chrome_opacity;
        let cdy = motion.chrome_offset_y * scale;
        // Sleek macOS dark frosted title bar with smooth Apple fade/glide.
        glass_panel(
            vertices,
            width,
            height,
            layout.title.x,
            layout.title.y + cdy,
            layout.title.width,
            layout.title.height,
            0.0,
            TITLE_TINT_SRGB,
            0.0,
            blur_sign * ca,
        );
        // Subtle 1px translucent bottom separator.
        round_rect(
            vertices,
            width,
            height,
            0.0,
            layout.title.height - scale + cdy,
            width,
            scale,
            0.0,
            [
                1.0,
                1.0,
                1.0,
                if layout.audio_mode { 0.06 } else { 0.04 } * ca,
            ],
            scale,
        );

        // macOS traffic lights with smooth hover glyph fade.
        let tl_cy = tokens.title_bar_height * scale * 0.5 + cdy;
        let tl_r = tokens.tl_diameter * scale * 0.5;
        let glyph_alpha = motion.traffic_hover * ca;
        for (index, color) in TRAFFIC_LIGHT_COLORS.into_iter().enumerate() {
            let disabled = layout.audio_mode && index == 2;
            let dot_color = if disabled {
                TRAFFIC_LIGHT_DISABLED
            } else {
                color
            };
            let tl_cx = (tokens.tl_left
                + tokens.tl_diameter * 0.5
                + index as f32 * tokens.tl_spacing)
                * scale;
            circle(
                vertices,
                width,
                height,
                tl_cx,
                tl_cy,
                tl_r,
                with_alpha(dot_color, ca),
                scale,
            );
            stroke_round_rect(
                vertices,
                width,
                height,
                tl_cx,
                tl_cy,
                tl_r,
                tl_r,
                tl_r,
                0.75 * scale,
                0.0,
                [
                    0.0,
                    0.0,
                    0.0,
                    if disabled { 0.14 } else { 0.22 } * ca,
                ],
                scale,
            );
            if glyph_alpha > 0.01 && !disabled {
                match index {
                    0 => {
                        let c = [0.22, 0.03, 0.03, 0.92 * glyph_alpha];
                        let d = 2.6 * scale;
                        segment(
                            vertices,
                            width,
                            height,
                            [tl_cx - d, tl_cy - d],
                            [tl_cx + d, tl_cy + d],
                            1.3 * scale,
                            c,
                            scale,
                        );
                        segment(
                            vertices,
                            width,
                            height,
                            [tl_cx + d, tl_cy - d],
                            [tl_cx - d, tl_cy + d],
                            1.3 * scale,
                            c,
                            scale,
                        );
                    }
                    1 => {
                        segment(
                            vertices,
                            width,
                            height,
                            [tl_cx - 3.0 * scale, tl_cy],
                            [tl_cx + 3.0 * scale, tl_cy],
                            1.35 * scale,
                            [0.30, 0.16, 0.01, 0.92 * glyph_alpha],
                            scale,
                        );
                    }
                    2 => {
                        let c = [0.02, 0.22, 0.05, 0.92 * glyph_alpha];
                        let d = 2.4 * scale;
                        segment(
                            vertices,
                            width,
                            height,
                            [tl_cx - d, tl_cy + d],
                            [tl_cx + d, tl_cy - d],
                            1.25 * scale,
                            c,
                            scale,
                        );
                        segment(
                            vertices,
                            width,
                            height,
                            [tl_cx + d, tl_cy - d],
                            [tl_cx + d - 2.4 * scale, tl_cy - d],
                            1.15 * scale,
                            c,
                            scale,
                        );
                        segment(
                            vertices,
                            width,
                            height,
                            [tl_cx + d, tl_cy - d],
                            [tl_cx + d, tl_cy - d + 2.4 * scale],
                            1.15 * scale,
                            c,
                            scale,
                        );
                        segment(
                            vertices,
                            width,
                            height,
                            [tl_cx - d, tl_cy + d],
                            [tl_cx - d + 2.4 * scale, tl_cy + d],
                            1.15 * scale,
                            c,
                            scale,
                        );
                        segment(
                            vertices,
                            width,
                            height,
                            [tl_cx - d, tl_cy + d],
                            [tl_cx - d, tl_cy + d - 2.4 * scale],
                            1.15 * scale,
                            c,
                            scale,
                        );
                    }
                    _ => unreachable!(),
                }
            }
        }
        if title_icon_left >= 0.0 {
            draw_file_glyph(
                vertices,
                width,
                height,
                title_icon_left,
                tl_cy,
                ca,
                scale,
                layout.audio_mode,
            );
        }
    }

    draw_window_border(vertices, width, height, scale);

    if !hud_visible {
        return;
    }

    let ha = if layout.audio_mode {
        1.0
    } else {
        motion.hud_opacity
    };
    let hdy = if layout.audio_mode {
        0.0
    } else {
        motion.hud_offset_y * scale
    };
    let shift = |r: Rect| Rect {
        x: r.x,
        y: r.y + hdy,
        width: r.width,
        height: r.height,
    };

    let hud = shift(layout.hud);
    if layout.audio_mode {
        glass_panel(
            vertices,
            width,
            height,
            hud.x,
            hud.y,
            hud.width,
            hud.height,
            0.0,
            AUDIO_DOCK_TINT_SRGB,
            0.0,
            blur_sign * ha,
        );
    } else {
        let compact_hud = layout.hud.height / scale < 70.0;
        let hud_r = if compact_hud {
            (tokens.hud_radius * 0.88) * scale
        } else {
            tokens.hud_radius * scale
        };
        drop_shadow(
            vertices,
            width,
            height,
            hud.x,
            hud.y + 4.0 * scale,
            hud.width,
            hud.height,
            hud_r,
            11.0 * scale,
            [0.0, 0.0, 0.0, 0.44 * ha],
        );
        glass_panel(
            vertices,
            width,
            height,
            hud.x,
            hud.y,
            hud.width,
            hud.height,
            hud_r,
            tokens.hud_tint,
            tokens.glass_edge_alpha,
            blur_sign * ha,
        );
    }

    let controls = [
        shift(layout.volume_icon),
        shift(layout.back),
        shift(layout.play_pause),
        shift(layout.forward),
        shift(layout.picture_in_picture),
        shift(layout.share),
        shift(layout.more),
    ];
    if !layout.audio_mode && motion.pip_active > 0.01 {
        let pip_r = controls[BTN_PIP];
        round_rect(
            vertices,
            width,
            height,
            pip_r.x,
            pip_r.y,
            pip_r.width,
            pip_r.height,
            7.0 * scale,
            with_alpha(ACTIVE_PILL, motion.pip_active * ha),
            scale,
        );
    }
    for (idx, control) in controls.iter().enumerate() {
        if layout.audio_mode && idx == BTN_PIP {
            continue;
        }
        let h = motion.button_hover[idx];
        if h > 0.01 {
            round_rect(
                vertices,
                width,
                height,
                control.x,
                control.y,
                control.width,
                control.height,
                7.0 * scale,
                with_alpha(HOVER_PILL, h * ha),
                scale,
            );
        }
    }

    let white = with_alpha(WHITE, ha);
    let compact_icon_factor = if !layout.audio_mode && layout.more.width / scale < 27.0 {
        0.90
    } else {
        1.0
    };
    let press_scale =
        |idx: usize| scale * compact_icon_factor * (1.0 - 0.10 * motion.button_press[idx]);

    let progress = state
        .duration
        .map(|duration| {
            if duration > 0.0 {
                (state.position / duration).clamp(0.0, 1.0) as f32
            } else {
                0.0
            }
        })
        .unwrap_or(0.0);
    let scrubber = shift(layout.scrubber);
    let scrubber_cy = scrubber.y + scrubber.height * 0.5;
    let track_h = lerp(
        tokens.scrubber_height,
        tokens.scrubber_hover_height,
        motion.scrubber_hover,
    ) * scale;
    let thumb_h = lerp(
        tokens.scrubber_thumb_size,
        tokens.scrubber_thumb_hover_size,
        motion.scrubber_hover,
    ) * scale;
    let thumb_w = thumb_h * 1.20;
    let thumb_travel = (scrubber.width - thumb_w).max(0.0);
    let thumb_cx = scrubber.x + thumb_w * 0.5 + thumb_travel * progress;

    round_rect(
        vertices,
        width,
        height,
        scrubber.x,
        scrubber_cy - track_h * 0.5,
        scrubber.width,
        track_h,
        track_h * 0.5,
        with_alpha(tokens.timeline_track, ha),
        scale,
    );
    let elapsed_w = (thumb_cx - scrubber.x).max(0.0);
    if elapsed_w > 0.5 {
        round_rect(
            vertices,
            width,
            height,
            scrubber.x,
            scrubber_cy - track_h * 0.5,
            elapsed_w,
            track_h,
            track_h * 0.5,
            white,
            scale,
        );
    }
    drop_shadow(
        vertices,
        width,
        height,
        thumb_cx - thumb_w * 0.5,
        scrubber_cy - thumb_h * 0.5 + 0.4 * scale,
        thumb_w,
        thumb_h,
        thumb_h * 0.5,
        lerp(2.4, 3.2, motion.scrubber_hover) * scale,
        [0.0, 0.0, 0.0, 0.28 * ha],
    );
    round_rect(
        vertices,
        width,
        height,
        thumb_cx - thumb_w * 0.5,
        scrubber_cy - thumb_h * 0.5,
        thumb_w,
        thumb_h,
        thumb_h * 0.5,
        white,
        scale,
    );

    if layout.volume.width > 0.0 {
        let volume = shift(layout.volume);
        let volume_cy = volume.y + volume.height * 0.5;
        let vol_track_h = lerp(4.4, 5.0, motion.volume_hover) * scale;
        let vol_thumb_h = lerp(
            tokens.volume_thumb_size,
            tokens.volume_thumb_size + 1.2,
            motion.volume_hover,
        ) * scale;
        let vol_thumb_w = vol_thumb_h * 1.20;
        let vol_fraction = if settings.playback.muted {
            0.0
        } else {
            motion.display_volume.clamp(0.0, 1.0)
        };
        let vol_travel = (volume.width - vol_thumb_w).max(0.0);
        let vol_thumb_cx = volume.x + vol_thumb_w * 0.5 + vol_travel * vol_fraction;

        round_rect(
            vertices,
            width,
            height,
            volume.x,
            volume_cy - vol_track_h * 0.5,
            volume.width,
            vol_track_h,
            vol_track_h * 0.5,
            with_alpha(tokens.volume_track, ha),
            scale,
        );
        let vol_fill_w = (vol_thumb_cx - volume.x).max(0.0);
        if vol_fill_w > 0.5 {
            round_rect(
                vertices,
                width,
                height,
                volume.x,
                volume_cy - vol_track_h * 0.5,
                vol_fill_w,
                vol_track_h,
                vol_track_h * 0.5,
                white,
                scale,
            );
        }
        drop_shadow(
            vertices,
            width,
            height,
            vol_thumb_cx - vol_thumb_w * 0.5,
            volume_cy - vol_thumb_h * 0.5 + 0.4 * scale,
            vol_thumb_w,
            vol_thumb_h,
            vol_thumb_h * 0.5,
            lerp(2.4, 3.0, motion.volume_hover) * scale,
            [0.0, 0.0, 0.0, 0.28 * ha],
        );
        round_rect(
            vertices,
            width,
            height,
            vol_thumb_cx - vol_thumb_w * 0.5,
            volume_cy - vol_thumb_h * 0.5,
            vol_thumb_w,
            vol_thumb_h,
            vol_thumb_h * 0.5,
            white,
            scale,
        );
    }
    draw_speaker(
        vertices,
        width,
        height,
        controls[BTN_VOLUME_ICON],
        f64::from(motion.display_volume),
        settings.playback.muted,
        white,
        press_scale(BTN_VOLUME_ICON),
    );

    let play = controls[BTN_PLAY_PAUSE];
    let play_s = press_scale(BTN_PLAY_PAUSE);
    let play_cx = (play.x + play.width * 0.5).round();
    let play_cy = (play.y + play.height * 0.5).round();
    if state.playback == masuzu_core::Playback::Playing {
        let bar_w = (4.5 * play_s).round().max(2.0);
        let bar_h = (17.5 * play_s).round();
        let bar_r = 1.4 * play_s;
        let gap = (5.4 * play_s).round();
        round_rect(
            vertices,
            width,
            height,
            play_cx - gap * 0.5 - bar_w,
            play_cy - bar_h * 0.5,
            bar_w,
            bar_h,
            bar_r,
            white,
            scale,
        );
        round_rect(
            vertices,
            width,
            height,
            play_cx + gap * 0.5,
            play_cy - bar_h * 0.5,
            bar_w,
            bar_h,
            bar_r,
            white,
            scale,
        );
    } else {
        iso_triangle(
            vertices,
            width,
            height,
            play_cx + 1.5 * play_s,
            play_cy,
            8.8 * play_s,
            10.0 * play_s,
            1.65 * play_s,
            1.0,
            white,
            scale,
        );
    }

    if controls[BTN_BACK].width > 0.0 {
        let back = controls[BTN_BACK];
        let back_s = press_scale(BTN_BACK);
        let back_cx = (back.x + back.width * 0.5).round();
        let back_cy = (back.y + back.height * 0.5).round();
        iso_triangle(
            vertices,
            width,
            height,
            back_cx - 5.25 * back_s,
            back_cy,
            5.6 * back_s,
            5.6 * back_s,
            1.0 * back_s,
            -1.0,
            white,
            scale,
        );
        iso_triangle(
            vertices,
            width,
            height,
            back_cx + 5.25 * back_s,
            back_cy,
            5.6 * back_s,
            5.6 * back_s,
            1.0 * back_s,
            -1.0,
            white,
            scale,
        );
    }

    if controls[BTN_FORWARD].width > 0.0 {
        let forward = controls[BTN_FORWARD];
        let fwd_s = press_scale(BTN_FORWARD);
        let fwd_cx = (forward.x + forward.width * 0.5).round();
        let fwd_cy = (forward.y + forward.height * 0.5).round();
        iso_triangle(
            vertices,
            width,
            height,
            fwd_cx - 5.25 * fwd_s,
            fwd_cy,
            5.6 * fwd_s,
            5.6 * fwd_s,
            1.0 * fwd_s,
            1.0,
            white,
            scale,
        );
        iso_triangle(
            vertices,
            width,
            height,
            fwd_cx + 5.25 * fwd_s,
            fwd_cy,
            5.6 * fwd_s,
            5.6 * fwd_s,
            1.0 * fwd_s,
            1.0,
            white,
            scale,
        );
    }

    if !layout.audio_mode && controls[BTN_PIP].width > 0.0 {
        let pip_base = lerp_color(ICON_SECONDARY, WHITE, motion.button_hover[BTN_PIP]);
        let pip_color = with_alpha(lerp_color(pip_base, ACCENT_BLUE, motion.pip_active), ha);
        let pip_fill = with_alpha(lerp_color(WHITE, ACCENT_BLUE, motion.pip_active), ha);
        draw_picture_in_picture(
            vertices,
            width,
            height,
            controls[BTN_PIP],
            pip_color,
            pip_fill,
            press_scale(BTN_PIP),
        );
    }
    if controls[BTN_SHARE].width > 0.0 {
        let share_color = with_alpha(
            lerp_color(ICON_SECONDARY, WHITE, motion.button_hover[BTN_SHARE]),
            ha,
        );
        draw_share(
            vertices,
            width,
            height,
            controls[BTN_SHARE],
            share_color,
            press_scale(BTN_SHARE),
        );
    }
    let more_color = with_alpha(
        lerp_color(ICON_SECONDARY, WHITE, motion.button_hover[BTN_MORE]),
        ha,
    );
    draw_more(
        vertices,
        width,
        height,
        controls[BTN_MORE],
        more_color,
        press_scale(BTN_MORE),
    );
}

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t.clamp(0.0, 1.0)
}

fn with_alpha(color: [f32; 4], alpha: f32) -> [f32; 4] {
    [color[0], color[1], color[2], color[3] * alpha.clamp(0.0, 1.0)]
}

fn lerp_color(a: [f32; 4], b: [f32; 4], t: f32) -> [f32; 4] {
    let t = t.clamp(0.0, 1.0);
    [
        a[0] + (b[0] - a[0]) * t,
        a[1] + (b[1] - a[1]) * t,
        a[2] + (b[2] - a[2]) * t,
        a[3] + (b[3] - a[3]) * t,
    ]
}

#[allow(clippy::too_many_arguments)]
fn draw_file_glyph(
    vertices: &mut Vec<Vertex>,
    width: f32,
    height: f32,
    left: f32,
    center_y: f32,
    alpha: f32,
    scale: f32,
    audio_mode: bool,
) {
    let cx = left + 5.2 * scale;
    let hw = 4.6 * scale;
    let hh = 6.0 * scale;
    let color = [0.76, 0.78, 0.84, 0.88 * alpha];
    stroke_round_rect(
        vertices,
        width,
        height,
        cx,
        center_y,
        hw,
        hh,
        1.5 * scale,
        1.2 * scale,
        0.0,
        color,
        scale,
    );
    if audio_mode {
        let stem_x = cx + 0.5 * scale;
        let head_y = center_y + 2.0 * scale;
        let top_y = center_y - 2.6 * scale;
        circle(
            vertices,
            width,
            height,
            stem_x - 1.1 * scale,
            head_y,
            1.35 * scale,
            color,
            scale,
        );
        segment(
            vertices,
            width,
            height,
            [stem_x, head_y],
            [stem_x, top_y],
            1.1 * scale,
            color,
            scale,
        );
        segment(
            vertices,
            width,
            height,
            [stem_x, top_y],
            [stem_x + 2.1 * scale, top_y + 1.0 * scale],
            1.1 * scale,
            color,
            scale,
        );
    } else {
        iso_triangle(
            vertices,
            width,
            height,
            cx + 0.4 * scale,
            center_y,
            2.1 * scale,
            2.5 * scale,
            0.4 * scale,
            1.0,
            color,
            scale,
        );
    }
}

fn draw_window_border(vertices: &mut Vec<Vertex>, width: f32, height: f32, scale: f32) {
    let t = (1.0 * scale).max(1.0);
    let edge = [1.0, 1.0, 1.0, 0.055];
    round_rect(vertices, width, height, 0.0, 0.0, width, t, 0.0, edge, scale);
    round_rect(
        vertices,
        width,
        height,
        0.0,
        height - t,
        width,
        t,
        0.0,
        edge,
        scale,
    );
    round_rect(vertices, width, height, 0.0, 0.0, t, height, 0.0, edge, scale);
    round_rect(
        vertices,
        width,
        height,
        width - t,
        0.0,
        t,
        height,
        0.0,
        edge,
        scale,
    );
}

fn draw_picture_in_picture(
    vertices: &mut Vec<Vertex>,
    width: f32,
    height: f32,
    icon: Rect,
    color: [f32; 4],
    fill_color: [f32; 4],
    scale: f32,
) {
    let cx = (icon.x + icon.width * 0.5).round();
    let cy = (icon.y + icon.height * 0.5).round();
    stroke_round_rect(
        vertices,
        width,
        height,
        cx,
        cy,
        7.4 * scale,
        5.5 * scale,
        2.1 * scale,
        1.25 * scale,
        0.0,
        color,
        scale,
    );
    round_rect(
        vertices,
        width,
        height,
        cx + 0.2 * scale,
        cy + 0.1 * scale,
        5.5 * scale,
        3.9 * scale,
        1.1 * scale,
        fill_color,
        scale,
    );
}

fn draw_share(
    vertices: &mut Vec<Vertex>,
    width: f32,
    height: f32,
    icon: Rect,
    color: [f32; 4],
    scale: f32,
) {
    let cx = (icon.x + icon.width * 0.5).round();
    let cy = (icon.y + icon.height * 0.5).round();
    let stroke = 1.25 * scale;
    let box_cy = (cy + 2.8 * scale).round();
    stroke_round_rect(
        vertices,
        width,
        height,
        cx,
        box_cy,
        6.5 * scale,
        5.3 * scale,
        2.5 * scale,
        stroke,
        2.6 * scale,
        color,
        scale,
    );
    let top_y = cy - 8.0 * scale;
    let stem_bottom = cy + 2.5 * scale;
    segment(
        vertices,
        width,
        height,
        [cx, stem_bottom],
        [cx, top_y],
        stroke,
        color,
        scale,
    );
    segment(
        vertices,
        width,
        height,
        [cx, top_y],
        [cx - 2.8 * scale, top_y + 2.8 * scale],
        stroke,
        color,
        scale,
    );
    segment(
        vertices,
        width,
        height,
        [cx, top_y],
        [cx + 2.8 * scale, top_y + 2.8 * scale],
        stroke,
        color,
        scale,
    );
}

fn draw_more(
    vertices: &mut Vec<Vertex>,
    width: f32,
    height: f32,
    icon: Rect,
    color: [f32; 4],
    scale: f32,
) {
    let cx = (icon.x + icon.width * 0.5).round();
    let cy = (icon.y + icon.height * 0.5).round();
    let stroke = 1.15 * scale;
    let half_h = 5.4 * scale;
    let chev_w = 5.1 * scale;
    for dx in [-5.6 * scale, 0.7 * scale] {
        let x0 = cx + dx;
        segment(
            vertices,
            width,
            height,
            [x0, cy - half_h],
            [x0 + chev_w, cy],
            stroke,
            color,
            scale,
        );
        segment(
            vertices,
            width,
            height,
            [x0 + chev_w, cy],
            [x0, cy + half_h],
            stroke,
            color,
            scale,
        );
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn draw_popup_menu(
    vertices: &mut Vec<Vertex>,
    width: f32,
    height: f32,
    scale: f32,
    tokens: Tokens,
    settings: &AppSettings,
    menu: &PopupMenu,
    layout: &PopupLayout,
    motion: UiMotion,
    standalone: bool,
    y_scale: f32,
    force_no_blur: bool,
) {
    let sy = y_scale.max(0.1);
    let fy = |v: f32| v * sy;
    let blur_sign = if standalone || force_no_blur || settings.appearance.glass_quality == "L3" {
        -1.0
    } else {
        1.0
    };
    let opacity = motion.menu_opacity;
    let content_alpha = opacity * motion.menu_content_opacity;
    let offset_y = motion.menu_offset_y * scale;
    let offset_x = motion.menu_slide_offset_x * scale;
    let b = layout.bounds;
    let panel_h = if !standalone && motion.menu_height_dp > 1.0 {
        motion.menu_height_dp * scale
    } else {
        b.height
    };
    let y = b.y + b.height - panel_h + offset_y;
    if standalone {
        glass_panel(
            vertices,
            width,
            height,
            0.0,
            0.0,
            width,
            height,
            0.0,
            [0.135, 0.137, 0.152, 1.0],
            0.0,
            -1.0,
        );
        draw_window_border(vertices, width, height, scale);
    } else {
        let radius = 12.0 * scale;
        drop_shadow(
            vertices,
            width,
            height,
            b.x,
            y + 5.0 * scale,
            b.width,
            panel_h,
            radius,
            14.0 * scale,
            [0.0, 0.0, 0.0, 0.52 * opacity],
        );
        glass_panel(
            vertices,
            width,
            height,
            b.x,
            y,
            b.width,
            panel_h,
            radius,
            [0.125, 0.125, 0.142, 0.84],
            tokens.glass_edge_alpha * 1.15,
            blur_sign * opacity,
        );
    }

    let clip_pad = 4.0 * scale;
    let clip_top = y + clip_pad;
    let clip_bot = (y + panel_h - clip_pad).max(clip_top);

    for (idx, row) in menu.rows.iter().enumerate() {
        let r = layout.row_rects[idx];
        let ry = r.y + offset_y;
        let rx = r.x + offset_x;
        if ry + r.height <= clip_top || ry >= clip_bot {
            continue;
        }
        match row {
            PopupRowKind::Separator => {
                let sep_y = ry + r.height * 0.5;
                if sep_y >= clip_top && sep_y <= clip_bot {
                    round_rect(
                        vertices,
                        width,
                        height,
                        rx + 8.0 * scale,
                        fy(sep_y).round(),
                        r.width - 16.0 * scale,
                        (1.0 * scale * sy).max(1.0),
                        0.0,
                        [1.0, 1.0, 1.0, 0.06 * content_alpha],
                        scale,
                    );
                }
            }
            PopupRowKind::Action {
                checked,
                enabled,
                has_submenu,
                is_back,
                ..
            } => {
                let hovered = menu.hovered_row == Some(idx) && *enabled;
                if hovered {
                    let vis_top = ry.max(clip_top);
                    let vis_bot = (ry + r.height).min(clip_bot);
                    if vis_bot > vis_top + 1.0 {
                        round_rect(
                            vertices,
                            width,
                            height,
                            rx,
                            fy(vis_top),
                            r.width,
                            fy(vis_bot - vis_top),
                            6.0 * scale,
                            [0.05, 0.36, 0.96, 0.82 * content_alpha],
                            scale,
                        );
                    }
                }
                let cy_virt = ry + r.height * 0.5;
                if cy_virt < clip_top + 3.0 * scale || cy_virt > clip_bot - 3.0 * scale {
                    continue;
                }
                let cy = fy(cy_virt).round();
                let glyph_color = if !enabled {
                    [0.75, 0.76, 0.80, 0.40 * content_alpha]
                } else {
                    with_alpha(WHITE, content_alpha)
                };
                if *is_back {
                    let bx = rx + 12.0 * scale;
                    segment(
                        vertices,
                        width,
                        height,
                        [bx + 3.0 * scale, cy - 3.6 * scale * sy],
                        [bx - 1.0 * scale, cy],
                        1.35 * scale,
                        glyph_color,
                        scale,
                    );
                    segment(
                        vertices,
                        width,
                        height,
                        [bx - 1.0 * scale, cy],
                        [bx + 3.0 * scale, cy + 3.6 * scale * sy],
                        1.35 * scale,
                        glyph_color,
                        scale,
                    );
                } else if *checked {
                    let cx = rx + 11.0 * scale;
                    segment(
                        vertices,
                        width,
                        height,
                        [cx - 3.4 * scale, cy + 0.2 * scale * sy],
                        [cx - 0.8 * scale, cy + 3.0 * scale * sy],
                        1.45 * scale,
                        glyph_color,
                        scale,
                    );
                    segment(
                        vertices,
                        width,
                        height,
                        [cx - 0.8 * scale, cy + 3.0 * scale * sy],
                        [cx + 4.2 * scale, cy - 3.2 * scale * sy],
                        1.45 * scale,
                        glyph_color,
                        scale,
                    );
                }
                if *has_submenu {
                    let sx = rx + r.width - 12.0 * scale;
                    let sub_c = if hovered {
                        with_alpha(WHITE, content_alpha)
                    } else {
                        [0.75, 0.77, 0.82, 0.65 * content_alpha]
                    };
                    segment(
                        vertices,
                        width,
                        height,
                        [sx - 2.0 * scale, cy - 3.4 * scale * sy],
                        [sx + 2.0 * scale, cy],
                        1.25 * scale,
                        sub_c,
                        scale,
                    );
                    segment(
                        vertices,
                        width,
                        height,
                        [sx + 2.0 * scale, cy],
                        [sx - 2.0 * scale, cy + 3.4 * scale * sy],
                        1.25 * scale,
                        sub_c,
                        scale,
                    );
                }
            }
        }
    }

    if !standalone && layout.max_scroll_dp > 0.5 && layout.content_height > panel_h {
        let track_pad = 7.0 * scale;
        let track_h = (panel_h - track_pad * 2.0).max(12.0 * scale);
        let thumb_h = ((panel_h / layout.content_height) * track_h).clamp(18.0 * scale, track_h);
        let progress = (menu.scroll_offset_dp / layout.max_scroll_dp).clamp(0.0, 1.0);
        let thumb_w = 3.0 * scale;
        let thumb_x = b.x + b.width - thumb_w - 3.5 * scale;
        let thumb_y = y + track_pad + (track_h - thumb_h) * progress;
        round_rect(
            vertices,
            width,
            height,
            thumb_x,
            thumb_y,
            thumb_w,
            thumb_h,
            thumb_w * 0.5,
            [1.0, 1.0, 1.0, 0.36 * content_alpha],
            scale,
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_speaker(
    vertices: &mut Vec<Vertex>,
    width: f32,
    height: f32,
    icon: Rect,
    volume: f64,
    muted: bool,
    color: [f32; 4],
    scale: f32,
) {
    let x = (icon.x + (icon.width - 17.5 * scale).max(3.0 * scale) * 0.5).round();
    let cy = (icon.y + icon.height * 0.5).round();
    round_rect(
        vertices,
        width,
        height,
        x,
        cy - 2.4 * scale,
        3.5 * scale,
        4.8 * scale,
        1.1 * scale,
        color,
        scale,
    );
    iso_triangle(
        vertices,
        width,
        height,
        x + 4.8 * scale,
        cy,
        3.7 * scale,
        5.0 * scale,
        1.05 * scale,
        -1.0,
        color,
        scale,
    );
    if muted {
        let x0 = x + 10.6 * scale;
        let x1 = x + 15.2 * scale;
        let dy = 2.3 * scale;
        segment(
            vertices,
            width,
            height,
            [x0, cy - dy],
            [x1, cy + dy],
            1.25 * scale,
            color,
            scale,
        );
        segment(
            vertices,
            width,
            height,
            [x1, cy - dy],
            [x0, cy + dy],
            1.25 * scale,
            color,
            scale,
        );
        return;
    }
    let arc_cx = x + 5.6 * scale;
    let vol = volume as f32;
    for (threshold, arc_r, half_angle) in [
        (0.01_f32, 4.8_f32, 0.42_f32),
        (0.30_f32, 7.3_f32, 0.48_f32),
        (0.65_f32, 9.8_f32, 0.52_f32),
    ] {
        if vol < threshold {
            continue;
        }
        arc_right(
            vertices,
            width,
            height,
            arc_cx,
            cy,
            arc_r * scale,
            half_angle,
            1.08 * scale,
            color,
            scale,
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn glass_panel(
    vertices: &mut Vec<Vertex>,
    width: f32,
    height: f32,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    radius: f32,
    tint_srgb: [f32; 4],
    rim_alpha: f32,
    blur_flag: f32,
) {
    if w <= 0.0 || h <= 0.0 {
        return;
    }
    let cx = x + w * 0.5;
    let cy = y + h * 0.5;
    let pad = if radius > 0.0 { 2.0 } else { 0.0 };
    emit_quad(
        vertices,
        width,
        height,
        x - pad,
        y - pad,
        w + pad * 2.0,
        h + pad * 2.0,
        [cx, cy],
        [w * 0.5, h * 0.5],
        tint_srgb,
        [MODE_GLASS, radius, rim_alpha, blur_flag],
    );
}

#[allow(clippy::too_many_arguments)]
fn drop_shadow(
    vertices: &mut Vec<Vertex>,
    width: f32,
    height: f32,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    radius: f32,
    sigma: f32,
    color: [f32; 4],
) {
    let pad = sigma * 2.6;
    emit_quad(
        vertices,
        width,
        height,
        x - pad,
        y - pad,
        w + pad * 2.0,
        h + pad * 2.0,
        [x + w * 0.5, y + h * 0.5],
        [w * 0.5, h * 0.5],
        color,
        [MODE_SHADOW, radius, sigma, 0.0],
    );
}

#[allow(clippy::too_many_arguments)]
fn round_rect(
    vertices: &mut Vec<Vertex>,
    width: f32,
    height: f32,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    radius: f32,
    color: [f32; 4],
    scale: f32,
) {
    if w <= 0.0 || h <= 0.0 {
        return;
    }
    let pad = 1.5 * scale;
    emit_quad(
        vertices,
        width,
        height,
        x - pad,
        y - pad,
        w + pad * 2.0,
        h + pad * 2.0,
        [x + w * 0.5, y + h * 0.5],
        [w * 0.5, h * 0.5],
        color,
        [MODE_ROUND_RECT, radius, 0.0, 0.0],
    );
}

#[allow(clippy::too_many_arguments)]
fn stroke_round_rect(
    vertices: &mut Vec<Vertex>,
    width: f32,
    height: f32,
    cx: f32,
    cy: f32,
    half_w: f32,
    half_h: f32,
    radius: f32,
    stroke: f32,
    top_gap: f32,
    color: [f32; 4],
    scale: f32,
) {
    let pad = stroke * 0.5 + 2.0 * scale;
    emit_quad(
        vertices,
        width,
        height,
        cx - half_w - pad,
        cy - half_h - pad,
        (half_w + pad) * 2.0,
        (half_h + pad) * 2.0,
        [cx, cy],
        [half_w, half_h],
        color,
        [MODE_STROKE_RECT, radius, stroke, top_gap],
    );
}

#[allow(clippy::too_many_arguments)]
fn circle(
    vertices: &mut Vec<Vertex>,
    width: f32,
    height: f32,
    cx: f32,
    cy: f32,
    radius: f32,
    color: [f32; 4],
    scale: f32,
) {
    round_rect(
        vertices,
        width,
        height,
        cx - radius,
        cy - radius,
        radius * 2.0,
        radius * 2.0,
        radius,
        color,
        scale,
    );
}

#[allow(clippy::too_many_arguments)]
fn iso_triangle(
    vertices: &mut Vec<Vertex>,
    width: f32,
    height: f32,
    cx: f32,
    cy: f32,
    half_w: f32,
    half_h: f32,
    radius: f32,
    dir: f32,
    color: [f32; 4],
    scale: f32,
) {
    let pad = 2.0 * scale;
    emit_quad(
        vertices,
        width,
        height,
        cx - half_w - pad,
        cy - half_h - pad,
        (half_w + pad) * 2.0,
        (half_h + pad) * 2.0,
        [cx, cy],
        [half_w, half_h],
        color,
        [MODE_ISO_TRIANGLE, radius, dir, 0.0],
    );
}

#[allow(clippy::too_many_arguments)]
fn segment(
    vertices: &mut Vec<Vertex>,
    width: f32,
    height: f32,
    start: [f32; 2],
    end: [f32; 2],
    thickness: f32,
    color: [f32; 4],
    scale: f32,
) {
    let half_t = thickness * 0.5;
    let pad = half_t + 2.0 * scale;
    let min_x = start[0].min(end[0]) - pad;
    let max_x = start[0].max(end[0]) + pad;
    let min_y = start[1].min(end[1]) - pad;
    let max_y = start[1].max(end[1]) + pad;
    emit_quad(
        vertices,
        width,
        height,
        min_x,
        min_y,
        max_x - min_x,
        max_y - min_y,
        start,
        end,
        color,
        [MODE_SEGMENT, half_t, 0.0, 0.0],
    );
}

#[allow(clippy::too_many_arguments)]
fn arc_right(
    vertices: &mut Vec<Vertex>,
    width: f32,
    height: f32,
    cx: f32,
    cy: f32,
    radius: f32,
    half_angle: f32,
    thickness: f32,
    color: [f32; 4],
    scale: f32,
) {
    let half_t = thickness * 0.5;
    let pad = half_t + 2.0 * scale;
    let min_x = cx + radius * half_angle.cos() - pad;
    let max_x = cx + radius + pad;
    let half_y = radius * half_angle.sin() + pad;
    emit_quad(
        vertices,
        width,
        height,
        min_x,
        cy - half_y,
        max_x - min_x,
        half_y * 2.0,
        [cx, cy],
        [radius, half_angle],
        color,
        [MODE_ARC_RIGHT, half_t, 0.0, 0.0],
    );
}

#[allow(clippy::too_many_arguments)]
fn emit_quad(
    vertices: &mut Vec<Vertex>,
    width: f32,
    height: f32,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    p0: [f32; 2],
    p1: [f32; 2],
    color: [f32; 4],
    params: [f32; 4],
) {
    let positions = [
        [x, y],
        [x + w, y],
        [x + w, y + h],
        [x, y],
        [x + w, y + h],
        [x, y + h],
    ];
    for position in positions {
        vertices.push(Vertex {
            position: [
                position[0] / width * 2.0 - 1.0,
                1.0 - position[1] / height * 2.0,
            ],
            p0,
            p1,
            color,
            params,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offscreen_hud_render_snapshot() {
        let Ok(out_path) = std::env::var("MASUZU_SNAPSHOT_OUT") else {
            return;
        };
        let audio_mode = std::env::var("MASUZU_SNAPSHOT_AUDIO").as_deref() == Ok("1");
        let long_title = std::env::var("MASUZU_SNAPSHOT_LONG_TITLE").as_deref() == Ok("1");
        let (width, height, scale): (u32, u32, f32) = if audio_mode {
            (960, 216, 2.0)
        } else {
            (960, 540, 1.5)
        };

        let (device, ctx) = create_d3d11_device().expect("D3D11 WARP device");
        let dxgi_device: IDXGIDevice = device.cast().unwrap();
        let d2d_factory =
            unsafe { dyn_gfx::d2d1_create_factory(D2D1_FACTORY_TYPE_SINGLE_THREADED) }.unwrap();
        let d2d_device = unsafe { d2d_factory.CreateDevice(&dxgi_device) }.unwrap();
        let d2d_context =
            unsafe { d2d_device.CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE) }.unwrap();
        unsafe {
            d2d_context.SetDpi(96.0, 96.0);
            d2d_context.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
        }
        let d2d_brush = unsafe {
            d2d_context.CreateSolidColorBrush(
                &D2D1_COLOR_F {
                    r: 1.0,
                    g: 1.0,
                    b: 1.0,
                    a: 1.0,
                },
                None,
            )
        }
        .unwrap();

        let dwrite = unsafe { dyn_gfx::dwrite_create_factory(DWRITE_FACTORY_TYPE_SHARED) }.unwrap();
        let (font_loader, font_collection, family_name) = load_embedded_inter_font(&dwrite);
        let family_wide: Vec<u16> = family_name.encode_utf16().chain(std::iter::once(0)).collect();
        let locale_wide: Vec<u16> = "en-US".encode_utf16().chain(std::iter::once(0)).collect();

        // Synthetic lotus-and-grid backdrop.
        let mut pixels = vec![0u8; (width * height * 4) as usize];
        for y in 0..height {
            for x in 0..width {
                let u = x as f32 / width as f32;
                let v = y as f32 / height as f32;
                let dx1 = (u - 0.5) * 1.8;
                let dy1 = v - 0.52;
                let d_lotus = (dx1 * dx1 + dy1 * dy1).sqrt();
                let mut r = 28.0 + 18.0 * (1.0 - v);
                let mut g = 34.0 + 26.0 * (1.0 - u);
                let mut b = 42.0 + 20.0 * u;
                if d_lotus < 0.42 {
                    let t = 1.0 - d_lotus / 0.42;
                    r = r * (1.0 - t) + 232.0 * t;
                    g = g * (1.0 - t) + 148.0 * t;
                    b = b * (1.0 - t) + 184.0 * t;
                }
                if d_lotus < 0.14 {
                    r = 248.0;
                    g = 224.0;
                    b = 88.0;
                }
                if x % 80 < 2 || y % 60 < 2 {
                    r = (r + 45.0).min(255.0);
                    g = (g + 45.0).min(255.0);
                    b = (b + 45.0).min(255.0);
                }
                let idx = ((y * width + x) * 4) as usize;
                pixels[idx] = r as u8;
                pixels[idx + 1] = g as u8;
                pixels[idx + 2] = b as u8;
                pixels[idx + 3] = 255;
            }
        }
        let video_desc = D3D11_TEXTURE2D_DESC {
            Width: width,
            Height: height,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_R8G8B8A8_UNORM_SRGB,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_IMMUTABLE,
            BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
            CPUAccessFlags: 0,
            MiscFlags: 0,
        };
        let video_init = D3D11_SUBRESOURCE_DATA {
            pSysMem: pixels.as_ptr().cast(),
            SysMemPitch: width * 4,
            SysMemSlicePitch: width * height * 4,
        };
        let mut video_tex = None;
        unsafe { device.CreateTexture2D(&video_desc, Some(&video_init), Some(&mut video_tex)) }
            .unwrap();
        let video_tex = video_tex.unwrap();
        let mut video_srv = None;
        unsafe { device.CreateShaderResourceView(&video_tex, None, Some(&mut video_srv)) }
            .unwrap();
        let video_srv = video_srv.unwrap();

        let make_blur = || {
            let desc = D3D11_TEXTURE2D_DESC {
                Width: BLUR_WIDTH,
                Height: BLUR_HEIGHT,
                MipLevels: 1,
                ArraySize: 1,
                Format: DXGI_FORMAT_R8G8B8A8_UNORM_SRGB,
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                Usage: D3D11_USAGE_DEFAULT,
                BindFlags: (D3D11_BIND_RENDER_TARGET | D3D11_BIND_SHADER_RESOURCE).0 as u32,
                CPUAccessFlags: 0,
                MiscFlags: 0,
            };
            let mut tex = None;
            unsafe { device.CreateTexture2D(&desc, None, Some(&mut tex)) }.unwrap();
            let tex = tex.unwrap();
            let mut rtv = None;
            unsafe { device.CreateRenderTargetView(&tex, None, Some(&mut rtv)) }.unwrap();
            let mut srv = None;
            unsafe { device.CreateShaderResourceView(&tex, None, Some(&mut srv)) }.unwrap();
            (tex, rtv.unwrap(), srv.unwrap())
        };
        let (bt_a, rtv_a, srv_a) = make_blur();
        let (bt_b, rtv_b, srv_b) = make_blur();
        let blur = BlurTargets {
            _tex_a: bt_a,
            _tex_b: bt_b,
            rtv_a,
            rtv_b,
            srv_a,
            srv_b,
        };

        let target_desc = D3D11_TEXTURE2D_DESC {
            Width: width,
            Height: height,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM_SRGB,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: (D3D11_BIND_RENDER_TARGET | D3D11_BIND_SHADER_RESOURCE).0 as u32,
            CPUAccessFlags: 0,
            MiscFlags: 0,
        };
        let mut target = None;
        unsafe { device.CreateTexture2D(&target_desc, None, Some(&mut target)) }.unwrap();
        let target = target.unwrap();
        let rtv_desc = D3D11_RENDER_TARGET_VIEW_DESC {
            Format: DXGI_FORMAT_B8G8R8A8_UNORM_SRGB,
            ViewDimension: D3D11_RTV_DIMENSION_TEXTURE2D,
            Anonymous: windows::Win32::Graphics::Direct3D11::D3D11_RENDER_TARGET_VIEW_DESC_0 {
                Texture2D: D3D11_TEX2D_RTV { MipSlice: 0 },
            },
        };
        let mut target_rtv = None;
        unsafe { device.CreateRenderTargetView(&target, Some(&rtv_desc), Some(&mut target_rtv)) }
            .unwrap();
        let target_rtv = target_rtv.unwrap();
        let target_surf: IDXGISurface = target.cast().unwrap();
        let bmp_props = D2D1_BITMAP_PROPERTIES1 {
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM_SRGB,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            dpiX: 96.0,
            dpiY: 96.0,
            bitmapOptions: D2D1_BITMAP_OPTIONS_TARGET | D2D1_BITMAP_OPTIONS_CANNOT_DRAW,
            colorContext: ManuallyDrop::new(None),
        };
        let target_bmp =
            unsafe { d2d_context.CreateBitmapFromDxgiSurface(&target_surf, Some(&bmp_props)) }
                .unwrap();

        let video_vs = create_vertex_shader(&device, VIDEO_VS_BYTES).unwrap();
        let video_ps = create_pixel_shader(&device, VIDEO_PS_BYTES).unwrap();
        let blur_vs = create_vertex_shader(&device, BLUR_VS_BYTES).unwrap();
        let blur_h_ps = create_pixel_shader(&device, BLUR_H_PS_BYTES).unwrap();
        let blur_v_ps = create_pixel_shader(&device, BLUR_V_PS_BYTES).unwrap();
        let hud_vs = create_vertex_shader(&device, HUD_VS_BYTES).unwrap();
        let hud_ps = create_pixel_shader(&device, HUD_PS_BYTES).unwrap();

        let input_descs = [
            D3D11_INPUT_ELEMENT_DESC {
                SemanticName: windows::core::s!("TEXCOORD"),
                SemanticIndex: 0,
                Format: DXGI_FORMAT_R32G32_FLOAT,
                InputSlot: 0,
                AlignedByteOffset: 0,
                InputSlotClass: D3D11_INPUT_PER_VERTEX_DATA,
                InstanceDataStepRate: 0,
            },
            D3D11_INPUT_ELEMENT_DESC {
                SemanticName: windows::core::s!("TEXCOORD"),
                SemanticIndex: 1,
                Format: DXGI_FORMAT_R32G32_FLOAT,
                InputSlot: 0,
                AlignedByteOffset: 8,
                InputSlotClass: D3D11_INPUT_PER_VERTEX_DATA,
                InstanceDataStepRate: 0,
            },
            D3D11_INPUT_ELEMENT_DESC {
                SemanticName: windows::core::s!("TEXCOORD"),
                SemanticIndex: 2,
                Format: DXGI_FORMAT_R32G32_FLOAT,
                InputSlot: 0,
                AlignedByteOffset: 16,
                InputSlotClass: D3D11_INPUT_PER_VERTEX_DATA,
                InstanceDataStepRate: 0,
            },
            D3D11_INPUT_ELEMENT_DESC {
                SemanticName: windows::core::s!("TEXCOORD"),
                SemanticIndex: 3,
                Format: DXGI_FORMAT_R32G32B32A32_FLOAT,
                InputSlot: 0,
                AlignedByteOffset: 24,
                InputSlotClass: D3D11_INPUT_PER_VERTEX_DATA,
                InstanceDataStepRate: 0,
            },
            D3D11_INPUT_ELEMENT_DESC {
                SemanticName: windows::core::s!("TEXCOORD"),
                SemanticIndex: 4,
                Format: DXGI_FORMAT_R32G32B32A32_FLOAT,
                InputSlot: 0,
                AlignedByteOffset: 40,
                InputSlotClass: D3D11_INPUT_PER_VERTEX_DATA,
                InstanceDataStepRate: 0,
            },
        ];
        let mut il = None;
        unsafe { device.CreateInputLayout(&input_descs, HUD_VS_BYTES, Some(&mut il)) }.unwrap();
        let il = il.unwrap();
        let mut rs = None;
        unsafe {
            device.CreateRasterizerState(
                &D3D11_RASTERIZER_DESC {
                    FillMode: D3D11_FILL_SOLID,
                    CullMode: D3D11_CULL_NONE,
                    DepthClipEnable: false.into(),
                    ..Default::default()
                },
                Some(&mut rs),
            )
        }
        .unwrap();
        let rs = rs.unwrap();
        let mut bs = None;
        unsafe {
            device.CreateBlendState(
                &D3D11_BLEND_DESC {
                    RenderTarget: [
                        D3D11_RENDER_TARGET_BLEND_DESC {
                            BlendEnable: true.into(),
                            SrcBlend: D3D11_BLEND_SRC_ALPHA,
                            DestBlend: D3D11_BLEND_INV_SRC_ALPHA,
                            BlendOp: D3D11_BLEND_OP_ADD,
                            SrcBlendAlpha: D3D11_BLEND_ONE,
                            DestBlendAlpha: D3D11_BLEND_INV_SRC_ALPHA,
                            BlendOpAlpha: D3D11_BLEND_OP_ADD,
                            RenderTargetWriteMask: D3D11_COLOR_WRITE_ENABLE_ALL.0 as u8,
                        },
                        Default::default(),
                        Default::default(),
                        Default::default(),
                        Default::default(),
                        Default::default(),
                        Default::default(),
                        Default::default(),
                    ],
                    ..Default::default()
                },
                Some(&mut bs),
            )
        }
        .unwrap();
        let bs = bs.unwrap();
        let mut sampler = None;
        unsafe {
            device.CreateSamplerState(
                &D3D11_SAMPLER_DESC {
                    Filter: D3D11_FILTER_MIN_MAG_LINEAR_MIP_POINT,
                    AddressU: D3D11_TEXTURE_ADDRESS_CLAMP,
                    AddressV: D3D11_TEXTURE_ADDRESS_CLAMP,
                    AddressW: D3D11_TEXTURE_ADDRESS_CLAMP,
                    ComparisonFunc: D3D11_COMPARISON_NEVER,
                    MaxLOD: f32::MAX,
                    ..Default::default()
                },
                Some(&mut sampler),
            )
        }
        .unwrap();
        let sampler = sampler.unwrap();
        let vp_data = VideoViewport {
            size: [width as f32, height as f32],
            _pad: [0.0, 0.0],
        };
        let mut vp_cb = None;
        unsafe {
            device.CreateBuffer(
                &D3D11_BUFFER_DESC {
                    ByteWidth: std::mem::size_of::<VideoViewport>() as u32,
                    Usage: D3D11_USAGE_IMMUTABLE,
                    BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32,
                    ..Default::default()
                },
                Some(&D3D11_SUBRESOURCE_DATA {
                    pSysMem: bytemuck::bytes_of(&vp_data).as_ptr().cast(),
                    ..Default::default()
                }),
                Some(&mut vp_cb),
            )
        }
        .unwrap();
        let vp_cb = vp_cb.unwrap();

        let tokens = Tokens::default();
        let mut settings = AppSettings::default();
        settings.playback.volume = 0.78;
        let state = if audio_mode {
            State {
                playback: masuzu_core::Playback::Playing,
                position: 14.0,
                duration: Some(162.0),
                title: if long_title {
                    "Lost Frequencies - Tomorrowland Thailand 2026 (Full Set) - 320kbps Master Edition.mp3"
                } else {
                    "seredris - Daylight - 128.MP3"
                }
                .into(),
                ..Default::default()
            }
        } else {
            State {
                playback: masuzu_core::Playback::Paused,
                position: 703.0,
                duration: Some(11468.0),
                title: if long_title {
                    "2026-10-22 Tomorrowland Mainstage Ultra 4K HDR 60fps Master Recording.mp4"
                } else {
                    "2026-10-22 12-18-03.mp4"
                }
                .into(),
                ..Default::default()
            }
        };
        let layout = HudLayout::new_with_mode(width as f32, height as f32, scale, tokens, audio_mode);

        let title_fmt = unsafe {
            let f = dwrite
                .CreateTextFormat(
                    PCWSTR(family_wide.as_ptr()),
                    font_collection.as_ref(),
                    DWRITE_FONT_WEIGHT_NORMAL,
                    DWRITE_FONT_STYLE_NORMAL,
                    DWRITE_FONT_STRETCH_NORMAL,
                    13.0 * scale,
                    PCWSTR(locale_wide.as_ptr()),
                )
                .unwrap();
            let _ = f.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
            f
        };
        let time_fmt = unsafe {
            let f = dwrite
                .CreateTextFormat(
                    PCWSTR(family_wide.as_ptr()),
                    font_collection.as_ref(),
                    DWRITE_FONT_WEIGHT_NORMAL,
                    DWRITE_FONT_STYLE_NORMAL,
                    DWRITE_FONT_STRETCH_NORMAL,
                    tokens.time_font_size * scale,
                    PCWSTR(locale_wide.as_ptr()),
                )
                .unwrap();
            let _ = f.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
            f
        };
        let mut scratch = Vec::new();
        let (title_l, title_m) = PlayerWindow::create_text_layout(
            &dwrite,
            &title_fmt,
            &state.title,
            16384.0 * scale,
            24.0 * scale,
            &mut scratch,
        )
        .unwrap();
        let (left_l, left_m) = PlayerWindow::create_text_layout(
            &dwrite,
            &time_fmt,
            if audio_mode { "00:14" } else { "0:11:43" },
            160.0 * scale,
            24.0 * scale,
            &mut scratch,
        )
        .unwrap();
        let (right_l, right_m) = PlayerWindow::create_text_layout(
            &dwrite,
            &time_fmt,
            if audio_mode { "02:42" } else { "3:11:08" },
            160.0 * scale,
            24.0 * scale,
            &mut scratch,
        )
        .unwrap();

        let width_dp = width as f32 / scale;
        let title_w_dp = title_m.width / scale;
        let (band_left_dp, band_right_dp) = title_band_dp(width_dp);
        let overflows = title_w_dp > (band_right_dp - band_left_dp - 18.0).max(20.0) + 1.0;
        let title_group_left_dp = if overflows {
            band_left_dp
        } else {
            ((width_dp - (title_w_dp + 18.0)) * 0.5).max(band_left_dp)
        };

        let mut vertices = Vec::new();
        let motion = UiMotion {
            display_volume: settings.playback.volume as f32,
            title_marquee_offset_dp: if overflows { 42.0 } else { 0.0 },
            ..UiMotion::default()
        };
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
            false,
        );
        let mut vb = None;
        unsafe {
            device.CreateBuffer(
                &D3D11_BUFFER_DESC {
                    ByteWidth: std::mem::size_of_val(vertices.as_slice()) as u32,
                    Usage: D3D11_USAGE_IMMUTABLE,
                    BindFlags: D3D11_BIND_VERTEX_BUFFER.0 as u32,
                    ..Default::default()
                },
                Some(&D3D11_SUBRESOURCE_DATA {
                    pSysMem: vertices.as_ptr().cast(),
                    ..Default::default()
                }),
                Some(&mut vb),
            )
        }
        .unwrap();
        let vb = vb.unwrap();

        run_blur_passes(
            &ctx, &blur_vs, &blur_h_ps, &blur_v_ps, &rs, &sampler, &vp_cb, &video_srv, &blur,
        );
        let vp = D3D11_VIEWPORT {
            TopLeftX: 0.0,
            TopLeftY: 0.0,
            Width: width as f32,
            Height: height as f32,
            MinDepth: 0.0,
            MaxDepth: 1.0,
        };
        let stride = std::mem::size_of::<Vertex>() as u32;
        let offset = 0u32;
        unsafe {
            ctx.OMSetRenderTargets(Some(&[Some(target_rtv.clone())]), None);
            ctx.ClearRenderTargetView(&target_rtv, &[0.006, 0.009, 0.015, 1.0]);
            ctx.RSSetViewports(Some(&[vp]));
            ctx.RSSetState(&rs);
            if !audio_mode {
                ctx.OMSetBlendState(None, None, u32::MAX);
                ctx.IASetInputLayout(None);
                ctx.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
                ctx.VSSetShader(&video_vs, None);
                ctx.PSSetShader(&video_ps, None);
                ctx.PSSetConstantBuffers(0, Some(&[Some(vp_cb.clone())]));
                ctx.PSSetSamplers(0, Some(&[Some(sampler.clone())]));
                ctx.PSSetShaderResources(0, Some(&[Some(video_srv.clone())]));
                ctx.Draw(3, 0);
                ctx.PSSetShaderResources(0, Some(&[None]));
            }
            ctx.OMSetBlendState(&bs, None, u32::MAX);
            ctx.IASetInputLayout(&il);
            ctx.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            ctx.IASetVertexBuffers(0, 1, Some(&Some(vb.clone())), Some(&stride), Some(&offset));
            ctx.VSSetShader(&hud_vs, None);
            ctx.PSSetShader(&hud_ps, None);
            ctx.PSSetConstantBuffers(0, Some(&[Some(vp_cb.clone())]));
            ctx.PSSetSamplers(0, Some(&[Some(sampler.clone())]));
            ctx.PSSetShaderResources(0, Some(&[Some(blur.srv_b.clone())]));
            ctx.Draw(vertices.len() as u32, 0);
            ctx.PSSetShaderResources(0, Some(&[None]));
            ctx.OMSetRenderTargets(None, None);
        }

        unsafe {
            d2d_context.SetTarget(&target_bmp);
            d2d_context.BeginDraw();
            d2d_brush.SetColor(&D2D1_COLOR_F {
                r: 242.0 / 255.0,
                g: 244.0 / 255.0,
                b: 248.0 / 255.0,
                a: 238.0 / 255.0,
            });
            let clip_left = (title_group_left_dp + 18.0) * scale;
            let clip_right = (band_right_dp * scale).max(clip_left + 4.0 * scale);
            let title_y = (layout.title.height - title_m.height) * 0.5;
            if overflows {
                let brush = create_marquee_fade_brush(
                    &d2d_context,
                    clip_left,
                    clip_right,
                    motion.title_marquee_offset_dp * scale,
                    scale,
                )
                .unwrap();
                let mut params = D2D1_LAYER_PARAMETERS1 {
                    contentBounds: D2D_RECT_F {
                        left: clip_left,
                        top: 0.0,
                        right: clip_right,
                        bottom: layout.title.height,
                    },
                    geometricMask: ManuallyDrop::new(None),
                    maskAntialiasMode: D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
                    maskTransform: Matrix3x2::identity(),
                    opacity: 1.0,
                    opacityBrush: ManuallyDrop::new(Some(brush.into())),
                    layerOptions: D2D1_LAYER_OPTIONS1_NONE,
                };
                d2d_context.PushLayer(&params, None);
                ManuallyDrop::drop(&mut params.opacityBrush);
                d2d_context.DrawTextLayout(
                    D2D_POINT_2F {
                        x: clip_left - motion.title_marquee_offset_dp * scale,
                        y: title_y,
                    },
                    &title_l,
                    &d2d_brush,
                    D2D1_DRAW_TEXT_OPTIONS_NONE,
                );
                d2d_context.PopLayer();
            } else {
                d2d_context.DrawTextLayout(
                    D2D_POINT_2F {
                        x: clip_left,
                        y: title_y,
                    },
                    &title_l,
                    &d2d_brush,
                    D2D1_DRAW_TEXT_OPTIONS_NONE,
                );
            }
            d2d_brush.SetColor(&D2D1_COLOR_F {
                r: 235.0 / 255.0,
                g: 238.0 / 255.0,
                b: 245.0 / 255.0,
                a: 232.0 / 255.0,
            });
            let timeline_cy = layout.scrubber.y + layout.scrubber.height * 0.5;
            d2d_context.DrawTextLayout(
                D2D_POINT_2F {
                    x: layout.left_time.x,
                    y: timeline_cy - left_m.height * 0.5,
                },
                &left_l,
                &d2d_brush,
                D2D1_DRAW_TEXT_OPTIONS_NONE,
            );
            let right_left =
                (layout.right_time.x + layout.right_time.width - right_m.width).max(layout.right_time.x);
            d2d_context.DrawTextLayout(
                D2D_POINT_2F {
                    x: right_left,
                    y: timeline_cy - right_m.height * 0.5,
                },
                &right_l,
                &d2d_brush,
                D2D1_DRAW_TEXT_OPTIONS_NONE,
            );
            d2d_context.EndDraw(None, None).unwrap();
            d2d_context.SetTarget(None);
        }

        let staging_desc = D3D11_TEXTURE2D_DESC {
            Width: width,
            Height: height,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM_SRGB,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: windows::Win32::Graphics::Direct3D11::D3D11_USAGE_STAGING,
            BindFlags: 0,
            CPUAccessFlags: windows::Win32::Graphics::Direct3D11::D3D11_CPU_ACCESS_READ.0 as u32,
            MiscFlags: 0,
        };
        let mut staging = None;
        unsafe { device.CreateTexture2D(&staging_desc, None, Some(&mut staging)) }.unwrap();
        let staging = staging.unwrap();
        unsafe {
            ctx.CopyResource(&staging, &target);
            ctx.Flush();
        }
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        unsafe {
            ctx.Map(
                &staging,
                0,
                windows::Win32::Graphics::Direct3D11::D3D11_MAP_READ,
                0,
                Some(&mut mapped),
            )
        }
        .unwrap();
        let bytes = unsafe {
            std::slice::from_raw_parts(mapped.pData.cast::<u8>(), (mapped.RowPitch * height) as usize)
        };
        write_bmp_bgra(&out_path, width, height, bytes, mapped.RowPitch);
        unsafe {
            ctx.Unmap(&staging, 0);
            if let Some(loader) = font_loader {
                let base: IDWriteFontFileLoader = loader.into();
                let _ = dwrite.UnregisterFontFileLoader(&base);
            }
        }
    }

    fn write_bmp_bgra(path: &str, width: u32, height: u32, bgra: &[u8], stride: u32) {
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
        std::fs::write(path, out).expect("write BMP snapshot");
    }

    #[test]
    fn title_band_is_symmetrically_centered_for_normal_windows() {
        for w in [340.0_f32, 480.0, 640.0, 1280.0] {
            let (l, r) = title_band_dp(w);
            assert_eq!(l, 74.0);
            assert!(((l + r) * 0.5 - w * 0.5).abs() < 0.01);
        }
        let (l_pip, r_pip) = title_band_dp(220.0);
        assert_eq!(l_pip, 74.0);
        assert!(r_pip > l_pip + 24.0);
        assert!(r_pip <= 220.0 - 12.0);
    }
}
