<p align="center"><img src="assets/branding/superfile.png" width="80" height="80" alt=""></p>
<h1 align="center">Superfile</h1>
<p align="center">A desktop file viewer and editor for Windows, macOS, and Linux.</p>
<p align="center"><strong>English</strong> · <a href="README.zh-CN.md">简体中文</a> &nbsp; | &nbsp; <a href="https://github.com/Super1Windcloud/SuperfileView/releases/latest">Download</a> · <a href="docs/format-catalog.md">File formats</a> · <a href="LICENSE">MIT license</a></p>

Open a folder and keep its notes, code, spreadsheets, and PDFs in one tab bar. Preview a file from the tree, pin it with a double-click, and return to your place when you reopen the workspace.

[![Superfile on macOS displaying the Tide Atlas Markdown notebook with its file tree, table, task list, and Mermaid diagram](docs/images/superfile-workspace.png)](docs/images/superfile-workspace.png)

| Edit source | Explore a table |
| :--- | :--- |
| [![Rust source with syntax highlighting, line numbers, and a minimap in the dark editor](docs/images/superfile-editor.png)](docs/images/superfile-editor.png) | [![Coastal survey measurements opened as a six-column CSV table](docs/images/superfile-table.png)](docs/images/superfile-table.png) |
| Switch from the field guide to its Rust data model. The minimap keeps long files navigable. | Open the survey CSV as a grid. Double-click a cell to edit it, or switch back to source. |

*Captured on macOS with the same sample folder. Click any screenshot for the full-size view.*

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

**Settings → Files** controls temporary previews, default views, read-only opening, and save timing. You can also change interface and editor font sizes, import fonts and themes, and switch between English and Simplified Chinese. **Supported File Formats** in the application menu lists the available reader and editing actions for each extension. [Theme guide](docs/themes.md) · [Feature status and limitations](docs/support.md)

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

## Credits and license

Maintained by **superwindcloud**. Parts of the Rust parsing and reading logic derive from [Glim](https://github.com/glimapp/glim) at commit `c8a135f7964417c6e674b1a6678ce77fe7a11516`. The project retains its [MIT license and copyright notice](LICENSE). Third-party dependencies carry their own licenses.
