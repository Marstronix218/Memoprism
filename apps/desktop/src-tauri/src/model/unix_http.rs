//! A minimal HTTP/1.1 client over a Unix domain socket, for talking to the
//! bundled llama-server. The socket lives in a directory only this user can
//! open, so no other local user or process can stand in for the server, and
//! nothing about the connection is visible as a TCP port. One request per
//! connection (`Connection: close`); no redirects, no proxies.

use std::{
    io::{self, BufRead, BufReader, Read, Write},
    os::unix::net::UnixStream,
    path::Path,
    time::Duration,
};

use super::cancel::CancelToken;

/// Responses larger than this are refused; completions are far smaller.
const MAX_BODY_BYTES: usize = 16 * 1024 * 1024;
const MAX_HEADER_LINE: usize = 8 * 1024;

#[derive(Debug)]
pub struct HttpResponse {
    pub status: u16,
    pub body: Vec<u8>,
}

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.to_string())
}

/// Sends one request and reads the whole response. `timeout` bounds each
/// read and write, including the wait for a slow completion.
pub fn request(
    socket: &Path,
    method: &str,
    path: &str,
    bearer: Option<&str>,
    json_body: Option<&[u8]>,
    timeout: Duration,
) -> io::Result<HttpResponse> {
    let cancel = CancelToken::default();
    let ignore = &mut |_: &[u8]| {};
    request_cancellable(
        socket, method, path, bearer, json_body, timeout, &cancel, ignore,
    )
}

/// [`request`], ending early with an error once `cancel` is cancelled: the
/// connection closes, which tells the server to stop. `on_body` also gets each
/// piece of a chunked body as it arrives.
#[allow(clippy::too_many_arguments)]
pub fn request_cancellable(
    socket: &Path,
    method: &str,
    path: &str,
    bearer: Option<&str>,
    json_body: Option<&[u8]>,
    timeout: Duration,
    cancel: &CancelToken,
    on_body: &mut dyn FnMut(&[u8]),
) -> io::Result<HttpResponse> {
    let mut stream = UnixStream::connect(socket)?;
    cancel.attach(&stream)?;
    let response = send(&mut stream, method, path, bearer, json_body, timeout)
        .and_then(|()| read_response(BufReader::new(&stream), on_body));
    cancel.detach();
    response
}

fn send(
    stream: &mut UnixStream,
    method: &str,
    path: &str,
    bearer: Option<&str>,
    json_body: Option<&[u8]>,
    timeout: Duration,
) -> io::Result<()> {
    stream.set_read_timeout(Some(timeout))?;
    stream.set_write_timeout(Some(timeout))?;
    let mut head = format!("{method} {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n");
    if let Some(key) = bearer {
        head.push_str(&format!("Authorization: Bearer {key}\r\n"));
    }
    if let Some(body) = json_body {
        head.push_str(&format!(
            "Content-Type: application/json\r\nContent-Length: {}\r\n",
            body.len()
        ));
    }
    head.push_str("\r\n");
    stream.write_all(head.as_bytes())?;
    if let Some(body) = json_body {
        stream.write_all(body)?;
    }
    stream.flush()
}

fn read_line(reader: &mut impl BufRead) -> io::Result<String> {
    let mut line = Vec::new();
    reader
        .by_ref()
        .take(MAX_HEADER_LINE as u64)
        .read_until(b'\n', &mut line)?;
    if !line.ends_with(b"\n") {
        return Err(invalid("truncated or oversized header line"));
    }
    String::from_utf8(line)
        .map(|line| line.trim_end_matches(['\r', '\n']).to_string())
        .map_err(|_| invalid("non-UTF-8 header"))
}

