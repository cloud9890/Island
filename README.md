# Island for Windows

Island is a Windows desktop utility built with Rust, Tauri 2 and WebView2. Its floating panel brings together media controls, a file shelf, screen capture and recording, clipboard tools, screen questions and live coding agent activity.

[Download Island 1.3.10 for Windows x64](https://github.com/cloud9890/Island/releases/tag/v1.3.10) as an installer or a portable ZIP.

Version **1.3.10** targets the displayed media session, rechecks delayed artwork and adds a fallback search for lyrics. See [media and stability notes](source/docs/STABILITY.md).

Version **1.3.9** simplifies panel animations, saves quick edits in order and fixes position, transparency and fullscreen preferences. Closing Settings preserves drafts and lowers the memory target without suspending the page. See the [stability review](STABILITY-REVIEW.md) for verification and open items.

Version **1.3.8** kept the folded Island visible and click-through while Settings was open and kept Settings awake when minimized.

Version **1.3.7** introduced on-demand loading for Settings, the capture selector, the screenshot editor and desktop snow.

Version **1.3.6** puts live previews beside the controls in wide Settings windows. Version **1.3.5** separates Settings from the floating panel and adds smoother transitions. Version **1.3.4** adds computer and microphone audio to MP4 screen recordings. See the [release notes](source/releases.json) and [audio verification report](TEST-REPORT-1.3.4.md).

## Record with sound

Open **Island Settings → Clipboard**, set **Screen recording format** to **MP4**, then choose **Sound in the recording**.

| Selection | MP4 audio |
| --- | --- |
| No sound (default) | Video only |
| Computer | Playback from the default Windows output |
| Microphone | Input from the default Windows microphone |
| Computer + mic | Both sources mixed into one stereo track |

Press **Ctrl+Alt+R** (default) to open the selector. Check the sound label before dragging over a region. A click records the full virtual desktop. Press the shortcut again to stop and save. GIF recordings are always silent.

The app uses the default devices at recording start. If a selected device is unavailable, check the Windows defaults and microphone permissions before trying again. Headphones help prevent speaker sound from also reaching the microphone.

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
| `app/Island-1.3.10-Setup.exe` | Per-user Windows installer. |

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
4. Record the [Windows stability checklist](source/docs/STABILITY.md) results alongside the test counts, with any unverified items explicitly marked.
5. Verify the version and hashes of the installer and portable ZIP against the release commit before publishing.

Remote updates require both `ISLAND_UPDATE_ENDPOINT` and `ISLAND_UPDATE_PUBLIC_KEY` at build time. Keep signing keys, provider credentials, user data and built executables outside Git.
