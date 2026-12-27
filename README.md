# Focus Calendar

跨平台番茄钟与 Google Calendar 联动客户端，使用 Tauri 2 + React + TypeScript + Rust + SQLite。本地优先，记录任务执行过程并支持文件导出，后续增加多设备同步与模型复盘。

当前状态（2026-12-02）：**0.0.5 已完成 Windows 自动化链路验收**，macOS 尚未验证。现可使用本地任务、番茄钟、恢复确认、今日/历史、持久化设置及关闭到托盘；二次启动恢复原窗口。下一功能是 0.0.6：补齐任务事件与可选复盘笔记，之后实现 0.0.7 文件导出。托盘物理点击、系统通知横幅和真实物理休眠仍待人工验收。

## 项目入口

| 内容 | 入口 |
| --- | --- |
| 项目蓝图、版本约定、下一步与当前阻塞 | [设计文档总览](设计文档/README.md) |
| 当前迭代的功能清单及总体状态 | [0.0 小版本总览](设计文档/0.0/README.md) |
| 下一功能的设计与进度 | [0.0.6](设计文档/0.0/0.0.6.md) |
| 最新界面与桌面验收 | [0.0.5](设计文档/0.0/0.0.5.md) |
| 实际变更与历史验证 | [项目进度](设计文档/progress.md) |
| 项目工作入口 | [AGENTS.md](AGENTS.md) |

## 产品边界

0.0 小版本完成本地任务、番茄钟、异常恢复、执行时间线、可选复盘和 ZIP 导出。文件包含 JSONL 记录、JSON 统计及 Markdown 报告，来自 SQLite 一致性快照。

Google 同步、跨设备占用与模型分析属于后续小版本，尚未分配功能编号。模型分析区分事实、自述与推断，不直接改写任务或日历。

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

以上检查、调试构建与开发模式已在 Windows 验证，开发模式验收时使用 `--no-watch`。首次构建需联网下载 Cargo 依赖；调试构建输出 [focus-calendar.exe](src-tauri/target/debug/focus-calendar.exe)，启动不依赖 Vite 服务。`npm run dev` 仅提供前端预览。正式发行构建可用 `npm run desktop:build`，本轮未验证 release 配置或生成安装器。

窗口启动截图和具体结果见 [0.0.1 验收记录](设计文档/0.0/0.0.1.md)。

## 本地数据与测试

SQLite 随应用编译，无需单独安装。Windows 数据保存在 `%APPDATA%/app.focuscalendar.desktop/focus.sqlite3`，升级前备份保留在同一目录；不要在应用运行时只复制主库而忽略 WAL。

运行 `cargo test --manifest-path src-tauri/Cargo.toml` 验证仓储与迁移（29 项）。当前任务目标支持 0–24 小时范围内的正时长；本地操作不依赖 Google 登录。浏览器预览不能读写桌面数据库，请启动原生客户端。

## 计时与独立验收

开始前可选择待完成任务和周期/休息长度；专注由 Rust 后台推进，页面重载不会重置计时。重启或检测到不确定间隙时只保留已确认时长，需显式继续、结束或取消。Windows 已接入电源消息回调和退出确认；真实物理休眠/唤醒及 macOS 电源钩子尚待验收。

仅调试构建可用 `FOCUS_CALENDAR_TEST_DATA_DIR`（绝对路径）隔离验收数据；正常使用不要设置，应用会读写默认用户目录。schema 2 升级前自动生成 v2 备份；旧应用不能打开升级后的库。实际结果见 0.0.3 版本文档。

恢复界面展示上次确认与检测时间，默认不补计。其他未知间隙最多显式确认 5 秒，已知休眠不允许补计。默认关闭窗口收起到托盘并继续计时，可从托盘或再次启动恢复窗口；设置中可禁用关闭到托盘。明确“退出应用”会先暂停活动周期，再询问保留记录退出、结束后退出或留在应用；数据写入失败时阻止直接退出。详见 0.0.4/0.0.5 的验收与限制。
