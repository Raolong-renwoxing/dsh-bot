fn main() {
    #[cfg(feature = "desktop")]
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        println!("cargo:rerun-if-changed=resident.rc");
        println!("cargo:rerun-if-changed=icon.ico");
        embed_resource::compile_for("resident.rc", ["chaobot-desktop"], embed_resource::NONE)
            .manifest_required()
            .unwrap();
    }
}
