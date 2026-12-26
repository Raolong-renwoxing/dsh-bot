# ChaoBot 升级交接清单

目标是让企微发起人在原聊天回答 DSH 的普通问题，原任务继续并返回结果。先通过通道测试，再改桌面交互。基线为 ChaoBot 分支 `b7ee47a`。[产品计划](UX_UPGRADE_PLAN.md)和本清单请一并保留。

## 当前进度

P0 与 UI.1 至 UI.4 及真机企微加 DSH Desktop 联调均已通过（Rust 45/45 单测、`npm run typecheck`、浏览器离线预览与合成回环验证、`release/ChaoBot.exe` 构建，以及真机企微单选 `t-114` 与多选 `t-115` 同会话续跑完成）。本机开发记录在 `target/chaobot-ux/decisions.tsv`，验证截图与记录在 `.agents/skills/verify-chaobot/evidence/20261226-ui-upgrade/`，已有的 `.agents/` 已保留且未提交。

## 任务顺序

- [x] 阅读 poteto-mode 原则，确认工作边界。上一轮已在隔离环境验证 DSH 网关普通阻塞提问协议。
- [x] 确定依赖。先验证通道，后做界面。主进程不启动生产企微或读写用户密钥。
- [x] 划分独立工作。通道测试、题目解析、事件关联和企微路由分文件。共享状态由任务生命周期管理，按连接、原会话、原事件与发起人隔离。交接清单只有主负责人更新。
- [x] P0.1 用真实 Rust 通道和本机模拟 WebSocket 复现手机收不到问题。旧代码在等企微收到问题时超时。
- [x] P0.2 转发并回答普通单选、多选、填空和成组问题。保留桌面审批。单选与多选/填空/多题均已走 Rust 双通道及解析器测试。
- [x] P0.3 检查并发、重投、失效、错误输入、进度找回、群私聊隔离和最终结果。开放白名单不再按全局最近任务恢复。仅单一明确用户的私聊保留跨重启回退。
- [x] P0.4 完整桌面 Rust 测试 43/43 通过，仍有原有的 Windows 资源清单链接警告。
- [x] P0 复核限时问题、重连和撤回的边界。只对仍存活的原请求答题，禁止自动续期或重派。已修复取消竞态回执误报、断连失效清理及限时提示，新增 2 项双通道回归，Rust 测试 45/45 通过。
- [x] UI.1 修复拒收和旧回执覆盖草稿，明确预览和发送目标。已统一 `SendResult` 回执、按草稿版本清理、同名目录消歧和全尺寸常显 `仅预览，不执行`。
- [x] UI.2 合并重复入口，简化工作区、新建、搜索和示例。已去掉重复 `派单`、侧栏 `⌘K` 和外层树，实现点 `+` 直接聚焦输入框、示例只预填、命令面板动作对齐。
- [x] UI.3 结果优先，展示等待地点，按需呈现工具和配置。已实现正文优先、区分本机审批卡与 DSH 审批/等你回答横幅、上滑不强拉底部、重试仅限失败/取消态、归档与清理进更多操作，并同步设置与命令面板的护眼主题状态。
- [x] UI.4 验证浏览器交互、两种窗口和主题、类型检查、发布构建。已通过 `1320 x 840` 与 `980 x 640` 双尺寸、深浅护眼主题、合成回环拒收/延迟回执回归、`typecheck`、`vite build` 与 `release/ChaoBot.exe` 构建。
- [x] 汇总各阶段结果，复查差异和决策记录，更新交接说明。已复查全量 diff 并完成范围内注释与问题清理，更新 `decisions.tsv` 与本清单。
- [x] 真实企微与 DSH Desktop 联调。已由本机实运行 `ChaoBot.exe` 桥接真实 DSH Desktop 与真实企微，完成单选提问 `t-114` 与多选提问 `t-115` 在同一会话 `session-65b5eee3-4d36-4157-a9e6-ee51eddd3e5f` 内的完整续跑与交付。

## 接手命令

从仓库根目录执行。若 Cargo 不在 PATH，按 `scripts/build-desktop.ps1` 设置本次 PowerShell 的环境。

```powershell
git status --short
$env:Path = "$env:USERPROFILE\.cargo\bin;$env:USERPROFILE\sdk\winlibs\mingw64\bin;$env:USERPROFILE\.tools\w64devkit\bin;$env:Path"
cargo test --locked --offline -p chaobot-desktop --lib
npm --prefix desktop run typecheck
```
