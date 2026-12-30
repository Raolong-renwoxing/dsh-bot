use std::{
    os::windows::process::CommandExt,
    process::{Command, Stdio},
};

pub fn desktop() -> Result<Command, String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let mut cmd = Command::new(exe);
    cmd.creation_flags(0x08000000)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    // Forward only --data-dir wherever it appears; window-launch options
    // such as --session or --probe belong to this process, not the backend.
    let mut args = std::env::args_os().skip(1);
    while let Some(arg) = args.next() {
        if arg == "--data-dir" {
            cmd.arg(arg).arg(args.next().ok_or("缺少数据目录")?);
            break;
        }
    }
    Ok(cmd)
}

// The resident launcher checks the pipe peer and the profile. Never accept an
// HTTP health response as proof that the service belongs to this distribution.
pub fn ensure_background() -> Result<(), String> {
    let status = desktop()?
        .arg("--ensure-background")
        .status()
        .map_err(|e| format!("无法启动 ChaoBot 后台：{e}"))?;
    if !status.success() {
        return Err("无法连接当前版本的后台，请先从托盘退出旧版 ChaoBot，或检查 8787 端口。".into());
    }
    Ok(())
}
