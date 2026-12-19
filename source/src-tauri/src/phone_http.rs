//! Bounded HTTPS transport for phone transfers. One request per connection.
//! Browser File/string uploads include Content-Length; chunked uploads are rejected.
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{
    atomic::{AtomicBool, AtomicUsize, Ordering},
    Arc,
};
use std::time::{Duration, Instant};
use tiny_http::{HTTPVersion, Header, Method, Response};

pub const MAX_UPLOAD: u64 = 256 * 1024 * 1024;
pub const CHUNK: u64 = 4 * 1024 * 1024;
pub const MAX_TEXT: u64 = 64 * 1024;
static CONNECTIONS: AtomicUsize = AtomicUsize::new(0);
struct Permit;
fn acquire_permit() -> Option<Permit> {
    let mut current = CONNECTIONS.load(Ordering::SeqCst);
    loop {
        if current >= 16 {
            return None;
        }
        match CONNECTIONS.compare_exchange_weak(
            current,
            current + 1,
            Ordering::SeqCst,
            Ordering::SeqCst,
        ) {
            Ok(_) => return Some(Permit),
            Err(actual) => current = actual,
        }
    }
}
impl Drop for Permit {
    fn drop(&mut self) {
        CONNECTIONS.fetch_sub(1, Ordering::SeqCst);
    }
}

type Tls = rustls::StreamOwned<rustls::ServerConnection, TcpStream>;
enum Wire {
    Tls(Box<Tls>),
    #[cfg(test)]
    Local(TcpStream),
}
impl Wire {
    fn io(&mut self) -> &mut dyn Duplex {
        match self {
            Wire::Tls(stream) => stream.as_mut(),
            #[cfg(test)]
            Wire::Local(socket) => socket,
        }
    }
}
trait Duplex: Read + Write {}
impl<T: Read + Write> Duplex for T {}
impl Drop for Wire {
    fn drop(&mut self) {
        match self {
            Wire::Tls(stream) => {
                stream.conn.send_close_notify();
                let _ = stream.flush();
            }
            #[cfg(test)]
            Wire::Local(_) => {}
        }
    }
}

struct Transport {
    socket: Arc<parking_lot::Mutex<Wire>>,
    stop: Arc<AtomicBool>,
    deadline: Instant,
}
impl Transport {
    fn check(&self) -> io::Result<()> {
        if self.stop.load(Ordering::SeqCst) {
            return Err(io::ErrorKind::ConnectionAborted.into());
        }
        if Instant::now() >= self.deadline {
            return Err(io::ErrorKind::TimedOut.into());
        }
        Ok(())
    }
}
impl Read for Transport {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let idle_deadline = Instant::now() + Duration::from_secs(10);
        loop {
            self.check()?;
            match self.socket.lock().io().read(buf) {
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                    ) && Instant::now() < idle_deadline => {}
                result => return result,
            }
        }
    }
}
impl Write for Transport {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.check()?;
        self.socket.lock().io().write(buf)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.socket.lock().io().flush()
    }
}

pub struct Request {
    method: Method,
    url: String,
    headers: Vec<Header>,
    body: io::Take<BufReader<Transport>>,
    writer: Transport,
    _permit: Permit,
}
impl Request {
    pub fn bind_device(&mut self, revoked: Arc<AtomicBool>) {
        self.body.get_mut().get_mut().stop = revoked.clone();
        self.writer.stop = revoked;
    }
    pub fn method(&self) -> &Method {
        &self.method
    }
    pub fn url(&self) -> &str {
        &self.url
    }
    pub fn headers(&self) -> &[Header] {
        &self.headers
    }
    pub fn as_reader(&mut self) -> &mut dyn Read {
        &mut self.body
    }
    pub fn remaining(&self) -> u64 {
        self.body.limit()
    }
    pub fn respond<R: Read>(mut self, response: Response<R>) -> io::Result<()> {
        let response = response
            .with_header(Header::from_bytes("Connection", "close").unwrap())
            .with_header(Header::from_bytes("Cache-Control", "no-store").unwrap())
            .with_header(Header::from_bytes("X-Content-Type-Options","nosniff").unwrap())
            .with_header(Header::from_bytes("Content-Security-Policy","default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; connect-src 'self'; img-src 'self' data:; frame-ancestors 'none'; base-uri 'none'; form-action 'self'").unwrap())
            .with_header(Header::from_bytes("Referrer-Policy", "no-referrer").unwrap());
        response.raw_print(
            &mut self.writer,
            HTTPVersion(1, 1),
            &self.headers,
            false,
            None,
        )?;
        self.writer.flush()
    }
}

fn reject(writer: &mut Transport, code: u16, message: &str) {
    let _ = Response::from_string(message)
        .with_status_code(code)
        .with_header(Header::from_bytes("Connection", "close").unwrap())
        .raw_print(writer, HTTPVersion(1, 1), &[], false, None);
}

