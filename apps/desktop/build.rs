fn main() {
    // GPUI's debug-mode element construction can exceed Windows' 1 MiB
    // default main-thread stack. Keep the event loop on the platform main thread.
    #[cfg(target_os = "windows")]
    println!("cargo:rustc-link-arg=/STACK:8388608");
}
