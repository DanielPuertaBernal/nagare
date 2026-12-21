//! Nagare desktop GUI. No console window on Windows.
#![cfg_attr(windows, windows_subsystem = "windows")]

fn main() -> eframe::Result {
    nagare::gui::run()
}
