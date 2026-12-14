//! Windows notification-area icon with a native context menu.
//!
//! The icon lives on its own thread with a hidden top-level window (a message-only window
//! would not receive the `TaskbarCreated` broadcast sent when Explorer restarts). It holds no
//! application logic: it shows the latest [`Snapshot`] published by the panel and forwards
//! validated [`Action`]s through a channel. Menu command ids are positions in the snapshot
//! that was shown, never data taken from a message, so a forged message cannot name an
//! arbitrary drive.

#[path = "icon.rs"]
mod icon;

use crate::app::Session;
use iced::{Task, window};
use std::cell::{Cell, RefCell};
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, mpsc};
use std::thread::JoinHandle;
use std::time::Duration;

use iced::futures::channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded};
use netdisk::locale::Language;
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Shell::{
    DefSubclassProc, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY,
    NOTIFYICONDATAW, RemoveWindowSubclass, SetWindowSubclass, Shell_NotifyIconW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreateIcon, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyIcon,
    DestroyMenu, DestroyWindow, DispatchMessageW, EndMenu, GetCursorPos, GetMessageW, MF_DISABLED,
    MF_GRAYED, MF_POPUP, MF_SEPARATOR, MF_STRING, MSG, PostMessageW, PostQuitMessage,
    RegisterClassW, RegisterWindowMessageW, SetForegroundWindow, TPM_RETURNCMD, TPM_RIGHTBUTTON,
    TrackPopupMenu, TranslateMessage, UnregisterClassW, WM_APP, WM_CLOSE, WM_DESTROY,
    WM_ENDSESSION, WM_LBUTTONUP, WM_NCDESTROY, WM_NULL, WM_QUERYENDSESSION, WM_RBUTTONUP,
    WNDCLASSW,
};

/// Window class of the hidden tray window.
pub(crate) const WINDOW_CLASS: &str = "NetDiskTrayWindow";
/// Notification-area callback message (`WM_APP + 1`); `lParam` carries the mouse message.
pub(crate) const CALLBACK_MESSAGE: u32 = WM_APP + 1;
/// Posted by `publish` when the language changed: the icon's tooltip is rewritten.
const REFRESH_TIP: u32 = WM_APP + 2;

const ID_OPEN: u32 = 1;
const ID_QUIT: u32 = 2;
const MOUNT_BASE: u32 = 0x1000;
const UNMOUNT_BASE: u32 = 0x2000;
const MAX_ENTRIES: usize = 256;
const MAX_LABEL: usize = 64;
const START_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Action {
    Open,
    Quit,
    Mount(usize),
    Unmount(usize),
    Failed(String),
}

#[derive(Default, Clone, Debug, PartialEq, Eq)]
pub(crate) struct Snapshot {
    pub mount: Vec<(usize, String)>,
    pub unmount: Vec<(usize, String)>,
    pub has_mounts: bool,
    pub can_quit: bool,
    /// Language of the menu and the tooltip; the tray thread reads it, never a global.
    pub language: Language,
}

