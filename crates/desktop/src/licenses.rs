//! Text of the licenses window. The crate list is what Cargo.lock locks and each crate's
//! own Cargo.toml declares for the direct dependencies of the workspace crates that
//! ship in the executable; nothing is paraphrased about their terms.

/// GNU GPL version 3, the licence of NetDisk's own source (the repository's LICENSE file).
pub(crate) const GPL: &str = include_str!("../../../LICENSE");

pub(crate) const WINFSP: &str =
    "WinFsp - Windows File System Proxy, Copyright (C) Bill Zissimopoulos";
pub(crate) const WINFSP_URL: &str = "https://github.com/winfsp/winfsp";
pub(crate) const WINFSP_RS_URL: &str = "https://github.com/SnowflakePowered/winfsp-rs";

/// (crate, locked version, SPDX licence declared by that version's Cargo.toml).
pub(crate) const CRATES: [(&str, &str, &str); 14] = [
    ("winfsp", "0.13.2+winfsp-2.1", "GPL-3.0"),
    ("winfsp-sys", "0.12.1+winfsp-2.1", "GPL-3.0"),
    ("iced", "0.13.1", "MIT"),
    ("tiny-skia", "0.11.4", "BSD-3-Clause"),
    ("rfd", "0.15.4", "MIT"),
    ("russh", "0.66.1", "Apache-2.0"),
    ("russh-sftp", "4.0.0", "Apache-2.0"),
    ("tokio", "1.54.1", "MIT"),
    ("futures-util", "0.3.34", "MIT OR Apache-2.0"),
    ("serde", "1.0.230", "MIT OR Apache-2.0"),
    ("serde_json", "1.0.157", "MIT OR Apache-2.0"),
    ("widestring", "1.2.1", "MIT OR Apache-2.0"),
    ("windows-sys", "0.61.2", "MIT OR Apache-2.0"),
    ("zeroize", "1.9.2", "Apache-2.0 OR MIT"),
];
