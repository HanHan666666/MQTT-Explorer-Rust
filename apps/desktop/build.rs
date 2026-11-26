use std::{env, path::Path};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    println!("cargo:rerun-if-changed=build.rs");
    if env::var("CARGO_CFG_TARGET_OS")?.as_str() != "windows" {
        return Ok(());
    }

    // GPUI's debug-mode element construction can exceed Windows' 1 MiB
    // default main-thread stack. Keep the event loop on the platform main thread.
    if env::var("CARGO_CFG_TARGET_ENV")?.as_str() == "msvc" {
        println!("cargo:rustc-link-arg=/STACK:8388608");
    }

    // Watch the directory so adding or removing the local icon triggers a relink.
    let resources = Path::new("resources");
    println!("cargo:rerun-if-changed={}", resources.display());
    if resources.join("app.ico").try_exists()? {
        embed_resource::compile(
            resources.join("app.rc"),
            embed_resource::ParamsIncludeDirs([resources]),
        )
        .manifest_required()?;
    }
    Ok(())
}
