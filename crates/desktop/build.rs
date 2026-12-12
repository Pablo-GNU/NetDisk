//! WinFsp's DLL is loaded by `main` from the WinFsp install directory, not by the
//! Windows loader at startup, so it is delay-loaded in every target of this crate
//! (including its unit tests, which never call into WinFsp).

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let dll = match std::env::var("CARGO_CFG_TARGET_ARCH").as_deref() {
        Ok("x86_64") => "winfsp-x64.dll",
        Ok("x86") => "winfsp-x86.dll",
        Ok("aarch64") => "winfsp-a64.dll",
        other => panic!("unsupported architecture for WinFsp: {other:?}"),
    };
    println!("cargo:rustc-link-lib=dylib=delayimp");
    println!("cargo:rustc-link-arg=/DELAYLOAD:{dll}");
}