pub(crate) struct Tray {
    snapshot: Arc<Mutex<Snapshot>>,
    hwnd: isize,
    stopping: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Tray {
    /// Creates the icon. Fails (with text in `lang`) if the window or icon cannot be created.
    pub(crate) fn start(
        lang: Language,
        session: Session,
    ) -> Result<(Self, UnboundedReceiver<Action>), String> {
        let (tx, rx) = unbounded();
        let snapshot = Arc::new(Mutex::new(Snapshot {
            language: lang,
            ..Snapshot::default()
        }));
        let stopping = Arc::new(AtomicBool::new(false));
        let ctx = Ctx {
            session,
            tx,
            snapshot: snapshot.clone(),
            stopping: stopping.clone(),
            taskbar_msg: 0,
            icon: 0,
        };
        let (ready_tx, ready_rx) = mpsc::channel();
        let thread = std::thread::Builder::new()
            .name("netdisk-tray".into())
            .spawn(move || run(ctx, ready_tx))
            .map_err(|e| {
                crate::language::say!(
                    lang,
                    "Could not start the notification area icon: {e}",
                    "No se pudo iniciar el icono de la bandeja: {e}"
                )
            })?;
        match ready_rx.recv_timeout(START_TIMEOUT) {
            Ok(Ok(hwnd)) => Ok((
                Self {
                    snapshot,
                    hwnd,
                    stopping,
                    thread: Some(thread),
                },
                rx,
            )),
            Ok(Err(e)) => {
                let _ = thread.join();
                Err(e)
            }
            Err(_) => Err(lang
                .pick(
                    "The notification area icon did not respond at startup.",
                    "El icono de la bandeja no respondió al iniciarse.",
                )
                .to_string()),
        }
    }

    /// Replaces the data the next context menu is built from.
    pub(crate) fn publish(&self, snapshot: Snapshot) {
        let relabel = {
            let mut shown = lock(&self.snapshot);
            let changed = shown.language != snapshot.language;
            *shown = snapshot;
            changed
        };
        if relabel {
            // SAFETY: posting to a window handle is valid even if the window is already gone.
            unsafe { PostMessageW(self.hwnd as HWND, REFRESH_TIP, 0, 0) };
        }
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        self.stopping.store(true, Ordering::SeqCst);
        // SAFETY: posting to a window handle is valid even if the window is already gone.
        unsafe { PostMessageW(self.hwnd as HWND, WM_CLOSE, 0, 0) };
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn lock(m: &Mutex<Snapshot>) -> MutexGuard<'_, Snapshot> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

// ---------------------------------------------------------------- pure menu model

#[derive(Debug, PartialEq, Eq)]
enum Entry {
    Item {
        id: u32,
        text: String,
        enabled: bool,
    },
    Submenu {
        text: String,
        items: Vec<(u32, String)>,
    },
    Separator,
}

/// Tooltip of the notification-area icon.
fn tooltip(lang: Language) -> &'static str {
    lang.pick("NetDisk — SFTP drives", "NetDisk — unidades SFTP")
}

/// Strips control characters, bounds the length and doubles `&` so it is not a mnemonic.
fn label(raw: &str, lang: Language) -> String {
    let clean: String = raw
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(MAX_LABEL)
        .collect();
    let clean = clean.trim();
    if clean.is_empty() {
        return lang.pick("(unnamed)", "(sin nombre)").to_string();
    }
    clean.replace('&', "&&")
}

fn list(text: &str, base: u32, entries: &[(usize, String)], lang: Language) -> Entry {
    if entries.is_empty() {
        return Entry::Item {
            id: 0,
            text: text.to_string(),
            enabled: false,
        };
    }
    let items = entries
        .iter()
        .take(MAX_ENTRIES)
        .enumerate()
        .map(|(pos, (_, name))| (base + pos as u32, label(name, lang)))
        .collect();
    Entry::Submenu {
        text: text.to_string(),
        items,
    }
}

fn build_menu(s: &Snapshot) -> Vec<Entry> {
    let lang = s.language;
    let quit = if s.has_mounts {
        lang.pick("Unmount all and exit", "Desmontar todo y cerrar")
    } else {
        lang.pick("Exit", "Cerrar")
    };
    vec![
        Entry::Item {
            id: ID_OPEN,
            text: lang.pick("Open", "Abrir").into(),
            enabled: true,
        },
        list(lang.pick("Mount", "Montar"), MOUNT_BASE, &s.mount, lang),
        list(
            lang.pick("Unmount", "Desmontar"),
            UNMOUNT_BASE,
            &s.unmount,
            lang,
        ),
        Entry::Separator,
        Entry::Item {
            id: ID_QUIT,
            text: quit.into(),
            enabled: s.can_quit,
        },
    ]
}

/// Maps a chosen command id back to an action, only if it is valid for the snapshot shown.
fn resolve(s: &Snapshot, id: u32) -> Option<Action> {
    let pick = |base: u32, entries: &[(usize, String)]| {
        let pos = id.checked_sub(base)? as usize;
        if pos >= MAX_ENTRIES {
            return None;
        }
        entries.get(pos).map(|(index, _)| *index)
    };
    match id {
        ID_OPEN => Some(Action::Open),
        ID_QUIT if s.can_quit => Some(Action::Quit),
        MOUNT_BASE..UNMOUNT_BASE => pick(MOUNT_BASE, &s.mount).map(Action::Mount),
        UNMOUNT_BASE.. => pick(UNMOUNT_BASE, &s.unmount).map(Action::Unmount),
        _ => None,
    }
}

const TRAY_ICON_SIZE: u32 = 32;

/// Icon planes for `CreateIcon` (1bpp AND mask with 1 = transparent, BGRA XOR), from the
/// shared brand renderer.
fn icon_planes(size: u32) -> (Vec<u8>, Vec<u8>) {
    let rgba = icon::rgba(size);
    let stride = (size as usize).div_ceil(16) * 2;
    let mut and = vec![0u8; stride * size as usize];
    let mut xor = vec![0u8; rgba.len()];
    for (i, p) in rgba.chunks_exact(4).enumerate() {
        let (x, y) = (i % size as usize, i / size as usize);
        if p[3] < 128 {
            and[y * stride + x / 8] |= 0x80 >> (x % 8);
        } else {
            xor[i * 4..][..4].copy_from_slice(&[p[2], p[1], p[0], p[3]]);
        }
    }
    (and, xor)
}

/// The brand icon for the application window.
pub(crate) fn window_icon() -> Option<iced::window::Icon> {
    iced::window::icon::from_rgba(icon::rgba(64), 64, 64).ok()
}

// ---------------------------------------------------------------- window thread

#[derive(Clone)]
struct Ctx {
    session: Session,
    tx: UnboundedSender<Action>,
    snapshot: Arc<Mutex<Snapshot>>,
    stopping: Arc<AtomicBool>,
    taskbar_msg: u32,
    icon: isize,
}

thread_local! {
    static CTX: RefCell<Option<Ctx>> = const { RefCell::new(None) };
    static MENU_OPEN: Cell<bool> = const { Cell::new(false) };
    static PANEL_SESSION: RefCell<Option<Session>> = const { RefCell::new(None) };
}

/// winit doesn't expose session messages. When the panel is hidden its zero-sized
/// event target can be the only WS_VISIBLE top-level window Restart Manager sees.
/// Watch both on their owner thread, independently of the notification icon.
pub(crate) fn watch_panel(session: Session) -> Task<()> {
    window::get_oldest().and_then(move |id| {
        let session = session.clone();
        window::run_with_handle(id, move |handle| {
            if let window::raw_window_handle::RawWindowHandle::Win32(win) = handle.as_raw() {
                use windows_sys::Win32::UI::WindowsAndMessaging::{
                    EnumThreadWindows, GetWindowThreadProcessId,
                };
                PANEL_SESSION.with(|s| s.replace(Some(session)));
                // SAFETY: iced supplies the live HWND on its owner thread. Enumeration is
                // synchronous and limited to that thread; no borrowed pointers escape.
                unsafe {
                    let hwnd = win.hwnd.get() as HWND;
                    let thread = GetWindowThreadProcessId(hwnd, null_mut());
                    EnumThreadWindows(thread, Some(watch_window), hwnd as LPARAM);
                }
            }
        })
    })
}

unsafe extern "system" fn watch_window(hwnd: HWND, panel: LPARAM) -> i32 {
    use windows_sys::Win32::UI::WindowsAndMessaging::GetClassNameW;
    let mut name = [0; 64];
    // SAFETY: live windows on this thread; GetClassNameW writes at most name.len() units.
    unsafe {
        let len = GetClassNameW(hwnd, name.as_mut_ptr(), name.len() as i32);
        if hwnd as LPARAM == panel
            || name[..len as usize]
                .iter()
                .copied()
                .eq("Winit Thread Event Target".encode_utf16())
        {
            SetWindowSubclass(hwnd, Some(panel_proc), 1, panel as usize);
        }
    }
    1
}

unsafe extern "system" fn panel_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    id: usize,
    panel: usize,
) -> LRESULT {
    if matches!(msg, WM_QUERYENDSESSION | WM_ENDSESSION | WM_CLOSE) {
        let result = std::panic::catch_unwind(|| {
            let session = PANEL_SESSION.with(|s| s.borrow().clone())?;
            // RM can follow up with WM_CLOSE. Do not let DefWindowProc destroy the
            // event target before it has delivered iced::exit().
            if msg == WM_CLOSE && hwnd as usize != panel && session.ending() {
                return Some(0);
            }
            session_message(&session, msg, wparam, lparam)
        });
        if let Ok(Some(value)) = result {
            return value;
        }
    } else if msg == WM_NCDESTROY {
        // SAFETY: this is the subclass and window being destroyed on this thread.
        unsafe { RemoveWindowSubclass(hwnd, Some(panel_proc), id) };
        if hwnd as usize == panel {
            PANEL_SESSION.with(|s| s.take());
        }
    }
    // SAFETY: forward all other messages (especially WM_CLOSE) unchanged to winit.
    unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) }
}

