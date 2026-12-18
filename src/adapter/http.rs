//! The HTTP adapter engine: build a request from the file's templates, send it, read the answer.
//!
//! Three layers, each usable alone:
//!
//! - [`Builder`]: a [`Request`] template expanded for one row and form ([`Builder::build`]). No
//!   client, no I/O: the speed run sends the same [`BuiltRequest`]s with its own async client.
//! - [`read_answer`] and [`read_candidates`]: a status and a body read through a [`Reading`].
//! - [`Engine`]: both, with a shared blocking client and the adapter's timeout.
//!
//! Nothing here prints. Error strings never carry a URL or a body (a URL holds the address).

use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use serde_json::Value;

use super::{Adapter, LevelRule, Reading, Request};
use crate::answer::{Answer, Failure, Level, Outcome};
use crate::row::{Form, Row};

/// A request ready to send.
#[derive(Clone, Debug, PartialEq)]
pub struct BuiltRequest {
    /// `GET` or `POST`.
    pub method: String,
    /// The full URL, query included. It carries the address: never print it; only the local
    /// failures log (`failures.jsonl`, never exported) keeps it.
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: Option<String>,
}

/// Expands an adapter's request templates. Cheap to clone; holds no client.
#[derive(Clone, Debug)]
pub struct Builder {
    adapter: Adapter,
    base: String,
    key: String,
    country_hint: bool,
}

impl Builder {
    /// `base` may be empty when no template uses `{base}`.
    pub fn new(adapter: &Adapter, base: &str) -> Result<Builder> {
        let base = base.trim().trim_end_matches('/').to_string();
        if !base.is_empty() {
            let url = reqwest::Url::parse(&base).with_context(|| format!("--base-url {base:?} is not a URL"))?;
            if !matches!(url.scheme(), "http" | "https") {
                bail!("--base-url {base:?}: only http and https are supported");
            }
        }
        let key = adapter.file.key_env.as_deref().and_then(|k| std::env::var(k).ok()).unwrap_or_default();
        Ok(Builder { adapter: adapter.clone(), base, key, country_hint: false })
    }

    /// Whether the one-line forms carry the row's country (`{country}`, `{country_lower}`); the
    /// fielded form always carries `{country}`.
    pub fn with_country_hint(mut self, on: bool) -> Builder {
        self.country_hint = on;
        self
    }

    pub fn adapter(&self) -> &Adapter {
        &self.adapter
    }

    /// `s` with the API key masked as `{key}`, as written and as percent-encoded.
    pub fn mask(&self, s: &str) -> String {
        if self.key.is_empty() {
            return s.to_string();
        }
        s.replace(&self.key, "{key}").replace(&percent_encode(&self.key), "{key}")
    }

    /// The template a form is sent with: `fielded` for the fielded form, `line` for the three
    /// one-line forms. `None` when the adapter does not offer it.
    pub fn template(&self, form: Form) -> Option<&Request> {
        let g = self.adapter.file.geocode.as_ref()?;
        match form {
            Form::Fielded => g.fielded.as_ref(),
            Form::Line | Form::LineNopostcode | Form::MadeUpNumber => g.line.as_ref(),
        }
    }

    /// The request for one row in one form. `None` when the adapter has no request for the
    /// form, or the form does not apply to the row (a made-up number on a street without one).
    pub fn build(&self, row: &Row, form: Form) -> Option<BuiltRequest> {
        let template = self.template(form)?;
        // A row with only the source's one-line string has no fields to send.
        if form == Form::Fielded && row.street.trim().is_empty() {
            return None;
        }
        let made_up;
        let row = if form == Form::MadeUpNumber {
            made_up = row.made_up_number()?;
            &made_up
        } else {
            row
        };
        self.expand(template, &row_vars(row, form, self.country_hint))
    }

    fn expand(&self, t: &Request, vars: &[(&str, String)]) -> Option<BuiltRequest> {
        let fill = |s: &str, enc: Enc| fill(s, vars, &self.base, &self.key, enc);
        let mut url = reqwest::Url::parse(&fill(&t.url, Enc::Path)).ok()?;
        let query: Vec<(String, String)> = t
            .query
            .iter()
            .map(|(k, v)| (k.clone(), fill(v, Enc::None)))
            .filter(|(_, v)| !v.trim().is_empty())
            .collect();
        if !query.is_empty() {
            url.query_pairs_mut().extend_pairs(query);
        }
        let headers = t
            .headers
            .iter()
            .map(|(k, v)| (k.clone(), fill(v, Enc::None)))
            .filter(|(_, v)| !v.trim().is_empty())
            .collect();
        let body = t.body.as_ref().map(|b| fill(b, Enc::Json));
        let method = t.method.as_deref().unwrap_or("GET").to_ascii_uppercase();
        Some(BuiltRequest { method, url: url.into(), headers, body })
    }
}

