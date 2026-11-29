//! Compiles the window, and embeds the installer (`INBAND_ENGINE`, the setup that Inno Setup built).
//! Without it, the program is the window of an installed InBand.

use std::path::PathBuf;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    println!("cargo:rerun-if-env-changed=INBAND_ENGINE");
    let engine = match std::env::var_os("INBAND_ENGINE") {
        Some(path) => {
            println!("cargo:rerun-if-changed={}", PathBuf::from(&path).display());
            std::fs::read(path)?
        }
        None => Vec::new(),
    };
    let out = PathBuf::from(std::env::var("OUT_DIR")?);
    std::fs::write(out.join("engine.bin"), engine)?;
    slint_build::compile("ui/window.slint")?;
    if std::env::var("CARGO_CFG_TARGET_OS").is_ok_and(|os| os == "windows") {
        let mut resource = winresource::WindowsResource::new();
        resource.set_icon("../packaging/windows/inband.ico");
        resource.set("ProductName", "InBand");
        resource.set("FileDescription", "InBand");
        resource.compile()?;
        // The libraries that the program names come from the directory of the system, before its
        // first line runs. See src/windows.rs for the others.
        if std::env::var("CARGO_CFG_TARGET_ENV").is_ok_and(|env| env == "msvc") {
            println!("cargo:rustc-link-arg-bins=/DEPENDENTLOADFLAG:0x800");
        }
    }
    Ok(())
}
