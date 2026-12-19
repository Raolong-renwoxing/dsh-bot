# DSH Bot Desktop（Rust 独立桌面应用）

面向 **DeepSeek Harness (`dsh 0.3.x`)** 的独立桌面端企业微信智能多 Bot 控制台（参考 **[Orca](https://orca.dev/bots)** 架构），基于 **Tauri 2 + Tokio + Axum + React/Vite** 构建。

## 核心架构

- **彻底独立桌面应用**：企业微信配置、扫码一键创建、长连接保活（WebSocket + 防互踢监督器）、多 Bot 人设（`SOUL.md`）、分层 Markdown 记忆与审计日志全部由独立 Rust 桌面端拥有，并支持系统托盘后台常驻。
- **双模式操控 DSH（官方 Web Remote API）**：
  - **托管启动模式（默认）**：自动拉起并守护 `dsh web --no-open --port <port>`，自动提取 Token 建立 `/connect` + `/api/remote.mux` 连接，并通过 `--patch` 自动挂载内置 MCP Server。
  - **外部接入模式**：支持粘贴已运行的 `dsh web` 启动链接（`http://127.0.0.1:3080/?token=...`）直接接入，与网页端实时共享会话、模型、定时任务与并发审批/提问。
- **零侵入内置 MCP Server**：内置 `axum` Streamable-HTTP MCP Server（`http://127.0.0.1:3091/mcp` + Bearer Token），无需给 DSH 安装任何插件即可暴露 28 个自然语言控制、记忆、定时任务与多 Bot 协作工具。
- **原生 Rust 企业微信协议客户端**：直接实现 `wss://openws.work.weixin.qq.com` 长连接、`aibot_subscribe` 鉴权、30s 心跳、非阻塞流式气泡、模板卡片审批/提问、AES-256-CBC（32 字节块 PKCS#7）附件解密与 3 步分片上传。
- **数据目录无缝兼容**：沿用 `$DSH_HOME/dsh-bot/`（Windows 默认 `%USERPROFILE%\.dsh\dsh-bot\`），直接兼容 `bots.json`、`chat-bindings.json`、`schedule-bindings.json`、`memory/**/*.md` 与 `audit.jsonl`；新增 `app-config.json` 存放桌面端独立配置，并支持一键导入旧 DSH Profile 中的企微通道配置。

## 目录结构

```text
dsh-bot/
├── crates/dsh-bot-core/   # 纯 Rust 核心引擎（WeCom / DSH Client / Process Manager / MCP / Memory / Bots）
├── src-tauri/             # Tauri 2 桌面壳（Commands / Events / 系统托盘）
├── src/                   # React + Vite + TypeScript 桌面端界面（Orca 风格侧边栏 + 7 大视图）
└── docs/                  # 企业微信输出美化探索报告
```

## 开发与验证

### Windows 工具链说明
本机默认使用 `stable-x86_64-pc-windows-gnu`（配合 WinLibs MinGW64）构建，也兼容 MSVC 工具链：

```powershell
$env:PATH = "$env:USERPROFILE\.cargo\bin;$env:USERPROFILE\sdk\winlibs\mingw64\bin;$env:PATH"
cargo test --workspace
```

### 前端检查与构建

```powershell
pnpm install
pnpm run typecheck
pnpm run build
```

### 启动桌面端

```powershell
pnpm tauri dev
```
