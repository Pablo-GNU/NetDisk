# NetDisk — Windows SSH volumes | feature/netdisk-windows
Location: odd/tasks/netdisk-windows.md | ask-on-risk | Windows MSVC: cargo test --locked, cargo build --release --locked
Forecast ~2000 authored lines. Review boundaries: profiles / SSH / filesystem / desktop / integration.

## Specs
S1. “Tengo la necesidad de tener una aplicacion que me permita motnar discos por SSH como si fuesen volumenes de windows.” Check real mount lifecycle and file operations.
S2. “es decir, que yo tenga un panel donde pueda ver los discos configurados y en cada disco un boton de montar (cambiara a desmontar cuando este montado) y otro de editar. ademas un boton global de crear donde pueda añadir discos.” “me gusta la opcion 3, edicion lateral.” Check UI against design/netdisk-ssh/03-panel.html.
S3. “quiero que esto me deje meter nombre, puerto, servidor (ip) y contraseña, la contraseña la podra almacenar o pregutnar en cada montaje. tambien me dejara seleccioar una clave privada para poder usar y guardara la clave en configuracion (la ruta del fichero).” “algo que tambien tiene que pedir es el nombre de usuario claro.” Check persistence, authentication and validation.
S4. “crees que podremos programar esto desde cero en rust?” “me gusta lo que dices de pocas dependencias y maxima eficiencia. sobre todo lo que quiero es velocidad en las copias de ficheros, muevo ficheros de 100gb facilmente.” Check 64-bit offsets, bounded transfers and integrity. Assumptions: WinFsp, SFTP, Windows credentials, Spanish UI, selectable drive letter and remote directory as designed. No promised throughput.

## Tasks
T1 S3,S4 | parent, foundation | in progress | profiles, credentials and build | pending
T2 S1,S3,S4 | worker, parallel | pending | SSH trust and SFTP | pending
T3 S1,S4 | worker, parallel | pending | WinFsp file operations | pending
T4 S2,S3 | worker, parallel | pending | desktop editor | pending
T5 S1–S4 | parent, dependent | pending | integration, checks and documentation | pending

## Log
L1 Tengo la necesidad de tener una aplicacion que me permita motnar discos por SSH como si fuesen volumenes de windows. es decir, que yo tenga un panel donde pueda ver los discos configurados y en cada disco un boton de montar (cambiara a desmontar cuando este montado) y otro de editar. ademas un boton global de crear donde pueda añadir discos. quiero que esto me deje meter nombre, puerto, servidor (ip) y contraseña, la contraseña la podra almacenar o pregutnar en cada montaje. tambien me dejara seleccioar una clave privada para poder usar y guardara la clave en configuracion (la ruta del fichero). piensa en el diseño y proponlo en gentle-desing
L2 2026-12-11 Corrections and preferences quoted in S2–S4. “bueno, entonces ya puedes desarrollarlo?” Chosen design/netdisk-ssh/03-panel.html; 01-lista.html and 02-tarjetas.html are alternatives. Each parallel behavior is independently substantial. No prior code, commits or runner. Direct SFTP benchmark on Windows: 2 GB at 70.77/109.96 MB/s up/down, not a mounted result. Use synthetic data only.
