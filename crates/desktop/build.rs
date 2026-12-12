//! WinFsp's DLL is loaded by `main` from the WinFsp install directory, not by the
//! Windows loader at startup, so it is delay-loaded in every target of this crate
//! (including its unit tests, which never call into WinFsp).
//!
//! The Explorer/taskbar icon is generated here from the same renderer the tray and window
//! use, compiled with the Windows SDK `rc.exe` and linked into the `netdisk` binary only.

#[path = "src/icon.rs"]
mod icon;

use std::path::{Path, PathBuf};
use std::process::Command;

const ICON_SIZES: [u32; 7] = [16, 20, 24, 32, 48, 64, 256];

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=src/icon.rs");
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

    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        link_icon();
    }
}

/// One `.ico` entry: a 32-bit BGRA DIB (bottom-up) followed by its 1-bit AND mask.
fn dib(size: u32) -> Vec<u8> {
    let rgba = icon::rgba(size);
    let side = size as usize;
    let stride = side.div_ceil(32) * 4;
    let mut xor = Vec::with_capacity(rgba.len());
    let mut and = vec![0u8; stride * side];
    for y in (0..side).rev() {
        for x in 0..side {
            let p = &rgba[(y * side + x) * 4..][..4];
            xor.extend_from_slice(&[p[2], p[1], p[0], p[3]]);
            if p[3] < 128 {
                and[(side - 1 - y) * stride + x / 8] |= 0x80 >> (x % 8);
            }
        }
    }
    let mut out = Vec::new();
    out.extend_from_slice(&40u32.to_le_bytes());
    out.extend_from_slice(&size.to_le_bytes());
    out.extend_from_slice(&(size * 2).to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&32u16.to_le_bytes());
    out.extend_from_slice(&[0; 4]); // BI_RGB
    out.extend_from_slice(&((xor.len() + and.len()) as u32).to_le_bytes());
    out.extend_from_slice(&[0; 16]); // resolution and palette counts
    out.extend(xor);
    out.extend(and);
    out
}

fn ico() -> Vec<u8> {
    let images: Vec<Vec<u8>> = ICON_SIZES.iter().map(|&s| dib(s)).collect();
    let mut out = Vec::new();
    out.extend_from_slice(&[0, 0, 1, 0]);
    out.extend_from_slice(&(images.len() as u16).to_le_bytes());
    let mut offset = 6 + 16 * images.len() as u32;
    for (&size, image) in ICON_SIZES.iter().zip(&images) {
        let dim = if size >= 256 { 0 } else { size as u8 };
        out.extend_from_slice(&[dim, dim, 0, 0, 1, 0, 32, 0]);
        out.extend_from_slice(&(image.len() as u32).to_le_bytes());
        out.extend_from_slice(&offset.to_le_bytes());
        offset += image.len() as u32;
    }
    for image in images {
        out.extend(image);
    }
    out
}

/// `rc.exe` from PATH, else the newest x64 one in the standard Windows Kits 10 location.
fn find_rc() -> PathBuf {
    if Command::new("rc.exe").arg("/?").output().is_ok() {
        return PathBuf::from("rc.exe");
    }
    let root = std::env::var_os("ProgramFiles(x86)")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Program Files (x86)"))
        .join(r"Windows Kits\10\bin");
    let mut found: Vec<PathBuf> = std::fs::read_dir(&root)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path().join(r"x64\rc.exe"))
        .filter(|p| p.is_file())
        .collect();
    found.sort();
    found.pop().unwrap_or_else(|| {
        panic!(
            "rc.exe not found on PATH or under {}; install the Windows SDK",
            root.display()
        )
    })
}

fn link_icon() {
    let out = PathBuf::from(std::env::var_os("OUT_DIR").expect("OUT_DIR"));
    std::fs::write(out.join("netdisk.ico"), ico()).expect("write netdisk.ico");
    std::fs::write(out.join("netdisk.rc"), "1 ICON \"netdisk.ico\"\r\n").expect("write netdisk.rc");
    let res: &Path = Path::new("netdisk.res");
    let status = Command::new(find_rc())
        .current_dir(&out)
        .args(["/nologo", "/fo"])
        .arg(res)
        .arg("netdisk.rc")
        .status()
        .expect("run rc.exe");
    assert!(status.success(), "rc.exe failed: {status}");
    println!(
        "cargo:rustc-link-arg-bin=netdisk={}",
        out.join(res).display()
    );
}
