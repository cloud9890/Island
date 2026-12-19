//! QR-session transfers. Only completed, verified uploads appear on the shelf.
use super::{extract_query_param, sanitize_filename, unique_dest_path};
use crate::{
    phone_http::{Request, CHUNK},
    state::AppState,
};
use parking_lot::Mutex;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, Manager};
use tempfile::NamedTempFile;
use tiny_http::{Header, Response, StatusCode};

const MAX_FILE: u64 = 32 * 1024 * 1024 * 1024;
const IDLE: Duration = Duration::from_secs(30 * 60);
type Failure = (u16, &'static str);
const DISK: Failure = (507, "Could not save the file. Check free space on the PC.");
const INCOMPLETE: Failure = (400, "Incomplete transfer");
const STALE: Failure = (409, "Upload expired or changed. Restart this file.");

// Keep telemetry independent of the QR state snapshot (which queries Windows
// network settings). The overlay only needs a few updates per second.
struct Meter {
    id: String,
    incoming: bool,
    sample: Instant,
    previous: u64,
    rate: f64,
}

impl Meter {
    fn new(id: String, incoming: bool, offset: u64) -> Self {
        Self {
            id,
            incoming,
            sample: Instant::now(),
            previous: offset,
            rate: 0.0,
        }
    }

    fn report(&mut self, app: &AppHandle, name: &str, bytes: u64, total: u64, phase: &str) {
        let elapsed = self.sample.elapsed().as_secs_f64();
        if phase == "active" {
            if elapsed < 0.32 {
                return;
            }
            let speed = bytes.saturating_sub(self.previous) as f64 / elapsed;
            self.rate = if self.rate == 0.0 || elapsed > 10.0 {
                speed
            } else {
                0.65 * self.rate + 0.35 * speed
            };
        } else {
            self.rate = 0.0;
        }
        self.previous = bytes;
        self.sample = Instant::now();
        let _ = app.emit(
            "phone:transfer",
            json!({
                "id":self.id,"incoming":self.incoming,"name":name,"bytes":bytes,
                "total":total,"speed":self.rate.round() as u64,"phase":phase
            }),
        );
    }
}

struct DownloadReader<'a> {
    reader: std::io::Take<std::fs::File>,
    app: &'a AppHandle,
    name: &'a str,
    meter: Meter,
    end: u64,
    size: u64,
    stop: &'a AtomicBool,
}

impl Read for DownloadReader<'_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let count = self.reader.read(buf)?;
        if count > 0 && !self.stop.load(Ordering::SeqCst) {
            self.meter.report(
                self.app,
                self.name,
                self.end - self.reader.limit(),
                self.size,
                "active",
            );
        }
        Ok(count)
    }
}

#[derive(Default)]
pub(super) struct Uploads(Mutex<HashMap<String, Arc<Mutex<Upload>>>>);

struct Upload {
    meter: Meter,
    touched: Instant,
    name: String,
    total: u64,
    offset: u64,
    checksum: u32,
    file: Option<NamedTempFile>,
    saved: Option<String>,
}

impl Upload {
    fn report(&mut self, app: &AppHandle, phase: &str) {
        self.meter.report(
            app,
            self.saved.as_deref().unwrap_or(&self.name),
            self.offset,
            self.total,
            phase,
        );
    }

    fn receipt(&self) -> Value {
        json!({"offset":self.offset,"crc":self.checksum,"done":self.saved.is_some(),"name":self.saved})
    }
}

fn temporary(dir: &Path) -> Result<NamedTempFile, Failure> {
    tempfile::Builder::new()
        .prefix(".island-")
        .suffix(".part")
        .tempfile_in(dir)
        .map_err(|_| DISK)
}

fn check_space(dir: &Path, size: u64) -> Result<(), Failure> {
    use windows::{core::HSTRING, Win32::Storage::FileSystem::GetDiskFreeSpaceExW};
    let mut available = 0;
    unsafe {
        GetDiskFreeSpaceExW(
            &HSTRING::from(dir.as_os_str()),
            Some(&mut available),
            None,
            None,
        )
    }
    .map_err(|_| DISK)?;
    if available < size + 256 * 1024 * 1024 {
        return Err(DISK);
    }
    Ok(())
}

