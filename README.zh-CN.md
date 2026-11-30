# Superfile

[English](README.md) | **简体中文**

使用 Rust 和 gpui-kit 通用组件构建的文档工作区，目标平台为 Windows、macOS 和 Linux。

Superfile 将文件、源码、文档、图片和结构化数据放在同一个工作区中。项目仍在开发，实施进度和平台验收范围见 [PLAN.md](PLAN.md) 与[当前功能状态](docs/support.md)。

作者：**superwindcloud**。

## 设计

- 各桌面平台共用 GPUI 阅读器和交互组件。
- 使用 crates.io 官方锁定依赖，不保留 `vendor` 或框架源码补丁。
- 文件 I/O 在后台执行，任务可取消，数据按页加载，阅读器状态持续保留。
- 使用独立的 Superfile 应用数据与缓存目录。
- 诊断日志保存在本地，没有远程遥测传输；支持无需客户端 Token 的[静态 Manifest 应用更新](docs/updates.md)。

应用不使用 Swift、Quick Look 或基于 WebView 的阅读器。Markdown 交互使用公开插件接口，Mermaid 通过 Rust 引擎渲染。HTML 使用 TextView 显示，不执行脚本。

## 实现状态

从应用菜单或设置打开「支持的文件格式」，可以搜索支持的后缀、预览方式和编辑能力。

| 范围 | 当前实现 |
| --- | --- |
| 工作区 | 文件树、多目录、标签、导航、最近工作区与会话状态 |
| 外观 | 可配置强调色（默认紫色）、Obsidian 基础配色，以及[社区主题浏览、下载和颜色变量映射](docs/themes.md) |
| 语言 | English 和简体中文；默认跟随系统，可在「设置 → 语言」切换并记住选择，无需重启 |
| 文本与源码 | 基础编辑、语法高亮、查找替换、自动/显式保存与草稿 |
| 文档与数据 | Markdown/HTML、结构化数据、CSV/TSV 表格、SQLite 单元格事务写回和 OpenAPI 索引 |
| 图片与书籍 | 位图、SVG、GIF、电子书，以及大纲和图形阅读器 |
| Office | 文档预览，DOCX/PPTX/XLSX/XLSM/ODT/ODS/ODP 中受支持字段可局部写回原包 |
| PDF | 从不可变私有快照按需生成页面图像，支持原文层搜索、选取复制、书签和跳页 |
| 压缩包 | ZIP、TAR 和常见压缩流 |

Windows 构建和基础启动已在本机验证，macOS 启动与更新对话框也已检查。构建工作流覆盖 Windows x64、macOS ARM64 和 Linux x64；Linux 原生运行及各平台真实安装、更新仍待验收。

「设置 → 默认文件类型」打开可搜索的对话框，显示系统文件格式、类型说明和当前默认打开应用。默认应用列可下拉选择系统登记的兼容应用：macOS、Linux 设置后回读确认，Windows 打开系统设置由用户确认，完成后刷新。数据在后台读取，可刷新或取消；部分来源不可读时会明确提示。开发运行也可使用。详见[系统文件关联](docs/file-associations.md)。

三个平台均通过右上角应用菜单访问文件和视图操作、设置、社区主题、默认文件类型、快捷键、更新及关于。开始页、侧栏收起和文件全屏时仍可访问；macOS 系统菜单共用同一份操作定义。菜单导航已通过自动化测试和 macOS 实际点击检查，Windows/Linux 视觉验收仍待完成。

在「设置 → 文件」可选择默认视图、只读打开、文件树临时预览和保存延迟。「视图 → 在文件中查找」可以查找本地文本并预览替换。「文件 → 查看当前文件详情」可查看原始字节。远端文本需显式启用编辑，并手动保存到支持原子替换的 SFTP 服务器。

工作区首页采用简洁的操作列表，分别显示「最近文件」和「最近文件夹」。本地打开记录在重启后保留，重复打开置顶；每组默认显示 5 项，可显示更多，最多保留 200 项。右键可在新窗口打开或仅移除历史记录，不删除实际文件。首次使用会带入已有工作区目录和保存的本地文件标签，多目录及 SSH 工作区仍单独保留。历史记录沿用应用数据库，Debug、Release 共用。

