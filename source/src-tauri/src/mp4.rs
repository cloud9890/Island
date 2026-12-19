//! H.264 in an MP4 container, using the Windows Media Foundation encoder.
use std::path::Path;
use windows::core::{Result, HSTRING};
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_MULTITHREADED};

// The recorder owns a dedicated thread. Keep COM and MF alive until the
// writer (the first field in Mp4) and all of its samples have been dropped.
struct Runtime;

impl Runtime {
    fn start() -> Result<Self> {
        unsafe {
            CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
            if let Err(e) = MFStartup(MF_VERSION, MFSTARTUP_FULL) {
                CoUninitialize();
                return Err(e);
            }
        }
        Ok(Self)
    }
}

impl Drop for Runtime {
    fn drop(&mut self) {
        unsafe {
            let _ = MFShutdown();
            CoUninitialize();
        }
    }
}

pub struct Mp4 {
    writer: IMFSinkWriter,
    _runtime: Runtime,
    stream: u32,
    audio_stream: Option<u32>,
    width: usize,
    height: usize,
}

impl Mp4 {
    #[cfg(test)]
    pub fn new(path: &Path, width: u32, height: u32, fps: u32, high: bool) -> Result<Self> {
        Self::open(
            path,
            width,
            height,
            fps,
            if high { "high" } else { "normal" },
            false,
        )
    }

