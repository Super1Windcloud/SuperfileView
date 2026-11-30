# Superfile Development Guidelines & System Agents

## 1. Project Overview & Scope
`superfile` is a high-performance, cross-platform desktop file viewer and editor for documents, code, images, books, audio/video, and structured data, built in Rust using `gpui-kit`.
- **Supported Platforms**: Windows, macOS, and Linux.
- **Architectural Principle**: Single unified codebase across all platforms. No platform-exclusive host shell/binary dependencies.

---

## 2. Architecture & Layering Rules
Maintain strict one-way dependency flow:
```
superfile-app -> superfile-services -> superfile-core
```
- **`superfile-core`**:
  - Contains pure data structures, format detection, and MIME resolution.
  - **Forbidden**: Never perform filesystem I/O, network calls, or import GPUI.
- **`superfile-services`**:
  - Handles paging, streaming, background caching, file parsing, and async tasks.
  - **Forbidden**: Never import GPUI or UI view types. Keep completely headless.
- **`superfile-app`**:
  - Keep `src/main.rs` thin. Place application lifecycle in `src/app/` and view components in `src/views/`.
  - **Forbidden**: Never perform blocking I/O or directory scans inside `render()` methods. Offload work to `cx.background_executor()` or service workers.

---

## 3. Cross-Platform Invariants
Windows, macOS, and Linux are required targets for every feature, bug fix, and refactor. Apply this requirement to shared code, platform adapters, dependencies, tests, build scripts, packaging, and CI configuration. A change developed on macOS must preserve the affected workflows on Windows and Linux, including session restore, file opening, and UI actions when those workflows are touched.

- Keep shared behavior in shared code. Isolate operating-system APIs, dependencies, and resources behind target-specific adapters with explicit platform guards. Where an OS capability is unavailable, handle it gracefully and keep the rest of the workflow usable.
- Use cross-platform path and process APIs. For affected workflows, account for Windows drive and UNC paths, filesystem case sensitivity, permissions and file locking, and the desktop or shell capabilities available on each target. Apply the platform-specific invariants below where relevant.

1. **Windows File Locking (Sharing Violations)**:
   - On Windows, open file descriptors prevent file renaming/replacement (`ERROR_SHARING_VIOLATION` / `os error 5`).
   - Always drop/close file handles and reader instances before calling `NamedTempFile::persist` or replacing target files atomically.
2. **File Timestamps & Permissions**:
   - On Windows, `File::set_times` requires write access permissions (`FILE_WRITE_ATTRIBUTES`).
   - Always open cache files with `File::options().read(true).write(true).open(...)` before setting timestamps.
3. **Pure Rust Implementations (No Host Binary Dependencies)**:
   - Never invoke host-installed CLI utilities (such as `/usr/bin/zip`, `/usr/bin/sqlite3`, `plutil`).
   - Use in-process pure Rust libraries (`zip`, `rusqlite`, pure parsers) for both production logic and test fixtures.
4. **Platform-Adaptive Keybindings**:
   - Use `format_shortcut_for_display` and `Shortcut::modifier_symbol` to show `Ctrl` / `Alt` / `Shift` on Windows & Linux, and `⌘` / `⌥` / `⇧` on macOS.
5. **Line Endings & Text Fixtures**:
   - Enforce `.gitattributes` (`* text=auto eol=lf`) to ensure multi-line test fixtures (CSV, JSON, Markdown) behave identically across Windows CRLF and Unix LF.
6. **Persistent Theme Paths Across Platforms and Build Profiles**:
   - Downloaded theme packages belong in the user's home-relative `.superfile/themes/` directory on Windows, macOS, and Linux. Debug builds, Release builds, direct Cargo launches, and packaged installations must share this location.
   - Never derive persistent theme storage from the working directory, executable location, `target/`, build profile, or disposable cache directory. Resolve the home directory through the shared platform service.
   - An explicit absolute `SUPERFILE_DATA_DIR` override places packages in its `themes/` subdirectory for every build profile. Never silently set a development-only override during normal startup verification.
   - Keep theme IDs and saved selections stable during migration. Validate package identity and size, publish atomically without overwriting existing destination files, and retain original packages. Verify repeated migration, concurrent publication, cancellation, and failure recovery.
7. **Framework Migration Cleanup**:
   - Audit manifests, the lockfile, `cargo tree --locked --target all`, source references, generated files, and architecture comments after a UI migration. Remove obsolete generation paths and unused direct declarations.
   - Trace dependency chains and inspect build scripts before deleting packages reported by an unused-dependency scanner. Current GPUI Kit dependencies and native platform bridges are not migration leftovers merely because their names or versions differ.
8. **Internationalized Retained Views**:
   - Keep English and Simplified Chinese catalogs aligned. Language changes must update retained input placeholders as well as freshly rendered labels, without clearing queries, edits, selection, or navigation state.
   - Preserve language preferences across launches and test locale fallback and live updates without changing global locale state in parallel tests.
9. **Cross-Platform UI Entry Points**:
   - Every user-facing page and application action must have a discoverable mouse-accessible entry inside the window on Windows, macOS, and Linux. Native macOS menus and keyboard shortcuts are supplemental entry points; `App::set_menus` alone does not render a Windows/Linux menu bar.
   - Share action definitions between native and in-window menus. Keep the application menu reachable with the sidebar collapsed, on the start page, and in file fullscreen; preserve the active workspace's focus and action routing.
   - Use platform-neutral localized labels such as "This Computer…" for shared features. Use platform-specific labels only behind explicit platform adaptation.
   - Verify rendered menu clicks and destination behavior, including narrow layouts and hidden-sidebar/fullscreen states. Cross-platform compilation and headless tests do not establish Windows/Linux visual acceptance; report native runtime checks separately.

