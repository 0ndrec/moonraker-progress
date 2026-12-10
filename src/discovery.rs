//! Finds Moonraker printers on the local network.
//!
//! Moonraker's mDNS (`[zeroconf]`) is off by default, so this scans the local /24 instead:
//! a short TCP connect to ports 80 (Mainsail/Fluidd via nginx) and 7125 (Moonraker), then
//! `GET /server/info`, which must return `klippy_state`.

use crate::config::host_of;
use serde_json::Value;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpStream, UdpSocket};
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub const PORTS: [u16; 2] = [80, 7125];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    pub url: String,
    /// Klipper host name (`/printer/info`), or the IP address.
    pub name: String,
}

/// The local IPv4 address used for the default route. A UDP "connect" sends no packets.
pub fn local_ipv4() -> Option<Ipv4Addr> {
    let s = UdpSocket::bind("0.0.0.0:0").ok()?;
    s.connect("192.0.2.1:9").ok()?; // TEST-NET-1: routing lookup only
    match s.local_addr().ok()?.ip() {
        IpAddr::V4(ip) if !ip.is_loopback() && !ip.is_unspecified() => Some(ip),
        _ => None,
    }
}

/// All other hosts of `ip`'s /24.
pub fn subnet_hosts(ip: Ipv4Addr) -> Vec<Ipv4Addr> {
    let [a, b, c, own] = ip.octets();
    (1..=254u8).filter(|d| *d != own).map(|d| Ipv4Addr::new(a, b, c, d)).collect()
}

/// The printer URL for a host: port 80 serves the web UI, so it is preferred.
pub fn printer_url(ip: Ipv4Addr, port: u16) -> String {
    if port == 80 { format!("http://{ip}") } else { format!("http://{ip}:{port}") }
}

/// Moonraker's `/server/info` `result` has `klippy_state`.
pub fn is_moonraker(server_info: &Value) -> bool {
    server_info["klippy_state"].is_string()
}

/// Keeps one URL per host (the first, in port order) and drops hosts already configured.
pub fn new_printers(mut found: Vec<Found>, configured_urls: &[String]) -> Vec<Found> {
    let host = |url: &str| host_of(url).split(':').next().unwrap_or("").to_ascii_lowercase();
    let configured: Vec<String> = configured_urls.iter().map(|u| host(u)).collect();
    let mut seen = Vec::new();
    found.retain(|f| {
        let h = host(&f.url);
        let keep = !configured.contains(&h) && !seen.contains(&h);
        seen.push(h);
        keep
    });
    found
}

fn agent(timeout: Duration) -> ureq::Agent {
    ureq::Agent::config_builder().timeout_global(Some(timeout)).build().into()
}

fn get_result(agent: &ureq::Agent, url: &str) -> Option<Value> {
    let mut resp = agent.get(url).call().ok()?;
    let v: Value = serde_json::from_str(&resp.body_mut().read_to_string().ok()?).ok()?;
    Some(v["result"].clone())
}

/// Checks one host:port for Moonraker.
pub fn probe(ip: Ipv4Addr, port: u16, connect_timeout: Duration) -> Option<Found> {
    TcpStream::connect_timeout(&SocketAddr::new(IpAddr::V4(ip), port), connect_timeout).ok()?;
    let url = printer_url(ip, port);
    let a = agent(Duration::from_secs(3));
    if !is_moonraker(&get_result(&a, &format!("{url}/server/info"))?) {
        return None;
    }
    let name = get_result(&a, &format!("{url}/printer/info"))
        .and_then(|p| p["hostname"].as_str().map(String::from))
        .filter(|h| !h.is_empty())
        .unwrap_or_else(|| ip.to_string());
    Some(Found { url, name })
}

/// Probes every `(ip, port)` with `threads` workers. Results are sorted by IP, then port order.
pub fn scan_targets(targets: Vec<(Ipv4Addr, u16)>, threads: usize, connect_timeout: Duration) -> Vec<Found> {
    let queue = Arc::new(Mutex::new(targets.into_iter().enumerate().collect::<Vec<_>>()));
    let results: Arc<Mutex<Vec<(usize, Found)>>> = Arc::default();
    let workers: Vec<_> = (0..threads.max(1))
        .map(|_| {
            let (queue, results) = (queue.clone(), results.clone());
            std::thread::spawn(move || {
                loop {
                    let Some((i, (ip, port))) = queue.lock().unwrap().pop() else { break };
                    if let Some(f) = probe(ip, port, connect_timeout) {
                        results.lock().unwrap().push((i, f));
                    }
                }
            })
        })
        .collect();
    for w in workers {
        let _ = w.join();
    }
    let mut r = std::mem::take(&mut *results.lock().unwrap());
    r.sort_by_key(|(i, _)| *i);
    r.into_iter().map(|(_, f)| f).collect()
}

