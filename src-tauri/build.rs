fn main() {
    if std::env::var_os("CARGO_FEATURE_MAC_APP_STORE").is_some()
        && std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos")
    {
        println!("cargo:rerun-if-changed=mac/access.m");
        let out = std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap());
        let arch = match std::env::var("CARGO_CFG_TARGET_ARCH").unwrap().as_str() {
            "aarch64" => "arm64",
            "x86_64" => "x86_64",
            _ => panic!("unsupported Mac architecture"),
        };
        let object = out.join("access.o");
        assert!(std::process::Command::new("xcrun")
            .args([
                "clang",
                "-fobjc-arc",
                "-arch",
                arch,
                "-c",
                "mac/access.m",
                "-o"
            ])
            .arg(&object)
            .status()
            .unwrap()
            .success());
        assert!(std::process::Command::new("xcrun")
            .args(["ar", "rcs"])
            .arg(out.join("libcatwalk_access.a"))
            .arg(object)
            .status()
            .unwrap()
            .success());
        println!("cargo:rustc-link-search=native={}", out.display());
        println!("cargo:rustc-link-lib=static=catwalk_access");
        println!("cargo:rustc-link-lib=framework=Foundation");
    }
    let mut attributes = tauri_build::Attributes::new();
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        attributes = attributes
            .windows_attributes(tauri_build::WindowsAttributes::new_without_app_manifest());
        embed_windows_manifest();
    }
    if let Err(error) = tauri_build::try_build(attributes) {
        panic!("{error:#}");
    }
}

/// Tauri only gives its Windows manifest to the app itself. Test programs need
/// it too: without it Windows loads an old common controls library and refuses
/// to start them (STATUS_ENTRYPOINT_NOT_FOUND). This is Tauri's own manifest,
/// linked into everything instead.
fn embed_windows_manifest() {
    let manifest = std::env::current_dir()
        .expect("the package folder is readable")
        .join("windows-app-manifest.xml");
    println!("cargo:rerun-if-changed={}", manifest.display());
    println!("cargo:rustc-link-arg=/MANIFEST:EMBED");
    println!("cargo:rustc-link-arg=/MANIFESTINPUT:{}", manifest.display());
}
