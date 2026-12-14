# NetDisk

Mounts SSH/SFTP folders as Windows drive letters, with a desktop panel to list, mount and edit disks. Windows 10/11 x64 only.

## Install on Windows

Download `NetDisk-Setup-1.1.0.exe` and its `.sha256` file from **GitHub Releases**. Compare the checksum with `Get-FileHash .\NetDisk-Setup-1.1.0.exe -Algorithm SHA256`. The installer is **unsigned**: SmartScreen or UAC may show an unknown publisher. If you trust the download and the checksum matches, choose **More info → Run anyway** when available and approve the administrator prompt.

Setup installs NetDisk in Program Files and adds a Start menu shortcut. Opening that shortcut or double-clicking `netdisk.exe` shows the panel.

**Before upgrading, save your work and close files on NetDisk drives.** When you let Setup close running applications, Windows Restart Manager asks the copy using the installed `netdisk.exe` to exit. If it does not respond, Setup can force it closed. Older versions such as 1.1.0 cannot perform the automatic unmount: a forced stop can interrupt writes and lose data. For those versions, use **Unmount all and exit** before upgrading for a clean release. Setup does not restart the app.

If you select **Start NetDisk with Windows (all users)**, the startup shortcut runs `netdisk.exe --background` at sign-in. Only the notification-area icon appears, with no window or taskbar button. Left-click the icon or choose **Open** to see the panel. If the icon is unavailable or stops working, NetDisk shows the panel instead.