fn read_response(
    mut reader: impl BufRead,
    on_body: &mut dyn FnMut(&[u8]),
) -> io::Result<HttpResponse> {
    let status_line = read_line(&mut reader)?;
    let mut parts = status_line.split_whitespace();
    if !parts.next().is_some_and(|v| v.starts_with("HTTP/1.")) {
        return Err(invalid("not an HTTP/1.x response"));
    }
    let status = parts
        .next()
        .and_then(|code| code.parse::<u16>().ok())
        .ok_or_else(|| invalid("missing status code"))?;
    let mut content_length = None;
    let mut chunked = false;
    loop {
        let line = read_line(&mut reader)?;
        if line.is_empty() {
            break;
        }
        let Some((name, value)) = line.split_once(':') else {
            return Err(invalid("malformed header"));
        };
        let value = value.trim();
        match name.trim().to_ascii_lowercase().as_str() {
            "content-length" => {
                content_length = Some(
                    value
                        .parse::<usize>()
                        .map_err(|_| invalid("bad content-length"))?,
                )
            }
            "transfer-encoding" => chunked = value.to_ascii_lowercase().contains("chunked"),
            _ => {}
        }
    }
    let body = if chunked {
        read_chunked(&mut reader, on_body)?
    } else if let Some(length) = content_length {
        if length > MAX_BODY_BYTES {
            return Err(invalid("response too large"));
        }
        let mut body = vec![0; length];
        reader.read_exact(&mut body)?;
        body
    } else {
        let mut body = Vec::new();
        reader
            .take(MAX_BODY_BYTES as u64 + 1)
            .read_to_end(&mut body)?;
        if body.len() > MAX_BODY_BYTES {
            return Err(invalid("response too large"));
        }
        body
    };
    Ok(HttpResponse { status, body })
}

