//! Desktop panel and profile editor (iced). `run` blocks until the window closes;
//! closing it releases active mounts first and stays open if one ends with a warning.

mod app;
mod form;
mod style;
#[cfg(test)]
mod tests;
mod view;

use app::App;
use iced::{Size, Task, window};
use netdisk::profile::Store;
use netdisk::remote::MountFn;

pub fn run(store: Store, mount: MountFn) -> iced::Result {
    iced::application("NetDisk", App::update, App::view)
        .subscription(App::subscription)
        .theme(|_| style::theme())
        .window(window::Settings {
            size: Size::new(1120.0, 720.0),
            min_size: Some(Size::new(860.0, 520.0)),
            exit_on_close_request: false,
            ..Default::default()
        })
        .run_with(move || (App::new(store, mount), Task::none()))
}
