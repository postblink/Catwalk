fn main() {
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
