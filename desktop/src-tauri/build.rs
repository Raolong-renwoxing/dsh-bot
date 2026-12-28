fn main() {
    // MinGW auto-exports Rust dependencies from the companion DLL and can
    // exceed the PE export ordinal limit. Only export explicit symbols.
    if std::env::var("TARGET").is_ok_and(|target| target.ends_with("-windows-gnu")) {
        println!("cargo:rustc-cdylib-link-arg=-Wl,--exclude-all-symbols");
    }
    #[cfg(feature = "desktop")]
    tauri_build::build()
}
