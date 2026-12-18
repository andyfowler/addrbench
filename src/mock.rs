//! A tiny geocoder for development and tests: std `TcpListener` on 127.0.0.1, a thread per
//! connection, HTTP/1.1 keep-alive, GET with a url-decoded query.
//!
//! It answers from a batch's own rows, found by their one-line form or by street and city, so
//! every figure of a report is non-trivial and the same every time:
//!
//! - most rows: house level, the reference point moved 2 to 40 m (Pelias: a quarter of them
//!   `interpolated`, 20 to 80 m);
//! - 15%: street level, 150 to 600 m off; 3%: house level in the wrong place, 2 to 8 km off;
//! - 10%: no match in every form; a few more miss without the postcode, and a few fielded
//!   answers drop to street level, so the forms disagree now and then;
//! - made-up house numbers: mostly no match or street level, a few at house level.
//!
//! Two shapes: Nominatim (`/search`, jsonv2 array) and Pelias (`/v1/search`,
//! `/v1/search/structured`; GeoJSON). A delay and an error rate (every k-th request a 500)
//! give the speed run something to fail against. Rows without a reference point get a made-up
//! point in the contiguous United States, so agreement has something to compare.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use serde_json::{Value, json};

use crate::cli::MockMode;
use crate::paths::Data;
use crate::row::Row;
use crate::thresholds::MADE_UP_OFFSET;
use crate::util;

/// A running mock. Stops (and frees its port) when dropped.
pub struct Mock {
    addr: SocketAddr,
    state: Arc<State>,
    accept: Option<JoinHandle<()>>,
}

impl Mock {
    /// `http://127.0.0.1:<port>`.
    pub fn base(&self) -> String {
        format!("http://{}", self.addr)
    }
    /// Requests answered so far.
    pub fn requests(&self) -> u64 {
        self.state.count.load(Ordering::Relaxed)
    }
}

impl Drop for Mock {
    fn drop(&mut self) {
        self.state.stop.store(true, Ordering::SeqCst);
        let _ = TcpStream::connect_timeout(&self.addr, Duration::from_millis(200));
        if let Some(h) = self.accept.take() {
            let _ = h.join();
        }
    }
}

/// Start a mock on 127.0.0.1, port 0. `error_rate` 0.1 answers every 10th request with a 500.
pub fn start(mode: MockMode, rows: Vec<Row>, delay_ms: f64, error_rate: f64) -> Result<Mock> {
    start_on(0, mode, rows, delay_ms, error_rate)
}

pub fn start_on(port: u16, mode: MockMode, rows: Vec<Row>, delay_ms: f64, error_rate: f64) -> Result<Mock> {
    if !(0.0..=1.0).contains(&error_rate) {
        bail!("--error-rate must be between 0 and 1");
    }
    let listener = TcpListener::bind(("127.0.0.1", port)).context("binding the mock's port")?;
    let addr = listener.local_addr()?;
    let state = Arc::new(State::new(mode, rows, delay_ms, error_rate));
    let st = state.clone();
    let accept = std::thread::Builder::new().name("mock-accept".into()).spawn(move || {
        for conn in listener.incoming() {
            if st.stop.load(Ordering::SeqCst) {
                break;
            }
            let Ok(conn) = conn else { continue };
            let st = st.clone();
            let _ = std::thread::Builder::new().name("mock-conn".into()).spawn(move || serve(conn, &st));
        }
    })?;
    Ok(Mock { addr, state, accept: Some(accept) })
}

struct State {
    mode: MockMode,
    rows: Vec<Row>,
    /// Normalised one-line form (with and without postcode) -> row.
    by_line: HashMap<String, usize>,
    /// Normalised street and city -> row.
    by_street: HashMap<(String, String), usize>,
    delay: Duration,
    error_every: u64,
    count: AtomicU64,
    stop: AtomicBool,
}

/// How the address was asked for.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Kind {
    Fielded,
    Line,
    LineNopostcode,
}