/// The placeholders of a row in a form. `{housenumber}` and `{street_name}` split `{street}`
/// where [`Row::street_parts`] can; otherwise the number is empty and the name is the whole
/// street. The line-nopostcode form has no `{postcode}` either;
/// the one-line forms have no country (`{country}`, `{country_lower}`) unless `hint`.
fn row_vars(row: &Row, form: Form, hint: bool) -> Vec<(&'static str, String)> {
    let nopostcode = form == Form::LineNopostcode;
    let opt = |v: &Option<String>| v.as_deref().map(str::trim).unwrap_or("").to_string();
    let country = if form == Form::Fielded || hint { opt(&row.country) } else { String::new() };
    let (housenumber, street_name) = match row.street_parts() {
        Some((n, name)) => (n.to_string(), name),
        None => (String::new(), row.street.trim().to_string()),
    };
    vec![
        ("line", row.line(!nopostcode)),
        ("street", row.street.trim().to_string()),
        ("housenumber", housenumber),
        ("street_name", street_name),
        ("unit", opt(&row.unit)),
        ("city", opt(&row.city)),
        ("region", opt(&row.region)),
        ("postcode", if nopostcode { String::new() } else { opt(&row.postcode) }),
        ("country_lower", country.to_lowercase()),
        ("country", country.to_uppercase()),
    ]
}

#[derive(Clone, Copy)]
enum Enc {
    /// Query values and headers: as is (the URL library encodes query values).
    None,
    /// URL path: percent-encoded; `{base}` is inserted as is.
    Path,
    /// JSON body: escaped for inside a JSON string.
    Json,
}

fn fill(template: &str, vars: &[(&str, String)], base: &str, key: &str, enc: Enc) -> String {
    let mut out = String::with_capacity(template.len() + 32);
    let mut rest = template;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        let Some(close) = after.find('}') else {
            out.push_str(&rest[open..]);
            return out;
        };
        let name = &after[..close];
        let value = match name {
            "key" => Some(key),
            _ => vars.iter().find(|(n, _)| *n == name).map(|(_, v)| v.as_str()),
        };
        match value {
            _ if name == "base" => out.push_str(base),
            Some(v) => match enc {
                Enc::None => out.push_str(v),
                Enc::Path => out.push_str(&percent_encode(v)),
                Enc::Json => {
                    let s = serde_json::to_string(v).unwrap_or_default();
                    out.push_str(&s[1..s.len() - 1]);
                }
            },
            // Not a placeholder (a JSON body's own brace, say): the brace is kept and the scan
            // goes on from just after it, so `{"q": "{line}"}` still fills `{line}`.
            None => {
                out.push('{');
                rest = after;
                continue;
            }
        }
        rest = &after[close + 1..];
    }
    out.push_str(rest);
    out
}

/// Percent-encode everything but RFC 3986 unreserved characters.
pub fn percent_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// What a response read to, before the run adds id, form, ms and config hash.
#[derive(Clone, Debug, PartialEq)]
pub struct Read {
    pub outcome: Outcome,
    pub lat: Option<f64>,
    pub lon: Option<f64>,
    pub level: Option<Level>,
    pub label: Option<String>,
    pub number: Option<String>,
    pub country: Option<String>,
    pub raw: Value,
    pub error: Option<String>,
}

impl Read {
    pub fn failed(outcome: Outcome, error: impl Into<String>) -> Read {
        Read {
            outcome,
            lat: None,
            lon: None,
            level: None,
            label: None,
            number: None,
            country: None,
            raw: Value::Null,
            error: Some(error.into()),
        }
    }
    pub fn no_match() -> Read {
        Read {
            outcome: Outcome::NoMatch,
            lat: None,
            lon: None,
            level: None,
            label: None,
            number: None,
            country: None,
            raw: Value::Null,
            error: None,
        }
    }
    pub fn into_answer(self, id: &str, form: Form, ms: f64, cfg: &str) -> Answer {
        Answer {
            id: id.to_string(),
            form,
            outcome: self.outcome,
            lat: self.lat,
            lon: self.lon,
            level: self.level,
            label: self.label,
            number: self.number,
            country: self.country,
            mutation: None,
            ms: round_ms(ms),
            raw: self.raw,
            error: self.error,
            cfg: cfg.to_string(),
        }
    }
}