/// Scans the local /24 for Moonraker printers that are not configured yet.
pub fn scan(configured_urls: &[String]) -> Vec<Found> {
    let Some(ip) = local_ipv4() else { return Vec::new() };
    let targets = subnet_hosts(ip).into_iter().flat_map(|h| PORTS.map(|p| (h, p))).collect();
    new_printers(scan_targets(targets, 64, Duration::from_millis(400)), configured_urls)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::FakeMoonraker;
    use serde_json::json;

    #[test]
    fn subnet() {
        let hosts = subnet_hosts(Ipv4Addr::new(192, 168, 1, 176));
        assert_eq!(hosts.len(), 253);
        assert_eq!(hosts[0], Ipv4Addr::new(192, 168, 1, 1));
        assert_eq!(*hosts.last().unwrap(), Ipv4Addr::new(192, 168, 1, 254));
        assert!(!hosts.contains(&Ipv4Addr::new(192, 168, 1, 176)), "skips itself");
    }

    #[test]
    fn urls() {
        let ip = Ipv4Addr::new(10, 0, 0, 7);
        assert_eq!(printer_url(ip, 80), "http://10.0.0.7");
        assert_eq!(printer_url(ip, 7125), "http://10.0.0.7:7125");
    }

    #[test]
    fn moonraker_detection() {
        assert!(is_moonraker(&json!({"klippy_connected": true, "klippy_state": "ready"})));
        assert!(is_moonraker(&json!({"klippy_state": "disconnected"})));
        assert!(!is_moonraker(&json!({"version": "1.0"})));
        assert!(!is_moonraker(&Value::Null));
    }

    #[test]
    fn dedupe_and_skip_configured() {
        let f = |url: &str| Found { url: url.into(), name: "x".into() };
        let found = vec![
            f("http://192.168.1.10"),
            f("http://192.168.1.10:7125"), // same host, second port
            f("http://192.168.1.156:7125"),
            f("http://192.168.1.20:7125"),
        ];
        let configured = vec!["http://192.168.1.156".to_string()];
        assert_eq!(new_printers(found, &configured), vec![f("http://192.168.1.10"), f("http://192.168.1.20:7125")]);
    }

    #[test]
    fn local_address_is_private_or_none() {
        // Works offline too: no packets are sent.
        if let Some(ip) = local_ipv4() {
            assert!(!ip.is_loopback());
        }
    }

    #[test]
    fn probe_finds_fake_moonraker() {
        let f = FakeMoonraker::start();
        f.route("/server/info", 200, r#"{"result": {"klippy_connected": true, "klippy_state": "ready"}}"#)
            .route("/printer/info", 200, r#"{"result": {"hostname": "voron"}}"#);
        let found = probe(Ipv4Addr::LOCALHOST, f.port, Duration::from_millis(500)).unwrap();
        assert_eq!(found, Found { url: format!("http://127.0.0.1:{}", f.port), name: "voron".into() });
    }

    #[test]
    fn probe_falls_back_to_ip_name_and_rejects_other_servers() {
        let f = FakeMoonraker::start();
        f.route("/server/info", 200, r#"{"result": {"klippy_state": "startup"}}"#);
        assert_eq!(probe(Ipv4Addr::LOCALHOST, f.port, Duration::from_millis(500)).unwrap().name, "127.0.0.1");

        let other = FakeMoonraker::start();
        other.route("/server/info", 200, r#"{"result": {"version": "nginx"}}"#);
        assert_eq!(probe(Ipv4Addr::LOCALHOST, other.port, Duration::from_millis(500)), None);

        let closed = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        assert_eq!(probe(Ipv4Addr::LOCALHOST, closed, Duration::from_millis(500)), None);
    }

    #[test]
    fn parallel_scan_keeps_order() {
        let a = FakeMoonraker::start();
        a.route("/server/info", 200, r#"{"result": {"klippy_state": "ready"}}"#)
            .route("/printer/info", 200, r#"{"result": {"hostname": "a"}}"#);
        let b = FakeMoonraker::start();
        b.route("/server/info", 200, r#"{"result": {"klippy_state": "ready"}}"#)
            .route("/printer/info", 200, r#"{"result": {"hostname": "b"}}"#);
        let closed = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let lo = Ipv4Addr::LOCALHOST;
        let found = scan_targets(vec![(lo, a.port), (lo, closed), (lo, b.port)], 3, Duration::from_millis(500));
        assert_eq!(found.iter().map(|f| f.name.as_str()).collect::<Vec<_>>(), ["a", "b"]);
    }

    /// Scans the real network: `cargo test live_scan -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn live_scan() {
        let started = std::time::Instant::now();
        let found = scan(&[]);
        println!("local ip: {:?}, took {:?}", local_ipv4(), started.elapsed());
        for f in &found {
            println!("{f:?}");
        }
    }
}
