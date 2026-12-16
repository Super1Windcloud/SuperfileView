<p align="center"><img src="assets/branding/superfile.png" width="64" height="64" alt=""></p>
<h1 align="center">Superfile</h1>
<p align="center"><strong>Read the spec. Edit the data. Stay in one workspace.</strong></p>
<p align="center">Open a PDF, edit a CSV, and inspect a 150 MB JSON file in the same tab bar.<br>Open source for Windows, macOS, and Linux.</p>
<p align="center">
  <a href="https://github.com/Super1Windcloud/SuperfileView/releases/latest"><strong>↓ Download Superfile</strong></a>
  &nbsp; · &nbsp;
  <a href="https://github.com/Super1Windcloud/SuperfileView"><strong>⭐ Star on GitHub</strong></a>
  &nbsp; · &nbsp;
  <a href="README.zh-CN.md">简体中文</a>
</p>

[![Superfile on macOS with a file tree, source and document tabs, Rust syntax highlighting, and a minimap](docs/images/superfile-editor.png)](docs/images/superfile-editor.png)

## Try it on a folder you already have

1. **Open a project folder.** Select a file in the tree and press Space to preview it. Double-click to pin its tab.
2. **Move from reading to editing.** Search a PDF by text, then switch to a CSV and double-click a cell to edit it.
3. **Pick up where you left off.** Reopen the workspace to recover your tabs and return to the PDF page you were reading.

| Read a Markdown notebook | Work with CSV data |
| :--- | :--- |
| [![Tide Atlas Markdown notebook with a table, task list, and Mermaid flowchart](docs/images/superfile-workspace.png)](docs/images/superfile-workspace.png) | [![Coastal survey measurements in a six-column CSV grid](docs/images/superfile-table.png)](docs/images/superfile-table.png) |

*macOS screenshots from the same sample workspace. Click any image to enlarge it.*

## Download and open a file

Choose a package from the [latest release](https://github.com/Super1Windcloud/SuperfileView/releases/latest).

| Platform | Installer | Portable package |
| --- | --- | --- |
| Windows x64 | NSIS `-setup.exe` | `.zip` |
| macOS Apple Silicon | `.dmg` | `.tar.gz` app bundle |
| Linux x64 | `.deb` | `.tar.gz` |

Launch Superfile and choose **Open File** or **Open Folder** from the start page. The application menu at the top right also works with the sidebar hidden. To open files from your system file manager by default, go to **Settings → Default File Types**. [File associations](docs/file-associations.md)

## What you can do

| Files | In the workspace |
| --- | --- |
| Text, source code, JSON | Edit with highlighting and find/replace. JSON opens as source and also offers an editable tree. For large JSON files up to 150 MB, the read-only source view supports full-text search, line navigation, and a minimap. |
| Markdown, HTML, PDF | Read Markdown tables, task lists, and Mermaid diagrams. Preview HTML with scripts disabled. Search and select PDF text, navigate bookmarks, and restore your page. |
| Office and structured data | Edit supported text and cells in DOCX, PPTX, XLSX, XLSM, ODT, ODS, and ODP. Edit CSV/TSV fields and write SQLite cell changes in a transaction. |
| Media, books, and archives | View images, SVGs, GIFs, ebooks, and diagrams. Browse ZIP and TAR archives. |
| Local folders and SSH | Search across local files and preview replacements. Compare edits with the version on disk. Opt in to editing remote text and save manually to an SFTP server supporting atomic replacement. |

For a new document, choose **Text file actions → File Type** in the toolbar to preview and edit Markdown, JSON, CSV, and other formats before saving. Use **Remote text file → File Type** for SFTP files. Switching views keeps existing filenames intact. Enable remote editing before writing back to the server.

**Settings → Files** controls temporary previews, default views, read-only opening, and save timing. You can also change interface and editor font sizes, import fonts and themes, and switch between English and Simplified Chinese. **Supported File Formats** in the application menu lists the available reader and editing actions for each extension. [Format catalog](docs/format-catalog.md) · [Theme guide](docs/themes.md) · [Feature status and limitations](docs/support.md)

## Build from source

Install Rust and Python 3. On macOS, install the Xcode Command Line Tools. On Windows, use MSVC Rust, the Visual Studio C++ Build Tools, a Windows SDK, and CMake. Linux needs the native libraries listed in the [build workflow](.github/workflows/build.yml). Running the app requires a graphical desktop.

```sh
cargo run --locked -p superfile
cargo run --locked -p superfile -- /path/to/file-or-folder
```

On Windows, pass a quoted path such as `'C:\Users\name\Documents'` in PowerShell. Intel Macs can build from source. Linux release packages are built on Ubuntu 24.04. Windows packages are unsigned and macOS bundles are ad-hoc signed.

<details>
<summary><strong>Development, checks, and releases</strong></summary>

Superfile uses Rust and shared gpui-kit controls. The core crate holds document and session models, services handle parsing and background I/O, and the app crate owns the interface. Diagnostic logs stay local. [Architecture](docs/architecture.md) · [Implementation plan](PLAN.md)

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
python3 scripts/check-locales.py
python3 scripts/check-architecture.py
```

Debug builds use incremental compilation. To include debug symbols, run `cargo --config 'profile.dev.debug=2' run --locked -p superfile`. Build artifacts live in `target/`. Set absolute `SUPERFILE_DATA_DIR` and `SUPERFILE_CACHE_DIR` paths for an isolated run. Downloaded themes normally live in `~/.superfile/themes/` across builds.

For macOS file-association testing, run `python3 scripts/package/macos/bundle.py --debug` and open **Superfile Debug.app** once. Normal builds use the committed [application artwork](assets/branding/icon-source.json).

Maintainers can preview a release with `just publish-plan` and publish with `just publish` using Git, Rust, and uv (Python 3.11+). The release task validates all six packages, publishes checksums and the update manifest, and synchronizes Hyperscoop. Resume an interrupted release with `just publish-resume vX.Y.Z`. [Release commands](justfile) · [Package workflow](.github/workflows/build.yml) · [Update protocol](docs/updates.md)

</details>

## Help shape Superfile

If Superfile saves you an extra app switch, give it a **Star** using the button at the top of the repository. Have a file type or workflow you want Superfile to handle better? Share the format, your platform, and what you expected to happen. [Open the repository to star it](https://github.com/Super1Windcloud/SuperfileView) · [Share feedback](https://github.com/Super1Windcloud/SuperfileView/issues)

## Credits and license

Maintained by **superwindcloud**. Parts of the Rust parsing and reading logic derive from [Glim](https://github.com/glimapp/glim) at commit `c8a135f7964417c6e674b1a6678ce77fe7a11516`. The project retains its [MIT license and copyright notice](LICENSE). Third-party dependencies carry their own licenses.
