use std::{
    env,
    path::PathBuf,
    process::{Command, Stdio},
};

fn main() {
    println!("cargo:rerun-if-changed=resources/app.rc");
    println!("cargo:rerun-if-changed=../../assets/icons/masuzu-player.ico");

    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }

    let manifest_dir = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").expect("manifest dir"));
    let output_dir = PathBuf::from(env::var_os("OUT_DIR").expect("build output dir"));
    let resource = output_dir.join("masuzu-player.res");
    let rc = find_resource_compiler().expect("Windows SDK resource compiler (rc.exe) is required");
    let status = Command::new(&rc)
        .args([
            "/nologo".into(),
            "/fo".into(),
            resource.as_os_str().to_owned(),
            "resources/app.rc".into(),
        ])
        .current_dir(&manifest_dir)
        .stdin(Stdio::null())
        .status()
        .unwrap_or_else(|error| panic!("could not start {}: {error}", rc.display()));
    assert!(
        status.success(),
        "rc.exe failed to compile the application icon"
    );
    println!("cargo:rustc-link-arg={}", resource.display());
}

fn find_resource_compiler() -> Option<PathBuf> {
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
        .map(|(_, path)| path.join("x64").join("rc.exe"))
        .find(|path| path.is_file())
}
