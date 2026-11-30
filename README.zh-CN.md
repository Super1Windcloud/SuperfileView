<p align="center"><img src="assets/branding/superfile.png" width="80" height="80" alt=""></p>
<h1 align="center">Superfile</h1>
<p align="center">适用于 Windows、macOS 和 Linux 的桌面文件预览与编辑工具。</p>
<p align="center"><a href="README.md">English</a> · <strong>简体中文</strong> &nbsp; | &nbsp; <a href="https://github.com/Super1Windcloud/SuperfileView/releases/latest">下载应用</a> · <a href="docs/format-catalog.zh-CN.md">文件格式目录</a> · <a href="LICENSE">MIT 许可证</a></p>

打开一个文件夹，就能在同一排标签里切换笔记、源码、表格和 PDF。从文件树临时预览，双击固定标签；下次打开工作区，可以接着上次的位置阅读。

[![macOS 上的 Superfile 正在预览 Tide Atlas 野外笔记，左侧是文件树，正文包含表格、任务清单与 Mermaid 流程图](docs/images/superfile-workspace.png)](docs/images/superfile-workspace.png)

| 编辑源码 | 浏览表格 |
| :--- | :--- |
| [![深色编辑器中的 Rust 源码、语法高亮、行号与右侧缩略图](docs/images/superfile-editor.png)](docs/images/superfile-editor.png) | [![海岸观测 CSV 以六列表格展示站点、时间、水温与盐度等数据](docs/images/superfile-table.png)](docs/images/superfile-table.png) |
| 从调查笔记切换到定义数据结构的 Rust 源码，右侧缩略图可用于定位长文件。 | 将观测记录作为表格打开，双击单元格修改数值，也可切回 CSV 原文。 |

*三张图均在 macOS 上用同一个示例文件夹实拍，点击可查看原图。*

## 下载并打开文件

在[最新发行版](https://github.com/Super1Windcloud/SuperfileView/releases/latest)中选择适合系统的安装包。

| 平台 | 安装包 | 便携包 |
| --- | --- | --- |
| Windows x64 | NSIS `-setup.exe` | `.zip` |
| macOS Apple Silicon | `.dmg` | `.tar.gz` 应用包 |
| Linux x64 | `.deb` | `.tar.gz` |

启动后，在首页选择**打开文件**或**打开文件夹**。收起侧栏后，仍可通过右上角的应用菜单操作。要在系统文件管理器中双击文件时使用 Superfile，请打开**设置 → 默认文件类型**。[系统文件关联说明](docs/file-associations.md)

## 可以做什么

| 文件类型 | 工作区中的操作 |
| --- | --- |
| 文本、源码、JSON | 语法高亮、查找替换和编辑。JSON 默认打开原文，也可切换到树视图编辑字段。150 MB 以内的大 JSON 可按只读原文打开，支持全文搜索、按行跳转和缩略图定位。 |
| Markdown、HTML、PDF | 阅读 Markdown 表格、任务清单与 Mermaid 图。HTML 预览禁用脚本。PDF 支持搜索和选取文字、通过书签跳页、恢复阅读页码。 |
| Office 与结构化数据 | 修改 DOCX、PPTX、XLSX、XLSM、ODT、ODS、ODP 中受支持的文字或单元格。直接编辑 CSV/TSV 字段，通过事务将单元格修改写回 SQLite。 |
| 媒体、电子书、压缩包 | 查看图片、SVG、GIF、电子书和图表，浏览 ZIP、TAR 归档。 |
| 本地文件夹与 SSH | 跨文件搜索、预览替换，对照磁盘版本。远端文本可按文件启用编辑，手动保存到支持原子替换的 SFTP 服务器。 |

在**设置 → 文件**中可配置临时预览、默认视图、只读打开和自动保存延迟。界面与编辑器字号可分别调整，也支持导入字体和主题、切换中英文。要查询某个扩展名能否编辑，打开应用菜单中的**支持的文件格式**。[主题指南](docs/themes.md) · [功能状态与当前限制](docs/support.md)

## 从源码运行

安装 Rust 和 Python 3。macOS 需要 Xcode Command Line Tools。Windows 需要 MSVC Rust、Visual Studio C++ Build Tools、Windows SDK 和 CMake。Linux 所需的原生库见[构建工作流](.github/workflows/build.yml)。运行应用需要图形桌面。

```sh
cargo run --locked -p superfile
cargo run --locked -p superfile -- /path/to/file-or-folder
```

在 Windows PowerShell 中可传入带引号的路径，例如 `'C:\Users\name\Documents'`。Intel Mac 支持从源码构建。Linux 发行包构建于 Ubuntu 24.04。Windows 安装包未签名，macOS 应用包使用 ad-hoc 签名。

<details>
<summary><strong>开发、检查与发布</strong></summary>

Superfile 使用 Rust 与跨平台 gpui-kit 控件。core 层定义文档与会话模型，services 层处理解析和后台 I/O，app 层负责桌面界面。诊断日志保存在本地。[架构说明](docs/architecture.md) · [实施计划](PLAN.md)

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
python3 scripts/check-locales.py
python3 scripts/check-architecture.py
```

Debug 构建使用增量编译。需要调试符号时，可运行 `cargo --config 'profile.dev.debug=2' run --locked -p superfile`。构建产物位于 `target/`，通过绝对路径设置 `SUPERFILE_DATA_DIR` 和 `SUPERFILE_CACHE_DIR` 可隔离运行。不同构建默认共用 `~/.superfile/themes/` 下的主题。

在 macOS 验证文件关联时，运行 `python3 scripts/package/macos/bundle.py --debug` 并打开一次 **Superfile Debug.app**。常规构建直接使用仓库中的[应用图标资源](assets/branding/icon-source.json)。

维护者可使用 Git、Rust 和 uv（Python 3.11+）运行 `just publish-plan` 预览版本，再用 `just publish` 发布。发布任务校验六个包、上传校验和与更新清单，并同步 Hyperscoop。中断后可用 `just publish-resume vX.Y.Z` 继续。[发布命令](justfile) · [打包工作流](.github/workflows/build.yml) · [更新协议](docs/updates.md)

</details>

## 作者与许可

由 **superwindcloud** 维护。部分 Rust 解析和阅读逻辑来自 [Glim](https://github.com/glimapp/glim)，参考提交为 `c8a135f7964417c6e674b1a6678ce77fe7a11516`。项目保留原有的 [MIT 许可证与版权声明](LICENSE)，第三方依赖遵循各自的许可证。