#[cfg(test)]
fn parse(
    socket: TcpStream,
    stop: Arc<AtomicBool>,
    token: &str,
    permit: Permit,
) -> io::Result<Option<Request>> {
    configure(&socket)?;
    parse_request(Wire::Local(socket), stop, token, permit)
}

fn configure(socket: &TcpStream) -> io::Result<()> {
    socket.set_nonblocking(false)?;
    socket.set_read_timeout(Some(Duration::from_millis(500)))?;
    socket.set_write_timeout(Some(Duration::from_secs(5)))?;
    socket.set_nodelay(true)
}

fn parse_request(
    wire: Wire,
    stop: Arc<AtomicBool>,
    token: &str,
    permit: Permit,
) -> io::Result<Option<Request>> {
    let socket = Arc::new(parking_lot::Mutex::new(wire));
    let mut writer = Transport {
        socket: socket.clone(),
        stop: stop.clone(),
        deadline: Instant::now() + Duration::from_secs(600),
    };
    let reader = Transport {
        socket,
        stop,
        deadline: Instant::now() + Duration::from_secs(10),
    };
    let mut reader = BufReader::new(reader);
    let mut raw = Vec::new();
    loop {
        let mut line = Vec::new();
        reader
            .by_ref()
            .take((16 * 1024 + 1 - raw.len()) as u64)
            .read_until(b'\n', &mut line)?;
        if line.is_empty() {
            return Ok(None);
        }
        let end = line == b"\r\n";
        raw.extend(line);
        if raw.len() > 16 * 1024 {
            reject(&mut writer, 431, "Headers too large");
            return Ok(None);
        }
        if end {
            break;
        }
    }
    let text = std::str::from_utf8(&raw).map_err(|_| io::ErrorKind::InvalidData)?;
    let mut lines = text.split("\r\n");
    let parts: Vec<_> = lines.next().unwrap_or("").split_whitespace().collect();
    if parts.len() != 3 || parts[2] != "HTTP/1.1" || !parts[1].starts_with('/') {
        reject(&mut writer, 400, "Invalid HTTP request");
        return Ok(None);
    }
    let method = match parts[0] {
        "GET" => Method::Get,
        "POST" => Method::Post,
        _ => {
            reject(&mut writer, 405, "Method not allowed");
            return Ok(None);
        }
    };
    let url = parts[1].to_owned();
    let query = url.split_once('?').map(|(_, q)| q).unwrap_or("");
    // The landing page accepts a returning device cookie. All other
    // requests need the session token as well as approval in the handler.
    let landing = method == Method::Get && url.split('?').next() == Some("/");
    if !landing
        && !url::form_urlencoded::parse(query.as_bytes()).any(|(k, v)| k == "t" && v == token)
    {
        reject(&mut writer, 403, "Invalid or expired QR link");
        return Ok(None);
    }
    let mut headers = Vec::new();
    let mut length = None;
    let mut expect_continue = false;
    for line in lines.filter(|s| !s.is_empty()) {
        let Some((name, value)) = line.split_once(':') else {
            reject(&mut writer, 400, "Invalid header");
            return Ok(None);
        };
        let value = value.trim();
        if name.eq_ignore_ascii_case("transfer-encoding") {
            reject(&mut writer, 411, "Content-Length is required");
            return Ok(None);
        }
        if name.eq_ignore_ascii_case("content-length") {
            if length.is_some() {
                reject(&mut writer, 400, "Duplicate Content-Length");
                return Ok(None);
            }
            length = value.parse::<u64>().ok();
            if length.is_none() {
                reject(&mut writer, 400, "Invalid Content-Length");
                return Ok(None);
            }
        }
        if name.eq_ignore_ascii_case("expect") {
            if !value.eq_ignore_ascii_case("100-continue") {
                reject(&mut writer, 417, "Unsupported expectation");
                return Ok(None);
            }
            expect_continue = true;
        }
        headers.push(Header::from_bytes(name, value).map_err(|_| io::ErrorKind::InvalidData)?);
    }
    if method == Method::Post && length.is_none() {
        reject(&mut writer, 411, "Content-Length is required");
        return Ok(None);
    }
    let limit = match url.split('?').next() {
        Some("/text") => MAX_TEXT,
        Some("/cancel" | "/pause") => 0,
        Some("/upload")
            if url::form_urlencoded::parse(query.as_bytes()).any(|(key, _)| key == "id") =>
        {
            CHUNK
        }
        _ => MAX_UPLOAD,
    };
    // Keep the socket idle timeout and stop flag for long downloads.
    if method == Method::Get && url.starts_with("/dl/") {
        writer.deadline = Instant::now() + Duration::from_secs(24 * 3600);
    }
    let length = length.unwrap_or(0);
    if length > limit {
        reject(&mut writer, 413, "Transfer exceeds the size limit");
        return Ok(None);
    }
    if expect_continue {
        writer.write_all(b"HTTP/1.1 100 Continue\r\n\r\n")?;
    }
    reader.get_mut().deadline = Instant::now() + Duration::from_secs(600);
    Ok(Some(Request {
        method,
        url,
        headers,
        body: reader.take(length),
        writer,
        _permit: permit,
    }))
}

