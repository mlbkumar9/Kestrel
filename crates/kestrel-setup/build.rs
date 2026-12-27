//! Embeds the Kestrel icon and version details in the Windows executable.

use std::env;

const ICON: &str = "../kestrel-gpui/assets/kestrel.ico";

fn main() {
    // The shared asset module serves the vector logo when this is set.
    println!("cargo:rustc-check-cfg=cfg(kestrel_mark)");
    println!("cargo:rustc-cfg=kestrel_mark");
    println!("cargo:rerun-if-changed={ICON}");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let version = env::var("CARGO_PKG_VERSION").expect("Cargo provides the package version");
    let mut resource = winresource::WindowsResource::new();
    resource
        .set_icon(ICON)
        .set("ProductName", "Kestrel")
        .set("FileDescription", "Kestrel Setup")
        .set("CompanyName", "mlbkumar9")
        .set("LegalCopyright", "Copyright (c) 2025 mlbkumar9")
        .set("FileVersion", &version)
        .set("ProductVersion", &version);
    resource
        .compile()
        .expect("Failed to compile the Kestrel Setup resources");
}
