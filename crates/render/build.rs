use std::{
    env,
    path::PathBuf,
    process::{Command, Stdio},
};

fn main() {
    println!("cargo:rerun-if-changed=src/shaders/video.hlsl");
    println!("cargo:rerun-if-changed=src/shaders/blur.hlsl");
    println!("cargo:rerun-if-changed=src/shaders/hud.hlsl");

    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }

    let manifest_dir = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").expect("manifest dir"));
    let out_dir = PathBuf::from(env::var_os("OUT_DIR").expect("out dir"));
    let fxc = find_fxc().expect("Windows SDK shader compiler (fxc.exe) is required");

    let shaders = [
        ("src/shaders/video.hlsl", "vs_main", "vs_4_0", "video_vs.cso"),
        ("src/shaders/video.hlsl", "fs_main", "ps_4_0", "video_ps.cso"),
        ("src/shaders/blur.hlsl", "vs_main", "vs_4_0", "blur_vs.cso"),
        ("src/shaders/blur.hlsl", "fs_blur_h", "ps_4_0", "blur_h_ps.cso"),
        ("src/shaders/blur.hlsl", "fs_blur_v", "ps_4_0", "blur_v_ps.cso"),
        ("src/shaders/hud.hlsl", "vs_main", "vs_4_0", "hud_vs.cso"),
        ("src/shaders/hud.hlsl", "fs_main", "ps_4_0", "hud_ps.cso"),
    ];

    for (src, entry, profile, out_name) in shaders {
        let src_path = manifest_dir.join(src);
        let out_path = out_dir.join(out_name);
        let output = Command::new(&fxc)
            .args([
                "/nologo",
                "/O3",
                "/T",
                profile,
                "/E",
                entry,
                "/Fo",
            ])
            .arg(&out_path)
            .arg(&src_path)
            .stdin(Stdio::null())
            .output()
            .unwrap_or_else(|error| panic!("could not start {}: {error}", fxc.display()));
        assert!(
            output.status.success(),
            "fxc.exe failed compiling {} ({}):\n{}\n{}",
            src,
            entry,
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

fn find_fxc() -> Option<PathBuf> {
    let program_files_x86 = env::var_os("ProgramFiles(x86)")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Program Files (x86)"));
    let kits_root = program_files_x86
        .join("Windows Kits")
        .join("10")
        .join("bin");
    let mut versions = std::fs::read_dir(kits_root)
        .ok()?
        .filter_map(Result::ok)
        .map(|entry| {
            (
                entry.file_name().to_string_lossy().into_owned(),
                entry.path(),
            )
        })
        .collect::<Vec<_>>();
    versions.sort_by_key(|(version, _)| version.clone());
    versions
        .into_iter()
        .rev()
        .map(|(_, path)| path.join("x64").join("fxc.exe"))
        .find(|path| path.is_file())
}
