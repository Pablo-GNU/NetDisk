# NetDisk — exit cleanly when the installer or Windows asks | fix/installer-close
Location: odd/tasks/installer-close.md | ask-on-risk | Risk: items 1/5 (mount release, installer) | Windows MSVC (cargo.exe from WSL, see editor-modal.md L2)
One unit: app shutdown on Restart Manager / session end, plus installer fallback. Isolated synthetic state only; no publishing.

## Specs
S1. “el instalador ha sido capaz de parar la aplicacion en ejecucion para continuar instlando pero no el servicio, he tenido que cerrar yo el proceso a mano para que el instalador pueda continuar.” Diagnosis (unconfirmed): Inno Setup CloseApplications=yes uses Restart Manager; NetDisk's close request only hides the window to the tray, so netdisk.exe keeps running. Required: when the installer (Restart Manager, ENDSESSION_CLOSEAPP) or a Windows session end asks NetDisk to close, the netdisk.exe process exits on its own, including when started hidden with --background and when the window is hidden in the tray, so the installer continues without manual intervention.
S2. User decision: “Desmontar y salir solo” — if disks are mounted, NetDisk releases every mounted disk without asking and exits. A user's X still hides to the tray and an explicit Quit still asks, unchanged.
S3. Upgrades from an already installed version that lacks S1 (1.1.0) must also not require closing the process by hand: the installer needs a fallback for a netdisk.exe that does not exit when asked.

## Tasks
T1 S1–S3 | worker | done | session-end/Restart Manager shutdown, installer fallback, tests, README | (this commit); RED: RM probe on old exe returned 351 after ~31 s, no exit; GREEN: 259 passed, RM probe exits visible/hidden/--background in <50 ms; real mounted-disk shutdown not observed; installer not compiled

## Log
L1 el instalador ha sido capaz de parar la aplicacion en ejecucion para continuar instlando pero no el servicio, he tenido que cerrar yo el proceso a mano para que el instalador pueda continuar.
L2 Question: with disks mounted, what to do when asked to close? Answer: “Desmontar y salir solo” (release mounted disks without asking and exit).
L3 Version for this fix: “mas bien la 1.1.1” (release as 1.1.1, not 1.2.0; publishing still to be confirmed).
L4 Hardening after review review-49e8ca59f5380d26 (approved, 8 advisories) and independent verify (S1 met, S2/S3 met in code; old exe RM 351 after 30 s, new exits ~30 ms): atomic ending flag (R4-002), sent-message pumping while waiting on WM_ENDSESSION (R3-003), in-flight mount and cross-thread message regressions (R3-004), RED then GREEN, 261 passed, RM probe exits visible/hidden/--background ~30 ms. R4-003 (log of shutdown warnings) deferred: file I/O would add blocking to the shutdown deadline. Real mounted WinFsp shutdown and ISCC compile still unobserved.
L5 Version 1.1.1 + duplicate session-end regression (passed immediately, characterization). Parent run: cargo test --locked 262 passed, 0 failed; release build OK. Reviews: 0f8ee33 review-49e8ca59f5380d26 approved; bef7156 review-9e1f48c6441eaf62 approved; independent verifies passed both. User: “no necesitas pedirme confirmacion, ya puedes ejecutar dicha tarea” (push main + fix/installer-close, tag v1.1.1).
