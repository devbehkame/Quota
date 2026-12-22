// Prevents an extra console window on Windows in release builds.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
#[cfg(windows)]
mod codex_vscode;
mod commands;
mod config;
#[cfg(debug_assertions)]
mod demo;
mod history;
mod instance;
mod profiles;
mod refresh;
#[cfg(windows)]
mod registry;
mod rename;
mod secrets;
mod startup;
mod tray;
mod ui;
mod updater;
#[cfg(windows)]
mod vscode;
mod weekly;
mod widget;
#[cfg(windows)]
mod windows_login;

fn main() {
    app::run()
}
