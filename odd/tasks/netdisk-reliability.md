# NetDisk — write integrity and reconnect | feature/netdisk-windows
Location: odd/tasks/netdisk-reliability.md | ask-on-risk | Windows MSVC: cargo test --locked, cargo build --release --locked
Two local slices from 11741c9. Estimate 400 lines each. T2 uses the T1 teardown result.

## Specs
S1. “seguridad de las estructuras y el desmontaje” — selected option: “Escrituras y desmontaje seguros”. “Evitar que dos escrituras simultáneas se sobrescriban y avisar si quedan datos sin confirmar al desmontar.” Check concurrent append, flush failures and unmount outcomes.
S2. “recuperacion ante cortes de red” — selected option: “Recuperación ante cortes de red”. “Detectar desconexiones, mostrar el estado real de la unidad y permitir volver a conectarla sin reiniciar NetDisk.” Check disconnect, explicit reconnect and failed reconnect. Preserve host trust and password prompts; never replay writes.

## Tasks
T1 S1 | worker (context) | in progress | protect writes and communicate unmount outcome | pending
T2 S2 | worker (context, dependent) | pending | detect loss and reconnect | pending

## Log
L1 vamos a retomar el trabajo. ayer me hiciste esa pregunta yu te digo que hagas slice de "seguridad de las estructuras y el desmontaje" y "recuperacion ante cortes de red".
L2 2026-12-12 Baseline 11741c9: 94 tests plus 2 opt-in mount checks. Simulate failures locally; no real user data, network disruption or publishing.
