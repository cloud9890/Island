# Island (`v1.3.10`) — Tauri v2 IPC Contract

The tables document IPC commands and events used by the frontend bundles in `source/dist/assets`.

> The table lists the JavaScript wrappers. In this working copy, files_held defaults to the shelf and accepts an optional paths array. It returns objects with path and processes. Recording failures emit record:error with a message, and record:done is reserved for finalized files. Update commands return a configuration error when no signed release channel was supplied at build time.

## Media in 1.3.10

- `media_control` accepts `prev`, `previous`, `next`, `play`, `pause` and `toggle`. For toggle, `playing` is the intended playback state. Pass the displayed track key on transport and seek requests. A stale key or an unavailable control returns false. Windows accepting a command does not guarantee an actual track change.
- `media:update` carries metadata. `media:cover` carries the matching key and image data URL, and may arrive later or change again. Bootstrap includes the current cover. Clear artwork on a key change and ignore images for other tracks.
- When lyrics are enabled, `lyrics_get` tries the [LRCLIB track and search endpoints](https://lrclib.net/docs). Input includes song metadata and duration when available. A match can have synced lines, plain text, or an instrumental flag. A service failure rejects the request. A missing match returns `found: false`.

## On-demand windows

Only the panel is created automatically. Each secondary page calls `auxiliary_ready` once its listeners are registered. The command uses the calling WebView label. The first request waits for this signal for up to 12 seconds after creation. A timeout releases the unresponsive page so the next request can retry.

- Settings receives `settings:goto` once its listeners are ready. Closing hides the page and lowers its memory target. Native minimize and restore keep the page awake. The `island:parked` event folds the panel and disables input until Settings is minimized or closed.
- Panel requests wait for Settings to release input. The synchronous `report_island_rect` and `set_island_hidden` commands preserve page order. The rounded hit test controls mouse pass-through independently of rendering.
- Screenshots and recordings share the selection overlay. A full-screen screenshot bypasses it. The overlay releases its frame on exit and its WebView after 15 idle seconds.
- The editor receives `editor:load` after the selected path is set. `editor_image` returns a data URL string. Closing the editor releases the window.
- Desktop snow starts only when active and releases its WebView after five inactive seconds. Reopening a temporary window invalidates any pending release.

## MP4 audio in 1.3.4

`recordingSound` accepts `none` (default), `system`, `mic` and `both`. For record mode, `overlay:start` includes the saved `format` and `sound`. The selector displays the current source. `record_begin` uses the saved sound setting for MP4 and forces `none` for GIF. The `record:started` payload includes `startedAt`, `format` and the effective `sound`.

The recorder uses Windows shared-mode loopback for the default playback device and shared-mode input for the default microphone. It aligns stereo PCM packets using the Windows performance counter and encodes one 48 kHz AAC track. Combined mode gives each source half gain. A failure to open a selected device emits `record:error`.

## Recording in 1.3.3

The overlay sends normalized edges as a start and span on each axis. The recorder rounds the start and end to physical pixels. `record:started` sets the timer after encoder setup. The first `record_stop` timestamps the end of the recording and wakes the worker. `record:done.durationMs` excludes time spent saving the file. GIF stores durations in hundredths of a second, and MP4 pads odd frame dimensions to even sizes by extending the last row or column.

## Chat requests in 1.3.2

`ai_chat` and `ai_run` stream `ai:chunk` events. A provider failure emits `ai:error` and rejects the command. The frontend handles the first terminal signal for each request ID and releases its listeners. An empty reply offers Retry in chat and leaves the clipboard unchanged in quick actions.

`ai_cancel` stops waiting for the current HTTP request, including connection and response reads. Cancellation closes the UI immediately. A local CLI process already running can finish independently and its result is discarded.

## Release history in 1.3.1

The Settings window reads `news_get` once at startup. It returns `version`, `from` and a descending `releases` array. Each entry contains a version and matching `en` and `ru` lists from `source/releases.json`. The release notes are bundled with the executable and remain available when the update service is offline.

## Desktop tools in 1.3.0

- Smart Clipboard reads the full text from `clip_list`. Copy actions pass transformed text to `clip_set_text` and leave the original entry unchanged.
- `capture_start` accepts mode `ask`. The overlay calls `capture_region` with normalized x, y, width and height. The handler requires a valid selection on the cached frame and emits `capture:question` to Island with the cropped JPEG data URL. The chat panel uses `attach_data` to add it to the pending attachments. Only sending the draft starts the AI request.
- The dashboard uses `agents_now`, `agents:update` and `agents_connections`. Connection settings are under Live events.

## JavaScript command wrappers (172)

| Command Name | JS Wrapper Method | Payload Arguments |
|---|---|---|
| `agents_answer` | `agentsAnswer` | `{id:e,verdict:t,answers:n??null}` |
| `agents_connect` | `agentsConnect` | `{agent:e,on:t,beside:n}` |
| `agents_connections` | `agentsConnections` | `{}` |
| `agents_now` | `agentsNow` | `{}` |
| `ai_cancel` | `aiCancel` | `{id:e}` |
| `ai_chat` | `aiChat` | `{id:e,messages:t}` |
| `ai_key_set` | `aiKeySet` | `{key:e}` |
| `ai_key_status` | `aiKeyStatus` | `{}` |
| `ai_models` | `aiModels` | `{}` |
| `ai_run` | `aiRun` | `{id:e,system:t,prompt:n}` |
| `ai_test` | `aiTest` | `{}` |
| `attach_data` | `attachData` | `{name:e,data:t}` |
| `attach_paths` | `attachPaths` | `{paths:e}` |
| `attach_pick` | `attachPick` | `{}` |
| `attachments_prune` | `attachmentsPrune` | `{keep:e}` |
| `audio_devices` | `audioDevices` | `{}` |
| `audio_inputs` | `audioInputs` | `{}` |
| `audio_set_default` | `audioSetDefault` | `{id:e}` |
| `auto_hide_toggle` | `autoHideToggle` | `{}` |
| `bootstrap` | `bootstrap` | `{}` |
| `brightness_list` | `brightnessList` | `{}` |
| `brightness_set` | `brightnessSet` | `{id:e,level:Math.round(t)}` |
| `bt_devices` | `btDevices` | `{}` |
| `bt_switch` | `btSwitch` | `{id:e,on:t}` |
| `capture_cancel` | `captureCancel` | `{}` |
| `capture_region` | `captureRegion` | `{x:e,y:t,w:n,h:r,mode:i}` |
| `capture_region_drawn` | `captureRegionDrawn` | `{x:e,y:t,w:n,h:r,drawing:i}` |
| `capture_start` | `captureStart` | `{mode:e}` |
| `chat_get` | `chatGet` | `{}` |
| `chat_set` | `chatSet` | `{json:e}` |
| `chime` | `chime` | `{}` |
| `chime_try` | `chimeTry` | `{sound:e}` |
| `clip_clear` | `clipClear` | `{}` |
| `clip_current_text` | `clipCurrentText` | `{}` |
| `clip_delete` | `clipDelete` | `{id:e}` |
| `clip_list` | `clipList` | `{query:e}` |
| `clip_paste` | `clipPaste` | `{id:e,paste:t}` |
| `clip_pin` | `clipPin` | `{id:e,pinned:t}` |
| `clip_set_png` | `clipSetPng` | `{dataUrl:e}` |
| `clip_set_text` | `clipSetText` | `{text:e}` |
| `color_history` | `colorHistory` | `{}` |
| `color_patch` | `colorPatch` | `{x:e,y:t,radius:n}` |
| `color_pick` | `colorPick` | `{x:e,y:t}` |
| `controls_get` | `controlsGet` | `{}` |
| `controls_set` | `controlsSet` | `{what:e,on:t}` |
| `dictate_cancel` | `dictateCancel` | `{}` |
| `dictate_toggle` | `dictateToggle` | `{target:e}` |
| `editor_image` | `editorImage` | `{}` |
| `editor_open` | `editorOpen` | `{path:e}` |
| `editor_save` | `editorSave` | `{dataUrl:e,copy:t}` |
| `files_held` | `filesHeld` | `{}` |
| `files_search` | `filesSearch` | `{query:e}` |
| `files_warm` | `filesWarm` | `{}` |
| `fullscreen_hide_toggle` | `fullscreenHideToggle` | `{}` |
| `hotkey_recording` | `hotkeyRecording` | `{on:e}` |
| `hotkeys_check` | `hotkeysCheck` | `{}` |
| `installed_browsers` | `installedBrowsers` | `{}` |
| `launcher_add` | `launcherAdd` | `{paths:e}` |
| `launcher_add_link` | `launcherAddLink` | `{link:e,name:t,icon:n}` |
| `launcher_edit_link` | `launcherEditLink` | `{id:e,link:t,name:n,icon:r}` |
| `launcher_groups_get` | `launcherGroupsGet` | `{}` |
| `launcher_groups_set` | `launcherGroupsSet` | `{json:e}` |
| `launcher_hotkeys_get` | `launcherHotkeysGet` | `{}` |
| `launcher_hotkeys_set` | `launcherHotkeysSet` | `{json:e}` |
| `launcher_launch` | `launcherLaunch` | `{id:e}` |
| `launcher_link_icon` | `launcherLinkIcon` | `{link:e}` |
| `launcher_list` | `launcherList` | `{}` |
| `launcher_pick_icon` | `launcherPickIcon` | `{}` |
| `launcher_remove` | `launcherRemove` | `{id:e}` |
| `license_activate` | `licenseActivate` | `{key:e}` |
| `license_copy_key` | `licenseCopyKey` | `{}` |
| `license_remove` | `licenseRemove` | `{}` |
| `license_status` | `licenseStatus` | `{}` |
| `lyrics_get` | `lyricsGet` | `{artist:e,title:t,album:n,durationMs:r}` |
| `media_control` | `mediaControl` | `{action,playing,key}` |
| `media_pick` | `mediaPick` | `{id:e}` |
| `media_rename` | `mediaRename` | `{appId:e,name:t}` |
| `media_seek` | `mediaSeek` | `{ms,key}` |
| `media_sources` | `mediaSources` | `{}` |
| `mic_toggle` | `micToggle` | `{}` |
| `mixer_list` | `mixerList` | `{}` |
| `mixer_set` | `mixerSet` | `{id:e,level:t,mute:n}` |
| `monitors_list` | `monitorsList` | `{}` |
| `news_get` | `newsGet` | `{}` |
| `news_told` | `newsTold` | `{}` |
| `note_folders_get` | `noteFoldersGet` | `{}` |
| `note_folders_set` | `noteFoldersSet` | `{json:e}` |
| `note_get` | `noteGet` | `{}` |
| `note_set` | `noteSet` | `{text:e}` |
| `notifications_access` | `notificationsAccess` | `{}` |
| `notifications_request` | `notificationsRequest` | `{}` |
| `obs_password_set` | `obsPasswordSet` | `{password:e}` |
| `obs_password_status` | `obsPasswordStatus` | `{}` |
| `obs_state` | `obsState` | `{}` |
| `ocr_file` | `ocrFile` | `{path:e}` |
| `open_captures` | `openCaptures` | `{kind:e}` |
| `open_path` | `openPath` | `{path:e,reveal:t,elevated:n}` |
| `open_programs` | `openPrograms` | `{}` |
| `open_settings` | `openSettings` | `{section:e??null}` |
| `open_task_manager` | `openTaskManager` | `{}` |
| `overlay_left` | `overlayLeft` | `{token:e}` |
| `palette_apps` | `paletteApps` | `{}` |
| `palette_icon` | `paletteIcon` | `{path:e}` |
| `palette_recent` | `paletteRecent` | `{}` |
| `phone_allow` | `phoneAllow` | `{}` |
| `phone_firewall` | `phoneFirewall` | `{}` |
| `phone_renew` | `phoneRenew` | `{}` |
| `phone_send` | `phoneSend` | `{paths:e}` |
| `phone_start` | `phoneStart` | `{}` |
| `phone_state` | `phoneState` | `{}` |
| `phone_stop` | `phoneStop` | `{}` |
| `phone_unsend` | `phoneUnsend` | `{id:e}` |
| `pick_sound` | `pickSound` | `{}` |
| `picker_size` | `pickerSize` | `{}` |
| `player_volume` | `playerVolume` | `{}` |
| `player_volume_set` | `playerVolumeSet` | `{level:e,mute:t}` |
| `power_action` | `powerAction` | `{action:e}` |
| `power_schedule` | `powerSchedule` | `{restart:e,seconds:t}` |
| `prtsc_taken` | `prtscTaken` | `{}` |
| `quit` | `quit` | `{}` |
| `rates` | `rates` | `{}` |
| `record_begin` | `recordBegin` | `{x:e,y:t,w:n,h:r,format:i}` |
| `record_start` | `recordStart` | `{}` |
| `record_stop` | `recordStop` | `{}` |
| `release_focus` | `releaseFocus` | `{}` |
| `reminders_get` | `remindersGet` | `{}` |
| `reminders_set` | `remindersSet` | `{json:e}` |
| `report_island_rect` | `reportRect` | `{x:e,y:t,w:n,h:r,expanded:i,tucked:a,through:o}` |
| `restart_island` | `restartIsland` | `{}` |
| `run_shell` | `runShell` | `{shell:e,command:t}` |
| `runs_as_admin` | `runsAsAdmin` | `{}` |
| `set_island_hidden` | `setIslandHidden` | `{hidden:e}` |
| `settings_get` | `settingsGet` | `{}` |
| `settings_set` | `settingsSet` | `{settings:e}` |
| `shelf_add` | `shelfAdd` | `{paths:e}` |
| `shelf_clear` | `shelfClear` | `{}` |
| `shelf_list` | `shelfList` | `{}` |
| `shelf_remove` | `shelfRemove` | `{id:e}` |
| `stt_key_set` | `sttKeySet` | `{key:e}` |
| `stt_key_status` | `sttKeyStatus` | `{}` |
| `stt_test` | `sttTest` | `{}` |
| `system_load` | `systemLoad` | `{}` |
| `take_focus` | `takeFocus` | `{}` |
| `theme_flip` | `themeFlip` | `{}` |
| `through_toggle` | `throughToggle` | `{}` |
| `timer_get` | `timerGet` | `{}` |
| `timer_set` | `timerSet` | `{json:e}` |
| `update_check` | `updateCheck` | `{}` |
| `update_install` | `updateInstall` | `{}` |
| `upload_image` | `uploadImage` | `{path:e}` |
| `volume_mute_toggle` | `volumeMuteToggle` | `{}` |
| `volume_set` | `volumeSet` | `{level:e}` |
| `volume_step` | `volumeStep` | `{delta:e}` |
| `vpn_chip` | `vpnChip` | `{}` |
| `vpn_refresh` | `vpnRefresh` | `{}` |
| `vpn_toggle_now` | `vpnToggle` | `{}` |
| `weather_get` | `weatherGet` | `{}` |
| `weather_refresh` | `weatherRefresh` | `{}` |
| `weather_search` | `weatherSearch` | `{query:e}` |
| `web_ai_browser` | `webAiBrowser` | `{service:e}` |
| `web_ai_embed` | `webAiEmbed` | `{service:e,...t,focus:n,word:++Se}` |
| `web_ai_hide` | `webAiHide` | `{word:++Se}` |
| `web_ai_open` | `webAiOpen` | `{service:e??null}` |
| `web_ai_permissions_reset` | `webAiPermissionsReset` | `{service:e??null}` |
| `web_ai_popped` | `webAiPopped` | `{}` |
| `web_ai_window` | `webAiWindow` | `{service:e}` |
| `web_ai_window_close` | `webAiWindowClose` | `{}` |
| `web_ai_window_show` | `webAiWindowShow` | `{}` |
| `whatsnew_clip` | `whatsnewClip` | `{version:e,name:t,lang:n}` |
| `wifi_join` | `wifiJoin` | `{ssid:e,password:t}` |
| `wifi_leave` | `wifiLeave` | `{}` |
| `wifi_networks` | `wifiNetworks` | `{}` |

## Frontend event subscriptions (78)

| Event Name | Subscribing Bundle(s) |
|---|---|
| `agents:ask` | `island-BIvltLhM.js` |
| `agents:ask-done` | `island-BIvltLhM.js` |
| `agents:card` | `island-BIvltLhM.js` |
| `agents:update` | `island-BIvltLhM.js` |
| `ai:chunk` | `Liquid-B0G64ooe.js` |
| `ai:done` | `Liquid-B0G64ooe.js` |
| `ai:error` | `Liquid-B0G64ooe.js` |
| `audio:state` | `island-BIvltLhM.js` |
| `bt:came` | `island-BIvltLhM.js` |
| `bt:devices` | `island-BIvltLhM.js` |
| `bt:low` | `island-BIvltLhM.js` |
| `capture:done` | `island-BIvltLhM.js` |
| `capture:error` | `island-BIvltLhM.js` |
| `capture:question` | `island-BIvltLhM.js` |
| `clipboard:new` | `island-BIvltLhM.js` |
| `cursor:near` | `island-BIvltLhM.js` |
| `desktop:virtual` | `island-BIvltLhM.js` |
| `dictation:done` | `island-BIvltLhM.js` |
| `dictation:error` | `island-BIvltLhM.js` |
| `dictation:level` | `island-BIvltLhM.js` |
| `dictation:state` | `island-BIvltLhM.js` |
| `downloads:done` | `island-BIvltLhM.js` |
| `downloads:update` | `island-BIvltLhM.js` |
| `editor:load` | `editor-2C2Eogkv.js` |
| `fullscreen` | `island-BIvltLhM.js` |
| `hotkeys:problems` | `settings-CgqUxvTH.js` |
| `hover` | `island-BIvltLhM.js` |
| `input:caps` | `island-BIvltLhM.js` |
| `input:lang` | `island-BIvltLhM.js` |
| `input:layout` | `island-BIvltLhM.js` |
| `island:blur` | `island-BIvltLhM.js` |
| `island:desktop` | `island-BIvltLhM.js` |
| `island:edge` | `island-BIvltLhM.js` |
| `island:force-close` | `island-BIvltLhM.js` |
| `island:keep` | `island-BIvltLhM.js` |
| `island:note` | `island-BIvltLhM.js` |
| `island:palette` | `island-BIvltLhM.js` |
| `island:parked` | `island-BIvltLhM.js` |
| `island:shy` | `island-BIvltLhM.js` |
| `island:toggle` | `island-BIvltLhM.js` |
| `island:warn` | `island-BIvltLhM.js` |
| `launcher:changed` | `island-BIvltLhM.js` |
| `license:changed` | `island-BIvltLhM.js`, `settings-CgqUxvTH.js` |
| `license:needed` | `island-BIvltLhM.js` |
| `mascot:look` | `island-BIvltLhM.js` |
| `mascot:sleep` | `island-BIvltLhM.js` |
| `media:bands` | `island-BIvltLhM.js` |
| `media:cover` | `island-BIvltLhM.js` |
| `media:level` | `island-BIvltLhM.js` |
| `media:update` | `island-BIvltLhM.js` |
| `notify:new` | `island-BIvltLhM.js` |
| `obs:state` | `island-BIvltLhM.js` |
| `outside-click` | `island-BIvltLhM.js` |
| `overlay:leave` | `overlay-snaBrnZ6.js` |
| `overlay:start` | `overlay-snaBrnZ6.js` |
| `phone:got` | `island-BIvltLhM.js` |
| `phone:state` | `island-BIvltLhM.js` |
| `phone:taken` | `island-BIvltLhM.js` |
| `power:update` | `island-BIvltLhM.js` |
| `privacy:update` | `island-BIvltLhM.js` |
| `record:done` | `island-BIvltLhM.js` |
| `record:error` | `island-BIvltLhM.js` |
| `record:started` | `island-BIvltLhM.js` |
| `settings:changed` | `island-BIvltLhM.js`, `settings-CgqUxvTH.js`, `type-CQUtAWiw.js` |
| `settings:goto` | `settings-CgqUxvTH.js` |
| `settings:hotkey` | `settings-CgqUxvTH.js` |
| `shelf:changed` | `island-BIvltLhM.js` |
| `system:load` | `island-BIvltLhM.js` |
| `update:available` | `island-BIvltLhM.js` |
| `update:none` | `island-BIvltLhM.js` |
| `update:progress` | `island-BIvltLhM.js` |
| `vpn:choose` | `island-BIvltLhM.js` |
| `vpn:update` | `island-BIvltLhM.js` |
| `weather:error` | `island-BIvltLhM.js` |
| `weather:update` | `island-BIvltLhM.js` |
| `webai:active` | `island-BIvltLhM.js` |
| `webai:open` | `island-BIvltLhM.js` |
| `webai:popped` | `island-BIvltLhM.js` |
