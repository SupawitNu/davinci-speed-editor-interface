#![cfg_attr(windows, windows_subsystem = "windows")]

#[cfg(windows)]
fn main() {
    if let Err(error) = speed_editor_bridge::gui::run() {
        rfd::MessageDialog::new()
            .set_title("Speed Editor Bridge")
            .set_level(rfd::MessageLevel::Error)
            .set_description(format!("{error:#}"))
            .show();
    }
}

#[cfg(not(windows))]
fn main() {
    eprintln!("The Speed Editor Bridge GUI is available on Windows.");
    std::process::exit(1);
}