fn publish(
    app: &AppHandle,
    stop: &AtomicBool,
    file: NamedTempFile,
    name: &str,
    size: u64,
) -> Result<String, Failure> {
    if file.as_file().metadata().map_err(|_| DISK)?.len() != size {
        return Err(INCOMPLETE);
    }
    file.as_file().sync_all().map_err(|_| DISK)?;
    let state = app.state::<AppState>();
    // Serialize filename selection with shelf changes. Never replace another
    // transfer or a file created externally between selection and rename.
    let guard = state.shelf_writes.lock();
    if stop.load(Ordering::SeqCst) {
        return Err(STALE);
    }
    let dest = unique_dest_path(&state.phone_dir, name);
    let saved = file.persist_noclobber(&dest).map_err(|_| DISK)?;
    drop(saved);
    let item = crate::drop_target::make_shelf_item(&dest.to_string_lossy(), true);
    let mut shelf = state.shelf_items();
    shelf.insert(0, item.clone());
    if stop.load(Ordering::SeqCst) || state.save_shelf(&shelf).is_err() {
        let _ = std::fs::remove_file(&dest);
        return Err(DISK);
    }
    drop(guard);
    let _ = app.emit("shelf:changed", json!(&shelf));
    let _ = app.emit(
        "phone:got",
        json!({"kind":"file","path":item.path,"name":item.name,"size":item.size,"icon":item.icon}),
    );
    Ok(item.name)
}

impl Uploads {
    // Never wait for a file lock while holding the session table. An active
    // request owns a second Arc until its last write and receipt are complete.
    pub fn expire(&self) {
        self.0.lock().retain(|_, entry| {
            Arc::strong_count(entry) > 1
                || entry
                    .try_lock()
                    .is_none_or(|job| job.touched.elapsed() < IDLE)
        });
    }

    fn get_or_start(
        &self,
        id: &str,
        dir: &Path,
        name: &str,
        total: u64,
        offset: u64,
    ) -> Result<Arc<Mutex<Upload>>, Failure> {
        let mut uploads = self.0.lock();
        if let Some(entry) = uploads.get(id) {
            return Ok(entry.clone());
        }
        if offset != 0 {
            return Err(STALE);
        }
        if uploads
            .values()
            .filter(|v| v.try_lock().is_none_or(|job| job.file.is_some()))
            .take(8)
            .count()
            == 8
        {
            return Err((429, "Finish or cancel an existing transfer first."));
        }
        if uploads.len() >= 1024 {
            let oldest = uploads
                .iter()
                .filter(|(_, v)| Arc::strong_count(v) == 1)
                .filter_map(|(id, v)| {
                    let job = v.try_lock()?;
                    job.saved.as_ref().map(|_| (id, job.touched))
                })
                .min_by_key(|(_, time)| *time)
                .map(|(id, _)| id.clone())
                .ok_or((429, "Transfer queue is busy."))?;
            uploads.remove(&oldest);
        }
        check_space(dir, total)?;
        let entry = Arc::new(Mutex::new(Upload {
            meter: Meter::new(AppState::gen_token(), true, 0),
            touched: Instant::now(),
            name: name.to_owned(),
            total,
            offset: 0,
            checksum: 0,
            file: Some(temporary(dir)?),
            saved: None,
        }));
        uploads.insert(id.to_owned(), entry.clone());
        Ok(entry)
    }

    pub fn handle(&self, mut req: Request, app: &AppHandle, stop: &AtomicBool, cancel: bool) {
        let (code, body) = match self.receive(&mut req, app, stop, cancel) {
            Ok(value) => (200, value),
            Err((code, message)) => (code, json!({"error":message})),
        };
        let _ = req.respond(
            Response::from_string(body.to_string())
                .with_status_code(code)
                .with_header(Header::from_bytes("Content-Type", "application/json").unwrap()),
        );
    }

