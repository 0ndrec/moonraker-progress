//! Test helper: a tiny fake Moonraker HTTP server on 127.0.0.1 with canned responses.

use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};

type Routes = Arc<Mutex<Vec<(String, u16, String)>>>;

pub struct FakeMoonraker {
    pub url: String,
    pub port: u16,
    routes: Routes,
    /// Every request path received, in order.
    pub requests: Arc<Mutex<Vec<String>>>,
}

impl FakeMoonraker {
    pub fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let routes: Routes = Arc::default();
        let requests: Arc<Mutex<Vec<String>>> = Arc::default();
        let (r, q) = (routes.clone(), requests.clone());
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { continue };
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut line = String::new();
                if reader.read_line(&mut line).is_err() {
                    continue;
                }
                // drain headers
                let mut h = String::new();
                while reader.read_line(&mut h).is_ok() && h.trim() != "" {
                    h.clear();
                }
                let path = line.split_whitespace().nth(1).unwrap_or("/").to_string();
                q.lock().unwrap().push(path.clone());
                let (status, body) = r
                    .lock()
                    .unwrap()
                    .iter()
                    .filter(|(prefix, _, _)| path.starts_with(prefix.as_str()))
                    .max_by_key(|(prefix, _, _)| prefix.len())
                    .map(|(_, s, b)| (*s, b.clone()))
                    .unwrap_or((404, r#"{"error": {"code": 404, "message": "Not Found"}}"#.into()));
                let resp = format!(
                    "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(resp.as_bytes());
            }
        });
        FakeMoonraker { url: format!("http://127.0.0.1:{port}"), port, routes, requests }
    }

    /// Serves `body` with `status` for paths starting with `prefix` (longest prefix wins).
    pub fn route(&self, prefix: &str, status: u16, body: impl Into<String>) -> &Self {
        let mut routes = self.routes.lock().unwrap();
        routes.retain(|(p, _, _)| p != prefix);
        routes.push((prefix.to_string(), status, body.into()));
        self
    }

    pub fn fixture(name: &str) -> String {
        std::fs::read_to_string(format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"))).unwrap()
    }

    pub fn requests_to(&self, prefix: &str) -> usize {
        self.requests.lock().unwrap().iter().filter(|p| p.starts_with(prefix)).count()
    }
}
