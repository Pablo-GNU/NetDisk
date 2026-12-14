# NetDisk — editor modal, narrow window and hidden startup | feature/editor-modal
Location: odd/tasks/editor-modal.md | ask-on-risk | Windows MSVC (cargo.exe from WSL): cargo test --locked, cargo build --release --locked
Two sequential units (both touch app.rs and README). Isolated synthetic profiles only; no publishing.

## Specs
S1. “Quiero eliminar el panel derecho de creacion y modificacion, quiero que se convierta en una modal que se abra y asi hacemos la aplicacion mas estrecha mostrando solo la lista de unidades configuradas.” The create/edit form opens as a modal layer over the disk list (Create and Edit open it; Cancel/close and a successful submit close it); the side editor column and its placeholder hint disappear; the window's default and minimum sizes shrink to fit the disk list, and the largest form (both languages, every auth variant, mounted/occupied-letter notices, long wrapping error) still fits inside the modal at the minimum window size (scroll inside the modal only if unavoidable, documented). Prompts and the licenses modal keep working over/after it. README "Window size" and design notes updated.
S2. “Quiero que el iniciar la aplicación con windows haga que aparezca en la barra de tareas donde el reloj pero no abierta en primer plano, es decir, que inicie oculta.” When launched by the Windows startup shortcut the app starts hidden: only the notification-area (tray) icon appears, no window and no taskbar button. Opening it from the tray shows the full panel content (no blank window; see panel-repaint.md). A normal launch (Start menu, double-click) still opens the window. If the tray is unavailable, the window is shown so the app is never stranded. Error notices that today bring a hidden window back still do. Installer startup shortcut passes the startup argument; README documents it.

## Tasks
T1 S1 | worker | done | editor as modal, narrow window, layout tests, README | (this commit); window 780×680, min 720×620; largest form 607 px fits with 13 spare; desktop 170 passed, full 250 passed, fmt + release build OK; no live visual check
T2 S2 | worker | done | start hidden from Windows startup, installer arg, tests, README | (this commit); desktop 176 passed, full 256 passed, fmt + release OK; Windows probe: no visible window with --background, tray click restored painted 780×680 panel; installer not compiled locally

## Log
L1 Necesito modificar algo.

1 - Quiero eliminar el panel derecho de creacion y modificacion, quiero que se convierta en una modal que se abra y asi hacemos la aplicacion mas estrecha mostrando solo la lista de unidades configuradas.

2 - Quiero que el iniciar la aplicación con windows haga que aparezca en la barra de tareas donde el reloj pero no abierta en primer plano, es decir, que inicie oculta.
L2 T1: Windows builds from WSL use CARGO_TARGET_DIR=%LOCALAPPDATA%\netdisk-target and a temporary libclang 18.1.1 in %TEMP%\netdisk-llvm-4b4bac21-… via WSLENV. RED 5 expected failures, GREEN 170 desktop; parent spot check 161+9 passed. Header "Language"/"Theme" captions dropped to fit the narrow window. Startup no longer opens the first disk's editor; a successful save closes the modal.
L3 T2: RED 3 hidden-state failures + parser failure, GREEN. Tray now starts before the iced application so initial visibility follows tray_ready. Real sign-in startup and manual tray clicks not observed. Risk: item 5 (installer startup shortcut arguments).
L4 T2 closure: native review review-c242fa57547f4fd7 (resilience, reliability) approved and acknowledged; advisory R3-001: tests do not assert the show/focus task for a never-shown window (covered only by the Windows probe). Independent verify: all S2 clauses met, 256 passed; installer not compiled (no ISCC); release exe 08:14 already contains --background (built from the committed tree). Advisories: Explorer tray not ready at sign-in shows the window for that session; Tray::start may delay first window up to 10 s (pre-existing). Already installed 1.0.0 startup shortcuts gain --background only after reinstalling a new version.
