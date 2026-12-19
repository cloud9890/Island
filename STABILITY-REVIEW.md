# Island 1.3.9 stability review

**Windows x64 release.** The installer and portable ZIP contain the same verified executable. The full desktop verification checklist remains open.

## What the evidence shows

The earlier isolated 1.3.8 session showed a Bluetooth notification widening the folded panel while Settings was open. It did not reproduce a constant once-per-second change. A minimize and restore exercise on an intermediate candidate exposed a shadowed timer variable in the close handler. That handler has since changed. The user reported that 1.3.9 was working well after the build. The earlier observations apply to the intermediate versions.

The history contains snapshots at 1.3.1, 1.3.6 and 1.3.8. Several changes landed together. A single originating commit for all reports cannot be identified from these snapshots.

## Changes by symptom

| Symptom or risk | Source finding and change |
| --- | --- |
| Blank or overlapping controls during switches | The panel delayed its first content by a frame and kept exiting elements mounted. One active tab now renders immediately. The outer shell keeps its size animation. The preview also drops its overlapping blur transition. |
| Settings clicks and rapid reopen | Native minimize and restore govern panel input. A shortcut waits for Settings to release it. Closing keeps the WebView alive with painting disabled and a lower memory target. Removing asynchronous suspension may increase hidden memory use. |
| Transparent desktop areas intercepting input | Mouse pass-through follows the rounded content bounds, with a separate hover margin. The native clipping region and frame changes for ordinary pointer crossings were removed. The hit test still uses a sampled pointer position. |
| Through mode and display preferences | The panel applies opacity once. Through mode follows the folded state. The horizontal position uses a percentage of available travel. Fullscreen behavior respects the hide setting, app exceptions and top-edge reveal. |
| Reverted or repeated edits | The Settings page sends ordered patches. Hotkey changes save before publishing. OBS refreshes wait for the preceding request and stop scheduling when hidden. |
| Unstable player and stale weather | Media snapshots are serialized. Missing status has a short grace period. Startup responses and old cover-color results cannot replace newer media events. Weather refreshes check the selected location. |
| Stale work | Removed four internal commands covering tall-panel polling, page scale, notch height and duplicate startup navigation. The panel releases its document listener, timers and synchronous store subscription on teardown. |

## Scope and checks

Ten automated searches covered the 93 tracked text files with targeted manual review of the relevant control flow. The searches covered text integrity, retired code, animation and layout, timers, subscriptions, IPC, error handling, synchronization, resource lifetime and release references. Five binary assets were excluded from source analysis. The frontend includes bundled libraries and minified application code.

- 34 Rust tests and 6 Node tests passed. These cover settings normalization, native style flags, proximity calculations, hotkeys, desk tools, version history and other existing checks.
- All 23 JavaScript modules parsed. Node linked 58 static imports without running the WebViews. All 172 shared JavaScript command wrappers have native handlers.
- Clippy completed with 40 warnings. The JavaScript lint comparison includes bundled dependencies. Existing warnings remain.
- The release build passed all 40 tests. The installer payload and ZIP contents were checked against the release executable. No final RAM benchmark was performed.

## Remaining Windows verification

Use an isolated profile with a single overlay. Compare against 1.3.8 with the same display settings and media sources.

1. With the pointer away, watch idle, playing and paused states for at least a minute each. Check that the pill stays stable between real status changes.
2. Exercise the existing Windows Settings smoke check. Repeat minimize, taskbar restore, close and rapid reopen. Check clicks inside the former Settings rectangle and just outside the panel.
3. Switch tabs quickly while typing, use a shortcut with Settings open, and verify a modal file picker retains focus. Confirm no stale control receives input.
4. Check through mode, edge reveal, fullscreen exceptions and reduced motion. Verify horizontal positioning on monitors with different scaling.
5. Compare the process tree's private memory and working set before Settings opens, after close, and after repeated reopen cycles. Check for retained growth and display glitches together.
