//! Module `src/record_audio.rs` — DPI-aware display bounds and audio capture preparation.

use windows::Win32::Foundation::POINT;
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MonitorFromPoint, MONITORINFO, MONITOR_DEFAULTTONEAREST,
};
use windows::Win32::UI::HiDpi::{
    SetThreadDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};

pub fn ensure_per_monitor_dpi() {
    unsafe {
        let _ = SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
}

pub fn monitor_rect_at(x: i32, y: i32) -> (i32, i32, i32, i32) {
    ensure_per_monitor_dpi();
    unsafe {
        let hmon = MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONEAREST);
        let mut mi = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if GetMonitorInfoW(hmon, &mut mi).as_bool() {
            let r = mi.rcMonitor;
            return (r.left, r.top, r.right - r.left, r.bottom - r.top);
        }
    }
    (0, 0, 1920, 1080)
}

// Audio and video run on the same COM-initialized recorder thread. WASAPI
// buffers each endpoint independently while the video encoder is busy.
use crate::mp4::Mp4;
use std::collections::VecDeque;
use windows::Win32::Media::Audio::*;
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_ALL};
use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};

const RATE: i64 = 48_000;
const SECOND: i64 = 10_000_000;
const LOOKAHEAD: u64 = 4_800;

fn qpc_time() -> windows::core::Result<i64> {
    let mut counter = 0;
    let mut frequency = 0;
    unsafe {
        QueryPerformanceFrequency(&mut frequency)?;
        QueryPerformanceCounter(&mut counter)?;
    }
    Ok((i128::from(counter) * i128::from(SECOND) / i128::from(frequency)) as i64)
}

struct Endpoint {
    reader: IAudioCaptureClient,
    client: IAudioClient,
    label: &'static str,
    next: Option<i64>,
    level: i32,
}

impl Endpoint {
    fn open(mic: bool, level: u32) -> Result<Self, String> {
        let label = if mic { "Microphone" } else { "Computer audio" };
        let initialize = || -> windows::core::Result<Self> {
            unsafe {
                let devices: IMMDeviceEnumerator =
                    CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
                let device = devices
                    .GetDefaultAudioEndpoint(if mic { eCapture } else { eRender }, eConsole)?;
                let client: IAudioClient = device.Activate(CLSCTX_ALL, None)?;
                // Let the Windows shared-mode mixer convert each device's native
                // rate and channel layout to the same interleaved stereo format.
                let pcm = WAVEFORMATEX {
                    wFormatTag: WAVE_FORMAT_PCM as u16,
                    nChannels: 2,
                    nSamplesPerSec: RATE as u32,
                    nAvgBytesPerSec: RATE as u32 * 4,
                    nBlockAlign: 4,
                    wBitsPerSample: 16,
                    cbSize: 0,
                };
                let flags = AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM
                    | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY
                    | if mic { 0 } else { AUDCLNT_STREAMFLAGS_LOOPBACK };
                client.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, 2 * SECOND, 0, &pcm, None)?;
                let reader = client.GetService::<IAudioCaptureClient>()?;
                Ok(Self {
                    reader,
                    client,
                    label,
                    next: None,
                    level: level.min(100) as i32,
                })
            }
        };
        initialize().map_err(|err| {
            let hint = if mic {
                "Check the default input device and microphone access in Windows."
            } else {
                "Check the default playback device in Windows."
            };
            format!("{label} is unavailable. {hint} {err}")
        })
    }

    fn drain(&mut self, origin: i64, mix: &mut Mix) -> windows::core::Result<()> {
        unsafe {
            while self.reader.GetNextPacketSize()? != 0 {
                let mut data = std::ptr::null_mut();
                let (mut count, mut flags, mut timestamp) = (0, 0, 0);
                self.reader.GetBuffer(
                    &mut data,
                    &mut count,
                    &mut flags,
                    None,
                    Some(&mut timestamp),
                )?;
                if count == 0 {
                    break;
                }
                // Consume the packet before releasing it. A silent packet can have
                // a null data pointer, and its clock must still advance.
                let silent = flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0 || data.is_null();
                let samples = if silent {
                    None
                } else {
                    Some(std::slice::from_raw_parts(data, count as usize * 4))
                };
                let uncertain =
                    timestamp == 0 || flags & AUDCLNT_BUFFERFLAGS_TIMESTAMP_ERROR.0 as u32 != 0;
                let measured = if uncertain {
                    self.next.unwrap_or(mix.written as i64)
                } else {
                    ((i128::from(timestamp) - i128::from(origin)) * i128::from(RATE)
                        / i128::from(SECOND)) as i64
                };
                // Keep packets contiguous across small clock jitter but retain
                // real gaps when the playback device has stopped producing data.
                let start = self
                    .next
                    .filter(|next| next.abs_diff(measured) < 96)
                    .unwrap_or(measured);
                self.next = Some(start + i64::from(count));
                if let Some(bytes) = samples {
                    mix.add(start, bytes, self.level);
                }
                self.reader.ReleaseBuffer(count)?;
            }
        }
        Ok(())
    }
}

