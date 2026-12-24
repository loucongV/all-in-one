use std::sync::Weak;

use anyhow::{Context, Result, bail};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

use super::protocol::dispatch_mcp_http_payload;
use crate::service::WorkbenchService;

const MAX_HTTP_BODY_BYTES: usize = 2 * 1024 * 1024;

/// Tiny WSL-local HTTP/1.1 → stdin/stdout JSON-RPC relay so WSL CLIs talk to WSL `127.0.0.1`
/// while AIO handles every MCP call in-process on Windows (immune to NAT/Firewall).
pub(super) const WSL_MCP_RELAY_PY: &str = r#"
import http.server, json, sys, threading

lock = threading.Lock()
req_id = 0

class Handler(http.server.BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"
    def log_message(self, fmt, *args):
        pass
    def do_GET(self):
        self.send_response(405)
        self.send_header("Content-Length", "0")
        self.end_headers()
    def do_DELETE(self):
        self.send_response(204)
        self.send_header("Content-Length", "0")
        self.end_headers()
    def do_POST(self):
        global req_id
        if self.path.split("?")[0] != "/mcp":
            self.send_response(404)
            self.send_header("Content-Length", "0")
            self.end_headers()
            return
        auth = self.headers.get("Authorization", "")
        te = self.headers.get("Transfer-Encoding", "")
        if "chunked" in te.lower():
            chunks = []
            while True:
                size_line = self.rfile.readline().strip()
                if not size_line:
                    break
                size = int(size_line.split(b";")[0], 16)
                if size == 0:
                    self.rfile.readline()
                    break
                chunks.append(self.rfile.read(size))
                self.rfile.readline()
            body = b"".join(chunks).decode("utf-8", "replace")
        else:
            length = int(self.headers.get("Content-Length", "0") or "0")
            body = self.rfile.read(length).decode("utf-8", "replace") if length > 0 else ""
        with lock:
            req_id += 1
            frame = json.dumps({"id": req_id, "auth": auth, "body": body}, ensure_ascii=False)
            sys.stdout.write(frame + "\n")
            sys.stdout.flush()
            resp_line = sys.stdin.readline()
        if not resp_line:
            self.send_response(503)
            self.send_header("Content-Length", "0")
            self.end_headers()
            return
        resp = json.loads(resp_line)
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
    mut stream: TcpStream,
    expected_token: &str,
    weak_svc: Weak<WorkbenchService>,
) -> Result<()> {
    let mut header_buf = Vec::with_capacity(4096);
    let mut byte = [0u8; 1];
    let header_end = loop {
        if header_buf.len() >= 16 * 1024 {
            write_http_response(&mut stream, 431, "").await?;
            return Ok(());
        }
        let n = stream.read(&mut byte).await?;
        if n == 0 {
            return Ok(());
        }
        header_buf.push(byte[0]);
        if header_buf.ends_with(b"\r\n\r\n") {
            break header_buf.len();
        }
    };

    let header_str = String::from_utf8_lossy(&header_buf[..header_end]);
    let mut lines = header_str.split("\r\n");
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
        write_http_response(&mut stream, 404, "").await?;
        return Ok(());
    }
    if method == "GET" {
        write_http_response(&mut stream, 405, "").await?;
        return Ok(());
    }
    if method == "DELETE" {
        write_http_response(&mut stream, 204, "").await?;
        return Ok(());
    }
    if method != "POST" {
        write_http_response(&mut stream, 405, "").await?;
        return Ok(());
    }

    let body_bytes = if is_chunked {
        read_chunked_body(&mut stream).await?
    } else {
        if content_length > MAX_HTTP_BODY_BYTES {
            write_http_response(&mut stream, 413, "").await?;
            return Ok(());
        }
        let mut buf = vec![0u8; content_length];
        if content_length > 0 {
            stream.read_exact(&mut buf).await?;
        }
        buf
    };
    let body = String::from_utf8_lossy(&body_bytes);
    let (status, resp_body) =
        dispatch_mcp_http_payload(&auth_header, &body, expected_token, &weak_svc).await;
    write_http_response(&mut stream, status, &resp_body).await?;
    Ok(())
}

async fn read_chunked_body(stream: &mut TcpStream) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    loop {
        let mut size_line = Vec::new();
        let mut b = [0u8; 1];
        loop {
            if stream.read(&mut b).await? == 0 {
                bail!("unexpected EOF in chunked body");
            }
            size_line.push(b[0]);
            if size_line.ends_with(b"\r\n") {
                break;
            }
            if size_line.len() > 64 {
                bail!("invalid chunk size header");
            }
        }
        let size_str = String::from_utf8_lossy(&size_line)
            .trim()
            .split(';')
            .next()
            .unwrap_or_default()
            .to_owned();
        let chunk_len = usize::from_str_radix(&size_str, 16).context("invalid hex chunk size")?;
        if chunk_len == 0 {
            let mut crlf = [0u8; 2];
            let _ = stream.read_exact(&mut crlf).await;
            break;
        }
        if out.len() + chunk_len > MAX_HTTP_BODY_BYTES {
            bail!("chunked body too large");
        }
        let start = out.len();
        out.resize(start + chunk_len, 0);
        stream.read_exact(&mut out[start..]).await?;
        let mut crlf = [0u8; 2];
        stream.read_exact(&mut crlf).await?;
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