/// One candidate of a response.
#[derive(Clone, Debug, PartialEq)]
pub struct Candidate {
    pub lat: f64,
    pub lon: f64,
    pub level: Level,
    pub label: Option<String>,
    pub number: Option<String>,
    pub country: Option<String>,
    pub raw: Value,
}

/// Every candidate of a response, in the system's order. `Err` is the outcome when the response
/// is not a list of candidates: an HTTP error, or a parse error. An empty (or null) list is
/// `Ok(vec![])`, and so is a status in `no_match_status`. An object in place of the list is one
/// candidate, for APIs that answer with a single result, and an empty object (`{}`) is none.
/// A candidate that cannot be read fails the whole response as a parse error, so a broken
/// adapter shows instead of hiding as a miss.
// The error is the finished answer (an HTTP or parse error), built once per request.
#[allow(clippy::result_large_err)]
pub fn read_candidates(reading: &Reading, status: u16, body: &str) -> Result<Vec<Candidate>, Read> {
    if reading.no_match_status.contains(&status) {
        return Ok(Vec::new());
    }
    if !(200..300).contains(&status) {
        return Err(Read::failed(Outcome::HttpError, format!("HTTP {status}")));
    }
    let doc: Value = serde_json::from_str(body)
        .map_err(|e| Read::failed(Outcome::ParseError, format!("response is not JSON ({})", json_category(&e))))?;
    let list = match lookup(&doc, &reading.results) {
        Some(Value::Array(a)) => a.as_slice(),
        Some(Value::Null) => &[],
        Some(Value::Object(o)) if o.is_empty() => &[],
        Some(one @ Value::Object(_)) => std::slice::from_ref(one),
        Some(_) => {
            return Err(Read::failed(Outcome::ParseError, format!("{} is not a list or an object", reading.results)));
        }
        None => return Err(Read::failed(Outcome::ParseError, format!("no {} in the response", reading.results))),
    };
    list.iter()
        .enumerate()
        .map(|(i, c)| read_candidate(reading, c).map_err(|e| Read::failed(Outcome::ParseError, format!("[{i}]: {e}"))))
        .collect()
}

/// The answer to one geocoding request: the first candidate, or the outcome that stopped it.
pub fn read_answer(reading: &Reading, status: u16, body: &str) -> Read {
    match read_candidates(reading, status, body) {
        Err(r) => r,
        Ok(list) => match list.into_iter().next() {
            None => Read::no_match(),
            Some(c) => Read {
                outcome: Outcome::Match,
                lat: Some(c.lat),
                lon: Some(c.lon),
                level: Some(c.level),
                label: c.label,
                number: c.number,
                country: c.country,
                raw: c.raw,
                error: None,
            },
        },
    }
}

fn read_candidate(reading: &Reading, c: &Value) -> Result<Candidate, String> {
    let lat = number_at(c, &reading.lat)?;
    let lon = number_at(c, &reading.lon)?;
    if !(-90.0..=90.0).contains(&lat) || !(-180.0..=180.0).contains(&lon) {
        return Err(format!("coordinate out of range ({lat}, {lon})"));
    }
    let label = reading.label.as_deref().and_then(|p| lookup(c, p)).and_then(|v| match v {
        Value::String(s) => Some(s.clone()),
        Value::Null => None,
        other => Some(other.to_string()),
    });
    let number = match &reading.housenumber {
        Some(p) => lookup(c, p).and_then(|v| match v {
            Value::String(s) => Some(s.trim().to_string()),
            Value::Number(n) => Some(n.to_string()),
            _ => None,
        }),
        None if reading.housenumber_in_label => label.as_deref().and_then(leading_number),
        None => None,
    }
    .filter(|n| !n.is_empty());
    let mut raw = serde_json::Map::new();
    for p in &reading.raw {
        if let Some(v) = lookup(c, p).filter(|v| !v.is_null()) {
            raw.insert(p.clone(), v.clone());
        }
    }
    let level = reading.levels.iter().find(|r| rule_holds(r, c)).map(|r| r.level).unwrap_or(reading.level_default);
    let raw = if raw.is_empty() { Value::Null } else { Value::Object(raw) };
    let country = match &reading.country {
        Some(path) => lookup(c, path).and_then(Value::as_str),
        None => crate::country::PATHS.iter().find_map(|p| lookup(c, p).and_then(Value::as_str)),
    }
    .and_then(crate::country::code)
    .map(String::from);
    Ok(Candidate { lat, lon, level, label, number, country, raw })
}

