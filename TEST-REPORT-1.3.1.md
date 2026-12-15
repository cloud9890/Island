# Island 1.3.1 desktop feature checks

Tested on Windows on 15 December 2026 at 125% display scale. The installed and portable executables matched SHA-256 `BF96377D8E2E3DBAE60D1CC189BC97B60B47E0FDEC259B9B1221CA5AC6122D15`. Tests ran against the portable executable with isolated settings, SQLite and WebView2 data. The installed app was exited through its menu before testing. The original installed executable was restarted and verified responsive after the test.

## Results

| Area | Observed behavior |
| --- | --- |
| Smart Clipboard | History actions produced the expected cleaned URL, URL domain, email domain, RGB, HEX, formatted and minified JSON, phone number, trimmed spaces and single-line text. The JSON integer 9007199254740993 stayed exact. The seven original synthetic entries stayed intact. |
| Screen selection | A click without dragging left selection open. Escape canceled without an attachment or request. A 280 × 160 drag on a local test image produced a JPEG with those dimensions and the expected center color. No separate screenshot appeared in the captures directory. |
| Screen question | Selecting Extract the text filled the draft. No request arrived before Send. The loopback server then received one image and the matching prompt. A streamed Unicode response appeared in chat and was saved in history. |
| Attachment limits | Three successive captures preserved a typed question. A fourth attempt showed the three-image limit. Removing all three cleared the pending images and left only the previously sent image in the attachment store. |
| AI agent dashboard | Synthetic events arrived through the real --agent-hook interface for Claude Code, Codex and OpenCode. Working, Waiting and Done each showed the correct project. All showed three sessions. SessionEnd cleared the list. A second completed session disappeared automatically after about 30 seconds. Settings opened Live events. |
| Command palette | Search found both AI agent dashboard and Ask about my screen. The screen command launched the native selector. |
| Settings and release notes | Windows routed the minimize target to Settings after hovering over Island. The window minimized and released input at three points. Updates showed 1.3.1 and entries for 1.3.0 and 1.2.0. |
| Automated checks | All six Node tests passed, including JSON, URL, color, text, session expiration, draft behavior and bilingual release history. |

## Finding

With the local AI endpoint offline, chat showed an error and Retry. After the endpoint was started, Retry resent the matching prompt and displayed the reply. The failed request also produced a JavaScript unhandled rejection in the log. The app remained responsive. This is an outstanding error-handling issue.

## Coverage limits

The local AI server checked the request and returned a controlled response. It did not test recognition quality or an external provider. The three hook sources were simulated through the executable. No developer tool was reconfigured. The isolated copy displayed Reconnect for hooks associated with another executable.