/// WM_ENDSESSION cannot return early, but a release can synchronously message this
/// thread (e.g. a drive-change broadcast). Service sent messages only: leave posted
/// input, timers and iced events for the owning loop, not a nested application loop.
pub(crate) fn wait_for_shutdown(worker: JoinHandle<()>) {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Foundation::WAIT_OBJECT_0;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        MWMO_INPUTAVAILABLE, MsgWaitForMultipleObjectsEx, PM_NOREMOVE, PM_QS_SENDMESSAGE,
        PeekMessageW, QS_SENDMESSAGE,
    };

    let handle = worker.as_raw_handle();
    // SAFETY: the owned JoinHandle keeps the sole wait handle valid. PeekMessageW
    // dispatches nonqueued sends itself, without removing anything from the queue.
    unsafe {
        let mut msg: MSG = std::mem::zeroed();
        while MsgWaitForMultipleObjectsEx(1, &handle, u32::MAX, QS_SENDMESSAGE, MWMO_INPUTAVAILABLE)
            == WAIT_OBJECT_0 + 1
        {
            PeekMessageW(&mut msg, null_mut(), 0, 0, PM_NOREMOVE | PM_QS_SENDMESSAGE);
        }
    }
    // Even a failed OS wait must not acknowledge shutdown before release completes.
    let _ = worker.join();
}

