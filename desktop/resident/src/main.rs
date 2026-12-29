#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

#[cfg(windows)]
fn main() {
    chaobot_desktop_lib::run()
}

#[cfg(not(windows))]
fn main() {
    eprintln!("The native desktop requires Windows. Use chaobot-core for headless operation.");
    std::process::exit(1);
}
