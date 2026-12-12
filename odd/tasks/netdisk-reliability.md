# NetDisk — write integrity and reconnect | feature/netdisk-windows
Location: odd/tasks/netdisk-reliability.md | ask-on-risk | Windows MSVC: cargo test --locked, cargo build --release --locked
Two initial local slices from 11741c9 plus the requested tray extension. Estimate 400 lines each. T2 and T3 use T1 teardown.

## Specs
S1. “seguridad de las estructuras y el desmontaje” — selected option: “Escrituras y desmontaje seguros”. “Evitar que dos escrituras simultáneas se sobrescriban y avisar si quedan datos sin confirmar al desmontar.” Check concurrent append, flush failures and unmount outcomes.
S2. “recuperacion ante cortes de red” — selected option: “Recuperación ante cortes de red”. “Detectar desconexiones, mostrar el estado real de la unidad y permitir volver a conectarla sin reiniciar NetDisk.” Check disconnect, explicit reconnect and failed reconnect. Preserve host trust and password prompts; never replay writes.
S3. “la "X" de cerrar no cierra la app entera, la manda a la barra de notificaciones (donde el reloj) y alli con un clic con el boton izquierdo se abre la app, y un clic con el moton derecho mostrar "Abrir", "Desmontar todo y cerrar" (si no hay nada montado solo dira Cerrar"), "Montar" que sera la entrada de una lista y mostrara la lista de discos configurados que no esten montados y que se puedan montar, y un "Desmontar" que mostrara un lista tambien pero de los discos que esten montandos y se puedan desmontar.”
S4. “Cada vez que se desmonte un disco, bien sea por la aplicacion o por la barra, se preguntara si se quiere desmontar y si se dice que si se desmontara y si se dice que no entonces no se desmontara.” Check both origins, explicit exit and cancellation.

## Tasks
T1 S1 | worker (context) | done | protect writes and communicate unmount outcome | c561fba, fc3f7d7
T2 S2 | worker (context, dependent) | done | detect loss and reconnect | 98f73cf, 62a05d9, 5ede62e
T3 S3,S4 | workers (context, native tray + panel) | in progress | Windows notification area and unmount consent | pending

## Log
L1 vamos a retomar el trabajo. ayer me hiciste esa pregunta yu te digo que hagas slice de "seguridad de las estructuras y el desmontaje" y "recuperacion ante cortes de red".
L2 2026-12-12 Baseline 11741c9: 94 tests plus 2 opt-in mount checks. Simulate failures locally; no real user data, network disruption or publishing.
L3 T1: 981 diff lines incl tests and docs. RED append 12 vs 48, lost flush/resize and late-mount warnings; partial RED for other new types. 111 green + two live mounts and Windows close OK; after correction focused 76 green + SSH loopback and independent recheck. High_risk review approved/consumed. Volume-level append lock can delay unrelated writes.
L4 T2: 1171 diff lines. Compile RED and state regressions, peer recovery and warning fixes, 140 green + 2 opt-in mounts. Independent recheck passed. High_risk review required longer SFTP probes, RED then 36 SSH tests + local cut and remount green, approved/consumed.
L5 2026-12-12 un detalle, la "X" de cerrar no cierra la app entera, la manda a la barra de notificaciones (donde el reloj) y alli con un clic con el boton izquierdo se abre la app, y un clic con el moton derecho mostrar "Abrir", "Desmontar todo y cerrar" (si no hay nada montado solo dira Cerrar"), "Montar" que sera la entrada de una lista y mostrara la lista de discos configurados que no esten montados y que se puedan montar, y un "Desmontar" que mostrara un lista tambien pero de los discos que esten montandos y se puedan desmontar. Cada vez que se desmonte un disco, bien sea por la aplicacion o por la barra, se preguntara si se quiere desmontar y si se dice que si se desmontara y si se dice que no entonces no se desmontara.