/// The number that starts a label: `"123B"` from `"123B Main St, Dover"`.
fn leading_number(label: &str) -> Option<String> {
    let first = label.trim().split(|c: char| c.is_whitespace() || c == ',').next()?;
    first.starts_with(|c: char| c.is_ascii_digit()).then(|| first.to_string())
}

fn number_at(c: &Value, path: &str) -> Result<f64, String> {
    let v = lookup(c, path).filter(|v| !v.is_null()).ok_or_else(|| format!("no {path}"))?;
    let n = as_number(v).ok_or_else(|| format!("{path} is not a number"))?;
    if !n.is_finite() {
        return Err(format!("{path} is not finite"));
    }
    Ok(n)
}

fn as_number(v: &Value) -> Option<f64> {
    match v {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    }
}

/// A path within a JSON value: dotted, with `[n]` for an index; `$` (or empty) is the value.
pub fn lookup<'a>(v: &'a Value, path: &str) -> Option<&'a Value> {
    let path = path.trim();
    let path = path.strip_prefix('$').unwrap_or(path);
    let path = path.strip_prefix('.').unwrap_or(path);
    let mut cur = v;
    if path.is_empty() {
        return Some(cur);
    }
    for seg in path.split('.') {
        let (name, mut idx) = match seg.find('[') {
            Some(i) => (&seg[..i], &seg[i..]),
            None => (seg, ""),
        };
        if !name.is_empty() {
            cur = cur.as_object()?.get(name)?;
        }
        while let Some(rest) = idx.strip_prefix('[') {
            let end = rest.find(']')?;
            let i: usize = rest[..end].trim().parse().ok()?;
            cur = cur.as_array()?.get(i)?;
            idx = &rest[end + 1..];
        }
        if !idx.is_empty() {
            return None;
        }
    }
    Some(cur)
}

/// Every condition must hold. See [`LevelRule`] for what a value means.
fn rule_holds(rule: &LevelRule, c: &Value) -> bool {
    rule.when.iter().all(|(path, want)| condition(want, lookup(c, path).filter(|v| !v.is_null())))
}

fn condition(want: &toml::Value, got: Option<&Value>) -> bool {
    match want {
        toml::Value::String(s) if s.trim() == "*" => got.is_some(),
        toml::Value::String(s) => {
            let Some(got) = got else { return false };
            let s = s.trim();
            if let Some(n) = s.strip_prefix(">=").and_then(|n| n.trim().parse::<f64>().ok()) {
                return as_number(got).is_some_and(|g| g >= n);
            }
            if let Some(n) = s.strip_prefix("<=").and_then(|n| n.trim().parse::<f64>().ok()) {
                return as_number(got).is_some_and(|g| g <= n);
            }
            if let Some((lo, hi)) = s.split_once("..")
                && let (Ok(lo), Ok(hi)) = (lo.trim().parse::<f64>(), hi.trim().parse::<f64>())
            {
                return as_number(got).is_some_and(|g| g >= lo && g <= hi);
            }
            text_of(got).is_some_and(|g| g.eq_ignore_ascii_case(s))
        }
        toml::Value::Array(items) => items.iter().any(|w| condition(w, got)),
        toml::Value::Integer(i) => got.and_then(as_number).is_some_and(|g| g == *i as f64),
        toml::Value::Float(f) => got.and_then(as_number).is_some_and(|g| g == *f),
        toml::Value::Boolean(b) => got.and_then(Value::as_bool) == Some(*b),
        _ => false,
    }
}

fn text_of(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => Some(s.trim().to_string()),
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(b.to_string()),
        _ => None,
    }
}

fn json_category(e: &serde_json::Error) -> &'static str {
    match e.classify() {
        serde_json::error::Category::Io => "i/o",
        serde_json::error::Category::Syntax => "syntax error",
        serde_json::error::Category::Data => "unexpected data",
        serde_json::error::Category::Eof => "cut short",
    }
}

/// A request as sent and the response, if one came back: what the failures log keeps.
#[derive(Debug)]
pub struct Exchange {
    pub request: BuiltRequest,
    pub status: Option<u16>,
    pub response: Option<String>,
}

