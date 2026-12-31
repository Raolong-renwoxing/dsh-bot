use std::{env,fs,path::PathBuf};
fn main(){
    for path in ["chaobot.rc", "../resident/icon.ico", "../quick/quick.rc",
                 "../../LICENSE-APACHE", "../../LICENSE-MIT", "../../NOTICE", "README.md"] {
        println!("cargo:rerun-if-changed={path}");
    }
    let version = env!("CARGO_PKG_VERSION");
    let macros = [
        format!("CHAOBOT_VERSION={version}"),
        format!("CHAOBOT_VERSION_NUM={},0", version.replace('.', ",")),
    ];
    embed_resource::compile_for("chaobot.rc", ["chaobot-native"], &macros)
        .manifest_required()
        .unwrap();
    println!("cargo:rerun-if-changed=assets");
    let mut paths: Vec<_> = fs::read_dir("assets").unwrap().map(|f|f.unwrap().file_name().into_string().unwrap()).collect();
    paths.sort();
    let mut src=String::from("match path {\n");
    for path in paths.iter().filter(|p|p.ends_with(".webp")||p.ends_with(".svg")){
        src.push_str(&format!("{path:?} => Some(std::borrow::Cow::Borrowed(&include_bytes!(concat!(env!(\"CARGO_MANIFEST_DIR\"), \"/assets/\", {path:?}))[..])),\n"));
    }
    src.push_str("_ => None }");
    fs::write(PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("assets.rs"),src).unwrap();
}
