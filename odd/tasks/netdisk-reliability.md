# NetDisk — write integrity and reconnect | feature/netdisk-windows
Location: odd/tasks/netdisk-reliability.md | ask-on-risk | Windows MSVC: cargo test --locked, cargo build --release --locked
Two local slices from 11741c9. Estimate 400 lines each. T2 uses the T1 teardown result.

## Specs
S1. “seguridad de las estructuras y el desmontaje” — selected option: “Escrituras y desmontaje seguros”. “Evitar que dos escrituras simultáneas se sobrescriban y avisar si quedan datos sin confirmar al desmontar.” Check concurrent append, flush failures and unmount outcomes.
S2. “recuperacion ante cortes de red” — selected option: “Recuperación ante cortes de red”. “Detectar desconexiones, mostrar el estado real de la unidad y permitir volver a conectarla sin reiniciar NetDisk.” Check disconnect, explicit reconnect and failed reconnect. Preserve host trust and password prompts; never replay writes.

## Tasks
T1 S1 | worker (context) | done | protect writes and communicate unmount outcome | c561fba, fc3f7d7
T2 S2 | worker (context, dependent) | in progress | detect loss and reconnect | pending

## Log
L1 vamos a retomar el trabajo. ayer me hiciste esa pregunta yu te digo que hagas slice de "seguridad de las estructuras y el desmontaje" y "recuperacion ante cortes de red".
L2 2026-12-12 Baseline 11741c9: 94 tests plus 2 opt-in mount checks. Simulate failures locally; no real user data, network disruption or publishing.
L3 T1: 981 diff lines incl tests and docs. RED append 12 vs 48, lost flush/resize and late-mount warnings; partial RED for other new types. 111 green + two live mounts and Windows close OK; after correction focused 76 green + SSH loopback and independent recheck. High_risk review approved/consumed. Volume-level append lock can delay unrelated writes.