/// A response as it came back.
#[derive(Clone, Debug)]
pub struct Sent {
    pub status: u16,
    pub body: String,
    pub ms: f64,
}

/// Why a request got no response. `Connect` is kept apart: nothing listening is not an answer
/// from the system, so the run stops on it instead of writing it down.
#[derive(Clone, Debug, PartialEq)]
pub enum SendError {
    Connect(String),
    Timeout(String),
    Other(String),
}

impl SendError {
    pub fn into_read(self) -> Read {
        match self {
            SendError::Timeout(e) => Read::failed(Outcome::Timeout, e),
            SendError::Connect(e) | SendError::Other(e) => Read::failed(Outcome::HttpError, e),
        }
    }
}

/// The builder, a shared blocking client and the adapter's timeout. Clones share the client.
#[derive(Clone)]
pub struct Engine {
    pub builder: Builder,
    client: reqwest::blocking::Client,
    timeout: Duration,
}

impl Engine {
    /// Must not be called from inside an async runtime (it makes a blocking client).
    pub fn new(adapter: &Adapter, base: &str) -> Result<Engine> {
        let builder = Builder::new(adapter, base)?;
        let timeout = Duration::from_secs_f64(adapter.file.limits.timeout_s.max(0.001));
        let client = reqwest::blocking::Client::builder()
            .user_agent(format!("addrbench/{} (geocoder benchmark)", crate::TOOL_VERSION))
            .timeout(timeout)
            .connect_timeout(timeout.min(Duration::from_secs(10)))
            .pool_max_idle_per_host(256)
            .build()
            .context("making the HTTP client")?;
        Ok(Engine { builder, client, timeout })
    }

    /// See [`Builder::with_country_hint`].
    pub fn with_country_hint(mut self, on: bool) -> Engine {
        self.builder = self.builder.with_country_hint(on);
        self
    }

    pub fn reading(&self) -> Option<&Reading> {
        self.builder.adapter.file.geocode.as_ref().map(|g| &g.reading)
    }

    /// Send one request and read the whole body.
    pub fn send(&self, req: &BuiltRequest) -> Result<Sent, SendError> {
        let method = reqwest::Method::from_bytes(req.method.as_bytes())
            .map_err(|_| SendError::Other(format!("method {:?} is not valid", req.method)))?;
        let mut rb = self.client.request(method, &req.url);
        for (k, v) in &req.headers {
            rb = rb.header(k, v);
        }
        if let Some(b) = &req.body {
            if !req.headers.iter().any(|(k, _)| k.eq_ignore_ascii_case("content-type")) {
                rb = rb.header("content-type", "application/json");
            }
            rb = rb.body(b.clone());
        }
        let t0 = Instant::now();
        let resp = rb.send().map_err(|e| self.classify(e))?;
        let status = resp.status().as_u16();
        let body = resp.text().map_err(|e| self.classify(e))?;
        Ok(Sent { status, body, ms: t0.elapsed().as_secs_f64() * 1000.0 })
    }

    fn classify(&self, e: reqwest::Error) -> SendError {
        let e = e.without_url();
        if e.is_timeout() {
            SendError::Timeout(format!("no answer within {} s", self.timeout.as_secs_f64()))
        } else if e.is_connect() {
            SendError::Connect("could not connect".into())
        } else {
            let mut msg = e.to_string();
            let mut src = std::error::Error::source(&e);
            while let Some(s) = src {
                msg = format!("{msg}: {s}");
                src = s.source();
            }
            SendError::Other(msg)
        }
    }

    /// Ask for one row in one form. `None` when the form is not offered or does not apply.
    /// `Err` is a failure of the connection (refused, reset, closed early), which the caller
    /// may retry before writing it down with [`SendError::into_read`]; a timeout is an answer
    /// (`timeout`), not an error here. The [`Exchange`] goes with it either way.
    pub fn geocode(&self, row: &Row, form: Form, cfg: &str) -> Option<(Result<Answer, SendError>, Exchange)> {
        let request = self.builder.build(row, form)?;
        let reading = self.reading()?;
        let t0 = Instant::now();
        let mut exchange = Exchange { request, status: None, response: None };
        let result = match self.send(&exchange.request) {
            Ok(sent) => {
                let answer = read_answer(reading, sent.status, &sent.body).into_answer(&row.id, form, sent.ms, cfg);
                exchange.status = Some(sent.status);
                exchange.response = Some(sent.body);
                Ok(answer)
            }
            Err(e @ SendError::Timeout(_)) => {
                Ok(e.into_read().into_answer(&row.id, form, t0.elapsed().as_secs_f64() * 1000.0, cfg))
            }
            Err(e) => Err(e),
        };
        Some((result, exchange))
    }

