# NetDisk — bilingual Windows panel | feature/netdisk-panel
Location: odd/tasks/netdisk-panel.md | ask-on-risk | Windows MSVC cargo test --locked, cargo build --release --locked
Forecast 1400 authored lines across restore, language and panel slices; no publishing.

## Specs
S1. “con un clic con el boton izquierdo se abre la app” — restore visible content, not a blank window.
S2. “y la aplicacion que este en ingles por defecto y como segundo idioma el español.” Check both locales and restart, including tray and prompts.
S3. “no se ven bien los iconos de los discos, etc. con respecto a la licencia del software del que dependemos, deberia estar en un modal que aparezca si se hace click en un icono pequeño que sea como un "Licencias" justo donde pone "Este Equipo" y quitamos eso de "Este Equipo".”
S4. “Cuando la app es virgen que no tiene nada configurado, sale el boton de "Crear disco" de siempre y uno donde la lista de discos. no tiene mucho sentido, yo en ese caso quitaria los dos botones y pondria uno centrado con el "crear disco", asi evitamos una UI fea y redundada. Por cierto, la lista de discos debe tener scroll para que sea mas bonita si crece la lista por haber muchos discos.”
S5. “y en cuanto a las cards de los discos, quita la fila de "Sin montar" y "Pedir contraseña" dejando solo la del nombre y la ruta. los botones de "montar y editar" que esten uno al lado del otro en la misma fila y centrados en la card, ademas, en lugar del texto que sean iconos. lo mismo con el de crear disco, que tambien sea icono, es mejor iconos que textos.” Placement clarified: “creo que estas poniendo los dos botones de conectar y editar debajo de las etiquetas de nombre y conexion y van en onde estaban antes:

ICONO | Nombre          | Botones
        conexion

pero bien alineados claro.”

## Tasks
T1 S1 | worker (context) | done | restore and redraw | 613d6fc; 86 lines, medium under_budget. Windows 196/196 on each of three restores, 117 panel tests passed.
T2 S2 | workers (context, parallel) | done | localize application and backend notices | c79c743 + ecb3639, e2715fd
T3 S3–S5 | workers (context, vector drawing + view) | done | icon actions, licenses, empty and scrolling views | 72176e1, 857c26c, e54fb76, e325f23. High-risk icon and view slices approved; L5 layout update medium under_budget. 231 passed (suite ~7 s), opt-in mounts passed separately before layout-only changes. Windows dark and light screenshots verified. Iced wheel probe moved list 300 px and editor 0; native drag inconclusive. Executable verified in target/release. Chosen design/netdisk-ssh/03-panel.html updated.

## Log
L1 en la aplicacion real, si te fijas, se parece al diseño que has planteado en design pero faltan cosas, no se ven bien los iconos de los discos, etc. con respecto a la licencia del software del que dependemos, deberia estar en un modal que aparezca si se hace click en un icono pequeño que sea como un "Licencias" justo donde pone "Este Equipo" y quitamos eso de "Este Equipo". Cuando la app es virgen que no tiene nada configurado, sale el boton de "Crear disco" de siempre y uno donde la lista de discos. no tiene mucho sentido, yo en ese caso quitaria los dos botones y pondria uno centrado con el "crear disco", asi evitamos una UI fea y redundada. Por cierto, la lista de discos debe tener scroll para que sea mas bonita si crece la lista por haber muchos discos. y en cuanto a las cards de los discos, quita la fila de "Sin montar" y "Pedir contraseña" dejando solo la del nombre y la ruta. los botones de "montar y editar" que esten uno al lado del otro en la misma fila y centrados en la card, ademas, en lugar del texto que sean iconos. lo mismo con el de crear disco, que tambien sea icono, es mejor iconos que textos. y la aplicacion que este en ingles por defecto y como segundo idioma el español.
L2 2026-12-12 Follow-up to odd/tasks/netdisk-reliability.md. Windows synthetic dark panel RED: 196 sampled dark pixels before X, 0 on restore. Resizing restored content; WM_PAINT alone did not. Use isolated synthetic data only.
L3 T2: 217 tests + two opt-in mounts passed. WinFsp cached localization recheck passed (compile-only RED). Launch validated both languages via panel and tray. Original 2338-line review exceeded budget; split on feature/netdisk-panel (735 + 1605 lines), authorization to recover scope for profile.rs, both high_risk reviews approved. e2715fd tree matches verified 69b6d7a exactly.
L4 T3 Win32 visual RED: canvas clipping. Switched to RGBA images, verified dark/light and empty views with Windows. Modal layer regression RED then GREEN. 231 tests + opt-in checks. Both high_risk reviews approved. Previous bottom-row interpretation superseded by L5.
L5 2026-12-12 creo que estas poniendo los dos botones de conectar y editar debajo de las etiquetas de nombre y conexion y van en onde estaban antes:

ICONO | Nombre          | Botones
        conexion

pero bien alineados claro.
