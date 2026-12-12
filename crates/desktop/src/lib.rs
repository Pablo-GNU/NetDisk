//! Desktop panel and profile editor (iced). `run` blocks until NetDisk exits. The window's X
//! hides it in the notification area; only an explicit Quit (after asking about every mounted
//! disk) releases the mounts and exits, staying open if one ends with a warning.

mod app;
mod form;
mod style;
#[cfg(test)]
mod tests;
mod theme;
mod tray;
mod view;

use app::App;
use iced::{Size, window};
use netdisk::profile::Store;
use netdisk::remote::MountFn;

pub fn run(store: Store, mount: MountFn) -> iced::Result {
    iced::application("NetDisk", App::update, App::view)
        .subscription(App::subscription)
        .theme(App::theme)
        .style(App::appearance)
        .window(window::Settings {
            size: Size::new(1120.0, 720.0),
            min_size: Some(Size::new(860.0, 520.0)),
            exit_on_close_request: false,
            icon: tray::window_icon(),
            ..Default::default()
        })
        .run_with(move || {
            let theme = theme::Preference::in_local_app_data(std::env::var_os("LOCALAPPDATA"));
            App::new(store, mount)
                .with_theme(theme)
                .with_tray(tray::Tray::start())
        })
}