    pub fn open(
        path: &Path,
        width: u32,
        height: u32,
        fps: u32,
        quality: &str,
        audio: bool,
    ) -> Result<Self> {
        let runtime = Runtime::start()?;
        let w = width.next_multiple_of(2);
        let h = height.next_multiple_of(2);
        let divisor = match quality {
            "compact" => 20,
            "high" => 6,
            _ => 12,
        };
        let bitrate = (u64::from(w) * u64::from(h) * u64::from(fps) / divisor)
            .clamp(400_000, 48_000_000) as u32;
        unsafe {
            let writer = MFCreateSinkWriterFromURL(&HSTRING::from(path.as_os_str()), None, None)?;
            let output = MFCreateMediaType()?;
            let input = MFCreateMediaType()?;
            for media in [&input, &output] {
                media.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
                media.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
                media.SetUINT64(&MF_MT_FRAME_SIZE, (u64::from(w) << 32) | u64::from(h))?;
                media.SetUINT64(&MF_MT_FRAME_RATE, (u64::from(fps) << 32) | 1)?;
                media.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, (1u64 << 32) | 1)?;
            }
            output.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_H264)?;
            output.SetUINT32(&MF_MT_AVG_BITRATE, bitrate)?;
            let stream = writer.AddStream(&output)?;
            input.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_RGB32)?;
            input.SetUINT32(&MF_MT_DEFAULT_STRIDE, w * 4)?;
            writer.SetInputMediaType(stream, &input, None)?;
            let audio_stream = if audio {
                let pcm = MFCreateMediaType()?;
                let aac = MFCreateMediaType()?;
                for media in [&pcm, &aac] {
                    media.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
                    media.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, 2)?;
                    media.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, 48_000)?;
                    media.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16)?;
                }
                pcm.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_PCM)?;
                pcm.SetUINT32(&MF_MT_AUDIO_BLOCK_ALIGNMENT, 4)?;
                pcm.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, 192_000)?;
                aac.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_AAC)?;
                aac.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, 20_000)?;
                aac.SetUINT32(&MF_MT_AAC_PAYLOAD_TYPE, 0)?;
                let index = writer.AddStream(&aac)?;
                writer.SetInputMediaType(index, &pcm, None)?;
                Some(index)
            } else {
                None
            };
            writer.BeginWriting()?;
            Ok(Self {
                writer,
                _runtime: runtime,
                stream,
                audio_stream,
                width: width as usize,
                height: height as usize,
            })
        }
    }

    pub fn frame(&self, rgba: &[u8], time: i64, duration: i64) -> Result<()> {
        let stride = self.width.next_multiple_of(2) * 4;
        let len = stride * self.height.next_multiple_of(2);
        assert_eq!(rgba.len(), self.width * self.height * 4);
        unsafe {
            let buffer = MFCreateMemoryBuffer(len as u32)?;
            let mut ptr = std::ptr::null_mut();
            buffer.Lock(&mut ptr, None, None)?;
            // MF RGB32 uses BGRA byte order. Pad odd dimensions for H.264.
            let dst = std::slice::from_raw_parts_mut(ptr, len);
            for (src, row) in rgba
                .chunks_exact(self.width * 4)
                .zip(dst.chunks_exact_mut(stride))
            {
                for (pixel, target) in src.chunks_exact(4).zip(row.chunks_exact_mut(4)) {
                    target.copy_from_slice(&[pixel[2], pixel[1], pixel[0], 255]);
                }
                // Extend the selected edge instead of adding a black border.
                if self.width % 2 != 0 {
                    row.copy_within(stride - 8..stride - 4, stride - 4);
                }
            }
            if self.height % 2 != 0 {
                dst.copy_within(len - 2 * stride..len - stride, len - stride);
            }
            buffer.Unlock()?;
            buffer.SetCurrentLength(len as u32)?;
            let sample = MFCreateSample()?;
            sample.AddBuffer(&buffer)?;
            sample.SetSampleTime(time)?;
            sample.SetSampleDuration(duration)?;
            self.writer.WriteSample(self.stream, &sample)
        }
    }

    /// Interleaved stereo PCM. Derive both endpoints from absolute frame
    /// counts so rounding cannot accumulate over a long recording.
    pub fn audio(&self, first: u64, frames: &[[i16; 2]]) -> Result<()> {
        let index = self
            .audio_stream
            .ok_or_else(|| windows::core::Error::from(windows::Win32::Foundation::E_INVALIDARG))?;
        if frames.is_empty() {
            return Ok(());
        }
        let len = std::mem::size_of_val(frames);
        let ticks = |n: u64| (n * 10_000_000 / 48_000) as i64;
        unsafe {
            let buffer = MFCreateMemoryBuffer(len as u32)?;
            let mut ptr = std::ptr::null_mut();
            buffer.Lock(&mut ptr, None, None)?;
            std::ptr::copy_nonoverlapping(frames.as_ptr().cast::<u8>(), ptr, len);
            buffer.Unlock()?;
            buffer.SetCurrentLength(len as u32)?;
            let sample = MFCreateSample()?;
            sample.AddBuffer(&buffer)?;
            sample.SetSampleTime(ticks(first))?;
            sample.SetSampleDuration(ticks(first + frames.len() as u64) - ticks(first))?;
            self.writer.WriteSample(index, &sample)
        }
    }

    pub fn finish(&self) -> Result<()> {
        unsafe { self.writer.Finalize() }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn encodes_and_reopens_h264_with_odd_dimensions() {
        let path =
            std::env::temp_dir().join(format!("{}.mp4", crate::state::AppState::gen_token()));
        {
            let encoder = Mp4::new(&path, 321, 241, 10, false).unwrap();
            for n in 0..5 {
                encoder
                    .frame(&vec![n as u8 * 40; 321 * 241 * 4], n * 1_000_000, 1_000_000)
                    .unwrap();
            }
            encoder.finish().unwrap();
        }
        {
            let _runtime = Runtime::start().unwrap();
            unsafe {
                let reader =
                    MFCreateSourceReaderFromURL(&HSTRING::from(path.as_os_str()), None).unwrap();
                let stream = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;
                let media = reader.GetNativeMediaType(stream, 0).unwrap();
                assert_eq!(media.GetGUID(&MF_MT_SUBTYPE).unwrap(), MFVideoFormat_H264);
                assert_eq!(
                    media.GetUINT64(&MF_MT_FRAME_SIZE).unwrap(),
                    (322u64 << 32) | 242
                );
                let mut sample = None;
                let mut flags = 0;
                let mut timestamp = 0;
                let mut actual_stream = 0;
                reader
                    .ReadSample(
                        stream,
                        0,
                        Some(&mut actual_stream),
                        Some(&mut flags),
                        Some(&mut timestamp),
                        Some(&mut sample),
                    )
                    .unwrap();
                assert!(
                    sample
                        .expect("expected an H.264 sample")
                        .GetTotalLength()
                        .unwrap()
                        > 0
                );
            }
        }
        std::fs::remove_file(path).unwrap();
    }
}