fn session_message(session: &Session, msg: u32, wparam: WPARAM, _flags: LPARAM) -> Option<LRESULT> {
    match msg {
        WM_QUERYENDSESSION => Some(1), // agree, but another app can still veto
        WM_ENDSESSION => {
            // Same policy for ENDSESSION_CLOSEAPP, logoff and shutdown. FALSE cancels.
            if wparam != 0 {
                session.end();
            }
            Some(0)
        }
        _ => None,
    }
}

fn ctx() -> Option<Ctx> {
    CTX.with(|c| c.borrow().clone())
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

fn icon_data(hwnd: HWND, icon: isize, lang: Language) -> NOTIFYICONDATAW {
    // SAFETY: NOTIFYICONDATAW is plain data for which all-zero is valid.
    let mut nid: NOTIFYICONDATAW = unsafe { std::mem::zeroed() };
    nid.cbSize = size_of::<NOTIFYICONDATAW>() as u32;
    nid.hWnd = hwnd;
    nid.uID = 1;
    nid.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
    nid.uCallbackMessage = CALLBACK_MESSAGE;
    nid.hIcon = icon as _;
    for (dst, src) in nid.szTip.iter_mut().zip(wide(tooltip(lang))) {
        *dst = src;
    }
    nid
}

fn add_icon(hwnd: HWND, ctx: &Ctx) -> bool {
    let nid = icon_data(hwnd, ctx.icon, language(ctx));
    // SAFETY: `nid` is fully initialised and outlives the call.
    unsafe { Shell_NotifyIconW(NIM_ADD, &nid) != 0 }
}

/// The language the panel last published (or started with).
fn language(ctx: &Ctx) -> Language {
    lock(&ctx.snapshot).language
}

fn fail(ctx: &Ctx, en: &str, es: &str) {
    let msg = language(ctx).pick(en, es);
    let _ = ctx.tx.unbounded_send(Action::Failed(msg.to_string()));
}

fn run(mut ctx: Ctx, ready: mpsc::Sender<Result<isize, String>>) {
    let lang = language(&ctx);
    let setup = (|| {
        let (and, xor) = icon_planes(TRAY_ICON_SIZE);
        let side = TRAY_ICON_SIZE as i32;
        // SAFETY: the planes have the sizes CreateIcon reads for a 1bpp/32bpp icon of this size.
        let icon = unsafe { CreateIcon(null_mut(), side, side, 1, 32, and.as_ptr(), xor.as_ptr()) };
        if icon.is_null() {
            return Err(lang
                .pick(
                    "Could not create the notification area icon.",
                    "No se pudo crear el icono de la bandeja.",
                )
                .to_string());
        }
        ctx.icon = icon as isize;
        let msg = wide("TaskbarCreated");
        // SAFETY: `msg` is NUL-terminated.
        ctx.taskbar_msg = unsafe { RegisterWindowMessageW(msg.as_ptr()) };
        if ctx.taskbar_msg == 0 {
            return Err(lang
                .pick(
                    "Could not register the Explorer restart notice.",
                    "No se pudo registrar el aviso de reinicio del Explorador.",
                )
                .to_string());
        }
        let class = wide(WINDOW_CLASS);
        // SAFETY: standard class registration and window creation with valid, live arguments.
        let (hinst, hwnd) = unsafe {
            let hinst = GetModuleHandleW(null());
            let wc = WNDCLASSW {
                style: 0,
                lpfnWndProc: Some(wnd_proc),
                cbClsExtra: 0,
                cbWndExtra: 0,
                hInstance: hinst,
                hIcon: null_mut(),
                hCursor: null_mut(),
                hbrBackground: null_mut(),
                lpszMenuName: null(),
                lpszClassName: class.as_ptr(),
            };
            if RegisterClassW(&wc) == 0 {
                return Err(lang
                    .pick(
                        "Could not register the notification area window.",
                        "No se pudo registrar la ventana de la bandeja.",
                    )
                    .to_string());
            }
            CTX.with(|c| *c.borrow_mut() = Some(ctx.clone()));
            let title = wide("NetDisk");
            let hwnd = CreateWindowExW(
                0,
                class.as_ptr(),
                title.as_ptr(),
                0,
                0,
                0,
                0,
                0,
                null_mut(),
                null_mut(),
                hinst,
                null(),
            );
            (hinst, hwnd)
        };
        let _ = hinst;
        if hwnd.is_null() {
            return Err(lang
                .pick(
                    "Could not create the notification area window.",
                    "No se pudo crear la ventana de la bandeja.",
                )
                .to_string());
        }
        if !add_icon(hwnd, &ctx) {
            // SAFETY: the window belongs to this thread.
            unsafe { DestroyWindow(hwnd) };
            return Err(lang
                .pick(
                    "Windows did not allow adding the icon to the notification area.",
                    "Windows no permitió añadir el icono a la bandeja.",
                )
                .to_string());
        }
        Ok(hwnd as isize)
    })();
    let ok = setup.is_ok();
    let _ = ready.send(setup);
    if ok {
        // SAFETY: standard message loop on the thread that owns the window.
        unsafe {
            let mut msg: MSG = std::mem::zeroed();
            loop {
                match GetMessageW(&mut msg, null_mut(), 0, 0) {
                    0 => break,
                    -1 => {
                        fail(
                            &ctx,
                            "The notification area icon was lost.",
                            "Se perdió el icono de la bandeja.",
                        );
                        break;
                    }
                    _ => {
                        TranslateMessage(&msg);
                        DispatchMessageW(&msg);
                    }
                }
            }
        }
        if !ctx.stopping.load(Ordering::SeqCst) {
            fail(
                &ctx,
                "The notification area icon closed unexpectedly.",
                "El icono de la bandeja se cerró inesperadamente.",
            );
        }
    }
    // SAFETY: cleanup of resources created above on this thread.
    unsafe {
        if ctx.icon != 0 {
            DestroyIcon(ctx.icon as _);
        }
        let class = wide(WINDOW_CLASS);
        UnregisterClassW(class.as_ptr(), GetModuleHandleW(null()));
    }
    CTX.with(|c| *c.borrow_mut() = None);
}

unsafe extern "system" fn wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    // A panic must never unwind across the FFI boundary.
    std::panic::catch_unwind(|| handle(hwnd, msg, wparam, lparam)).unwrap_or_else(|_| {
        // SAFETY: default processing of the same message.
        unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
    })
}

