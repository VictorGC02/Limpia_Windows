use std::path::Path;

fn prune_previous_changelogs() {
    let pkg_ver = std::env::var("CARGO_PKG_VERSION").unwrap_or_default();
    if pkg_ver.is_empty() {
        return;
    }
    let current_name = format!("Changelog-{pkg_ver}.json");
    let src_dir = Path::new("src");
    if let Ok(entries) = std::fs::read_dir(src_dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            let is_changelog = name.starts_with("Changelog-")
                && (name.ends_with(".json") || name.ends_with(".xml"));
            if is_changelog && name != current_name {
                let _ = std::fs::remove_file(&path);
            }
        }
    }
}

fn main() {
    let pkg_ver = std::env::var("CARGO_PKG_VERSION").unwrap_or_else(|_| "1.0.1".to_string());
    let ver_quad = format!("{pkg_ver}.0");

    println!("cargo:rerun-if-changed=assets/limpia-windows_icon.ico");
    println!("cargo:rerun-if-changed=src/Changelog-{pkg_ver}.json");
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=Cargo.toml");
    println!("cargo:rerun-if-env-changed=PROFILE");

    prune_previous_changelogs();

    if std::env::var_os("CARGO_CFG_WINDOWS").is_some() {
        let mut res = winresource::WindowsResource::new();
        let icon_path = Path::new("assets/limpia-windows_icon.ico");
        if icon_path.exists() {
            res.set_icon("assets/limpia-windows_icon.ico");
        }
        let file_desc = format!(
            "Limpia Windows {pkg_ver} - Mantenimiento, Diagnóstico y Optimización"
        );
        res.set("ProductName", "Limpia Windows");
        res.set("FileDescription", &file_desc);
        res.set("InternalName", "LimpiaWindows");
        res.set("OriginalFilename", "LimpiaWindows.exe");
        res.set("FileVersion", &ver_quad);
        res.set("ProductVersion", &ver_quad);

        // En release incrustamos requireAdministrator (UAC real); en debug/test asInvoker para que cargo test ejecute sin UAC.
        let is_release = std::env::var("PROFILE").as_deref() == Ok("release");
        let exec_level = if is_release {
            "requireAdministrator"
        } else {
            "asInvoker"
        };
        let manifest = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0">
  <assemblyIdentity version="{ver_quad}" processorArchitecture="amd64" name="LimpiaWindows" type="win32"/>
  <description>Limpia Windows {pkg_ver}</description>
  <trustInfo xmlns="urn:schemas-microsoft-com:asm.v3">
    <security>
      <requestedPrivileges>
        <requestedExecutionLevel level="{exec_level}" uiAccess="false"/>
      </requestedPrivileges>
    </security>
  </trustInfo>
  <compatibility xmlns="urn:schemas-microsoft-com:compatibility.v1">
    <application>
      <supportedOS Id="{{8e0f7a12-bfb3-4fe8-b9a5-48fd50a15a9a}}"/>
    </application>
  </compatibility>
  <application xmlns="urn:schemas-microsoft-com:asm.v3">
    <windowsSettings>
      <dpiAware xmlns="http://schemas.microsoft.com/SMI/2005/WindowsSettings">true/pm</dpiAware>
      <dpiAwareness xmlns="http://schemas.microsoft.com/SMI/2016/WindowsSettings">PerMonitorV2</dpiAwareness>
    </windowsSettings>
  </application>
</assembly>"#
        );
        res.set_manifest(&manifest);

        if let Err(err) = res.compile() {
            panic!("Error compilando recursos Win32 en build.rs: {err}");
        }
    }
}
