# ChaoBot Windows 快捷输入

这个窗口使用 Win32 多行编辑框和按钮。启动时不连接网络，不注册全局快捷键，不修改开机启动项。重复启动同一份程序和数据目录会尝试唤醒已有窗口。

## 运行

将新版 ChaoBot.exe、WebView2Loader.dll 和 chaobot-quick.exe 放到同一目录。打开 chaobot-quick.exe 或从托盘选择“快捷输入”。准备发送时，由同目录 ChaoBot.exe 启动或确认后台。旧版后台或其他程序占用 8787 端口时先保留草稿，不自动切换到其他程序。

也可在仓库根目录按[原生窗口构建说明](../native/README.md)生成整个预览包，随后运行以下命令。

~~~powershell
./target/native-bundle/chaobot-quick.exe
~~~

按 Enter 换行，Ctrl+A 全选。点击“发送”或按 Ctrl+Enter 提交到主管家。检测到输入法还在组词时不提交。发送期间编辑框只读。

“主控已接收”只表示后台收到了消息。到主窗口查看回复、处理审批。如果结果不明确，先核对会话再决定是否重发。窗口不自动重试。草稿只留在内存中，关闭窗口会丢弃草稿。

## 验证

~~~powershell
cargo test --locked --release --manifest-path desktop/quick/Cargo.toml
~~~

测试打开隐藏的原生窗口，通过临时本机端口模拟接收、拒绝、重定向和断线，不访问真实后台。中文候选框位置、多显示器缩放和键盘焦点切换仍需前台验证。
