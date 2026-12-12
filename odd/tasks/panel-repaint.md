# NetDisk — panel rendering and tray dialog | feature/netdisk-panel
Location: odd/tasks/panel-repaint.md | ask-on-risk | Windows MSVC cargo test --locked, cargo build --release --locked
Forecast two local slices, ~350 lines each. Isolated synthetic profiles only.

## Specs
S1. “redibuja mal, por alguna razon deja zonas oscuras en el formulario a medida que paso el raton por encima.” Check repeated pointer movement in a real window.
S2. “la label de conexion ocupa mas de una linea, lo que tiene que hacer es mostrarla con puntos suspensivos recortandola para que no ocupe mas de lo debido.” Check long and short labels with no data mutation.
S3. “la ventana no deberia poder hacerse mas pequeña que el tamaño del formulario mas grande, ni el de edicion ni el de creacion, hay que ver cual es el mas grande, de esta manera se evita el scroll en esa zona. solo tendra scroll la lista de discos.” Compare both forms and authentication variants.
S4. “cuando se muestre el modal de desconexion no es necesario que se abra toda la aplicacion, asi si esta escondida en la bandeja del reloj no se abre todo, solo el modal es suficiente.” Check yes, no and keeping the main window hidden.

## Tasks
T1 S1–S3 | worker (context, parallel) | in progress | desktop layout and paint | pending
T2 S4 | worker (context, parallel) | pending | standalone tray confirmation | pending

## Log
L1 [Image #1] te paso esta captura para que veas que redibuja mal, por alguna razon deja zonas oscuras en el formulario a medida que paso el raton por encima. ademas, la label de conexion ocupa mas de una linea, lo que tiene que hacer es mostrarla con puntos suspensivos recortandola para que no ocupe mas de lo debido.

la ventana no deberia poder hacerse mas pequeña que el tamaño del formulario mas grande, ni el de edicion ni el de creacion, hay que ver cual es el mas grande, de esta manera se evita el scroll en esa zona. solo tendra scroll la lista de discos.

cuando se muestre el modal de desconexion no es necesario que se abra toda la aplicacion, asi si esta escondida en la bandeja del reloj no se abre todo, solo el modal es suficiente.
L2 Baseline e783c05: reproduced on Windows with synthetic data. Hover changed dark panel RGB 26/24/48 to 2/2/2. Connection wrapped to three lines. Existing hidden tray releases call forward() and show the entire panel.
