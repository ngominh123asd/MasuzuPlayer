use naga::{
    front::wgsl,
    valid::{Capabilities, ValidationFlags, Validator},
};

#[test]
fn hud_shader_is_valid_wgsl() {
    let source = include_str!("../src/shaders/hud.wgsl");
    let module = wgsl::parse_str(source).expect("HUD WGSL should parse");
    Validator::new(ValidationFlags::all(), Capabilities::all())
        .validate(&module)
        .expect("HUD WGSL should pass Naga validation");
}

#[test]
fn video_shader_is_valid_wgsl() {
    let source = include_str!("../src/shaders/video.wgsl");
    let module = wgsl::parse_str(source).expect("video WGSL should parse");
    Validator::new(ValidationFlags::all(), Capabilities::all())
        .validate(&module)
        .expect("video WGSL should pass Naga validation");
}

#[test]
fn blur_shader_is_valid_wgsl() {
    let source = include_str!("../src/shaders/blur.wgsl");
    let module = wgsl::parse_str(source).expect("blur WGSL should parse");
    Validator::new(ValidationFlags::all(), Capabilities::all())
        .validate(&module)
        .expect("blur WGSL should pass Naga validation");
}
