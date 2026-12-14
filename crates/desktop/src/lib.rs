//! Desktop panel and profile editor (iced). `run` blocks until NetDisk exits. The window's X
//! hides it in the notification area. Quit asks about each mount and stays open for warnings;
//! a Windows session end releases every mount and exits without prompting.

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

fn initial_window(app: &mut App, background: bool) -> window::Settings {
    app.hidden = background && app.tray_ready;
    window::Settings {
        visible: !app.hidden,
        size: view::DEFAULT_SIZE,
        min_size: Some(view::MIN_SIZE),
        exit_on_close_request: false,
        icon: tray::window_icon(),
        ..Default::default()
    }
}

pub fn run(store: Store, mount: MountFn, background: bool) -> iced::Result {
    let theme = theme::Preference::in_local_app_data(std::env::var_os("LOCALAPPDATA"));
    let language = language::Preference::in_local_app_data(std::env::var_os("LOCALAPPDATA"));
    let app = App::new(store, mount)
        .with_theme(theme)
        .with_language(language);
    // Know whether the tray works before deciding the window's initial visibility.
    let lang = app.lang;
    let end = app.session.listen();
    let panel = tray::watch_panel(app.session.clone());
    let tray = tray::Tray::start(lang, app.session.clone());
    let (mut app, actions) = app.with_tray(tray);
    let actions = iced::Task::batch([actions, end, panel.discard()]);

    iced::application("NetDisk", App::update, App::view)
        .subscription(App::subscription)
        .theme(App::theme)
        .style(App::appearance)
        .window(initial_window(&mut app, background))
        .run_with(move || (app, actions))
}
