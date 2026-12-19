# Windows stability and media

The comparison baseline for this release is [Island 1.3.9](https://github.com/cloud9890/Island/releases/tag/v1.3.9). Version 1.3.10 includes the following safeguards.

## Playback

- Automatic selection favors a playing session. A source picked by the user takes precedence. The panel sends the visible track key with transport requests to avoid controlling another player during a switch. A global media key is only a fallback for the current Windows session.
- The player checks for late artwork after a title change. If Chrome provides only its fallback icon, the panel can show a neutral placeholder. Image filtering is heuristic.
- With lyrics enabled, Island sends track metadata to [LRCLIB](https://lrclib.net/docs). Exact matches come first. A search can recover missing or plain-only results using cleaned metadata. When the runtime differs by several seconds, the expanded player can show plain text instead of poorly timed scrolling. Some tracks have no published lyrics.

## Diagnostics

The optional PowerShell 7 command below samples an already running Island process. It starts no app and does not change playback, Settings or volume.

```powershell
pwsh -NoProfile -File .\source\Measure-Island.ps1 -Minutes 30 -IntervalSeconds 5
```

For multiple instances add `-IslandProcessId` followed by the intended PID. The local CSV in `scratch` contains UTC time, elapsed time, process and handle counts, CPU usage as a share of logical processors, private memory and summed working sets. Only Island and descendant WebView2 processes are included. Working sets can include shared pages more than once. CPU from a process that exits between samples may be missed.

`PrivateChangeMiB` compares a recent average with the first sample window. Each window is about one minute with at least three samples. Warm up the app before comparing versions. Use the same monitor, scale, profile, media and idle intervals. Investigate persistent growth after repeated returns to idle. A higher reading alone cannot establish a leak.

## Crash recovery

Settings writes use a temporary file and replacement in the data directory. A valid previous save is kept in `.island-backup-settings.json`. If the main file cannot be loaded, startup tries this backup before falling back to defaults. After recovery the most recent edit may be missing. Back up the data directory before manual recovery.

The local `island.log` records panic time, version, thread and source location. At startup, logs of at least 2 MiB rotate to `island.previous.log`. Review logs before sharing them. They can include diagnostic messages from WebView2.

## 1.3.10 verification

The Windows x64 build passed the existing 34 Rust and 6 Node tests. Both packages contained the same release executable. Live playback across multiple players, the Settings smoke check, backup recovery and extended resource monitoring remain unverified for this release.

## Windows release checklist

Record build version, display scale, media source, duration, observations and any skipped checks. Use the existing [Settings smoke check](../tests/settings_window.py) with an isolated instance. The smoke check moves the cursor and minimizes Settings.

- [ ] Run existing Node and Rust suites. Review the native and JavaScript diagnostics for newly introduced findings.
- [ ] Minimize, restore and close Settings. Check the desktop under the former window and the margins around the panel. Reopen and verify edits.
- [ ] Switch tabs quickly and compare reduced motion with normal motion. Check keyboard focus and click-through after a shortcut.
- [ ] Try Previous, Next, pause and seek in the folded and expanded players. Include two simultaneous sources and a manually selected source. Confirm the intended player receives one command.
- [ ] Change tracks rapidly in Chrome. Check delayed covers, missing covers, title changes, synced lyrics, plain-only results, and the no-match state.
- [ ] Compare private memory, CPU and handles against 1.3.9 during repeated panel cycles and an extended idle period. Check for unexpected exits and panic logs.
- [ ] For an authorized release, verify both packages, their checksums, and their behavior with isolated local data.
