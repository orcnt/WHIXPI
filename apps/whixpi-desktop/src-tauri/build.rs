fn main() {
    #[cfg(target_os = "windows")]
    {
        let windows = tauri_build::WindowsAttributes::new()
            .app_manifest(include_str!("whixpi-desktop.manifest"));
        let attrs = tauri_build::Attributes::new().windows_attributes(windows);
        if let Err(err) = tauri_build::try_build(attrs) {
            eprintln!("tauri_build failed: {err}");
            std::process::exit(1);
        }
    }

    #[cfg(not(target_os = "windows"))]
    {
        if let Err(err) = tauri_build::try_build(tauri_build::Attributes::new()) {
            eprintln!("tauri_build failed: {err}");
            std::process::exit(1);
        }
    }
}
