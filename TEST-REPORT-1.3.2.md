# Island 1.3.2 verification

Checked on Windows x64 on 15 December 2026.

## Automated checks

- The release build passed 11 Rust library tests and 23 binary tests. These cover Unicode stream decoding, screenshot cropping, invalid selections and other Windows integrations.
- Six Node tests passed, including the screen question workflow and bilingual release history. All 21 JavaScript modules passed syntax checks.

## Interactive checks with simulated events

The [1.3.1 report](TEST-REPORT-1.3.1.md) recorded an unhandled rejection after a failed AI request. The native command both emitted an error event and rejected its promise. The frontend used to observe only the event.

| Interaction | Observed result |
| --- | --- |
| Deliver an offline error event and reject the same command | The chat handler reported one failure and removed all listeners. |
| Retry with a streamed reply | The reply appeared once and the handler completed once. |
| Resolve the command before the final Unicode chunk | The handler appended the missing suffix once. |
| Stop during listener registration | No command started and no listener remained. |
| Stop an active request and deliver a late result | The frontend requested cancellation and ignored the late result. |
| Return an empty reply | The handler reported an error instead of finishing with blank output. |
| Ask about the screen with six files attached | The handler kept the draft and showed the attachment limit before selection. |
| Reject capture startup | Chat reopened with the error and the existing question. |

## Coverage limits

The interactive checks used the production JavaScript modules with simulated command results and events. The installed app stayed open. This run did not exercise live AI providers, the packaged WebView, a real network cancellation, clipboard contention or an installation. Stopping a local CLI request discards its answer but can leave the external process running until it finishes.
