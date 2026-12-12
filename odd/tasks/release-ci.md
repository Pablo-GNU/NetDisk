# NetDisk — release CI and Windows installer | feature/release-ci
Location: odd/tasks/release-ci.md | ask-on-risk | Risk: item 5 (CI/release/installer)
Windows MSVC: cargo test --locked, cargo build --release --locked; GitHub Actions windows-latest.

## Specs
S1. “ahora si puedes mete un CI para que se compile con la version 1.0.0 en github directamente el .exe”
S2. “pero con un instalador, que no de error por no estar firmado, solo que lo avise windows si quiere.” The installer is unsigned; no signing step may exist or fail. Windows SmartScreen/UAC may warn (“unknown publisher”); that is acceptable.
S3. Trigger (user decision): pushing a tag v* (e.g. v1.0.0) builds and publishes a GitHub Release with the installer attached. Every push and pull request also builds and tests, without publishing.
S4. Installer (user decision): Inno Setup .exe named NetDisk-Setup-<version>.exe, with Start menu shortcut, uninstaller, optional start with Windows.
S5. WinFsp (user decision): the installer bundles the official WinFsp 2.1 MSI (pinned URL + SHA-256, credited) and installs it only if WinFsp is missing.
S6. Version (user decision): workspace and crate versions become 1.0.0; the release workflow fails if the tag (without “v”) differs from the Cargo version.

## Tasks
T1 S2,S4,S5,S6 | worker | done | version 1.0.0 and Inno Setup installer | 82bd207 (prior panel verification log: cb37a88) | Windows MSVC: cargo test --locked 249 passed, 0 failed, 3 ignored; cargo build --release --locked passed in a fresh temporary target. Pinned portable Inno Setup 6.7.4 recompiled NetDisk-Setup-1.0.0.exe with the fixed AppId, publisher, Restart Manager settings, WinFsp and LICENSE. Installer not run; upgrade/uninstall behavior unverified.
T2 S1,S3,S5,S6 | worker | done | GitHub Actions CI and tag release | d32d921 | Both YAML files parsed (CPAN::Meta::YAML). Native PowerShell recheck rejected v0.1.0 (exit 1), accepted v1.0.0 (exit 0). Verified downloaded SHA-256: winfsp-2.1.25156.msi 073a70e00f77423e34bed98b86e600def93393ba5822204fac57a29324db9f7a; innosetup-6.7.4.exe a549929319f9120716677c685535ca4671e4b937b5fdc87e2585f32d8eb30e8c. Packaging produced the .exe.sha256; no GitHub run or publication.

## Log
L1 ahora si puedes mete un CI para que se compile con la version 1.0.0 en github directamente el .exe
L2 pero con un instalador, que no de error por no estar firmado, solo que lo avise windows si quiere.
L3 Decisions (ask_user_question): tag v* → Release, plus build/test on push/PR; Inno Setup .exe; bundle WinFsp and install if missing; Cargo to 1.0.0.
L4 Independent verification: no blockers; S1 unverified until a real Actions run. Before v1.0.0, fixed the permanent AppId and publisher metadata, enabled CloseApplications without restart, pinned verified portable Inno Setup 6.7.4 even on runners with ISCC installed, and clarified source builds vs release installers in README.
L5 Native review approved the candidate (review-51b88c420e9adb0e) with advisories. Follow-up R4-001/R3-003: serialize same-tag publishing, retry uploads on a draft with --clobber, then publish only after success. R3-002: remove a previous all-users startup shortcut when startup is unchecked; [Icons] handles uninstall. Both workflows parsed, and Inno Setup 6.7.4 recompiled NetDisk-Setup-1.0.0.exe. GitHub publishing and Windows upgrade/uninstall not exercised.
L6 T2 (S1,S3): Actions run 49003822781 (windows-latest) failed `tests::licenses_text_is_the_real_one` because CRLF in Cargo.lock prevented the WinFsp version match. On Windows MSVC, the isolated test with CRLF copies of Cargo.lock and LICENSE reproduced the failure (exit 101) and passed after normalizing Cargo.lock line endings in the test. Native `cargo test --locked -p netdisk-desktop` on the LF checkout: 169 passed, 0 failed, 2 ignored.
L7 T1–T2 (S1,S4): Actions 49006450171 (v1.0.0, Rust 1.100.1) compiled netdisk-desktop and finished the release build, then `package.ps1:30` failed: `No generated NetDisk icon found.` The run’s test paths show `build/netdisk-desktop/<hash>/out`, not the assumed `build/netdisk-desktop-<hash>/out`; the release OUT_DIR was not printed. On Windows PowerShell 5.1 (pwsh 7 unavailable), replaying that nested layout with a fresh Cargo 1.99.1 build’s icon and exe reproduced exit 1. Searching for a unique `netdisk.ico` under `release` produced `NetDisk-Setup-1.0.0.exe` and a verified `.exe.sha256` on both layouts (exit 0).
L8 Release run 49008251995 green; https://github.com/Pablo-GNU/NetDisk/releases/tag/v1.0.0 published at f2020b4 with NetDisk-Setup-1.0.0.exe (6,243,548 B) and .sha256. User installed it on Windows and verified it: “funciona perfectamente”.
