use embed_manifest::manifest::{DpiAwareness, Setting, SupportedOS};
use embed_manifest::{embed_manifest, new_manifest};

fn main() {
    // Only Windows targets get a manifest; on other hosts the crate builds a stub binary.
    if std::env::var_os("CARGO_CFG_WINDOWS").is_some() {
        embed_manifest(
            new_manifest("Pettan.App")
                .dpi_awareness(DpiAwareness::PerMonitorV2)
                .long_path_aware(Setting::Enabled)
                .supported_os(SupportedOS::Windows10..=SupportedOS::Windows10),
        )
        .expect("unable to embed manifest");
    }
    println!("cargo:rerun-if-changed=build.rs");
}
