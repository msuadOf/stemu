fn main() {
    println!("cargo:rustc-check-cfg=cfg(libos_native)");
    println!("cargo:rustc-check-cfg=cfg(libos_wasm)");
    println!("cargo:rustc-check-cfg=cfg(libos_linux)");
    println!("cargo:rustc-check-cfg=cfg(libos_unix)");
    println!("cargo:rustc-check-cfg=cfg(kani)");
    let flags = std::env::var("DEP_LIBOS_PLATFORM_CFG_FLAGS")
        .expect("libos build script must export DEP_LIBOS_PLATFORM_CFG_FLAGS");
    for flag in flags.split(',').filter(|s| !s.is_empty()) {
        println!("cargo:rustc-cfg={flag}");
    }
    println!("cargo:rerun-if-changed=build.rs");
}