---

## 4. System Subagents
This project defines three specialized subagents to coordinate engineering and review:

### `rust-architect`
- **Focus**: `superfile-core` and `superfile-services`.
- **Responsibilities**:
  - Enforce crate layering invariants and pure core boundaries.
  - Manage streaming, paging, resource admission, and memory safety for arbitrarily large files.
  - Implement pure Rust decoders and format parsers.
  - Ensure lock contention safety and thread pool efficiency.

### `gpui-expert`
- **Focus**: `superfile-app` UI presentation and view lifecycle.
- **Responsibilities**:
  - Design and refine GPUI views, controls, and layout with `gpui-kit`.
  - Maintain anti-slop UI standards: strict adherence to theme tokens, consistent paddings, and semantic typography.
  - Manage platform-aware keyboard shortcut routing and display.
  - Optimize high-DPI scaling and font database resolution.

### `cross-platform-qa`
- **Focus**: Verification, test automation, and multi-OS matrix compliance.
- **Responsibilities**:
  - Execute the full workspace test suite on macOS: `cargo test --workspace --locked`.
  - Enforce clean lints: `cargo clippy --workspace --all-targets --locked -- -D warnings`.
  - Enforce formatting: `cargo fmt --all --check`.
  - Validate architecture and locale scripts: `python scripts/check-locales.py` and `python scripts/check-architecture.py`.
  - Review affected behavior against the cross-platform invariants in Section 3 and report the checks actually run under Section 5.

---

## 5. Verification Commands
Run the following verification suite on macOS before submitting any changes:
```powershell
# Format check
cargo fmt --all --check

# Clippy linter
cargo clippy --workspace --all-targets --locked -- -D warnings

# Test suite (all 188+ unit & integration tests)
cargo test --workspace --locked

# Script validations
python scripts/check-locales.py
python scripts/check-architecture.py
```

macOS is the required platform for routine build and test verification. Run additional Windows or Linux checks when explicitly requested or required by an applicable release procedure. The implementation requirements in Section 3 apply to all three platforms.

- Report which checks ran and on which platform. Distinguish compilation and headless tests from native runtime checks, and state the blocker for any required check that could not run.
- Use existing build workflows and available validation environments. Add or reintroduce dedicated compatibility CI jobs only when explicitly requested.

**Preserve the user's foreground focus.** Run Superfile launches, UI automation, screenshots, and window inspection in the background or headlessly. Do not activate, raise, or focus the Superfile window unless the user explicitly requests foreground interaction.

After the required checks, verify startup from the existing workspace with the normal launch command when it can run without taking focus:

```sh
cargo run --locked -p superfile
```

- Startup verification is part of delivery, including documentation and configuration tasks. A plain launch can forward to an existing Superfile instance and activate its window. If the launch would take focus, keep that instance running and verify the built executable in the background with `cargo run --locked -p superfile -- --version`. Report this as a version check and explain the focus constraint. Use headless GPUI tests for UI behavior when relevant.
- Use the user's current path configuration. Do not inject isolated data/cache paths for this normal launch, since that would conceal storage differences between Debug and Release. Explicit user requests for isolation or for skipping startup take precedence.
- Keep the launched application available for review. If a previous instance started by this task must be replaced, close only that instance gracefully; never kill unrelated or user-started processes.
- Verify compilation and startup, inspect startup failures, and report the result accurately. A running process alone does not establish visual or Windows/Linux runtime acceptance. If startup cannot complete, report the blocker instead of silently omitting the launch.

---

## 6. Commit Message & Delivery Guidelines
- **All commit messages MUST be written in English.**
- Strictly adhere to the **Conventional Commits** specification:
  - Format: `<type>(<scope>): <concise summary in English>`
  - Allowed types: `feat`, `fix`, `refactor`, `perf`, `test`, `build`, `ci`, `docs`, `chore`.
- Provide clear, bulleted details covering:
  - Motivation and implementation background
  - Defensive design and cross-platform handling
  - Automated verification evidence and test results

---

## 7. Required Hyperscoop Bucket Synchronization After Releases

Every Superfile release task includes updating its Hyperscoop bucket after successful publication. An authorized release also authorizes these associated manifest and submodule-pointer commits and pushes; do not ask for a separate confirmation solely for this synchronization. A status-only request does not authorize publication or bucket changes.

1. Confirm the GitHub Release and Windows x64 portable ZIP are published. Read the actual version, asset URL and SHA-256 from the release metadata, `latest.json` and `SHA256SUMS.txt`. Failed, cancelled or incomplete releases must not advance the bucket; the stable manifest must follow the published stable channel.
2. Update `/Users/super/demo/hyperscoop/hyperscoop_source_bucket/bucket/superfile.json`. Preserve its command shim, Start menu shortcut and working `checkver`/`autoupdate` rules. Use the portable ZIP and its verified hash, without inventing asset names or checksum sidecars.
3. Download and hash the ZIP, verify its x64 PE architecture and the executable paths referenced by `bin` and `shortcuts`, and validate the official Scoop schema and update URL/checksum extraction rules. Report Windows installation as unverified unless it was actually exercised.
4. Inspect both repositories for unrelated changes. Commit only the Superfile manifest in the `hyperscoop_source_bucket` submodule and push its configured upstream (currently `master`) first.
5. Update, commit and push only the submodule pointer in `/Users/super/demo/hyperscoop` to its configured upstream (currently `main`). A bucket addition alone does not require releasing a new Hyperscoop binary.
6. Verify both remote refs, the remote manifest content and the parent pointer. Report the released version, bucket commit, parent commit and validation results. The release task is incomplete until both pushes are verified, or a concrete blocker is reported.