impl State {
    fn new(mode: MockMode, rows: Vec<Row>, delay_ms: f64, error_rate: f64) -> State {
        let mut by_line = HashMap::new();
        let mut by_street = HashMap::new();
        for (i, r) in rows.iter().enumerate() {
            by_line.entry(norm(&r.line(false))).or_insert(i);
            by_line.entry(norm(&r.line(true))).or_insert(i);
            by_street.entry((norm(&r.street), norm(r.city.as_deref().unwrap_or("")))).or_insert(i);
        }
        let error_every = if error_rate > 0.0 { (1.0 / error_rate).round().max(1.0) as u64 } else { 0 };
        State {
            mode,
            rows,
            by_line,
            by_street,
            delay: Duration::from_secs_f64(delay_ms.max(0.0) / 1000.0),
            error_every,
            count: AtomicU64::new(0),
            stop: AtomicBool::new(false),
        }
    }

    /// The row asked for, whether its number was made up, and how it was asked.
    fn find_line(&self, q: &str) -> Option<(usize, bool, Kind)> {
        let kind = |i: usize| {
            let r: &Row = &self.rows[i];
            if r.postcode.as_deref().is_some_and(|p| !p.trim().is_empty() && norm(q).contains(&norm(p))) {
                Kind::Line
            } else {
                Kind::LineNopostcode
            }
        };
        if let Some(&i) = self.by_line.get(&norm(q)) {
            return Some((i, false, kind(i)));
        }
        let real = unmade(q)?;
        self.by_line.get(&norm(&real)).map(|&i| (i, true, Kind::Line))
    }

    fn find_fielded(&self, street: &str, city: &str) -> Option<(usize, bool, Kind)> {
        if let Some(&i) = self.by_street.get(&(norm(street), norm(city))) {
            return Some((i, false, Kind::Fielded));
        }
        let real = unmade(street)?;
        self.by_street.get(&(norm(&real), norm(city))).map(|&i| (i, true, Kind::Fielded))
    }
}

fn norm(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase()
}

/// The text with a made-up house number put back (`100123 Main St` -> `123 Main St`).
fn unmade(s: &str) -> Option<String> {
    let t = s.trim();
    let digits: String = t.chars().take_while(|c| c.is_ascii_digit()).collect();
    let n: u64 = digits.parse().ok()?;
    if n < MADE_UP_OFFSET {
        return None;
    }
    Some(format!("{}{}", n - MADE_UP_OFFSET, &t[digits.len()..]))
}

/// FNV-1a: deterministic across runs and machines.
fn hash(parts: &[&str]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for p in parts {
        for b in p.bytes().chain([0xff]) {
            h ^= u64::from(b);
            h = h.wrapping_mul(0x0100_0000_01b3);
        }
    }
    h
}

