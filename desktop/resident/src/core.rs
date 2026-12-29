use std::path::PathBuf;
use std::process::ExitCode;

#[tokio::main]
async fn main() -> ExitCode {
    let args = std::env::args_os().skip(1).collect::<Vec<_>>();
    let data_dir = match args.as_slice() {
        [] => None,
        [flag, path] if flag == "--data-dir" && !path.is_empty() => Some(PathBuf::from(path)),
        [flag] if flag == "--help" || flag == "-h" => {
            println!("chaobot-core [--data-dir <目录>]\n在 127.0.0.1:8787 运行 ChaoBot 后台。");
            return ExitCode::SUCCESS;
        }
        _ => {
            eprintln!("用法：chaobot-core [--data-dir <目录>]");
            return ExitCode::from(2);
        }
    };
    match chaobot_desktop_lib::run_core(data_dir).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("ChaoBot 后台启动或运行失败：{error}");
            ExitCode::FAILURE
        }
    }
}
