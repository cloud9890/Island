# Island 1.3.4 audio verification

## Results

- All 34 existing Rust tests and six Node tests passed. The 21 JavaScript modules passed syntax checks.
- The Windows default playback and microphone endpoints each accepted the recorder's 48 kHz, 16-bit stereo format with a 96,000-frame buffer. The device check opened and closed the endpoints without starting either stream.
- Three 3-second synthetic videos used Island's PCM mixer and Windows Media Foundation encoder. FFmpeg decoded each file as H.264 video with a stereo AAC-LC track at 48 kHz. Each decoded track lasted about 3.008 seconds.

| Synthetic input | Strongest frequencies in both decoded channels |
| --- | --- |
| Computer only | 440 Hz at −13.4 dBFS |
| Microphone only | 660 Hz at −13.4 dBFS |
| Both | 440 Hz and 660 Hz, each at −19.4 dBFS |

The combined signal retained both tones at the expected half gain. The samples bypassed live capture. No real microphone or playback audio was recorded. Live synchronization, physical device changes and the desktop recording UI remain unverified.
