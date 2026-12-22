fn main() {
    // Recompile Windows resources when the application icon changes.
    println!("cargo:rerun-if-changed=icons/icon.ico");
    tauri_build::build()
}