Setup bundles the [official WinFsp 2.1 MSI](https://github.com/winfsp/winfsp/releases/tag/v2.1) (WinFsp - Windows File System Proxy, Copyright (C) Bill Zissimopoulos) and installs it only if WinFsp is missing. Uninstalling NetDisk from Windows Settings leaves WinFsp installed for other applications.

## Build from source

1. Install [WinFsp](https://winfsp.dev) (standard install, x64).
2. Install Rust (MSVC toolchain) and LLVM's `libclang`; point `LIBCLANG_PATH` at the folder holding `libclang.dll`.
3. Build and run:

```powershell
$env:LIBCLANG_PATH = "C:\path\to\libclang\folder"
cargo test --locked
cargo build --release --locked
.\target\release\netdisk.exe
```

If `CARGO_TARGET_DIR` is set, the executable is in its `release` folder instead. On WSL-backed sources, use a Windows-local target directory for compiler locks. The build was tested with x64 MSVC, Windows SDK 10.0.26100.0 and libclang 18.1.1. You can run a source build directly without a NetDisk installer. GitHub Releases ship `NetDisk-Setup-<version>.exe`.

## Publish a release

Every push and pull request builds and tests on Windows x64 (stable MSVC). Only a `v*` tag push publishes a GitHub Release, after CI passes. Set `workspace.package.version` in `Cargo.toml`, update the workspace entries in `Cargo.lock` and commit the changes first. For version 1.1.0:

```powershell
git tag v1.1.0
git push origin v1.1.0
```

The release job rejects tags that do not exactly match `v` plus the Cargo version. It builds with `cargo build --release --locked`, verifies the bundled WinFsp MSI against its pinned SHA-256, compiles the unsigned installer with Inno Setup 6 and publishes `NetDisk-Setup-1.1.0.exe` and `NetDisk-Setup-1.1.0.exe.sha256`.

## Details

| Topic | Behaviour |
|-------|-----------|
| libclang | Needed at build time by WinFsp's bindings (`winfsp-sys`). Not needed to run. |
| WinFsp DLL | Delay-loaded. At first mount NetDisk loads it by absolute path from the install directory in `HKLM\SOFTWARE\WOW6432Node\WinFsp` (`InstallDir`), or else from the system's Program Files (x86) `WinFsp` folder. The current directory and `PATH` are never searched. |
| Settings | `%LOCALAPPDATA%\NetDisk\profiles.json` (disks) and `hosts.json` (pinned host keys). No passwords in either file. |
| Theme | The header's **Light / Dark** switch (**Claro / Oscuro** in Spanish) changes the look at once; the default is dark. The choice is remembered as `light` or `dark` in `%LOCALAPPDATA%\NetDisk\theme`, separate from the disks. It is only written when you switch (if that folder is unavailable the theme still changes but is not remembered), and NetDisk never writes it when it starts. |
| Disk list | Cards are icon-driven: a drive glyph with the letter really in use, the name and a one-line identity (`user@host:port/remote/path`) that is cut with “…” at the width the card really has (measured with the real font; newlines and tabs show as spaces) while its tooltip and the stored data keep the whole text and, at the right of the card centred vertically against those two lines, **Mount**/**Unmount** and **Edit** icons side by side (**Reconnect** too after a connection loss) with tooltips in both languages. Below that row, a status line appears only for exceptions: mounting/unmounting in progress, disconnected, unconfirmed unmount, temporary letter, changes not applied; a release warning always stays in red, and acknowledging it spells out "Acknowledge and reconnect". Only the disk list scrolls; the header, notices and status line stay fixed. **Create disk** above the list and **Edit** on a card open a centred modal. **Close**, **Cancel** or Escape discards the draft. A successful save returns to the list; a validation error keeps the form open. With no disks, the panel shows one large centred create icon (Cancel returns to it). |
| Window size | The window opens at **780 × 680** logical pixels, with a minimum of **720 × 620**. The disk list uses the full content width; the modal is at most 620 wide and does not scroll. At 720 wide, iced's headless tiny-skia layout tests measured these window heights in both languages: create or edit 418 (ask), 459 (key), 481 (saved password), 512 (saved password + error). Editing a mounted disk with its preferred letter occupied needs 590 with a saved password and a validation error. With a long wrapping error it needs 544 (ask), 585 (key) or **607 (saved password, the largest)**, leaving 13 pixels to spare. |
| Licenses | The small **Licenses** (**Licencias**) icon at the right of the header opens a scrollable window with NetDisk's GPL-3.0-only notice, the WinFsp attribution and repository URL, the winfsp-rs bindings, the direct dependencies with the version in `Cargo.lock` and the license their crate declares, and the full GPLv3 text. Close or Escape dismisses it without changing notices or starting a mount. Only one modal is visible at a time: prompts take priority over licenses, then the editor. Dismissing a higher-priority modal restores the previous one, including any unsaved draft. |
| Language | English is the default. The header's **English / Español** switch changes every text of the panel at once, including the notification-area menu and tooltip, with no restart. The choice is remembered as `en` or `es` in `%LOCALAPPDATA%\NetDisk\language`, separate from the theme and the disks. It is only written when you switch (if that folder is unavailable the language still changes but is not remembered, and a notice says so); NetDisk never writes it when it starts. It is read before the disks are loaded, so startup errors use it too, and the backend (disk list, SSH and drive errors) follows the same choice. Texts already on screen when you switch, such as a previous notice, keep the language they were written in; passwords, credentials and disks are not touched. |
| Drive letters | The letter saved for a disk is its preferred one and is never changed to resolve a conflict. Free letters exclude those used by Windows, saved for any other disk (mounted or not), mapped by another disk in any state (mounted, disconnected or unconfirmed) and claimed by a mount in progress; a disk's own active mapping is not a conflict. The editor offers only free letters and checks the choice again on **Guardar**; a preferred letter that something else holds now stays saved (with an explanation) until you pick another one yourself. Mounting or reconnecting a disk whose letter is in use shows **Auto-assign** (**Autoasignar**), **Assign manually** (**Asignar manualmente**, only available letters) and **Cancel** (**Cancelar**); the X, Escape and Cancel mount nothing. The alternative lasts for that mount only: the disk, tile, tray and confirmations show the letter really used, the editor keeps showing the preferred one with no "changes not applied" ("cambios sin aplicar") for the difference, and the next fresh mount uses it again when it is free. The letter is checked again after any password, passphrase or host-key prompt and right before mounting (prompts never carry a secret to another letter). If Windows takes it between that check and the mount, a failed attempt is detected by looking at the drive map again, not by reading the error text, and asks again; nothing is retried and no Windows drive is overridden. With no free letter it says so and only offers **Cancelar**. From the tray, **Montar** still lists only directly mountable disks; a choice that became stale asks about the letter and the window comes forward. |
| Password: save | Stored in Windows Credential Manager; read only from the saved disk when mounting. |
| Password: ask | Typed at each mount, kept only until authentication ends. |
| Private key | Only the file path is saved; a passphrase, if any, is asked like a password. |
| Host key | First connection shows the SHA256 fingerprint; the host is pinned only after you accept it. A changed key is refused. |
| Lifecycle | Each mount lives on its own thread; unmounting (or quitting the app) stops it, waits for it and reports whether the release was clean, released with a write warning, or unconfirmed. |
| Windows shutdown and upgrades | When Windows confirms sign-out, shutdown or a Restart Manager close request, NetDisk releases all mounted disks and exits without asking, even with the panel hidden or started with `--background`. It waits for releases but does not stay open to show write warnings or unconfirmed unmounts. Close files first. A cancelled Windows shutdown leaves the session alone. |
| Notification area | The window's **X** always hides NetDisk in the notification area (next to the clock); mounts and the session stay as they are. An open prompt is declined like **No** (a password is discarded, a host key is not trusted, an unmount or exit confirmation is cancelled) and nothing is released. Left click on the icon reopens and focuses the window. Right click shows **Open**; **Mount** (configured disks not mounted whose letter is free: not used by Windows and not held by another NetDisk mapping; checked again when chosen, and WinFsp still decides at mount time); **Unmount** (disks currently mounted); and **Unmount all and exit**, which reads **Exit** when nothing is mounted. Only that last menu entry exits. In Spanish these read **Abrir**, **Montar**, **Desmontar**, **Desmontar todo y cerrar** and **Cerrar**, and the icon's tooltip reads "NetDisk — SFTP drives" in English and "NetDisk — unidades SFTP" in Spanish; both follow the header switch at once. The menu lists only what can run now, and a stale choice is checked again and never turns into the opposite action. When NetDisk is hidden, **Unmount** and **Unmount all and exit** show only standalone Windows confirmation dialogs. The main panel stays hidden on cancellation and clean release. Credential and host-key prompts, conflicts and errors that need attention still bring the panel forward. If the icon cannot be created or stops working, the X no longer hides: it asks to quit instead, so the app is never stranded without a way out. |
| Unmount confirmation | Every unmount you trigger (the panel's Unmount, the tray's Unmount, the release before Reconnect, and quitting) first asks "Unmount NAME (X:)?" ("¿Desmontar NAME (X:)?" in Spanish) naming the actual disk and drive. **Yes** (**Sí**) continues; **No** leaves the disk mounted and its letter reserved. In the panel, Escape also cancels. In the standalone dialog, **No** is the default and Windows supplies the localized button labels. Quitting asks about each mounted disk in turn and releases nothing until all say Yes; one No cancels the quit. Quitting is refused while a mount or prompt is open. |
| Connection loss | NetDisk watches each mount without blocking the window. Between probes the watcher checks the SSH transport every 2 s and the panel reads its result every 2 s. A probe waits the full SFTP request timeout (60 s) so a busy transfer does not get a shorter deadline. Two consecutive unanswered probes count as lost; a silent server can take about 140 s (10 + 60 + 10 + 60 s) plus the panel poll. SSH keepalive can detect a dropped connection sooner. Ordinary errors such as permission denied, not found or end of file are never treated as a disconnect. |

## Panel and tray labels

| English | Spanish |
|---------|---------|
| My disks · Create disk · Edit · Mount · Unmount · Reconnect · Acknowledge and reconnect (the first five and Reconnect are icon tooltips) | Mis discos · Crear disco · Editar · Montar · Desmontar · Reconectar · Reconocer y reconectar |
| Language · Theme · Light · Dark · Licenses | Idioma · Tema · Claro · Oscuro · Licencias |
| Not mounted · Mounted on X: · Disconnected · Unmount not confirmed | Sin montar · Montado en X: · Desconectado · Desmontaje sin confirmar |
| Name · Drive · Server (IP) · Port · SSH user · Remote folder · Authentication | Nombre · Unidad · Servidor (IP) · Puerto · Usuario SSH · Carpeta remota · Autenticación |
| Save password in Windows · Private key path · Browse… · Save changes · Cancel · Close | Guardar contraseña en Windows · Ruta de la clave privada · Examinar… · Guardar cambios · Cancelar · Cerrar |
| Auto-assign · Assign manually · Mount on this letter · Trust and mount · Yes · No | Autoasignar · Asignar manualmente · Montar en esta letra · Confiar y montar · Sí · No |
| Tray: Open · Mount · Unmount · Unmount all and exit · Exit | Bandeja: Abrir · Montar · Desmontar · Desmontar todo y cerrar · Cerrar |
| Tray tooltip: NetDisk — SFTP drives | Tooltip de la bandeja: NetDisk — unidades SFTP |

## Limitations

- **Preview build: use copies of your data.** Within one NetDisk mount, appends and truncations to a file are applied one at a time, so concurrent appends no longer overwrite each other; writes from other computers or other mounts are not coordinated. Close files before unmounting or closing NetDisk. NetDisk waits up to 5 s for unflushed writes, then still releases the drive. It warns in red, in the chosen language, if a write or flush failed (counted even when the application saw the error), a file was closed with unconfirmed writes, or the wait ran out: those writes may not have reached the server. If the release itself cannot be confirmed, the disk shows "Unmount not confirmed" ("Desmontaje sin confirmar"), its letter stays reserved and it cannot be mounted or unmounted from the panel; check the drive in Windows. When you choose to quit, the panel ignores other actions and stays open to show any such warning; quit again to exit. Compare file hashes before deleting originals.
- **After a connection loss** the disk shows "Disconnected" ("Desconectado") and its letter stays reserved; Windows may keep showing the drive and its operations fail until you act. **Reconnect** (**Reconectar**) first releases the old drive in the background (with the same outcome report as unmounting), and only after a clean release mounts again from the saved disk, asking again for the password, passphrase or host-key confirmation as for any mount. If the release ends with a write warning it stays in red and nothing is remounted until you choose "Acknowledge and reconnect" ("Reconocer y reconectar") or Unmount; an unconfirmed release keeps the letter reserved. If the new connection fails, the disk is "Not mounted" ("Sin montar") and you can press Mount again. Writes interrupted by the loss are never replayed or retried: check the files before deleting originals. Quitting is refused while a reconnect is in progress.
- Windows x64 with WinFsp installed; no Linux/macOS support.
- SFTP only; a password or key is required, no agent or Windows-credential SSO.
- The UI is in English by default, with Spanish as the second language. Verify the first fingerprint with your server administrator before accepting it. Use a restricted SSH account: the selected folder is not a security sandbox.
- Throughput depends on the network and server. A direct SFTP transfer is not a benchmark of the mounted drive.

## License

NetDisk's original source is licensed under **GPL-3.0-only** (GNU General Public License version 3 only, not "or later"). See [LICENSE](LICENSE). No WinFsp-specific exception is granted.

NetDisk uses WinFsp - Windows File System Proxy, Copyright (C) Bill Zissimopoulos, https://github.com/winfsp/winfsp, through the [winfsp-rs](https://github.com/SnowflakePowered/winfsp-rs) bindings, which are licensed GPLv3.

## Check the Windows mount

`cargo test --locked -p netdisk-drive -- --ignored --nocapture` temporarily mounts an in-memory volume on an unused letter using a standard x64 WinFsp installation. It exercises Windows file operations and unmounting without contacting an SSH server. `cargo test --locked -p netdisk-desktop --bin netdisk -- --ignored --nocapture` runs an SSH/SFTP server on loopback with synthetic credentials and checks fingerprint confirmation, mounting, reads, writes and unmounting. Run these mount tests separately. To check a specific server, use a disposable remote folder, copy a test file in both directions and compare SHA-256 hashes.
