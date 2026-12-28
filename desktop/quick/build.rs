fn main() {
    println!("cargo:rerun-if-changed=quick.rc");
    embed_resource::compile_for_everything("quick.rc", embed_resource::NONE)
        .manifest_required()
        .unwrap();
}