fn read_chunked(reader: &mut impl BufRead, on_body: &mut dyn FnMut(&[u8])) -> io::Result<Vec<u8>> {
    let mut body = Vec::new();
    loop {
        let size_line = read_line(reader)?;
        let size = usize::from_str_radix(size_line.split(';').next().unwrap_or("").trim(), 16)
            .map_err(|_| invalid("bad chunk size"))?;
        if size == 0 {
            // Skip trailers up to the final empty line.
            while !read_line(reader)?.is_empty() {}
            return Ok(body);
        }
        if body.len() + size > MAX_BODY_BYTES {
            return Err(invalid("response too large"));
        }
        let start = body.len();
        body.resize(start + size, 0);
        reader.read_exact(&mut body[start..])?;
        if !read_line(reader)?.is_empty() {
            return Err(invalid("missing chunk terminator"));
        }
        on_body(&body[start..]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{os::unix::net::UnixListener, thread::JoinHandle};

    /// Serves one canned response and returns the raw request it received.
    fn serve_once(dir: &Path, response: &'static [u8]) -> (std::path::PathBuf, JoinHandle<String>) {
        let socket = dir.join("test.sock");
        let listener = UnixListener::bind(&socket).unwrap();
        let handle = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut request = String::new();
            let mut length = 0;
            loop {
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                if let Some(value) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                    length = value.trim().parse().unwrap();
                }
                request.push_str(&line);
                if line == "\r\n" {
                    break;
                }
            }
            let mut body = vec![0; length];
            reader.read_exact(&mut body).unwrap();
            request.push_str(&String::from_utf8(body).unwrap());
            (&stream).write_all(response).unwrap();
            request
        });
        (socket, handle)
    }

    #[test]
    fn sends_bearer_and_json_and_reads_a_sized_response() {
        let dir = tempfile::tempdir().unwrap();
        let (socket, server) = serve_once(
            dir.path(),
            b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 11\r\n\r\n{\"ok\":true}",
        );
        let response = request(
            &socket,
            "POST",
            "/v1/chat/completions",
            Some("k3y"),
            Some(b"{\"a\":1}"),
            Duration::from_secs(5),
        )
        .unwrap();
        assert_eq!(response.status, 200);
        assert_eq!(response.body, b"{\"ok\":true}");
        let sent = server.join().unwrap();
        assert!(sent.starts_with("POST /v1/chat/completions HTTP/1.1\r\n"));
        assert!(sent.contains("Authorization: Bearer k3y\r\n"));
        assert!(sent.contains("Content-Length: 7\r\n"));
        assert!(sent.ends_with("\r\n\r\n{\"a\":1}"));
    }

    #[test]
    fn reads_chunked_and_close_delimited_bodies() {
        let dir = tempfile::tempdir().unwrap();
        let (socket, server) = serve_once(
            dir.path(),
            b"HTTP/1.1 503 Service Unavailable\r\nTransfer-Encoding: chunked\r\n\r\n4\r\nLoad\r\n3;x=y\r\ning\r\n0\r\n\r\n",
        );
        let response = request(
            &socket,
            "GET",
            "/health",
            None,
            None,
            Duration::from_secs(5),
        )
        .unwrap();
        assert_eq!(response.status, 503);
        assert_eq!(response.body, b"Loading");
        assert!(!server.join().unwrap().contains("Authorization"));

        let dir = tempfile::tempdir().unwrap();
        let (socket, server) = serve_once(dir.path(), b"HTTP/1.0 200 OK\r\n\r\nplain");
        let response = request(
            &socket,
            "GET",
            "/health",
            None,
            None,
            Duration::from_secs(5),
        )
        .unwrap();
        assert_eq!(
            (response.status, response.body.as_slice()),
            (200, &b"plain"[..])
        );
        server.join().unwrap();
    }

    #[test]
    fn cancelling_closes_the_connection_and_ends_the_wait() {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("test.sock");
        let listener = UnixListener::bind(&socket).unwrap();
        let cancel = CancelToken::default();
        let client = std::thread::spawn({
            let (socket, cancel) = (socket.clone(), cancel.clone());
            move || {
                request_cancellable(
                    &socket,
                    "POST",
                    "/v1/chat/completions",
                    None,
                    Some(b"{}"),
                    Duration::from_secs(60),
                    &cancel,
                    &mut |_| {},
                )
            }
        });
        // The server has the whole request and is still working on it.
        let (stream, _) = listener.accept().unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(30)))
            .unwrap();
        let mut reader = BufReader::new(stream);
        while read_line(&mut reader).unwrap() != "" {}
        let mut body = [0; 2];
        reader.read_exact(&mut body).unwrap();

        cancel.cancel();

        // It sees the client leave, and the client stops waiting.
        assert_eq!(reader.read(&mut body).unwrap(), 0);
        assert!(client.join().unwrap().is_err());
        // Nothing is sent for a request cancelled before it started.
        let refused = request_cancellable(
            &socket,
            "POST",
            "/v1/chat/completions",
            None,
            Some(b"{}"),
            Duration::from_secs(5),
            &cancel,
            &mut |_| {},
        );
        assert_eq!(refused.unwrap_err().kind(), io::ErrorKind::Interrupted);
        let mut nothing = Vec::new();
        listener
            .accept()
            .unwrap()
            .0
            .read_to_end(&mut nothing)
            .unwrap();
        assert!(nothing.is_empty());
    }

    #[test]
    fn a_chunked_body_is_passed_on_as_it_arrives() {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("test.sock");
        let listener = UnixListener::bind(&socket).unwrap();
        let (seen, seen_by_client) = std::sync::mpsc::channel();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            stream
                .write_all(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n3\r\none\r\n")
                .unwrap();
            // The rest is sent only once the client has shown the start.
            let first: Vec<u8> = seen_by_client
                .recv_timeout(Duration::from_secs(30))
                .unwrap();
            stream.write_all(b"3\r\ntwo\r\n0\r\n\r\n").unwrap();
            first
        });
        let mut pieces = Vec::new();
        let response = request_cancellable(
            &socket,
            "GET",
            "/",
            None,
            None,
            Duration::from_secs(30),
            &CancelToken::default(),
            &mut |piece| {
                pieces.push(piece.to_vec());
                let _ = seen.send(piece.to_vec());
            },
        )
        .unwrap();
        assert_eq!(server.join().unwrap(), b"one");
        assert_eq!(pieces, [b"one".to_vec(), b"two".to_vec()]);
        assert_eq!(response.body, b"onetwo");
    }

    #[test]
    fn rejects_malformed_responses_and_missing_sockets() {
        let dir = tempfile::tempdir().unwrap();
        let (socket, server) = serve_once(dir.path(), b"SSH-2.0-nope\r\n\r\n");
        assert!(request(
            &socket,
            "GET",
            "/health",
            None,
            None,
            Duration::from_secs(5)
        )
        .is_err());
        server.join().unwrap();

        let dir = tempfile::tempdir().unwrap();
        let (socket, server) = serve_once(
            dir.path(),
            b"HTTP/1.1 200 OK\r\nContent-Length: 10\r\n\r\nshort",
        );
        assert!(request(
            &socket,
            "GET",
            "/health",
            None,
            None,
            Duration::from_secs(5)
        )
        .is_err());
        server.join().unwrap();

        assert!(request(
            &dir.path().join("absent.sock"),
            "GET",
            "/health",
            None,
            None,
            Duration::from_secs(1)
        )
        .is_err());
    }
}