impl Drop for Endpoint {
    fn drop(&mut self) {
        unsafe {
            let _ = self.client.Stop();
        }
    }
}

#[derive(Default)]
struct Mix {
    written: u64,
    pending: VecDeque<[i32; 2]>,
}

impl Mix {
    fn add(&mut self, first: i64, bytes: &[u8], level: i32) {
        let offset = first - self.written as i64;
        let skip = (-offset).max(0) as usize;
        let begin = offset.max(0) as usize;
        if skip >= bytes.len() / 4 || begin > RATE as usize * 4 {
            return;
        }
        let samples = &bytes[skip * 4..];
        let end = begin + samples.len() / 4;
        if self.pending.len() < end {
            self.pending.resize(end, [0; 2]);
        }
        for (dst, src) in self
            .pending
            .range_mut(begin..end)
            .zip(samples.chunks_exact(4))
        {
            dst[0] += i32::from(i16::from_le_bytes([src[0], src[1]])) * level;
            dst[1] += i32::from(i16::from_le_bytes([src[2], src[3]])) * level;
        }
    }

    fn write_until(&mut self, writer: &Mp4, end: u64, both: bool) -> Result<(), String> {
        // Fill quiet intervals with silence instead of shifting later audio.
        while self.written < end {
            let count = (end - self.written).min(2048) as usize;
            let mut frames = [[0i16; 2]; 2048];
            for dst in &mut frames[..count] {
                if let Some(pair) = self.pending.pop_front() {
                    *dst = pair.map(|v| {
                        // Preserve the headroom of the selected mix.
                        let value = v / if both { 200 } else { 100 };
                        value.clamp(i16::MIN as i32, i16::MAX as i32) as i16
                    });
                }
            }
            writer
                .audio(self.written, &frames[..count])
                .map_err(|e| format!("Cannot encode MP4 audio. {e}"))?;
            self.written += count as u64;
        }
        Ok(())
    }
}

pub struct RecordingAudio {
    endpoints: Vec<Endpoint>,
    origin: i64,
    mix: Mix,
    combined: bool,
}

impl RecordingAudio {
    pub fn start(
        mode: &str,
        system_level: u32,
        mic_level: u32,
        offset: i64,
    ) -> Result<Self, String> {
        let mut endpoints = Vec::new();
        if system_level != 0 && matches!(mode, "system" | "both") {
            endpoints.push(Endpoint::open(false, system_level)?);
        }
        if mic_level != 0 && matches!(mode, "mic" | "both") {
            endpoints.push(Endpoint::open(true, mic_level)?);
        }
        if endpoints.is_empty() {
            return Err("Unknown recording audio source".into());
        }
        for input in &endpoints {
            unsafe { input.client.Start() }
                .map_err(|e| format!("Cannot start {}. {e}", input.label))?;
        }
        // Reopen devices on resume. Map new packet timestamps onto the
        // first unwritten sample, without any wall time spent paused.
        let origin = qpc_time().map_err(|e| e.to_string())? - offset;
        let written = (offset as u64 * RATE as u64) / SECOND as u64;
        Ok(Self {
            endpoints,
            origin,
            // Muting one channel must not raise the level of the other.
            combined: mode == "both",
            mix: Mix {
                written,
                pending: VecDeque::new(),
            },
        })
    }

    pub fn write(&mut self, writer: &Mp4, ticks: i64, last: bool) -> Result<(), String> {
        for input in &mut self.endpoints {
            input
                .drain(self.origin, &mut self.mix)
                .map_err(|e| format!("{} capture failed. {e}", input.label))?;
        }
        let end = (ticks as u64 * RATE as u64) / SECOND as u64;
        // Keep 100 ms for packets that arrive later from the other endpoint.
        let until = if last {
            end.max(1)
        } else {
            end.saturating_sub(LOOKAHEAD)
        };
        self.mix.write_until(writer, until, self.combined)
    }
}