pub fn serve(
    listener: TcpListener,
    stop: Arc<AtomicBool>,
    token: String,
    tls: Arc<rustls::ServerConfig>,
    cleanup: impl Fn(),
    handler: impl Fn(Request) + Send + Sync + 'static,
) {
    let handler = Arc::new(handler);
    let mut last_cleanup = Instant::now();
    while !stop.load(Ordering::SeqCst) {
        if last_cleanup.elapsed() >= Duration::from_secs(60) {
            cleanup();
            last_cleanup = Instant::now();
        }
        match listener.accept() {
            Ok((socket, _)) => {
                let Some(permit) = acquire_permit() else {
                    drop(socket);
                    continue;
                };
                let stop = stop.clone();
                let token = token.clone();
                let handler = handler.clone();
                let tls = tls.clone();
                let _ = std::thread::Builder::new()
                    .name("phone-transfer".into())
                    .spawn(move || {
                        if configure(&socket).is_err() {
                            return;
                        }
                        let Ok(conn) = rustls::ServerConnection::new(tls) else {
                            return;
                        };
                        let wire = Wire::Tls(Box::new(Tls::new(conn, socket)));
                        if let Ok(Some(req)) = parse_request(wire, stop, &token, permit) {
                            handler(req);
                        }
                    });
            }
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(15))
            }
            Err(_) => break,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reads_exact_body_and_cancels_a_stalled_upload() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let mut client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        client
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        client
            .write_all(b"POST /text?t=secret HTTP/1.1\r\nContent-Length: 5\r\n\r\nhelloEXTRA")
            .unwrap();
        CONNECTIONS.fetch_add(1, Ordering::SeqCst);
        let mut req = parse(
            listener.accept().unwrap().0,
            Arc::new(AtomicBool::new(false)),
            "secret",
            Permit,
        )
        .unwrap()
        .unwrap();
        let mut text = String::new();
        req.as_reader().read_to_string(&mut text).unwrap();
        assert_eq!(text, "hello");
        assert_eq!(req.remaining(), 0);
        req.respond(Response::from_string("OK")).unwrap();
        let mut response = String::new();
        client.read_to_string(&mut response).unwrap();
        assert!(response.contains("200 OK"));

        let mut client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        client
            .write_all(b"POST /upload?t=secret HTTP/1.1\r\nContent-Length: 10000\r\n\r\n")
            .unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        CONNECTIONS.fetch_add(1, Ordering::SeqCst);
        let mut req = parse(listener.accept().unwrap().0, stop.clone(), "secret", Permit)
            .unwrap()
            .unwrap();
        let started = Instant::now();
        let worker = std::thread::spawn(move || req.as_reader().read(&mut [0; 8]));
        std::thread::sleep(Duration::from_millis(50));
        stop.store(true, Ordering::SeqCst);
        assert!(worker.join().unwrap().is_err());
        assert!(started.elapsed() < Duration::from_secs(3));
    }
    #[test]
    fn rejects_oversized_and_unauthorized_requests_before_reading_body() {
        for (headers, expected) in [
            (
                "POST /upload?t=secret HTTP/1.1\r\nContent-Length: 268435457\r\n\r\n",
                "413",
            ),
            (
                "POST /text?t=secret HTTP/1.1\r\nContent-Length: 65537\r\n\r\n",
                "413",
            ),
            (
                "POST /upload?t=wrong HTTP/1.1\r\nContent-Length: 10\r\n\r\n",
                "403",
            ),
            (
                "POST /upload?t=secret HTTP/1.1\r\nTransfer-Encoding: chunked\r\n\r\n",
                "411",
            ),
        ] {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let mut client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
            client
                .set_read_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            client.write_all(headers.as_bytes()).unwrap();
            let (socket, _) = listener.accept().unwrap();
            CONNECTIONS.fetch_add(1, Ordering::SeqCst);
            assert!(
                parse(socket, Arc::new(AtomicBool::new(false)), "secret", Permit)
                    .unwrap()
                    .is_none()
            );
            let mut response = String::new();
            client.read_to_string(&mut response).unwrap();
            assert!(
                response.starts_with(&format!("HTTP/1.1 {expected}")),
                "{response}"
            );
        }
    }
}
