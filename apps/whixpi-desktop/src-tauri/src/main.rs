#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::process::ExitCode;

fn main() -> ExitCode {
    if let Err(err) = whixpi_desktop_lib::run() {
        eprintln!("WHIXPI startup failed: {}", whixpi_log::sanitize_line(&err));
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}
