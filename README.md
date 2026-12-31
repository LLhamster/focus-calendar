# Focus Calendar

Focus Calendar 是一款本地优先的番茄钟与任务管理桌面应用，使用 Tauri 2、React、TypeScript、Rust 和 SQLite。支持待计划池、执行历史与复盘、Google 日历同步和可选的模型分析。

## [下载 Focus Calendar v0.5.4](https://github.com/LLhamster/focus-calendar/releases/tag/v0.5.4)

Windows x64 用户可选择 `setup.exe` 或 `.msi`。macOS 用户请按 Apple 芯片或 Intel 芯片选择相应的 `.dmg`。升级前建议先在偏好设置中备份数据库。有进行中的专注时，请通过「退出应用」保留记录并退出。

## v0.5.4 使用说明

- **今日专注** 左侧选择任务，右侧设置本轮时长。日期菜单可刷新或切换全部日期。任务详情保留完整描述和预期成果。
- **计时与悬浮窗** 开始后自动收起导航。点击任务名查看详情，点击「任务清单」返回导航。主窗口和悬浮窗共用当前任务与计时状态。
- **待计划池** 转入今日时，备注写入新任务的描述。已转入的任务和旧记录保持原样。Google 日历事件说明仍对应预期成果。
- **执行历史** 详情展示开工时的描述、成果目标、时间线和复盘。跨午夜的自然完成周期按结束日期计数。ZIP 导出包含当前任务描述和历史快照，分享前请检查内容。

## 开发与验证

需要 Node.js、Rust MSVC、Visual Studio C++ 构建工具和 WebView2。Rust 安装后重新打开终端以加载 Cargo PATH。当前 Windows 使用 Node 24.16.0、Rust/Cargo 1.100.0。

```powershell
npm ci
npm run check
npm run build
npm run check:rust
npm run desktop:dev
npm run desktop:build -- --debug
```

Windows 已验证前端生产构建、Rust 测试和隔离桌面工作流。`npm run dev` 仅提供前端预览。使用 `npm run tauri -- build` 构建安装包，发布标签由 GitHub Actions 在 Windows 和 macOS 上分别打包。

## 本地数据与测试

SQLite 随应用编译，无需单独安装。Windows 数据保存在 `%APPDATA%/app.focuscalendar.desktop/focus.sqlite3`，升级前备份保留在同一目录；不要在应用运行时只复制主库而忽略 WAL。

运行 `cargo test --manifest-path src-tauri/Cargo.toml` 验证仓储、迁移和计时等功能。当前任务目标支持 0–24 小时范围内的正时长；本地操作不依赖 Google 登录。浏览器预览不能读写桌面数据库，请启动原生客户端。

## 计时与独立验收

开始前可选择待完成任务和周期/休息长度；专注由 Rust 后台推进，页面重载不会重置计时。重启或检测到不确定间隙时只保留已确认时长，需显式继续、结束或取消。Windows 已接入电源消息回调和退出确认；真实物理休眠/唤醒及 macOS 电源钩子尚待验收。

仅调试构建可用 `FOCUS_CALENDAR_TEST_DATA_DIR`（绝对路径）隔离验收数据；正常使用不要设置，应用会读写默认用户目录。v0.5.4 沿用 schema v7 和原有数据目录。

恢复界面展示上次确认与检测时间，默认不补计。其他未知间隙最多显式确认 5 秒，已知休眠不允许补计。默认关闭窗口收起到托盘并继续计时，可从托盘或再次启动恢复窗口；设置中可禁用关闭到托盘。明确“退出应用”会先暂停活动周期，再询问保留记录退出、结束后退出或留在应用；数据写入失败时阻止直接退出。