/// What the mock says about one row asked one way.
#[derive(Debug, PartialEq)]
enum Verdict {
    None,
    /// level (`address`, `interpolated`, `street`), lat, lon
    Hit(&'static str, f64, f64),
}

fn verdict(row: &Row, made_up: bool, kind: Kind, pelias: bool) -> Verdict {
    let id = row.id.as_str();
    let (lat0, lon0) = row.reference().unwrap_or_else(|| {
        let h = hash(&[id, "where"]);
        (30.0 + (h % 1_700) as f64 / 100.0, -120.0 + ((h >> 16) % 4_500) as f64 / 100.0)
    });
    let at = |metres: (u64, u64), salt: &str| {
        let h = hash(&[id, salt, "offset"]);
        let d = (metres.0 + h % (metres.1 - metres.0 + 1)) as f64;
        let angle = (((h >> 20) % 3600) as f64 / 10.0).to_radians();
        let dlat = d * angle.cos() / 111_320.0;
        let dlon = d * angle.sin() / (111_320.0 * lat0.to_radians().cos().max(0.01));
        ((lat0 + dlat).clamp(-90.0, 90.0), (lon0 + dlon).clamp(-180.0, 180.0))
    };
    if made_up {
        return match hash(&[id, "made-up"]) % 100 {
            0..65 => Verdict::None,
            65..92 => {
                let (a, o) = at((100, 400), "made-up");
                Verdict::Hit("street", a, o)
            }
            _ => {
                let (a, o) = at((30, 200), "made-up");
                Verdict::Hit("address", a, o)
            }
        };
    }
    let form = hash(&[
        id,
        match kind {
            Kind::Fielded => "fielded",
            Kind::Line => "line",
            Kind::LineNopostcode => "nopostcode",
        },
    ]) % 100;
    match hash(&[id, "row"]) % 1000 {
        0..100 => Verdict::None,
        100..250 => {
            let (a, o) = at((150, 600), "street");
            Verdict::Hit("street", a, o)
        }
        250..280 => {
            let (a, o) = at((2_000, 8_000), "far");
            Verdict::Hit("address", a, o)
        }
        _ if kind == Kind::LineNopostcode && form < 4 => Verdict::None,
        _ if kind == Kind::Fielded && form < 3 => {
            let (a, o) = at((150, 600), "street");
            Verdict::Hit("street", a, o)
        }
        u if pelias && u % 4 == 0 => {
            let (a, o) = at((20, 80), "interpolated");
            Verdict::Hit("interpolated", a, o)
        }
        _ => {
            let (a, o) = at((2, 40), "house");
            Verdict::Hit("address", a, o)
        }
    }
}

fn serve(conn: TcpStream, st: &State) {
    let _ = conn.set_nodelay(true);
    let _ = conn.set_read_timeout(Some(Duration::from_millis(250)));
    let Ok(mut out) = conn.try_clone() else { return };
    let mut reader = BufReader::new(conn);
    let mut idle_since = Instant::now();
    loop {
        // Request line, waking now and then to notice a stop.
        let mut line = Vec::new();
        loop {
            match reader.read_until(b'\n', &mut line) {
                Ok(0) => return,
                Ok(_) => break,
                Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {
                    if st.stop.load(Ordering::SeqCst) || (line.is_empty() && idle_since.elapsed().as_secs() > 60) {
                        return;
                    }
                }
                Err(_) => return,
            }
        }
        let request_line = String::from_utf8_lossy(&line).trim().to_string();
        if request_line.is_empty() {
            continue;
        }
        let mut close = request_line.ends_with("HTTP/1.0");
        let mut length = 0usize;
        loop {
            let mut h = Vec::new();
            match reader.read_until(b'\n', &mut h) {
                Ok(0) => return,
                Ok(_) => {}
                Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {
                    if st.stop.load(Ordering::SeqCst) {
                        return;
                    }
                    continue;
                }
                Err(_) => return,
            }
            let h = String::from_utf8_lossy(&h);
            let h = h.trim();
            if h.is_empty() {
                break;
            }
            if let Some((k, v)) = h.split_once(':') {
                let (k, v) = (k.trim().to_ascii_lowercase(), v.trim());
                if k == "content-length" {
                    length = v.parse().unwrap_or(0);
                } else if k == "connection" {
                    close = v.eq_ignore_ascii_case("close");
                }
            }
        }
        if length > 0 {
            let mut body = vec![0u8; length.min(1 << 20)];
            if reader.read_exact(&mut body).is_err() {
                return;
            }
        }
        let n = st.count.fetch_add(1, Ordering::Relaxed) + 1;
        if !st.delay.is_zero() {
            std::thread::sleep(st.delay);
        }
        let target = request_line.split_whitespace().nth(1).unwrap_or("/");
        let (status, body) = if st.error_every > 0 && n.is_multiple_of(st.error_every) {
            (500, json!({"error": "mock: deliberate failure"}).to_string())
        } else {
            answer(st, target)
        };
        let reason = match status {
            200 => "OK",
            400 => "Bad Request",
            404 => "Not Found",
            _ => "Internal Server Error",
        };
        let head = format!(
            "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json; charset=utf-8\r\nContent-Length: {}\r\n{}\r\n",
            body.len(),
            if close { "Connection: close\r\n" } else { "" }
        );
        if out.write_all(head.as_bytes()).and_then(|_| out.write_all(body.as_bytes())).is_err() {
            return;
        }
        if close {
            return;
        }
        idle_since = Instant::now();
    }
}

fn answer(st: &State, target: &str) -> (u16, String) {
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    let q: HashMap<String, String> = query
        .split('&')
        .filter(|p| !p.is_empty())
        .map(|p| {
            let (k, v) = p.split_once('=').unwrap_or((p, ""));
            (url_decode(k), url_decode(v))
        })
        .collect();
    let get = |k: &str| q.get(k).map(String::as_str).unwrap_or("");
    match (st.mode, path) {
        (MockMode::Nominatim, "/search") => {
            let found = if q.contains_key("q") {
                st.find_line(get("q"))
            } else if q.contains_key("street") {
                st.find_fielded(get("street"), get("city"))
            } else {
                return (400, json!({"error": {"code": 400, "message": "Nothing to search for."}}).to_string());
            };
            let hits: Vec<Value> = found
                .and_then(|(i, made_up, kind)| match verdict(&st.rows[i], made_up, kind, false) {
                    Verdict::None => None,
                    Verdict::Hit(level, lat, lon) => Some(nominatim_place(&st.rows[i], made_up, level, lat, lon)),
                })
                .into_iter()
                .collect();
            (200, Value::Array(hits).to_string())
        }
        (MockMode::Pelias, "/v1/search" | "/v1/search/structured") => {
            let found = if path == "/v1/search" {
                st.find_line(get("text"))
            } else {
                st.find_fielded(get("address"), get("locality"))
            };
            let features: Vec<Value> = found
                .and_then(|(i, made_up, kind)| match verdict(&st.rows[i], made_up, kind, true) {
                    Verdict::None => None,
                    Verdict::Hit(level, lat, lon) => Some(pelias_feature(&st.rows[i], made_up, level, lat, lon)),
                })
                .into_iter()
                .collect();
            (200, feature_collection(features))
        }
        _ => (404, json!({"error": format!("mock {:?}: no such endpoint", st.mode)}).to_string()),
    }
}

fn house_number(row: &Row, made_up: bool) -> Option<String> {
    let n: String = row.street.trim().chars().take_while(|c| c.is_ascii_digit()).collect();
    if n.is_empty() {
        return None;
    }
    Some(if made_up { (n.parse::<u64>().unwrap_or(0) + MADE_UP_OFFSET).to_string() } else { n })
}

fn street_name(row: &Row) -> String {
    row.street.trim().trim_start_matches(|c: char| c.is_ascii_digit()).trim().to_string()
}

fn nominatim_place(row: &Row, made_up: bool, level: &str, lat: f64, lon: f64) -> Value {
    let h = hash(&[&row.id, "osm"]);
    let parts: Vec<String> = [
        if level == "street" { None } else { house_number(row, made_up) },
        Some(street_name(row)),
        row.city.clone(),
        row.region.clone(),
        row.postcode.clone(),
        row.country.clone(),
    ]
    .into_iter()
    .flatten()
    .filter(|s| !s.trim().is_empty())
    .collect();
    let (category, kind, addresstype, rank) = match level {
        "street" => ("highway", "residential", "road", 26),
        _ if h.is_multiple_of(3) => ("building", "yes", "building", 30),
        _ => ("place", "house", "place", 30),
    };
    json!({
        "place_id": h % 1_000_000_000,
        "licence": "Data © OpenStreetMap contributors, ODbL 1.0. http://osm.org/copyright",
        "osm_type": if level == "street" { "way" } else { "node" },
        "osm_id": h % 10_000_000_000,
        "lat": format!("{lat:.7}"),
        "lon": format!("{lon:.7}"),
        "category": category,
        "type": kind,
        "place_rank": rank,
        "importance": 0.00001,
        "addresstype": addresstype,
        "name": "",
        "display_name": parts.join(", "),
        "boundingbox": [format!("{:.7}", lat - 0.00005), format!("{:.7}", lat + 0.00005),
                        format!("{:.7}", lon - 0.00005), format!("{:.7}", lon + 0.00005)],
    })
}

fn pelias_feature(row: &Row, made_up: bool, level: &str, lat: f64, lon: f64) -> Value {
    let h = hash(&[&row.id, "pelias"]);
    let number = if level == "street" { None } else { house_number(row, made_up) };
    let street = street_name(row);
    let name = match &number {
        Some(n) => format!("{n} {street}"),
        None => street.clone(),
    };
    let label: Vec<String> = [Some(name.clone()), row.city.clone(), row.region.clone(), row.country.clone()]
        .into_iter()
        .flatten()
        .filter(|s| !s.trim().is_empty())
        .collect();
    let (layer, source, match_type, accuracy, confidence) = match level {
        "street" => ("street", "openstreetmap", "fallback", "centroid", 0.6),
        "interpolated" => ("address", "mixed", "interpolated", "point", 0.8),
        _ => ("address", "openaddresses", "exact", "point", 1.0),
    };
    let mut props = json!({
        "id": format!("{:012x}", h & 0xffff_ffff_ffff),
        "gid": format!("{source}:{layer}:{:012x}", h & 0xffff_ffff_ffff),
        "layer": layer,
        "source": source,
        "name": name,
        "street": street,
        "confidence": confidence,
        "match_type": match_type,
        "accuracy": accuracy,
        "label": label.join(", "),
    });
    for (k, v) in [
        ("housenumber", number),
        ("locality", row.city.clone()),
        ("region", row.region.clone()),
        ("postalcode", row.postcode.clone()),
        ("country_code", row.country.clone()),
    ] {
        if let Some(v) = v {
            props[k] = Value::String(v);
        }
    }
    json!({"type": "Feature", "geometry": {"type": "Point", "coordinates": [lon, lat]}, "properties": props})
}

fn feature_collection(features: Vec<Value>) -> String {
    json!({
        "geocoding": {"version": "0.2", "attribution": "mock", "engine": {"name": "Pelias", "version": "1.0"}},
        "type": "FeatureCollection",
        "features": features,
    })
    .to_string()
}

fn url_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'+' => out.push(b' '),
            b'%' if i + 2 < b.len() => {
                match u8::from_str_radix(std::str::from_utf8(&b[i + 1..i + 3]).unwrap_or("zz"), 16) {
                    Ok(v) => {
                        out.push(v);
                        i += 2;
                    }
                    Err(_) => out.push(b'%'),
                }
            }
            c => out.push(c),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// `addrbench mock`: serve a batch until killed.
pub fn cmd(data: &Data, args: &crate::cli::MockArgs) -> Result<()> {
    let (manifest, rows) = crate::batch::load(data, &args.batch)?;
    let n = rows.len();
    let mock = start_on(args.port, args.mode, rows, args.delay_ms, args.error_rate)?;
    let base = mock.base();
    let mode = match args.mode {
        MockMode::Nominatim => "nominatim",
        MockMode::Pelias => "pelias",
    };
    println!("{base}");
    let mut how = format!("mock {mode} geocoder answering from {} rows of {}", util::thousands(n as u64), manifest.id);
    if args.delay_ms > 0.0 {
        how += &format!(", {} ms added to each answer", args.delay_ms);
    }
    if mock.state.error_every > 0 {
        how += &match mock.state.error_every {
            1 => ", every request answered 500".to_string(),
            k => format!(", every {} request answered 500", ordinal(k)),
        };
    }
    println!("{how}");
    println!("serving until stopped (Ctrl-C)");
    println!();
    println!("next:  addrbench run {mode} --base-url {base} --name {}", manifest.id);
    std::io::stdout().flush()?;
    loop {
        std::thread::park();
    }
}

fn ordinal(n: u64) -> String {
    let suffix = match (n % 10, n % 100) {
        (_, 11..=13) => "th",
        (1, _) => "st",
        (2, _) => "nd",
        (3, _) => "rd",
        _ => "th",
    };
    format!("{n}{suffix}")
}
