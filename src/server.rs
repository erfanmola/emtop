//! A deliberately small, read-only HTTP server for companion apps.

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream, ToSocketAddrs};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::hub::Hub;
use crate::metrics::Snapshot;

const MAX_CONNECTIONS: usize = 32;
const MAX_HEAD: usize = 8 * 1024;

pub struct Server {
    pub addr: SocketAddr,
}

/// Binds now, so errors surface to the caller, then serves in the background.
/// `token` of `None` disables authentication.
pub fn start(hub: Arc<Hub>, listen: &str, token: Option<String>) -> std::io::Result<Server> {
    let addr = listen
        .to_socket_addrs()?
        .next()
        .ok_or_else(|| std::io::Error::other("no address"))?;
    let listener = TcpListener::bind(addr)?;
    let addr = listener.local_addr()?;
    let token: Option<Arc<str>> = token.map(Into::into);
    let open = Arc::new(AtomicUsize::new(0));
    thread::Builder::new().name("http".into()).spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else {
                thread::sleep(Duration::from_millis(100));
                continue;
            };
            if open.fetch_add(1, Ordering::SeqCst) >= MAX_CONNECTIONS {
                open.fetch_sub(1, Ordering::SeqCst);
                let _ = respond(&mut stream, 503, "application/json", br#"{"error":"busy"}"#);
                continue;
            }
            let (hub, token, count) = (hub.clone(), token.clone(), open.clone());
            let spawned = thread::Builder::new()
                .name("http-conn".into())
                .spawn(move || {
                    let _ = handle(&hub, &mut stream, token.as_deref());
                    count.fetch_sub(1, Ordering::SeqCst);
                });
            if spawned.is_err() {
                open.fetch_sub(1, Ordering::SeqCst);
            }
        }
    })?;
    Ok(Server { addr })
}

fn handle(hub: &Hub, stream: &mut TcpStream, token: Option<&str>) -> std::io::Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    stream.set_write_timeout(Some(Duration::from_secs(10)))?;
    let started = Instant::now();
    let mut head = Vec::with_capacity(512);
    let mut chunk = [0u8; 1024];
    while !head.windows(4).any(|w| w == b"\r\n\r\n") {
        let n = stream.read(&mut chunk)?;
        if n == 0 || head.len() + n > MAX_HEAD || started.elapsed() > Duration::from_secs(10) {
            return Ok(());
        }
        head.extend_from_slice(&chunk[..n]);
    }
    let head = String::from_utf8_lossy(&head);
    let mut lines = head.split("\r\n");
    let mut request = lines.next().unwrap_or_default().split(' ');
    let method = request.next().unwrap_or_default();
    let target = request.next().unwrap_or_default();
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    let param = |name: &str| {
        query
            .split('&')
            .filter_map(|kv| kv.split_once('='))
            .find(|(k, _)| *k == name)
            .map(|(_, v)| v)
    };

    if method != "GET" {
        return reply(stream, 405, &json!({"error": "only GET is supported"}));
    }
    if path == "/v1/health" {
        return reply(
            stream,
            200,
            &json!({"ok": true, "version": env!("CARGO_PKG_VERSION")}),
        );
    }
    if let Some(expected) = token {
        let given = lines
            .filter_map(|l| l.split_once(':'))
            .find(|(k, _)| k.eq_ignore_ascii_case("authorization"))
            .and_then(|(_, v)| v.trim().strip_prefix("Bearer "));
        if !given.is_some_and(|g| same(g.trim(), expected)) {
            return reply(
                stream,
                401,
                &json!({"error": "missing or wrong bearer token"}),
            );
        }
    }

    match path {
        "/v1/summary" => reply(stream, 200, &summary(&hub.snapshot())),
        "/v1/snapshot" => {
            let top = param("processes").and_then(|v| v.parse().ok()).unwrap_or(0);
            reply(stream, 200, &full(hub, top))
        }
        "/v1/history" => {
            let points: usize = param("points")
                .and_then(|v| v.parse().ok())
                .unwrap_or(usize::MAX);
            let mut value = serde_json::to_value(&hub.read().history).unwrap_or_default();
            tail(&mut value, points);
            reply(stream, 200, &value)
        }
        "/v1/stream" => {
            let everything = param("view") == Some("snapshot");
            stream.write_all(
                b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
            )?;
            let mut seq = 0;
            loop {
                if hub.wait_newer(seq, Duration::from_secs(15)) {
                    let snapshot = hub.snapshot();
                    seq = snapshot.seq;
                    let value = if everything {
                        serde_json::to_value(&*snapshot).unwrap_or_default()
                    } else {
                        summary(&snapshot)
                    };
                    write!(stream, "data: {value}\n\n")?;
                } else {
                    stream.write_all(b": keep-alive\n\n")?;
                }
                stream.flush()?;
            }
        }
        _ => reply(stream, 404, &json!({"error": "unknown path"})),
    }
}

