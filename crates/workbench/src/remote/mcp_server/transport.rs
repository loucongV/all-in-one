use std::sync::{Arc, Weak};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;

use super::McpTokenRegistry;
use super::protocol::dispatch_mcp_http_payload;
use crate::service::WorkbenchService;

const MAX_HTTP_BODY_BYTES: usize = 2 * 1024 * 1024;
const MAX_HTTP_HEADER_BYTES: usize = 16 * 1024;
const MAX_CHUNK_LINE_BYTES: usize = 64;
const MAX_CHUNK_TRAILER_BYTES: usize = 4096;
const HTTP_IO_TIMEOUT: Duration = Duration::from_secs(15);

/// Reads a single `\n`-terminated line capped at `max_bytes` so malformed clients cannot trigger
/// unbounded memory allocation before a newline arrives.
async fn read_bounded_line(
    reader: &mut BufReader<TcpStream>,
    max_bytes: usize,
    buf: &mut Vec<u8>,
) -> Result<usize> {
    buf.clear();
    let n = (&mut *reader)
        .take((max_bytes + 1) as u64)
        .read_until(b'\n', buf)
        .await?;
    if n > max_bytes || (n == max_bytes && !buf.ends_with(b"\n")) {
        bail!("HTTP line exceeded limit of {max_bytes} bytes");
    }
    Ok(n)
}

/// Multiplexed WSL-local HTTP/1.1 → stdin/stdout JSON-RPC relay so WSL CLIs talk to WSL
/// `127.0.0.1` while AIO handles every MCP call concurrently in-process on Windows (immune to
/// NAT/Firewall and immune to head-of-line blocking when one session runs a long broker tool).
pub(super) const WSL_MCP_RELAY_PY: &str = r#"
import http.server, json, os, sys, threading

MAX_BODY = 2 * 1024 * 1024
write_lock = threading.Lock()
state_lock = threading.Lock()
next_req_id = 0
pending = {}
closed = False

def stdin_reader():
    global closed
    try:
        while True:
            line = sys.stdin.readline()
            if not line:
                break
            try:
                resp = json.loads(line)
            except Exception:
                continue
            rid = resp.get("id")
            with state_lock:
                slot = pending.pop(rid, None)
            if slot is not None:
                slot["resp"] = resp
                slot["ev"].set()
    finally:
        with state_lock:
            closed = True
            for slot in list(pending.values()):
                slot["ev"].set()
            pending.clear()
        os._exit(0)

threading.Thread(target=stdin_reader, daemon=True).start()

class Handler(http.server.BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"
    def log_message(self, fmt, *args):
        pass
    def _send_empty(self, status):
        self.send_response(status)
        self.send_header("Content-Length", "0")
        self.end_headers()
    def do_GET(self):
        self._send_empty(405)
    def do_DELETE(self):
        self._send_empty(204)
    def do_POST(self):
        global next_req_id
        if self.path.split("?")[0] != "/mcp":
            self._send_empty(404)
            return
        auth = self.headers.get("Authorization", "")
        te = self.headers.get("Transfer-Encoding", "")
        if "chunked" in te.lower():
            chunks = []
            total = 0
            while True:
                size_line = self.rfile.readline(128).strip()
                if not size_line:
                    break
                try:
                    size = int(size_line.split(b";")[0], 16)
                except ValueError:
                    self._send_empty(400)
                    return
                if size == 0:
                    self.rfile.readline(4096)
                    break
                if total + size > MAX_BODY:
                    self._send_empty(413)
                    return
                chunks.append(self.rfile.read(size))
                total += size
                self.rfile.readline(8)
            body = b"".join(chunks).decode("utf-8", "replace")
        else:
            try:
                length = int(self.headers.get("Content-Length", "0") or "0")
            except ValueError:
                self._send_empty(400)
                return
            if length < 0 or length > MAX_BODY:
                self._send_empty(413)
                return
            body = self.rfile.read(length).decode("utf-8", "replace") if length > 0 else ""

        ev = threading.Event()
        slot = {"ev": ev, "resp": None}
        with state_lock:
            if closed:
                self._send_empty(503)
                return
            next_req_id += 1
            rid = next_req_id
            pending[rid] = slot
        try:
            frame = json.dumps({"id": rid, "auth": auth, "body": body}, ensure_ascii=False)
            with write_lock:
                sys.stdout.write(frame + "\n")
                sys.stdout.flush()
        except Exception:
            with state_lock:
                pending.pop(rid, None)
            self._send_empty(503)
            return

        if not ev.wait(timeout=320):
            with state_lock:
                pending.pop(rid, None)
            self._send_empty(504)
            return
        resp = slot["resp"]
        if resp is None:
            self._send_empty(503)
            return
        status = int(resp.get("status", 200))
        payload = resp.get("body", "").encode("utf-8")
        self.send_response(status)
        if payload:
            self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(payload)))
        self.end_headers()
        if payload:
            self.wfile.write(payload)

