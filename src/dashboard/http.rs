//! Just enough HTTP/1.1 for a page and its API: one request per connection,
//! one thread per connection, and a limit to everything a client can use up.

use std::io::{self, Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

const MAX_CONNECTIONS: usize = 64;
const MAX_HEADERS: usize = 64;
const MAX_HEAD_BYTES: usize = 32 * 1024;
const MAX_BODY_BYTES: usize = 2 * 1024 * 1024;
/// For a whole request: browsers open connections ahead of need and leave
/// them silent.
const PATIENCE: Duration = Duration::from_secs(10);

pub struct Request {
    pub method: String,
    /// Path and query as sent.
    pub target: String,
    headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Request {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(known, _)| known.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }
}

pub struct Response {
    pub status: u16,
    pub headers: Vec<(&'static str, &'static str)>,
    pub content: Vec<u8>,
}

/// Answer requests in background threads until the process ends. For what is
/// no valid request, the handler gets the reason.
pub fn serve(
    listener: TcpListener,
    handler: impl Fn(Result<&Request, &str>) -> Response + Send + Sync + 'static,
) {
    let handler = Arc::new(handler);
    let open = Arc::new(AtomicUsize::new(0));
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(stream) = stream else {
                // Out of file handles, most likely; give others time to end.
                std::thread::sleep(Duration::from_millis(100));
                continue;
            };
            let Some(slot) = Slot::take(&open) else {
                continue;
            };
            let handler = Arc::clone(&handler);
            // Should no thread be available, the connection closes unanswered.
            std::thread::Builder::new()
                .spawn(move || {
                    let _slot = slot;
                    // Errors mean that the client has gone.
                    answer(stream, handler.as_ref()).ok();
                })
                .ok();
        }
    });
}

/// One of the allowed connections, given back on drop.
struct Slot(Arc<AtomicUsize>);

impl Slot {
    fn take(open: &Arc<AtomicUsize>) -> Option<Self> {
        let slot = Self(Arc::clone(open));
        (open.fetch_add(1, Ordering::SeqCst) < MAX_CONNECTIONS).then_some(slot)
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

fn answer(
    mut stream: TcpStream,
    handler: &impl Fn(Result<&Request, &str>) -> Response,
) -> io::Result<()> {
    stream.set_write_timeout(Some(PATIENCE))?;
    let mut incoming = Hurried {
        stream: &stream,
        deadline: Instant::now() + PATIENCE,
    };
    let response = match read_request(&mut incoming) {
        Ok(request) => handler(Ok(&request)),
        Err(e) if e.kind() == io::ErrorKind::InvalidData => handler(Err(&e.to_string())),
        Err(e) => return Err(e),
    };
    write_response(&mut stream, &response)?;
    stream.shutdown(Shutdown::Write)
}

/// Reads until a deadline. A timeout alone would start anew with each byte.
struct Hurried<'a> {
    stream: &'a TcpStream,
    deadline: Instant,
}

impl Read for Hurried<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let left = self.deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(io::ErrorKind::TimedOut.into());
        }
        self.stream.set_read_timeout(Some(left))?;
        self.stream.read(buffer)
    }
}

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

fn read_request(stream: &mut impl Read) -> io::Result<Request> {
    let mut received = Vec::new();
    let (mut request, body_start, body_length) = loop {
        read_some(stream, &mut received)?;
        if let Some(head) = parse_head(&received)? {
            break head;
        }
        if received.len() > MAX_HEAD_BYTES {
            return Err(invalid("The request head is too large."));
        }
    };
    while received.len() < body_start + body_length {
        read_some(stream, &mut received)?;
    }
    request.body = received[body_start..body_start + body_length].to_vec();
    Ok(request)
}

fn read_some(stream: &mut impl Read, received: &mut Vec<u8>) -> io::Result<()> {
    let mut chunk = [0; 8 * 1024];
    match stream.read(&mut chunk)? {
        0 => Err(io::ErrorKind::UnexpectedEof.into()),
        count => {
            received.extend_from_slice(&chunk[..count]);
            Ok(())
        }
    }
}

/// The request without its body, and where the body starts and how long it
/// is. `None` when the head has not arrived in full.
fn parse_head(received: &[u8]) -> io::Result<Option<(Request, usize, usize)>> {
    let mut headers = [httparse::EMPTY_HEADER; MAX_HEADERS];
    let mut head = httparse::Request::new(&mut headers);
    let body_start = match head.parse(received) {
        Ok(httparse::Status::Complete(length)) => length,
        Ok(httparse::Status::Partial) => return Ok(None),
        Err(e) => return Err(invalid(&format!("Invalid request: {e}"))),
    };
    let request = Request {
        method: head.method.unwrap_or_default().to_string(),
        target: head.path.unwrap_or_default().to_string(),
        headers: head
            .headers
            .iter()
            .map(|header| {
                let value = String::from_utf8_lossy(header.value).into_owned();
                (header.name.to_string(), value)
            })
            .collect(),
        body: Vec::new(),
    };
    if request.header("Transfer-Encoding").is_some() {
        return Err(invalid("A body needs a Content-Length."));
    }
    let body_length = match request.header("Content-Length").map(str::parse) {
        None => 0,
        Some(Ok(length)) if length <= MAX_BODY_BYTES => length,
        Some(_) => return Err(invalid("The request is too large.")),
    };
    Ok(Some((request, body_start, body_length)))
}

fn write_response(stream: &mut impl Write, response: &Response) -> io::Result<()> {
    let mut head = format!(
        "HTTP/1.1 {} {}\r\nConnection: close\r\nContent-Length: {}\r\n",
        response.status,
        reason(response.status),
        response.content.len()
    );
    for (name, value) in &response.headers {
        head.push_str(&format!("{name}: {value}\r\n"));
    }
    head.push_str("\r\n");
    stream.write_all(head.as_bytes())?;
    stream.write_all(&response.content)?;
    stream.flush()
}

fn reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        409 => "Conflict",
        503 => "Service Unavailable",
        _ => "Internal Server Error",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Hands out its content in tiny pieces, as a slow network does.
    struct Trickle<'a>(&'a [u8]);

    impl Read for Trickle<'_> {
        fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
            let count = self.0.len().min(3);
            buffer[..count].copy_from_slice(&self.0[..count]);
            self.0 = &self.0[count..];
            Ok(count)
        }
    }

    #[test]
    fn requests_arrive_in_pieces() {
        let text = b"POST /api/x?y=1 HTTP/1.1\r\nhost: a\r\nContent-Length: 5\r\n\r\nhello";
        let request = read_request(&mut Trickle(text)).unwrap();
        assert_eq!(request.method, "POST");
        assert_eq!(request.target, "/api/x?y=1");
        assert_eq!(request.header("Host"), Some("a"));
        assert_eq!(request.body, b"hello");
    }

    #[test]
    fn bad_requests_are_refused() {
        let huge_head = format!("GET / HTTP/1.1\r\nX: {}", "x".repeat(MAX_HEAD_BYTES));
        for text in [
            "nonsense\r\n\r\n",
            "POST / HTTP/1.1\r\nContent-Length: 99999999999\r\n\r\n",
            "POST / HTTP/1.1\r\nContent-Length: -1\r\n\r\n",
            "POST / HTTP/1.1\r\nTransfer-Encoding: chunked\r\n\r\n0\r\n\r\n",
            huge_head.as_str(),
        ] {
            let error = read_request(&mut text.as_bytes()).err().unwrap();
            assert_eq!(error.kind(), io::ErrorKind::InvalidData, "{text:.60}");
        }
    }
}