/// Compact view with what a status bar needs.
pub fn summary(s: &Snapshot) -> Value {
    let root = s
        .filesystems
        .iter()
        .find(|f| f.mount == "/")
        .map(|f| json!({"used": f.used, "total": f.total, "pct": f.used_fraction() * 100.0}));
    let (rx, tx) = s
        .networks
        .iter()
        .filter(|n| n.physical)
        .fold((0.0, 0.0), |a, n| (a.0 + n.rx_bps, a.1 + n.tx_bps));
    json!({
        "seq": s.seq,
        "timestamp_ms": s.timestamp_ms,
        "hostname": s.host.hostname,
        "uptime_secs": s.host.uptime_secs,
        "cpu": {"usage_pct": s.cpu.usage.total, "temp_c": s.cpu.temp_c, "power_w": s.cpu.power_w, "load1": s.cpu.load[0]},
        "memory": {"used": s.memory.used, "total": s.memory.total, "swap_used": s.memory.swap_used},
        "gpus": s.gpus.iter().map(|g| json!({
            "name": g.name, "usage_pct": g.util_pct, "temp_c": g.temp_c, "power_w": g.power_w,
            "memory_used": g.mem_used, "memory_total": g.mem_total, "fan_pct": g.fan_pct,
        })).collect::<Vec<_>>(),
        "disk_root": root,
        "network": {"rx_bps": rx, "tx_bps": tx},
    })
}

fn full(hub: &Hub, top: usize) -> Value {
    if top > 0 {
        hub.want_processes();
    }
    let snapshot = hub.snapshot();
    let mut value = serde_json::to_value(&*snapshot).unwrap_or_default();
    if top > 0 {
        let mut procs: Vec<_> = snapshot.processes.iter().filter(|p| !p.is_thread).collect();
        procs.sort_by(|a, b| b.cpu_pct.total_cmp(&a.cpu_pct));
        procs.truncate(top.min(100));
        value["processes"] = serde_json::to_value(procs).unwrap_or_default();
    }
    value
}

/// Keeps the newest `points` entries of every series.
fn tail(value: &mut Value, points: usize) {
    match value {
        Value::Array(a) if a.first().is_some_and(Value::is_number) => {
            a.drain(..a.len().saturating_sub(points));
        }
        Value::Array(a) => a.iter_mut().for_each(|v| tail(v, points)),
        Value::Object(o) => o.values_mut().for_each(|v| tail(v, points)),
        _ => {}
    }
}

/// Comparison whose duration does not depend on where the strings differ.
fn same(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0u8, |d, (x, y)| d | (x ^ y)) == 0
}

fn reply(stream: &mut TcpStream, status: u16, body: &Value) -> std::io::Result<()> {
    respond(
        stream,
        status,
        "application/json",
        body.to_string().as_bytes(),
    )
}

fn respond(stream: &mut TcpStream, status: u16, kind: &str, body: &[u8]) -> std::io::Result<()> {
    let reason = match status {
        200 => "OK",
        401 => "Unauthorized",
        404 => "Not Found",
        405 => "Method Not Allowed",
        _ => "Service Unavailable",
    };
    write!(
        stream,
        "HTTP/1.1 {status} {reason}\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
        body.len()
    )?;
    stream.write_all(body)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(addr: SocketAddr, request: &str) -> String {
        let mut stream = TcpStream::connect(addr).unwrap();
        stream.write_all(request.as_bytes()).unwrap();
        let mut reply = String::new();
        stream.read_to_string(&mut reply).unwrap();
        reply
    }

    #[test]
    fn everything_but_health_needs_the_token() {
        let hub = Hub::start(250, false, || {});
        assert!(hub.wait_newer(0, Duration::from_secs(5)));
        let addr = start(hub, "127.0.0.1:0", Some("sesame".into()))
            .unwrap()
            .addr;
        let get =
            |path: &str, auth: &str| request(addr, &format!("GET {path} HTTP/1.1\r\n{auth}\r\n"));

        assert!(get("/v1/health", "").starts_with("HTTP/1.1 200"));
        for path in [
            "/v1/summary",
            "/v1/snapshot",
            "/v1/history",
            "/v1/stream",
            "/nope",
        ] {
            assert!(get(path, "").starts_with("HTTP/1.1 401"), "{path}");
            assert!(
                get(path, "Authorization: Bearer nope\r\n").starts_with("HTTP/1.1 401"),
                "{path}"
            );
        }
        let auth = "Authorization: Bearer sesame\r\n";
        assert!(get("/v1/summary", auth).contains("\"cpu\""));
        assert!(get("/nope", auth).starts_with("HTTP/1.1 404"));
        assert!(request(addr, "POST /v1/summary HTTP/1.1\r\n\r\n").starts_with("HTTP/1.1 405"));
    }

    #[test]
    fn command_lines_are_never_served() {
        let hub = Hub::start(250, false, || {});
        assert!(hub.wait_newer(0, Duration::from_secs(5)));
        let value = full(&hub, 100);
        assert!(!value["processes"].as_array().unwrap().is_empty());
        assert!(!value.to_string().contains("--config configs/"));
    }

    #[test]
    fn history_can_be_trimmed() {
        let mut v = json!({"cpu": [1, 2, 3], "gpus": [{"util": [4, 5, 6]}]});
        tail(&mut v, 2);
        assert_eq!(v, json!({"cpu": [2, 3], "gpus": [{"util": [5, 6]}]}));
    }
}
