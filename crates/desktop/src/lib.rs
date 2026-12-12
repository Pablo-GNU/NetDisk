//! Desktop panel and profile editor (iced). `run` blocks until NetDisk exits. The window's X
//! hides it in the notification area; only an explicit Quit (after asking about every mounted
//! disk) releases the mounts and exits, staying open if one ends with a warning.

mod app;
mod ellipsis;
mod form;
mod glyphs;
mod language;
#[cfg(test)]
mod layout_tests;
mod style;
#[cfg(test)]
mod tests;
mod theme;
mod tray;
mod view;

use app::App;
use iced::window;
use netdisk::locale::{self, Language};
use netdisk::profile::Store;
use netdisk::remote::MountFn;

/// Reads the remembered language (English when there is none) and makes it the backend's
/// language. Call it before loading the disks, so even their errors speak it. Never writes.
pub fn init_language() -> Language {
    let lang = language::Preference::in_local_app_data(std::env::var_os("LOCALAPPDATA")).load();
    locale::set_current(lang);
    lang
}

pub fn run(store: Store, mount: MountFn) -> iced::Result {
    iced::application("NetDisk", App::update, App::view)
        .subscription(App::subscription)
        .theme(App::theme)
        .style(App::appearance)
        .window(window::Settings {
            size: view::DEFAULT_SIZE,
            min_size: Some(view::MIN_SIZE),
            exit_on_close_request: false,
            icon: tray::window_icon(),
            ..Default::default()
        })
        .run_with(move || {
            let theme = theme::Preference::in_local_app_data(std::env::var_os("LOCALAPPDATA"));
            let language =
                language::Preference::in_local_app_data(std::env::var_os("LOCALAPPDATA"));
            let app = App::new(store, mount)
                .with_theme(theme)
                .with_language(language);
            // The tray starts in the language the panel shows.
            let lang = app.lang;
            app.with_tray(tray::Tray::start(lang))
        })
}
