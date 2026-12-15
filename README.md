# Island for Windows

Island is a Windows desktop utility built with Rust, Tauri 2 and WebView2. Its floating panel brings together media controls, a file shelf, screen capture and recording, clipboard tools, screen questions and live coding agent activity.

Version **1.3.1** includes a Settings window input fix and offline release history. See the [release notes](source/releases.json) and [desktop test report](TEST-REPORT-1.3.1.md) for coverage and known issues.

## Build on Windows x64

Use PowerShell 7, Node.js 24, Rust with rustup, a 64-bit MinGW-w64 toolchain with `gcc` on PATH, and NSIS 3. Running Island requires the Microsoft Edge WebView2 Runtime.

From the repository root, install the GNU Rust toolchain and run the release script.

```powershell
rustup toolchain install stable-x86_64-pc-windows-gnu
pwsh -NoProfile -File .\source\build-release.ps1
```

If NSIS is outside PATH, pass `-MakensisPath "C:\Program Files (x86)\NSIS\makensis.exe"` to the script. Use `-KeepBuildCache` to retain compiled dependencies between builds.

The script checks release history, validates JavaScript, runs the Node and Rust tests, builds the app and packages two local outputs.

| Output | Purpose |
| --- | --- |
| `app/Island.exe` | Portable app. Keep `portable.txt` next to the executable to store data in `app/runtime-data/`. |
| `app/Island-1.3.1-Setup.exe` | Per-user Windows installer. |

Island allows one running instance. Exit the installed copy through its menu before launching the portable build.

## Run checks separately

```powershell
node --test source/tests/deskTools.test.mjs source/tests/releases.test.mjs
cargo +stable-x86_64-pc-windows-gnu test --locked --manifest-path source/src-tauri/Cargo.toml --lib --bin island
```

For the [Settings smoke test](source/tests/settings_window.py), use an isolated instance with Settings open and active. Run `python source/tests/settings_window.py <process-id>` with the Island process ID. The test moves the pointer and minimizes Settings.

## Project layout

- [Native app](source/src-tauri) contains Windows integrations, Tauri commands, configuration and the locked Rust dependencies.
- [Frontend](source/dist) contains the HTML, CSS and JavaScript loaded by Tauri. These files are build inputs. No npm build is required.
- [IPC reference](source/docs/IPC_API.md) describes the commands and events used by the frontend.
- [Installer](source/installer/island.nsi) defines the per-user install and uninstall flow.

## Release checklist

1. Add the new version and matching English and Russian notes at the top of [releases.json](source/releases.json). Preserve older entries for the Updates screen.
2. Update the version in Cargo.toml, Cargo.lock, tauri.conf.json, the NSIS script and the setup filename in build-release.ps1.
3. Run the release script and verify the portable and installed copies separately.

Remote updates require both `ISLAND_UPDATE_ENDPOINT` and `ISLAND_UPDATE_PUBLIC_KEY` at build time. Keep signing keys, provider credentials, user data and built executables outside Git.