srv = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
port = srv.server_address[1]
sys.stdout.write(f"PORT={port}\n")
sys.stdout.flush()
srv.serve_forever()
"#;

pub(super) async fn handle_http_connection(
    stream: TcpStream,
    registry: Arc<McpTokenRegistry>,
    weak_svc: Weak<WorkbenchService>,
) -> Result<()> {
    let mut reader = BufReader::with_capacity(8192, stream);
    let mut header_buf = Vec::with_capacity(2048);
    let mut line_buf = Vec::with_capacity(256);

    let header_read_res = tokio::time::timeout(HTTP_IO_TIMEOUT, async {
        loop {
            let remaining = MAX_HTTP_HEADER_BYTES.saturating_sub(header_buf.len());
            if remaining == 0 {
                return Ok::<bool, anyhow::Error>(false);
            }
            let n = match read_bounded_line(&mut reader, remaining, &mut line_buf).await {
                Ok(n) => n,
                Err(_) => return Ok(false),
            };
            if n == 0 {
                return Ok(true);
            }
            header_buf.extend_from_slice(&line_buf);
            if line_buf == b"\r\n" || line_buf == b"\n" {
                return Ok(true);
            }
        }
    })
    .await
    .context("HTTP header read timed out")??;
    if !header_read_res {
        write_http_response(reader.get_mut(), 431, "").await?;
        return Ok(());
    }
    if header_buf.is_empty() {
        return Ok(());
    }

    let header_str = String::from_utf8_lossy(&header_buf);
    let mut lines = header_str.lines();
    let request_line = lines.next().unwrap_or_default();
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or_default();
    let raw_path = parts.next().unwrap_or_default();
    let path = raw_path.split('?').next().unwrap_or_default();

    let mut content_length: usize = 0;
    let mut is_chunked = false;
    let mut auth_header = String::new();
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            let key = k.trim().to_ascii_lowercase();
            let val = v.trim();
            match key.as_str() {
                "content-length" => content_length = val.parse().unwrap_or(0),
                "transfer-encoding" if val.to_ascii_lowercase().contains("chunked") => {
                    is_chunked = true;
                }
                "authorization" => auth_header = val.to_owned(),
                _ => {}
            }
        }
    }

    if path != "/mcp" {
        write_http_response(reader.get_mut(), 404, "").await?;
        return Ok(());
    }
    if method == "GET" {
        write_http_response(reader.get_mut(), 405, "").await?;
        return Ok(());
    }
    if method == "DELETE" {
        write_http_response(reader.get_mut(), 204, "").await?;
        return Ok(());
    }
    if method != "POST" {
        write_http_response(reader.get_mut(), 405, "").await?;
        return Ok(());
    }

    let body_bytes = if is_chunked {
        tokio::time::timeout(HTTP_IO_TIMEOUT, read_chunked_body(&mut reader))
            .await
            .context("HTTP chunked body read timed out")??
    } else {
        if content_length > MAX_HTTP_BODY_BYTES {
            write_http_response(reader.get_mut(), 413, "").await?;
            return Ok(());
        }
        let mut buf = vec![0u8; content_length];
        if content_length > 0 {
            tokio::time::timeout(HTTP_IO_TIMEOUT, reader.read_exact(&mut buf))
                .await
                .context("HTTP body read timed out")??;
        }
        buf
    };
    let body = String::from_utf8_lossy(&body_bytes);
    let (status, resp_body) =
        dispatch_mcp_http_payload(&auth_header, &body, &registry, &weak_svc).await;
    write_http_response(reader.get_mut(), status, &resp_body).await?;
    Ok(())
}

