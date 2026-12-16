<div align="center">
  <img src="public/icon-transparent.png" width="104" alt="WorkBuddy Shift Fork" />

  <h1>WorkBuddy Shift（fork）</h1>

  <p><strong>在上游基础上增加「切号包含切换文件」的个人 fork。</strong></p>

  <p>
    <a href="./LICENSE"><img src="https://img.shields.io/github/license/YXuuan/workbuddy-shift_fork?color=3fb950" alt="license" /></a>
    <img src="https://img.shields.io/badge/version-0.10.9-blue" alt="version" />
    <img src="https://img.shields.io/badge/upstream-0.10.8-lightgrey" alt="upstream" />
  </p>
</div>

> **非官方第三方工具**，与腾讯 / WorkBuddy / CodeBuddy 无任何关联。本仓库是
> [`magicapple123/workbuddy-shift`](https://github.com/magicapple123/workbuddy-shift) 的个人 fork，
> 基于 MIT 协议二次开发；不兼容其它 fork 的用户数据与更新通道。

## 与上游的关系

| 项目 | 内容 |
| --- | --- |
| 上游 | `https://github.com/magicapple123/workbuddy-shift`，基线版本 `0.10.8` |
| 本 fork | `https://github.com/YXuuan/workbuddy-shift_fork`，内部构建版本 `0.10.9` |
| 版本口径 | 对外 fork 版本标识 `0.10.8.1`（在上游 0.10.8 后加 `.1`） |
| 数据兼容 | 沿用上游的账号库与更新数据结构；从上游升级不会丢失账号数据 |

版本说明：`0.10.8.1` 不是合法 semver，Cargo 与 npm 都无法解析。因此构建产物内部统一使用
`0.10.9`（patch + 1），对外发布的 fork 版本标识为 `0.10.8.1`，语义都是「上游 0.10.8 之后的第一次 fork 修订」。

## 本 fork 相对上游的改动

### 新增：切号包含切换文件（设置 → 切号与同步）

账号切换时，除了上游已有的会话 / 设置 / 定时任务同步，还会**按账号切换你指定的本地文件**。
典型用途：让不同账号使用各自独立的 WorkBuddy 客户端配置，例如：

```
C:\Users\YXuuan\.workbuddy\app\app-config.json
```

工作方式：

1. 在「设置 → 切号与同步 → 切号包含切换文件」打开总开关，添加需要随账号切换的本地文件绝对路径；
   每个路径可单独启用 / 停用或删除。桌面版可用文件选择器，WebUI 可手动粘贴路径。
2. 建议首次启用后点「立即保存当前文件到当前账号」，为当前账号建立初始快照。
3. 每次切号（包括未重启客户端的切换）会：
   - 先把当前文件内容保存为**源账号**的快照（旧版本移入 `history/`，可回滚）；
   - 再把**目标账号**的快照还原到该文件；
   - 目标账号没有快照时，先把现场备份到 `backups/file-switch/conflicts/`，再删除该文件。
4. 每个文件独立处理，单个文件失败不阻断切号；结果写入「上次结果」与 `file_switch_state.json`。
5. 快照与备份位于 `<数据目录>/backups/file-switch/`，按「账号 uid + 绝对路径 SHA256」隔离，只存本机。
   文件为原始字节（可能含敏感信息），请勿外传。

实现位置：

- 核心逻辑：`crates/wb-shift-core/src/modules/file_switch/`
- 切号钩子：`crates/wb-shift-core/src/modules/switch/execute.rs`
- 桌面命令：`src-tauri/src/commands/file_switch.rs`
- WebUI 路由：`crates/wb-shift-server/src/api/handlers/file_switch.rs`
- 设置页：`src/pages/settings/file-switch-card.tsx`

### 构建与发布调整（fork 专用）

- 手动 `workflow_dispatch` 构建关闭 updater 签名，只产出可安装的 NSIS / dmg / deb，不生成 `.sig` 与更新清单；
- tag 构建在 fork 上同样跳过 updater 签名与 npm 发布，只产出安装包并创建 GitHub Release；
- 上游的 UI、账号、会话、统计、同步等既有功能保持不变。

### 已删除（相对上游）

- GitHub Pages 只读演示工作流 `.github/workflows/pages.yml`（上游名为「Deploy public demo to GitHub Pages」）；
- 文档与首页中与 GitHub Pages 在线演示相关的链接和说明。

## 能力概览（继承自上游）

- 账号集中管理：WorkBuddy（国内 / 国际）、CodeBuddy IDE / CLI、VS Code 与 JetBrains 插件一键切换；
- 会话复制与跨账号同步、关联会话分歧比较；
- 积分到期提醒、官方请求用量与 Token 统计（CSV / Excel 导出）；
- 后台保活与续期、自动签到、派猫猫旅行、CLI 自动轮换、限额监听；
- 存储清理、会话悬浮窗、设置包导入导出与诊断工具。

完整功能说明见上游项目文档，本 fork 不重复维护。

## 从源码构建

需要 Node.js ≥ 20.19、pnpm ≥ 12、Rust 工具链（Windows 需 MSVC C++ Build Tools）。

```bash
corepack enable pnpm
pnpm install --frozen-lockfile
pnpm run typecheck        # tsc strict
pnpm test                 # vitest
pnpm run build            # 前端生产构建
pnpm run tauri build --bundles nsis     # Windows 安装包
```

本地开发与测试细则见 [`docs/DEVELOPMENT.md`](docs/DEVELOPMENT.md)，常见问题见 [`docs/FAQ.md`](docs/FAQ.md)。

## 数据与安全

账号库、快照与备份都保存在本机应用数据目录。切号文件快照是**明文原始字节**，
与账号凭据、会话备份同样只落本机；请勿把 `backups/` 目录整体外传。

## 许可

[MIT](./LICENSE)。基于 workbuddy-switch（MIT）与 magicapple123/workbuddy-shift 二次开发，
上游版权声明见 [`NOTICE`](./NOTICE)。
