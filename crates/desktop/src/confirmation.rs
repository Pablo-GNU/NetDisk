//! Native, standalone yes/no question for releasing a disk while the panel is hidden in the
//! notification area. The answer comes back as a message; nothing here touches app state.

use super::Purpose;
use crate::language::say;
use iced::futures::channel::oneshot;
use netdisk::locale::Language;
use std::thread;

/// What the dialog says. Built from the same wording as the panel's confirmation.
pub struct Question {
    pub title: String,
    pub text: String,
}

impl Question {
    /// `label` is "name (X:)"; this is disk `position` of `total` being asked about.
    pub fn new(
        lang: Language,
        purpose: Purpose,
        label: &str,
        position: usize,
        total: usize,
    ) -> Self {
        let (title, headline, detail) = match purpose {
            Purpose::Unmount => (
                lang.pick("NetDisk - Unmount", "NetDisk - Desmontar"),
                say!(lang, "Unmount {label}?", "¿Desmontar {label}?"),
                lang.pick(
                    "The drive will no longer be available on this PC.",
                    "La unidad dejará de estar disponible en este equipo.",
                ),
            ),
            Purpose::Reconnect => (
                lang.pick("NetDisk - Reconnect", "NetDisk - Reconectar"),
                say!(
                    lang,
                    "Unmount {label} to reconnect?",
                    "¿Desmontar {label} para reconectar?"
                ),
                lang.pick(
                    "The previous connection is released, then the disk is mounted again.",
                    "Se libera la conexión anterior y después se vuelve a montar el disco.",
                ),
            ),
            Purpose::Quit => (
                lang.pick("NetDisk - Exit", "NetDisk - Salir"),
                say!(
                    lang,
                    "Unmount {label} and exit NetDisk?",
                    "¿Desmontar {label} y cerrar NetDisk?"
                ),
                lang.pick(
                    "NetDisk will not exit or unmount anything until you confirm every disk.",
                    "NetDisk no se cierra ni desmonta nada hasta que confirmes todos los discos.",
                ),
            ),
        };
        let mut text = format!("{headline}\n\n{detail}");
        if total > 1 {
            text.push_str(&format!(
                "\n\n{}",
                say!(lang, "Disk {} of {}", "Disco {} de {}", position, total)
            ));
        }
        // A NUL would cut the text short for the Win32 call.
        Self {
            title: title.to_owned(),
            text: text.replace('\0', ""),
        }
    }
}

/// Asks on a worker thread so the UI and the tray stay responsive. Anything but a clear
/// "Yes" (including a failed dialog or a panicked thread) is a No.
pub async fn ask(question: Question) -> bool {
    let (tx, rx) = oneshot::channel();
    thread::spawn(move || {
        let _ = tx.send(confirm(&question));
    });
    rx.await.unwrap_or(false)
}

/// Blocks until the user answers; the owner is the desktop, so the main window is never
/// involved. "No" is the default button and any failure of the call is a No.
pub fn confirm(question: &Question) -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        IDYES, MB_DEFBUTTON2, MB_ICONWARNING, MB_SETFOREGROUND, MB_TOPMOST, MB_YESNO, MessageBoxW,
    };
    let wide = |s: &str| s.encode_utf16().chain(Some(0)).collect::<Vec<u16>>();
    let (title, text) = (wide(&question.title), wide(&question.text));
    // SAFETY: both buffers are NUL-terminated and live through the call; a null owner is valid.
    let answer = unsafe {
        MessageBoxW(
            std::ptr::null_mut(),
            text.as_ptr(),
            title.as_ptr(),
            MB_YESNO | MB_ICONWARNING | MB_DEFBUTTON2 | MB_SETFOREGROUND | MB_TOPMOST,
        )
    };
    answer == IDYES
}