    fn receive(
        &self,
        req: &mut Request,
        app: &AppHandle,
        stop: &AtomicBool,
        cancel: bool,
    ) -> Result<Value, Failure> {
        let url = req.url().to_owned();
        let field = |key| extract_query_param(&url, key);
        let name = sanitize_filename(&field("name").unwrap_or_else(|| "file".into()));
        if name.encode_utf16().count() > 230 {
            return Err((400, "Shorten the filename and try again."));
        }
        let state = app.state::<AppState>();
        let dir = &state.phone_dir;
        let len = req.remaining();
        let Some(id) = field("id") else {
            // Older phone tabs use one bounded POST. Stage those files too.
            if cancel || url.starts_with("/pause") || field("offset").is_some() {
                return Err(INCOMPLETE);
            }
            check_space(dir, len)?;
            let mut file = temporary(dir)?;
            let count = std::io::copy(req.as_reader(), &mut file).map_err(|_| DISK)?;
            if count != len {
                return Err(INCOMPLETE);
            }
            let saved = publish(app, stop, file, &name, len)?;
            return Ok(json!({"name":saved,"done":true}));
        };
        if id.len() != 32 || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err((400, "Invalid transfer ID"));
        }
        let pause = url.split('?').next() == Some("/pause");
        if cancel || pause {
            let entry = self.0.lock().get(&id).cloned();
            if let Some(entry) = entry {
                let mut job = entry.lock();
                if job.saved.is_some() {
                    return Ok(job.receipt());
                }
                if pause {
                    job.report(app, "paused");
                    return Ok(job.receipt());
                }
                if job.file.take().is_some() {
                    job.report(app, "cancelled");
                    self.0.lock().remove(&id);
                }
            }
            return Ok(json!({"cancelled":true}));
        }
        let number = |key| {
            field(key)
                .and_then(|v| v.parse::<u64>().ok())
                .ok_or(INCOMPLETE)
        };
        let total = number("size")?;
        let offset = number("offset")?;
        let expected = u32::try_from(number("crc")?).map_err(|_| INCOMPLETE)?;
        if total > MAX_FILE || len > CHUNK {
            return Err((413, "File or chunk exceeds the transfer limit."));
        }
        if offset > total
            || len != (total - offset).min(CHUNK)
            || (len == 0 && total != 0)
            || offset % CHUNK != 0
        {
            return Err(INCOMPLETE);
        }

        // No network reads while the session table is locked. A slow phone
        // cannot block a second upload or leave a partial chunk on disk.
        let mut bytes = vec![0; len as usize];
        req.as_reader()
            .read_exact(&mut bytes)
            .map_err(|_| INCOMPLETE)?;
        if stop.load(Ordering::SeqCst) {
            return Err(STALE);
        }
        let entry = self.get_or_start(&id, dir, &name, total, offset)?;
        let mut job = entry.lock();
        if job.name != name || job.total != total || (job.file.is_none() && job.saved.is_none()) {
            return Err(STALE);
        }
        job.touched = Instant::now();
        // The preceding response may have been lost, including the final
        // receipt. A retry must never append twice or publish a second file.
        if (job.offset != 0 || job.saved.is_some())
            && offset + len == job.offset
            && expected == job.checksum
        {
            return Ok(job.receipt());
        }
        if job.offset != offset || job.saved.is_some() {
            return Err(STALE);
        }
        let mut crc = crc32fast::Hasher::new_with_initial(job.checksum);
        crc.update(&bytes);
        if crc.finalize() != expected {
            return Err((422, "Checksum mismatch. Retry this chunk."));
        }
        check_space(dir, len)?;
        let file = job.file.as_mut().ok_or(STALE)?;
        file.seek(SeekFrom::Start(offset))
            .and_then(|_| file.write_all(&bytes))
            .map_err(|_| DISK)?;
        job.offset += len;
        job.checksum = expected;
        if job.offset == total {
            let tmp = job.file.take().ok_or(STALE)?;
            match publish(app, stop, tmp, &name, total) {
                Ok(saved) => job.saved = Some(saved),
                Err(e) => {
                    job.report(app, "failed");
                    self.0.lock().remove(&id);
                    return Err(e);
                }
            }
        }
        if !stop.load(Ordering::SeqCst) {
            job.report(
                app,
                if offset + len == total {
                    "done"
                } else {
                    "active"
                },
            );
        }
        Ok(job.receipt())
    }
}