已发布的 0.x 版本仍处于持续开发阶段。扫描文档 OCR、受保护文档编辑、Office 公式重算及更多音视频编解码组合仍待实现或验收。格式目录表示候选路由，不保证完整支持。具体范围见[功能状态](docs/support.md)。

## 构建与运行

安装 Rust、Python 3 和平台所需的原生工具：

| 平台 | 构建要求 |
| --- | --- |
| Windows | MSVC Rust 工具链、Visual Studio C++ Build Tools、Windows SDK 和 CMake |
| macOS | Xcode Command Line Tools |
| Linux | [构建工作流](.github/workflows/build.yml)中列出的开发库 |

打开应用需要可用的图形驱动和桌面图形会话。

```sh
cargo run --locked -p superfile
cargo run --locked -p superfile -- /absolute/path/to/file-or-folder
```

Debug 使用增量编译，默认跳过调试符号。需要定位源码或查看变量时，可用 `cargo --config 'profile.dev.debug=2' run --locked -p superfile` 临时开启。Release 保留三级优化和 ThinLTO，应用 crate 使用并行代码生成。可用 `cargo build --release --locked -p superfile --timings` 测量 Release 构建耗时。

Windows 示例：

```powershell
cargo run --locked -p superfile -- 'C:\Users\name\Documents'
```

构建产物存放在项目的 `target/` 目录中。用户数据和缓存使用平台目录下的 `Superfile` 子目录。开发或隔离验证时，可将 `SUPERFILE_DATA_DIR` 与 `SUPERFILE_CACHE_DIR` 设置为绝对路径。

下载的主题在 Windows、macOS、Linux 上统一保存于用户主目录的 `.superfile/themes/`，Debug 和 Release 共用。主题页显示实际路径并可打开文件夹；显式设置 `SUPERFILE_DATA_DIR` 时，主题存放在其 `themes/` 子目录。详见[主题存储与迁移说明](docs/themes.md)。

应用图标源文件为 `assets/branding/superfile-source.png`，使用提供的左侧文件/放大镜图标。[来源与提取提示词](assets/branding/icon-source.json)随资源保存。通过 `NODE_PATH=/path/to/node_modules node scripts/render-icons.mjs` 可生成 PNG、SVG 和 Windows ICO；macOS 上还会生成 ICNS。该可选工具需要 `sharp`，正常构建直接使用已提交资源。
macOS 启动时会从内嵌 ICNS 设置 Dock 图标，因此直接 `cargo run` 也能显示图标，无需先打包 `.app`。

在 macOS 上测试默认打开应用时，执行 `python3 scripts/package/macos/bundle.py --debug`，再打开一次生成的 **Superfile Debug.app**。它使用独立的应用标识，下拉列表读取 Launch Services 登记的候选。

## Tag 自动发布

在 Superfile 仓库使用 `just`、Git、Rust 和 `uv`（Python 3.11+）：

```sh
just publish-plan           # 预览下一个补丁版
just publish                # 发布下一个稳定补丁版
just publish minor          # 次版本加一，补丁版本归零
just publish major          # 主版本加一，次版本和补丁版本归零
just publish v1.2.3         # 指定稳定版本
just publish-resume v1.2.3  # 中断后从原 tag 继续
```

可用 `just publish-plan minor` 或 `just publish-plan major` 确认目标版本。`just publish` 会运行工作区检查，提交版本和锁文件，原子推送 `main` 与 tag，等待 GitHub Actions，校验发布附件，并同步 Hyperscoop。默认使用已存在的 `~/demo/hyperscoop`；若不存在，则使用与本仓库同级的 `hyperscoop` 目录。可通过 `SUPERFILE_HYPERSCOOP` 指定其他检出路径，并确保其中的 bucket 子模块已初始化。Git 使用仓库已有的认证。GitHub 公开数据也可通过已有的 `GH_TOKEN` 读取，以免遇到匿名限流。Actions 失败时，重跑失败的任务后用原 tag 继续。

先将工作流和相关脚本提交、推送到 GitHub，再在该提交上建立版本 tag：

```sh
git tag v0.0.3
git push origin v0.0.3
```

[发布工作流](.github/workflows/build.yml)接受 `v1.2.3`、`1.2.3` 或 `v1.2.3-rc.1` 形式的 tag。预发布 tag 自动建立 GitHub Prerelease。CI 仅在自己的检出目录中同步 Cargo 工作区和锁文件里的项目版本，因此应用显示的版本与 tag 一致，不改动外部依赖或回写仓库。