    /// The failures-log line for an answer to `exchange`'s request; `None` for a match.
    pub fn failure(&self, answer: &Answer, exchange: &Exchange) -> Option<Failure> {
        let r = &exchange.request;
        Failure::of(
            answer,
            format!("{} {}", r.method, r.url),
            r.body.as_deref(),
            exchange.status,
            exchange.response.as_deref(),
            |s| self.builder.mask(s),
        )
    }
}

/// Whether any of the adapter's request templates uses `{base}`.
pub fn needs_base(adapter: &Adapter) -> bool {
    let uses = |r: &Request| {
        r.url.contains("{base}")
            || r.body.as_deref().is_some_and(|b| b.contains("{base}"))
            || r.query.values().chain(r.headers.values()).any(|v| v.contains("{base}"))
    };
    let g = adapter.file.geocode.as_ref();
    g.and_then(|g| g.fielded.as_ref()).is_some_and(uses) || g.and_then(|g| g.line.as_ref()).is_some_and(uses)
}

/// The forms an adapter can send, in order: from its `[geocode]` requests, or every form for a
/// `[command]`.
pub fn forms_offered(adapter: &Adapter) -> Vec<Form> {
    if adapter.file.command.is_some() && adapter.file.geocode.is_none() {
        return Form::ALL.to_vec();
    }
    let Some(g) = adapter.file.geocode.as_ref() else { return Vec::new() };
    Form::ALL
        .into_iter()
        .filter(|f| match f {
            Form::Fielded => g.fielded.is_some(),
            _ => g.line.is_some(),
        })
        .collect()
}

/// The base an adapter file suggests in a `# base: <url>` comment (a remote service's public
/// address), for messages only.
pub fn usual_base(adapter: &Adapter) -> Option<String> {
    adapter.text.lines().find_map(|l| l.trim().strip_prefix("# base:").map(|b| b.trim().to_string()))
}

/// Milliseconds to the microsecond, so answers files carry no float noise.
pub fn round_ms(ms: f64) -> f64 {
    (ms * 1000.0).round() / 1000.0
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An API answering with one result object rather than a list: the object is the candidate,
    /// and `{}` (all fields at their defaults, as proto3 JSON writes "nothing") is no match.
    #[test]
    fn a_single_result_object_is_one_candidate_and_an_empty_one_none() {
        let reading: Reading =
            toml::from_str("results = \"$\"\nlat = \"geo.lat\"\nlon = \"geo.lon\"\nlabel = \"name\"").unwrap();
        let one = read_candidates(&reading, 200, r#"{"geo":{"lat":48.85,"lon":2.29},"name":"x"}"#).unwrap();
        assert_eq!(one.len(), 1);
        assert_eq!((one[0].lat, one[0].lon, one[0].label.as_deref()), (48.85, 2.29, Some("x")));
        assert!(read_candidates(&reading, 200, "{}").unwrap().is_empty());
        assert_eq!(read_answer(&reading, 200, "{}").outcome, Outcome::NoMatch);
        // A non-empty object without coordinates is still a broken adapter, not a miss.
        assert_eq!(read_answer(&reading, 200, r#"{"name":"x"}"#).outcome, Outcome::ParseError);
        assert_eq!(read_answer(&reading, 200, "7").outcome, Outcome::ParseError);
    }

    /// A JSON body's own braces are not placeholders, and do not hide the ones inside them.
    #[test]
    fn a_json_body_fills_the_placeholders_inside_its_braces() {
        let vars = [("line", r#"1 "A" St, {B}"#.to_string())];
        let fill_json = |t: &str| fill(t, &vars, "http://h", "", Enc::Json);
        assert_eq!(fill_json(r#"{"q": "{line}"}"#), r#"{"q": "1 \"A\" St, {B}"}"#);
        assert_eq!(fill_json(r#"{"a": {"q": "{line}", "n": 1}}"#), r#"{"a": {"q": "1 \"A\" St, {B}", "n": 1}}"#);
        assert_eq!(fill_json(r#"{"u": "{base}", "x": "{nope}"}"#), r#"{"u": "http://h", "x": "{nope}"}"#);
        assert_eq!(fill_json("{ {line"), "{ {line");
    }
}
