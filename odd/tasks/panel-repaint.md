# NetDisk — panel rendering and tray dialog | feature/netdisk-panel
Location: odd/tasks/panel-repaint.md | ask-on-risk | Windows MSVC cargo test --locked, cargo build --release --locked
Forecast two local slices, ~350 lines each. Isolated synthetic profiles only.

## Specs
S1. “redibuja mal, por alguna razon deja zonas oscuras en el formulario a medida que paso el raton por encima.” Check repeated pointer movement in a real window.
S2. “la label de conexion ocupa mas de una linea, lo que tiene que hacer es mostrarla con puntos suspensivos recortandola para que no ocupe mas de lo debido.” Check long and short labels with no data mutation.
S3. “la ventana no deberia poder hacerse mas pequeña que el tamaño del formulario mas grande, ni el de edicion ni el de creacion, hay que ver cual es el mas grande, de esta manera se evita el scroll en esa zona. solo tendra scroll la lista de discos.” Compare both forms and authentication variants.
S4. “cuando se muestre el modal de desconexion no es necesario que se abra toda la aplicacion, asi si esta escondida en la bandeja del reloj no se abre todo, solo el modal es suficiente.” Check yes, no and keeping the main window hidden.

## Tasks
T1 S1–S3 | worker (context, parallel) | done | desktop layout and paint | a13e5e2 + 0e463f5
T2 S4 | worker (context, parallel) | done | standalone tray confirmation | e264be2 | 169 passed, 0 failed, 2 ignored; native review not due (medium, 463 lines, under_budget)

## Log
L1 [Image #1] te paso esta captura para que veas que redibuja mal, por alguna razon deja zonas oscuras en el formulario a medida que paso el raton por encima. ademas, la label de conexion ocupa mas de una linea, lo que tiene que hacer es mostrarla con puntos suspensivos recortandola para que no ocupe mas de lo debido.

la ventana no deberia poder hacerse mas pequeña que el tamaño del formulario mas grande, ni el de edicion ni el de creacion, hay que ver cual es el mas grande, de esta manera se evita el scroll en esa zona. solo tendra scroll la lista de discos.

cuando se muestre el modal de desconexion no es necesario que se abra toda la aplicacion, asi si esta escondida en la bandeja del reloj no se abre todo, solo el modal es suficiente.
L2 Baseline e783c05: reproduced on Windows with synthetic data. Hover changed dark panel RGB 26/24/48 to 2/2/2. Connection wrapped to three lines. Existing hidden tray releases call forward() and show the entire panel.
L3 T1 987 diff lines incl 503 layout test lines. Windows stable on hover, no right scrollbar, connection ellipsis. RED on combined notices; measured 19 variants × 2 languages. High-risk review approved after restoring full separate warnings. Final largest 678, minimum 1140 × 680. T2 independent 153 passed plus parent native No test.
L4 T2 S4 at e264be2: `cargo test --locked -p netdisk-desktop` on native Windows via PowerShell with a Windows-local target and temporary libclang 18.1.1: 169 passed, 0 failed, 2 ignored. Automated tests passed for both Yes and No with the main window hidden. Only No was observed manually on Windows (L3); Yes with the window hidden in the tray remains unverified manually.
L5 User verified S4 manually on Windows with build 17:26 (e264be2 included): hidden in tray, Unmount → only the dialog, Yes unmounted and the panel stayed hidden. “va perfecto.”
