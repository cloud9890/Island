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
    width: usize,
    height: usize,
}

impl Mp4 {
    pub fn new(path: &Path, width: u32, height: u32, fps: u32, high: bool) -> Result<Self> {
        let runtime = Runtime::start()?;
        let w = width.next_multiple_of(2);
        let h = height.next_multiple_of(2);
        let bitrate = (u64::from(w) * u64::from(h) * u64::from(fps) / if high { 6 } else { 12 })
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
            writer.BeginWriting()?;
            Ok(Self {
                writer,
                _runtime: runtime,
                stream,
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
            dst.fill(0);
            for (src, row) in rgba
                .chunks_exact(self.width * 4)
                .zip(dst.chunks_exact_mut(stride))
            {
                for (pixel, target) in src.chunks_exact(4).zip(row.chunks_exact_mut(4)) {
                    target.copy_from_slice(&[pixel[2], pixel[1], pixel[0], 255]);
                }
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