async fn read_chunked_body(reader: &mut BufReader<TcpStream>) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    let mut line = Vec::with_capacity(64);
    loop {
        let n = read_bounded_line(reader, MAX_CHUNK_LINE_BYTES, &mut line)
            .await
            .context("invalid chunk size header")?;
        if n == 0 {
            bail!("unexpected EOF in chunked body");
        }
        let size_str = String::from_utf8_lossy(&line)
            .trim()
            .split(';')
            .next()
            .unwrap_or_default()
            .to_owned();
        let chunk_len = usize::from_str_radix(&size_str, 16).context("invalid hex chunk size")?;
        if chunk_len == 0 {
            let mut trailer_bytes = 0usize;
            loop {
                let remaining = MAX_CHUNK_TRAILER_BYTES.saturating_sub(trailer_bytes);
                if remaining == 0 {
                    bail!("chunked trailers exceeded limit");
                }
                let tn = read_bounded_line(reader, remaining, &mut line).await?;
                if tn == 0 || line == b"\r\n" || line == b"\n" {
                    break;
                }
                trailer_bytes += tn;
            }
            break;
        }
        if out.len() + chunk_len > MAX_HTTP_BODY_BYTES {
            bail!("chunked body too large");
        }
        let start = out.len();
        out.resize(start + chunk_len, 0);
        reader.read_exact(&mut out[start..]).await?;
        let term_n = read_bounded_line(reader, 2, &mut line)
            .await
            .context("invalid chunk payload terminator")?;
        if term_n == 0 || (line != b"\r\n" && line != b"\n") {
            bail!("invalid chunk payload terminator");
        }
    }
    Ok(out)
}

async fn write_http_response(stream: &mut TcpStream, status: u16, body: &str) -> Result<()> {
    let reason = match status {
        200 => "OK",
        202 => "Accepted",
        204 => "No Content",
        400 => "Bad Request",
        401 => "Unauthorized",
        404 => "Not Found",
        405 => "Method Not Allowed",
        413 => "Payload Too Large",
        431 => "Request Header Fields Too Large",
        _ => "Internal Server Error",
    };
    let bytes = body.as_bytes();
    let header = if bytes.is_empty() {
        format!("HTTP/1.1 {status} {reason}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
    } else {
        format!(
            "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            bytes.len()
        )
    };
    stream.write_all(header.as_bytes()).await?;
    if !bytes.is_empty() {
        stream.write_all(bytes).await?;
    }
    stream.flush().await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn wsl_mcp_relay_exits_promptly_when_stdin_closes() {
        // Stub out TCP socket bind so the test runs deterministically even inside network-isolated
        // sandboxes while executing the verbatim `WSL_MCP_RELAY_PY` script, its real `stdin_reader`
        // daemon thread, and a blocking `serve_forever()` main loop.
        let harness = r#"
import http.server, os, threading

class _StubServer:
    def __init__(self, addr, handler):
        self.server_address = (addr[0], 12345)
    def serve_forever(self):
        threading.Event().wait()

http.server.ThreadingHTTPServer = _StubServer
exec(os.environ["AIO_TEST_RELAY_PY"], {})
"#;
        let mut child = tokio::process::Command::new("python3")
            .args(["-u", "-c", harness])
            .env("AIO_TEST_RELAY_PY", WSL_MCP_RELAY_PY)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .spawn()
            .expect("spawn python3 relay");

        let stdin = child.stdin.take().expect("piped stdin");
        let stdout = child.stdout.take().expect("piped stdout");
        let mut reader = BufReader::new(stdout);
        let mut port_line = String::new();
        tokio::time::timeout(Duration::from_secs(5), reader.read_line(&mut port_line))
            .await
            .expect("relay startup timeout")
            .expect("read port line");
        assert_eq!(port_line.trim(), "PORT=12345");

        // Dropping stdin simulates AIO exiting or force-stopping on Windows.
        drop(stdin);
        let status = tokio::time::timeout(Duration::from_secs(3), child.wait())
            .await
            .expect("relay must exit on stdin EOF without leaking WSL sessions")
            .expect("wait child");
        assert!(status.success(), "expected clean exit, got {status}");
    }
}
