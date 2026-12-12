# NetDisk

Mounts SSH/SFTP folders as Windows drive letters, with a desktop panel to list, mount and edit disks. Windows 10/11 x64 only.

## Quick path

1. Install [WinFsp](https://winfsp.dev) (standard install, x64).
2. Install Rust (MSVC toolchain) and LLVM's `libclang`; point `LIBCLANG_PATH` at the folder holding `libclang.dll`.
3. Build and run:

```powershell
$env:LIBCLANG_PATH = "C:\path\to\libclang\folder"
cargo test --locked
cargo build --release --locked
.\target\release\netdisk.exe
```

If `CARGO_TARGET_DIR` is set, the executable is in its `release` folder instead. On WSL-backed sources, use a Windows-local target directory for compiler locks. The build was tested with x64 MSVC, Windows SDK 10.0.26100.0 and libclang 18.1.1. No installer is required for NetDisk itself.

## Details

| Topic | Behaviour |
|-------|-----------|
| libclang | Needed at build time by WinFsp's bindings (`winfsp-sys`). Not needed to run. |
| WinFsp DLL | Delay-loaded. At first mount NetDisk loads it by absolute path from the install directory in `HKLM\SOFTWARE\WOW6432Node\WinFsp` (`InstallDir`), or else from the system's Program Files (x86) `WinFsp` folder. The current directory and `PATH` are never searched. |
| Settings | `%LOCALAPPDATA%\NetDisk\profiles.json` (disks) and `hosts.json` (pinned host keys). No passwords in either file. |
| Password: save | Stored in Windows Credential Manager; read only from the saved disk when mounting. |
| Password: ask | Typed at each mount, kept only until authentication ends. |
| Private key | Only the file path is saved; a passphrase, if any, is asked like a password. |
| Host key | First connection shows the SHA256 fingerprint; the host is pinned only after you accept it. A changed key is refused. |
| Lifecycle | Each mount lives on its own thread; unmounting (or closing the app) stops it, waits for it and reports whether the release was clean, released with a write warning, or unconfirmed. |
| Connection loss | NetDisk watches each mount without blocking the window. A watcher checks the SSH transport every 2 s and the panel reads its result every 2 s, so a dropped connection shows as "Desconectado" within about 4 s. An idle drive whose SFTP channel died, or a server that silently vanishes, is found by one small request every ~10 s that waits up to 15 s; two unanswered requests in a row count as lost, so detection takes up to about 50 s (10 + 15 + 10 + 15 s) plus the panel poll. The 30 s SSH keepalive (about 2 minutes) is only a backstop. Ordinary errors such as permission denied, not found or end of file are never treated as a disconnect. |

## Limitations

- **Preview build: use copies of your data.** Within one NetDisk mount, appends and truncations to a file are applied one at a time, so concurrent appends no longer overwrite each other; writes from other computers or other mounts are not coordinated. Close files before unmounting or closing NetDisk. NetDisk waits up to 5 s for unflushed writes, then still releases the drive. It warns in red, in Spanish, if a write or flush failed (counted even when the application saw the error), a file was closed with unconfirmed writes, or the wait ran out: those writes may not have reached the server. If the release itself cannot be confirmed, the disk shows "Desmontaje sin confirmar", its letter stays reserved and it cannot be mounted or unmounted from the panel; check the drive in Windows. While closing the window, the panel ignores other actions and stays open to show any such warning (also for a mount that was still connecting); close it again to exit. Compare file hashes before deleting originals.
- **After a connection loss** the disk shows "Desconectado" and its letter stays reserved; Windows may keep showing the drive and its operations fail until you act. **Reconectar** first releases the old drive in the background (with the same outcome report as unmounting), and only after a clean release mounts again from the saved disk, asking again for the password, passphrase or host-key confirmation as for any mount. If the release ends with a write warning it stays in red and nothing is remounted until you choose "Reconocer y reconectar" (or Desmontar); an unconfirmed release keeps the letter reserved. If the new connection fails, the disk is "Sin montar" and you can press Montar again. Writes interrupted by the loss are never replayed or retried: check the files before deleting originals. Closing the window during a reconnect cancels it and nothing is mounted again.
- Windows x64 with WinFsp installed; no Linux/macOS support.
- SFTP only; a password or key is required, no agent or Windows-credential SSO.
- The UI is in Spanish. Verify the first fingerprint with your server administrator before accepting it. Use a restricted SSH account: the selected folder is not a security sandbox.
- Throughput depends on the network and server. A direct SFTP transfer is not a benchmark of the mounted drive.

## Check the Windows mount

`cargo test --locked -p netdisk-drive -- --ignored --nocapture` temporarily mounts an in-memory volume on an unused letter using a standard x64 WinFsp installation. It exercises Windows file operations and unmounting without contacting an SSH server. `cargo test --locked -p netdisk-desktop --bin netdisk -- --ignored --nocapture` runs an SSH/SFTP server on loopback with synthetic credentials and checks fingerprint confirmation, mounting, reads, writes and unmounting. Run these mount tests separately. To check a specific server, use a disposable remote folder, copy a test file in both directions and compare SHA-256 hashes.
