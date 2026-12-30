use std::cell::RefCell;
use std::process::ExitCode;

use abs_bar::config::Config;
use abs_bar::ui::{Bars, Services};
use adw::prelude::*;
use gtk::glib;

fn main() -> ExitCode {
    if let Some(argument) = std::env::args().nth(1) {
        if matches!(argument.as_str(), "-h" | "--help") {
            print!("{}", Config::help());
            return ExitCode::SUCCESS;
        }
        eprintln!("abs-bar: unknown argument {argument:?}, see --help");
        return ExitCode::FAILURE;
    }

    let app = adw::Application::builder().application_id("io.github.androeat.absbar").build();
    let bars = RefCell::new(None);
    app.connect_activate(move |app| {
        // Starting the program again activates the running one, which has nothing more to show.
        if bars.borrow().is_some() {
            return;
        }
        if !gtk4_layer_shell::is_supported() {
            eprintln!("abs-bar: the compositor does not support layer shell");
            std::process::exit(1);
        }
        // Stays without windows while no monitor is connected.
        std::mem::forget(app.hold());
        *bars.borrow_mut() = Some(Bars::show(app, Services::start(Config::from_env())));
    });
    match app.run_with_args(&[] as &[&str]) {
        glib::ExitCode::SUCCESS => ExitCode::SUCCESS,
        _ => ExitCode::FAILURE,
    }
}
