//! Embeds the application manifest, the icon and the version information (spec 07 §7).
//!
//! `cfg(windows)` here is the *host*: rc.exe is only available when building on Windows.
//! The CI and release builds run on Windows; a Linux cross-check (clippy) skips this.

/// DLLs that `pettan.exe` imports but does not call before `main` reaches the window
/// (spec 05 §2.3, DESIGN §9). Without delay loading, the loader maps and initialises all of
/// them before `main`; a second instance (spec 05 §2.2) never needs any of them.
/// - `dwmapi`: step 3 (dark title bar); `d2d1`, `dwrite`, `d3d11`: the first `WM_PAINT`
///   (step 6). `dxgi` is reached through the device's interfaces, not imported.
/// - `ole32`, `oleaut32`: COM on the workers (in parallel with the UI thread) and after the
///   first frame (step 7); `oleaut32` also holds the error info `windows::core::Error` reads.
/// - `shell32`: drag and drop after the first frame, dialogs.
/// - `comctl32`: only `TaskDialogIndirect`, when closing with unsaved changes (spec 05 §7.6).
///   Loaded on that call, it is version 6 through the manifest's dependency.
///
/// Only functions are imported from these (no data), which delay loading requires.
const DELAY_LOAD: [&str; 8] = [
    "comctl32.dll",
    "d2d1.dll",
    "d3d11.dll",
    "dwrite.dll",
    "dwmapi.dll",
    "ole32.dll",
    "oleaut32.dll",
    "shell32.dll",
];

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=res/pettan.ico");
    // The target's (not the host's) toolchain: these are MSVC linker options.
    let target_os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let target_env = std::env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
    if target_os == "windows" && target_env == "msvc" {
        for dll in DELAY_LOAD {
            println!("cargo:rustc-link-arg-bin=pettan=/DELAYLOAD:{dll}");
        }
        // The helper that loads a delayed DLL on its first call.
        println!("cargo:rustc-link-arg-bin=pettan=delayimp.lib");
    }
    #[cfg(windows)]
    {
        if std::env::var_os("CARGO_CFG_WINDOWS").is_some() {
            windows_resources();
        }
    }
}

#[cfg(windows)]
fn windows_resources() {
    use std::path::PathBuf;

    let version = std::env::var("CARGO_PKG_VERSION").expect("CARGO_PKG_VERSION");
    let mut parts: Vec<u16> = version
        .split(['.', '-', '+'])
        .take(3)
        .map(|p| p.parse().unwrap_or(0))
        .collect();
    parts.resize(4, 0);
    let [a, b, c, d] = [parts[0], parts[1], parts[2], parts[3]];

    let out = PathBuf::from(std::env::var_os("OUT_DIR").expect("OUT_DIR"));
    let res = PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR")).join("res");

    // Same settings as before (per-monitor v2 DPI, long paths, UTF-8 code page, common controls 6).
    let manifest = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<assembly xmlns="urn:schemas-microsoft-com:asm.v1" xmlns:asmv3="urn:schemas-microsoft-com:asm.v3" manifestVersion="1.0">
  <assemblyIdentity name="Pettan.App" type="win32" version="{a}.{b}.{c}.{d}"/>
  <dependency><dependentAssembly>
    <assemblyIdentity language="*" name="Microsoft.Windows.Common-Controls" processorArchitecture="*" publicKeyToken="6595b64144ccf1df" type="win32" version="6.0.0.0"/>
  </dependentAssembly></dependency>
  <compatibility xmlns="urn:schemas-microsoft-com:compatibility.v1"><application>
    <maxversiontested Id="10.0.18362.1"/>
    <supportedOS Id="{{8e0f7a12-bfb3-4fe8-b9a5-48fd50a15a9a}}"/>
  </application></compatibility>
  <asmv3:application><asmv3:windowsSettings>
    <activeCodePage xmlns="http://schemas.microsoft.com/SMI/2019/WindowsSettings">UTF-8</activeCodePage>
    <dpiAware xmlns="http://schemas.microsoft.com/SMI/2005/WindowsSettings">true/pm</dpiAware>
    <dpiAwareness xmlns="http://schemas.microsoft.com/SMI/2016/WindowsSettings">permonitorv2,permonitor</dpiAwareness>
    <longPathAware xmlns="http://schemas.microsoft.com/SMI/2016/WindowsSettings">true</longPathAware>
    <printerDriverIsolation xmlns="http://schemas.microsoft.com/SMI/2011/WindowsSettings">true</printerDriverIsolation>
  </asmv3:windowsSettings></asmv3:application>
  <asmv3:trustInfo><asmv3:security><asmv3:requestedPrivileges>
    <asmv3:requestedExecutionLevel level="asInvoker" uiAccess="false"/>
  </asmv3:requestedPrivileges></asmv3:security></asmv3:trustInfo>
</assembly>
"#
    );
    std::fs::write(out.join("pettan.manifest"), manifest).expect("write manifest");

    let rc_path = |p: PathBuf| p.display().to_string().replace('\\', "\\\\");
    // The version strings include Japanese: tell rc.exe the script is UTF-8.
    let rc = format!(
        r#"#pragma code_page(65001)
1 ICON "{icon}"
1 24 "{manifest}"
1 VERSIONINFO
FILEVERSION {a},{b},{c},{d}
PRODUCTVERSION {a},{b},{c},{d}
FILEOS 0x40004
FILETYPE 0x1
BEGIN
  BLOCK "StringFileInfo"
  BEGIN
    BLOCK "041104B0"
    BEGIN
      VALUE "CompanyName", "pasta04"
      VALUE "FileDescription", "pettan 画像エディター"
      VALUE "FileVersion", "{version}"
      VALUE "InternalName", "pettan"
      VALUE "OriginalFilename", "pettan.exe"
      VALUE "ProductName", "pettan"
      VALUE "ProductVersion", "{version}"
    END
  END
  BLOCK "VarFileInfo"
  BEGIN
    VALUE "Translation", 0x411, 1200
  END
END
"#,
        icon = rc_path(res.join("pettan.ico")),
        manifest = rc_path(out.join("pettan.manifest")),
    );
    let rc_file = out.join("pettan.rc");
    std::fs::write(&rc_file, rc).expect("write rc");
    embed_resource::compile(&rc_file, embed_resource::NONE)
        .manifest_required()
        .expect("リソースを埋め込めません。Windows SDK(rc.exe)が入っているか確かめてください。");
}
