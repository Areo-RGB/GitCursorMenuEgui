# Git Cursor Menu Egui

Native Windows replacement for the Python Git Cursor Menu. The palette is built with Rust and `egui/eframe`; the Win32 helper owns the Alt+9 hotkey, Explorer selection lookup, tray icon, and native tray menu.

## Features

- Alt+9 toggles a cursor-positioned, always-on-top command palette.
- A single named Windows mutex prevents duplicate tray icons and asks an existing instance to show itself.
- Explorer selection is read through STA COM (`ShellWindows`/`IShellFolderViewDual`). Non-filesystem selections are ignored.
- Zip Folder creates a temporary Git index, respects Git ignore rules, and writes a numbered ZIP beside the selected item.
- Create Remote uses non-interactive `gh repo create --private --source ... --remote ... --push`, asks before replacing an existing origin, and restores the origin/temporary remote on every failure path.
- About and Exit are available from the palette and the tray context menu.
- Child commands have a 120-second timeout and disable Git/GitHub credential prompts.
- The executable embeds the existing multi-size icon and a Per-Monitor-V2 manifest.

## Actions-only build

This repository intentionally does not require local Rust, Cargo, Node, Tauri, or dependency installation. GitHub Actions resolves the declared Cargo dependencies on `windows-latest`, runs formatting, Clippy, tests, and builds:

```text
cargo build --release --target x86_64-pc-windows-msvc
```

The workflow uploads both the raw portable executable and a ZIP containing it. No Tauri bundling, installer, WiX, or NSIS step is used.

Push this folder to a GitHub repository to run the workflow; it also supports **Run workflow** from the Actions tab.

To use the application’s Create Remote action, authenticate the GitHub CLI on the target machine (`gh auth login`). The live Explorer/tray path is intentionally a manual smoke test; COM and UI state behavior are covered by the unit-testable layers in `src/model.rs` and `src/operations.rs`.