| 构建目标 | Release 附件 |
| --- | --- |
| Windows x64 | NSIS `-setup.exe` 安装包、`.zip` 便携包 |
| Linux x64 | `.deb` 安装包、`.tar.gz` 便携包 |
| macOS Apple Silicon | ARM64 `.dmg` 安装包、`.tar.gz` 应用包 |

标签构建固定使用 Rust 1.99.1，并在 GitHub Actions 存在匹配的缓存时恢复。手动推送标签前请先执行本地检查。标签流水线只执行版本校验、Release 编译、打包校验和发布。工作区测试、Clippy、格式与仓库审查作为发布流程之外的开发检查。三个构建均完成且 6 个包完整后，统一生成 `SHA256SUMS.txt` 和 `latest.json`，共 8 个附件并上传至对应的 GitHub Release，自动生成发布说明；上传后检查附件名称和大小。任一平台失败则不进入发布作业。权限只在发布作业提升至 `contents: write`，使用 GitHub 自动提供的 [`GITHUB_TOKEN`](https://docs.github.com/en/actions/tutorials/authenticate-with-github_token)，不需要额外 PAT。

自动发布提供 macOS Apple Silicon 安装包；Intel macOS 仍可从源码手动构建和打包。此矩阵用于工作流调整后的新标签；v0.0.4 保留其标签提交内的四目标配置。

Linux 包在 Ubuntu 24.04 构建，`.deb` 根据二进制生成共享库依赖，便携包仍需要兼容的系统库和图形驱动。当前未配置 Windows 代码签名或 Apple Developer ID 签名/公证；macOS 包只做 ad-hoc 签名。首次远端运行结果需在 GitHub Actions 页面确认，失败时可直接重跑相应作业。

本地检查发布脚本（Python 3.11 及以上）：

```sh
python -m unittest discover -s scripts/package -p 'test_*.py' -v
```

打包脚本默认只读取 `target/<target>/release/` 下的精确目标二进制，不会回退到 debug 或其他架构。`SUPERFILE_DIST_DIR` 可隔离输出目录；`SUPERFILE_PACKAGE_BINARY` 只用于本地显式指定打包测试输入，工作流不设置此覆盖。

## 应用更新

更新功能使用 [`gpui-updater-core`](https://github.com/AprilNEA/gpui-updater) 读取固定 [latest.json](https://github.com/Super1Windcloud/SuperfileView/releases/latest/download/latest.json)，不调用 GitHub API，不内置 Token。默认每次启动都检查新版，后台下载并校验后再弹窗，用户可选择“重启并更新”或“稍后”。应用菜单与设置 → 应用 → 软件更新均可重新打开对话框、手动检查或关闭启动更新。安装需要用户确认并保存工作区修改。开发构建和包管理器安装可查看下载包并按适用方式更新。详见[更新说明](docs/updates.md)。

## 检查

```sh
python scripts/check-locales.py
python scripts/check-architecture.py
cargo fmt --all -- --check
cargo check --locked --workspace --all-targets
cargo test --locked -p superfile-core --lib search::tests
cargo test --locked -p superfile-services --test portable_documents
```

这些检查覆盖指定代码路径，不能替代各平台的原生 UI 验收。Tag 工作流构建 release 安装包和便携包；签名与公证范围见上文。

## 项目结构

```text
crates/
  superfile-core/       文档、表格、图形、查找与会话模型
  superfile-services/   文件 I/O、解析、分页、保存和后台服务
  superfile-app/        superfile 可执行文件与 gpui-kit 界面
assets/                图标、格式目录、语言和阅读资源策略
scripts/               构建辅助工具与静态检查
```

模块边界与后续工作见[架构说明](docs/architecture.md)和[实施计划](PLAN.md)。详细开发文档目前使用中文维护。

## 来源与许可

部分 Rust 解析和阅读逻辑源自 [Glim](https://github.com/glimapp/glim)，参考提交为 `c8a135f7964417c6e674b1a6678ce77fe7a11516`。Superfile 独立演进，保留复用代码的 [MIT 许可与版权声明](LICENSE)。第三方依赖保留各自的许可证。