fn handle(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if let Some(ctx) = ctx() {
        if let Some(result) = session_message(&ctx.session, msg, wparam, lparam) {
            return result;
        }
        match msg {
            CALLBACK_MESSAGE => {
                match lparam as u32 {
                    WM_LBUTTONUP => {
                        let _ = ctx.tx.unbounded_send(Action::Open);
                    }
                    WM_RBUTTONUP => show_menu(hwnd, &ctx),
                    _ => {}
                }
                return 0;
            }
            WM_CLOSE => {
                // SAFETY: ends any open menu, then destroys this thread's own window.
                unsafe {
                    EndMenu();
                    DestroyWindow(hwnd);
                }
                return 0;
            }
            WM_DESTROY => {
                let nid = icon_data(hwnd, ctx.icon, language(&ctx));
                // SAFETY: removes our icon; ends this thread's message loop.
                unsafe {
                    Shell_NotifyIconW(NIM_DELETE, &nid);
                    PostQuitMessage(0);
                }
                return 0;
            }
            m if m == ctx.taskbar_msg && m != 0 => {
                if !add_icon(hwnd, &ctx) {
                    fail(
                        &ctx,
                        "Could not restore the notification area icon after Explorer restarted.",
                        "No se pudo restaurar el icono de la bandeja tras reiniciar el Explorador.",
                    );
                }
                return 0;
            }
            REFRESH_TIP => {
                let nid = icon_data(hwnd, ctx.icon, language(&ctx));
                // SAFETY: `nid` is fully initialised and outlives the call.
                unsafe { Shell_NotifyIconW(NIM_MODIFY, &nid) };
                return 0;
            }
            _ => {}
        }
    }
    // SAFETY: default processing for everything not handled above.
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

fn show_menu(hwnd: HWND, ctx: &Ctx) {
    if MENU_OPEN.with(|m| m.replace(true)) {
        return;
    }
    // The lock is released before the (modal) popup runs.
    let snap = lock(&ctx.snapshot).clone();
    let chosen = popup(hwnd, &build_menu(&snap));
    MENU_OPEN.with(|m| m.set(false));
    if let Some(action) = chosen.and_then(|id| resolve(&snap, id)) {
        let _ = ctx.tx.unbounded_send(action);
    }
}

fn popup(hwnd: HWND, entries: &[Entry]) -> Option<u32> {
    // SAFETY: every handle is created and destroyed here on the owning thread; the wide
    // strings live until the corresponding AppendMenuW call returns.
    unsafe {
        let menu = CreatePopupMenu();
        if menu.is_null() {
            return None;
        }
        for entry in entries {
            match entry {
                Entry::Separator => {
                    AppendMenuW(menu, MF_SEPARATOR, 0, null());
                }
                Entry::Item { id, text, enabled } => {
                    let flags = if *enabled {
                        MF_STRING
                    } else {
                        MF_STRING | MF_GRAYED | MF_DISABLED
                    };
                    AppendMenuW(menu, flags, *id as usize, wide(text).as_ptr());
                }
                Entry::Submenu { text, items } => {
                    let sub = CreatePopupMenu();
                    if sub.is_null() {
                        continue;
                    }
                    for (id, t) in items {
                        AppendMenuW(sub, MF_STRING, *id as usize, wide(t).as_ptr());
                    }
                    AppendMenuW(
                        menu,
                        MF_STRING | MF_POPUP,
                        sub as usize,
                        wide(text).as_ptr(),
                    );
                }
            }
        }
        let mut pt = POINT { x: 0, y: 0 };
        GetCursorPos(&mut pt);
        SetForegroundWindow(hwnd);
        let cmd = TrackPopupMenu(
            menu,
            TPM_RETURNCMD | TPM_RIGHTBUTTON,
            pt.x,
            pt.y,
            0,
            hwnd,
            null(),
        );
        PostMessageW(hwnd, WM_NULL, 0, 0);
        DestroyMenu(menu);
        (cmd > 0).then_some(cmd as u32)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_messages_only_end_a_confirmed_shutdown() {
        use windows_sys::Win32::UI::WindowsAndMessaging::ENDSESSION_CLOSEAPP;

        let session = crate::app::Session::default();
        for flags in [0, ENDSESSION_CLOSEAPP as LPARAM] {
            assert_eq!(
                session_message(&session, WM_QUERYENDSESSION, 0, flags),
                Some(1)
            );
            assert_eq!(session_message(&session, WM_ENDSESSION, 0, flags), Some(0));
            assert_eq!(session_message(&session, WM_CLOSE, 0, flags), None);
        }
        assert!(!session.ending());
        for flags in [0, ENDSESSION_CLOSEAPP as LPARAM] {
            let session = crate::app::Session::default();
            assert_eq!(session_message(&session, WM_ENDSESSION, 1, flags), Some(0));
            assert!(session.ending());
        }
    }

    fn snap() -> Snapshot {
        Snapshot {
            mount: vec![(3, "Casa & Oficina".into()), (7, "Backup".into())],
            unmount: vec![(5, "Nube\n\tX".into())],
            has_mounts: true,
            can_quit: true,
            language: Language::English,
        }
    }

    fn spanish(s: Snapshot) -> Snapshot {
        Snapshot {
            language: Language::Spanish,
            ..s
        }
    }

    #[test]
    fn menu_lists_actions_and_escapes_labels() {
        let menu = build_menu(&snap());
        assert_eq!(
            menu[0],
            Entry::Item {
                id: ID_OPEN,
                text: "Open".into(),
                enabled: true
            }
        );
        assert_eq!(
            menu[1],
            Entry::Submenu {
                text: "Mount".into(),
                items: vec![
                    (MOUNT_BASE, "Casa && Oficina".into()),
                    (MOUNT_BASE + 1, "Backup".into())
                ],
            }
        );
        assert_eq!(
            menu[2],
            Entry::Submenu {
                text: "Unmount".into(),
                items: vec![(UNMOUNT_BASE, "Nube  X".into())]
            }
        );
        assert_eq!(
            menu[4],
            Entry::Item {
                id: ID_QUIT,
                text: "Unmount all and exit".into(),
                enabled: true
            }
        );
    }

    #[test]
    fn spanish_menu_and_tooltip_keep_the_same_actions() {
        let menu = build_menu(&spanish(snap()));
        let texts: Vec<&str> = menu
            .iter()
            .filter_map(|e| match e {
                Entry::Item { text, .. } | Entry::Submenu { text, .. } => Some(text.as_str()),
                Entry::Separator => None,
            })
            .collect();
        assert_eq!(
            texts,
            ["Abrir", "Montar", "Desmontar", "Desmontar todo y cerrar"]
        );
        let idle = build_menu(&spanish(Snapshot::default()));
        assert!(matches!(&idle[4], Entry::Item { text, .. } if text == "Cerrar"));
        assert_eq!(tooltip(Language::English), "NetDisk — SFTP drives");
        assert_eq!(tooltip(Language::Spanish), "NetDisk — unidades SFTP");
        // Ids and actions do not depend on the words shown.
        assert_eq!(
            resolve(&spanish(snap()), MOUNT_BASE + 1),
            Some(Action::Mount(7))
        );
    }

    #[test]
    fn quit_text_and_enabled_follow_snapshot() {
        let menu = build_menu(&Snapshot::default());
        assert_eq!(
            menu[4],
            Entry::Item {
                id: ID_QUIT,
                text: "Exit".into(),
                enabled: false
            }
        );
        // Empty lists are disabled entries without submenu.
        assert_eq!(
            menu[1],
            Entry::Item {
                id: 0,
                text: "Mount".into(),
                enabled: false
            }
        );
        assert_eq!(
            menu[2],
            Entry::Item {
                id: 0,
                text: "Unmount".into(),
                enabled: false
            }
        );
    }

    #[test]
    fn resolve_maps_only_valid_ids() {
        let s = snap();
        assert_eq!(resolve(&s, ID_OPEN), Some(Action::Open));
        assert_eq!(resolve(&s, ID_QUIT), Some(Action::Quit));
        assert_eq!(resolve(&s, MOUNT_BASE + 1), Some(Action::Mount(7)));
        assert_eq!(resolve(&s, UNMOUNT_BASE), Some(Action::Unmount(5)));
        for bad in [
            0,
            3,
            MOUNT_BASE + 2,
            UNMOUNT_BASE + 1,
            UNMOUNT_BASE + 5000,
            u32::MAX,
        ] {
            assert_eq!(resolve(&s, bad), None, "{bad}");
        }
        let blocked = Snapshot {
            can_quit: false,
            ..s
        };
        assert_eq!(resolve(&blocked, ID_QUIT), None);
        assert_eq!(resolve(&Snapshot::default(), MOUNT_BASE), None);
    }

    #[test]
    fn labels_are_bounded_and_never_empty() {
        assert_eq!(label("  \n ", Language::English), "(unnamed)");
        assert_eq!(label("  \n ", Language::Spanish), "(sin nombre)");
        assert_eq!(label(&"a".repeat(500), Language::English).len(), MAX_LABEL);
    }

    #[test]
    fn icon_planes_have_expected_size_and_transparent_corners() {
        let (and, xor) = icon_planes(TRAY_ICON_SIZE);
        assert_eq!((and.len(), xor.len()), (128, 4096));
        assert_eq!(and[0] & 0x80, 0x80); // corner is transparent
        assert_eq!(xor[..4], [0, 0, 0, 0]);
        assert_eq!(and[16 * 4 + 1] & 0x80, 0); // body is opaque
        assert!(xor.chunks(4).any(|p| p == [0x41, 0xFF, 0xB4, 255])); // lime, as BGRA
    }

    #[test]
    fn window_icon_is_created() {
        assert!(window_icon().is_some());
    }
}
