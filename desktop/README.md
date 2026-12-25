# ChaoBot Desktop & Web GUI

面向本地 ZeroClaw（Rust）工程主管后端的深色毛玻璃桌面端前端，融合 Grok Bot 的拟人化 Personal Bot 美学与 Alma 的会话流交互体验。

## 技术栈

- **桌面端外壳**：Tauri 2（原生 WebView、系统托盘最小化、原生系统通知、仅允许 `127.0.0.1` / `localhost` 回环通信）
- **前端工程**：React 19 + TypeScript + Vite 6 + Tailwind CSS v4 + Lucide Icons
- **同源纯 Web 兼容**：直接执行 `npm run build:web` 即可打包为纯静态 `dist/` 交由 ZeroClaw 网关托管访问，零 Tauri 强依赖。

## 核心界面与功能

- **左侧拟人化 Bot 联系人栏**：顶部固定 **ChaoBot 主管家**；需要审批的 Worker 自动置顶「需要你确认」（借鉴 Alma *Needs you, first*）；独立彩色微徽章区分 **Claude Code / Codex / DSH**；底部折叠「已归档会话」及工具状态快捷胶囊。
- **顶部悬浮毛玻璃分段胶囊**：`对话 | 今日 | 例行` 弹簧滑块切换，支持 `⌘K` / `Ctrl+K` 居中毛玻璃命令面板速切任意会话。
- **主对话画布与内嵌卡片**：
  - 紧凑单行 **Worker 任务派单卡**（含等宽工作区路径、状态呼吸灯与 `>` 一键钻入会话）
  - Worker 钻入视图支持 `对话流 | 变更 Diff | 终端` 三态切换与 Alma 风格折叠执行步骤
  - **琥珀色半透明高风险审批卡**（大按钮 `拒绝` / `同意执行`，点击原地平滑过渡为确认态）
  - **柔和珊瑚红大白话报错卡**（一键跳转设置对应修复标签）
- **居中毛玻璃设置浮层 & 4 步开箱向导**：`大模型 | 企业微信 | 本机工具 | 安全审批`，含失焦校验、密钥圆点掩码、一键连通检测与延迟毫秒数、CLI 扫描及原子探活失败回滚。

## 开发与构建

```bash
cd desktop
npm install

# 1. 启动前端开发服务（http://127.0.0.1:1420）
npm run dev

# 2. 构建纯静态 Web 产物（dist/，供 ZeroClaw 网关托管）
npm run build:web

# 3. 启动 / 打包 Tauri 2 原生桌面应用（需本机安装 Tauri CLI）
npx @tauri-apps/cli dev
npx @tauri-apps/cli build
```

> 当本机 `127.0.0.1:8787` 尚未启动 ZeroClaw 后端时，界面会自动进入离线交互预览模式（可体验派单、流式输出、高风险审批、工具扫描与 4 步向导），启动后端后点击右上角状态胶囊即可一键重连。