// Return a half-open interval. A browser can resume with either an explicit
// end (inclusive on the wire) or an open-ended range.
fn byte_range(header: &str, size: u64) -> Option<(u64, u64)> {
    let (start, end) = header.strip_prefix("bytes=")?.split_once('-')?;
    if start.is_empty() {
        let count = end.parse::<u64>().ok()?;
        return (count > 0 && size > 0).then_some((size.saturating_sub(count), size));
    }
    let start = start.parse::<u64>().ok()?;
    let end = if end.is_empty() {
        size
    } else {
        end.parse::<u64>().ok()?.saturating_add(1).min(size)
    };
    (start < end).then_some((start, end))
}

pub(super) fn download(
    req: Request,
    path: &str,
    name: &str,
    app: &AppHandle,
    stop: &AtomicBool,
) -> bool {
    let Ok(mut file) = std::fs::File::open(path) else {
        let _ = req.respond(Response::empty(404));
        return false;
    };
    let Ok(meta) = file.metadata() else {
        let _ = req.respond(Response::empty(500));
        return false;
    };
    let size = meta.len();
    let etag = meta
        .modified()
        .ok()
        .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|stamp| format!("\"{:x}-{:x}\"", size, stamp.as_nanos()));
    let field = |name: &'static str| {
        req.headers()
            .iter()
            .find(|h| h.field.equiv(name))
            .map(|h| h.value.as_str())
    };
    let validator = field("If-Range");
    let range = field("Range").filter(|_| validator.is_none() || validator == etag.as_deref());
    let fallback: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_graphic() && !matches!(c, '"' | '\\') {
                c
            } else {
                '_'
            }
        })
        .collect();
    let encoded: String = url::form_urlencoded::byte_serialize(name.as_bytes()).collect();
    let disposition = format!(
        "attachment; filename=\"{fallback}\"; filename*=UTF-8''{}",
        encoded.replace('+', "%20")
    );
    let mut headers = vec![
        Header::from_bytes("Accept-Ranges", "bytes").unwrap(),
        Header::from_bytes("Content-Type", "application/octet-stream").unwrap(),
        Header::from_bytes("Content-Disposition", disposition).unwrap(),
    ];
    if let Some(tag) = etag {
        headers.push(Header::from_bytes("ETag", tag).unwrap());
    }
    let (code, start, end) = if let Some(range) = range {
        let Some((start, end)) = byte_range(range, size) else {
            let _ = req.respond(Response::empty(416).with_header(
                Header::from_bytes("Content-Range", format!("bytes */{size}")).unwrap(),
            ));
            return false;
        };
        headers.push(
            Header::from_bytes("Content-Range", format!("bytes {start}-{}/{size}", end - 1))
                .unwrap(),
        );
        (206, start, end)
    } else {
        (200, 0, size)
    };
    let Ok(length) = usize::try_from(end - start) else {
        let _ = req.respond(Response::empty(413));
        return false;
    };
    if file.seek(SeekFrom::Start(start)).is_err() {
        let _ = req.respond(Response::empty(500));
        return false;
    }
    // Don't mark an arbitrary probe (e.g. a suffix preview) as downloaded.
    let complete = end == size && (start == 0 || validator.is_some());
    let mut reader = DownloadReader {
        reader: file.take(end - start),
        app,
        name,
        stop,
        size,
        end,
        meter: Meter::new(AppState::gen_token(), false, start),
    };
    let response = Response::new(StatusCode(code), headers, &mut reader, Some(length), None)
        .with_chunked_threshold(usize::MAX);
    let sent = req.respond(response).is_ok() && reader.reader.limit() == 0;
    if stop.load(Ordering::SeqCst) {
        return false;
    }
    let phase = if !sent {
        "failed"
    } else if complete {
        "done"
    } else {
        "partial"
    };
    reader
        .meter
        .report(app, name, end - reader.reader.limit(), size, phase);
    sent && complete
}
