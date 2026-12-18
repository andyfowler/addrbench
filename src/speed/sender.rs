//! The open-loop request sender, lifted from an earlier open-loop load tester and kept to its
//! method (wrk2's): requests are scheduled by the clock at a fixed rate whatever the system
//! does, and each latency is measured from the request's *due* time, so a slow system cannot
//! hide by slowing the sender. Nothing waits for a response before the next request; the only
//! bound is a cap on requests in flight, and a request that would exceed it is counted as
//! dropped (a failure of the run, not silently skipped).
//!
//! The schedule runs on its own thread, sleeping to within 200 µs of each due time and spinning
//! the rest (an async timer has millisecond granularity, which would add up to a millisecond of
//! the sender's own lateness to every latency). That lateness is still measured: `lag` is from
//! the due time to when the request's task started, so a late sender is visible and not blamed
//! on the system. Latency is also kept from the actual send, for comparison.
//!
//! Nothing here prints a request URL or a transport error's text: the URL carries the address.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use hdrhistogram::Histogram;
use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use reqwest::{Method, Url};

use super::Prepared;

/// A prepared request, parsed once so the send path does no parsing.
struct Ready {
    method: Method,
    url: Url,
    headers: HeaderMap,
    body: Option<String>,
}

impl Ready {
    /// `index` names the request in an error (never its URL, which carries the address).
    fn from_prepared(p: &Prepared, index: usize) -> Result<Ready> {
        let what = || format!("request {} of the replay", index + 1);
        let method = Method::from_bytes(p.method.to_ascii_uppercase().as_bytes())
            .ok()
            .with_context(|| format!("{}: method is not a valid HTTP method", what()))?;
        let url = Url::parse(&p.url).ok().with_context(|| format!("{}: its URL does not parse", what()))?;
        let mut headers = HeaderMap::new();
        for (k, v) in &p.headers {
            let name =
                HeaderName::from_bytes(k.as_bytes()).ok().with_context(|| format!("{}: bad header name", what()))?;
            let value = HeaderValue::from_str(v).ok().with_context(|| format!("{}: bad header value", what()))?;
            headers.append(name, value);
        }
        Ok(Ready { method, url, headers, body: p.body.clone() })
    }
}

/// Why a request was not ok. Kinds only: never the error's text.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Failure {
    Status(u16),
    Timeout,
    Connect,
    Transport,
}

impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Failure::Status(s) => write!(f, "HTTP {s}"),
            Failure::Timeout => f.write_str("timeout"),
            Failure::Connect => f.write_str("connect error"),
            Failure::Transport => f.write_str("transport error"),
        }
    }
}

fn failure(e: &reqwest::Error) -> Failure {
    if e.is_timeout() {
        Failure::Timeout
    } else if e.is_connect() {
        Failure::Connect
    } else {
        Failure::Transport
    }
}

/// What one request reports back, in microseconds.
struct Done {
    /// Due time to the task starting: the sender's own lateness.
    lag_us: u64,
    /// For a 2xx: (due to done, sent to done) and when it finished.
    ok: Option<(u64, u64, Instant)>,
    failure: Option<Failure>,
}

/// One rate for one duration, measured.
pub struct Measured {
    pub rate: u32,
    pub scheduled: u64,
    pub ok: u64,
    pub errors: u64,
    pub dropped: u64,
    /// 2xx answers a second: ok over the window, or until the last 2xx if that came later.
    pub achieved: f64,
    /// Latency of 2xx answers from the due time (the headline), from the send, and the
    /// sender's lag for every request launched.
    pub from_due: Histogram<u64>,
    pub from_send: Histogram<u64>,
    pub lag: Histogram<u64>,
    pub failures: BTreeMap<Failure, u64>,
}

fn histogram() -> Histogram<u64> {
    // 1 µs to an hour, three significant figures.
    Histogram::new_with_bounds(1, 3_600_000_000, 3).expect("valid histogram bounds")
}

fn micros(d: Duration) -> u64 {
    u64::try_from(d.as_micros()).unwrap_or(u64::MAX)
}

/// Milliseconds at a quantile; 0 for an empty histogram.
pub fn ms_at(h: &Histogram<u64>, q: f64) -> f64 {
    if h.is_empty() { 0.0 } else { h.value_at_quantile(q) as f64 / 1_000.0 }
}

pub fn ms_max(h: &Histogram<u64>) -> f64 {
    if h.is_empty() { 0.0 } else { h.max() as f64 / 1_000.0 }
}

/// Sleep until within 200 µs of `due`, then spin.
fn pace_until(due: Instant) {
    loop {
        let now = Instant::now();
        if now >= due {
            return;
        }
        let left = due - now;
        if left > Duration::from_micros(300) {
            std::thread::sleep(left - Duration::from_micros(200));
        } else {
            std::hint::spin_loop();
        }
    }
}

pub struct Sender {
    rt: tokio::runtime::Runtime,
    client: reqwest::Client,
    requests: Arc<Vec<Ready>>,
    /// The next request to send: the batch is cycled in order across warm-up, rates and runs,
    /// so a timed rate does not replay exactly the rows the warm-up just warmed.
    cursor: u64,
    max_inflight: usize,
}

impl Sender {
    pub fn new(prepared: &[Prepared], timeout: Duration, max_inflight: usize) -> Result<Sender> {
        anyhow::ensure!(!prepared.is_empty(), "no requests to send");
        let requests =
            prepared.iter().enumerate().map(|(i, p)| Ready::from_prepared(p, i)).collect::<Result<Vec<_>>>()?;
        // The schedule has a thread of its own; the runtime gets the rest of the CPUs this process
        // may use (all of them unless pinned with taskset).
        let cpus = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(2);
        let workers = cpus.saturating_sub(1).max(1);
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(workers)
            .thread_name("addrbench-speed")
            .enable_all()
            .build()?;
        let client = reqwest::Client::builder()
            .timeout(timeout)
            .pool_max_idle_per_host(max_inflight)
            .tcp_nodelay(true)
            .build()?;
        Ok(Sender { rt, client, requests: Arc::new(requests), cursor: 0, max_inflight: max_inflight.max(1) })
    }

    /// Send at `rate` a second for `duration`, then wait for every request still in flight.
    pub fn run(&mut self, rate: u32, duration: Duration) -> Measured {
        let rate = rate.max(1);
        let n = (f64::from(rate) * duration.as_secs_f64()).round() as u64;
        let first = self.cursor;
        self.cursor += n;
        let inflight = Arc::new(AtomicU64::new(0));
        let (tx, rx) = mpsc::channel::<Done>();
        let start = Instant::now() + Duration::from_millis(50);

        let mut m = Measured {
            rate,
            scheduled: n,
            ok: 0,
            errors: 0,
            dropped: 0,
            achieved: 0.0,
            from_due: histogram(),
            from_send: histogram(),
            lag: histogram(),
            failures: BTreeMap::new(),
        };
        let mut last_ok = start;
        let (requests, client, handle) = (Arc::clone(&self.requests), self.client.clone(), self.rt.handle().clone());
        let (max_inflight, in_flight) = (self.max_inflight as u64, Arc::clone(&inflight));
        let schedule = std::thread::Builder::new()
            .name("addrbench-sender".into())
            .spawn(move || {
                let mut dropped = 0u64;
                for i in 0..n {
                    let due = start + Duration::from_nanos(i * 1_000_000_000 / u64::from(rate));
                    pace_until(due);
                    if in_flight.load(Ordering::Relaxed) >= max_inflight {
                        dropped += 1;
                        continue;
                    }
                    in_flight.fetch_add(1, Ordering::Relaxed);
                    let index = ((first + i) % requests.len() as u64) as usize;
                    let (requests, client, in_flight, tx) =
                        (Arc::clone(&requests), client.clone(), Arc::clone(&in_flight), tx.clone());
                    handle.spawn(async move {
                        let begun = Instant::now();
                        let r = &requests[index];
                        let mut req = client.request(r.method.clone(), r.url.clone()).headers(r.headers.clone());
                        if let Some(b) = &r.body {
                            req = req.body(b.clone());
                        }
                        let sent = Instant::now();
                        let outcome = match req.send().await {
                            Ok(resp) => {
                                let status = resp.status();
                                match resp.bytes().await {
                                    Ok(_) if status.is_success() => Ok(()),
                                    Ok(_) => Err(Failure::Status(status.as_u16())),
                                    Err(e) => Err(failure(&e)),
                                }
                            }
                            Err(e) => Err(failure(&e)),
                        };
                        let done = Instant::now();
                        let lag_us = micros(begun.saturating_duration_since(due));
                        let msg = match outcome {
                            Ok(()) => Done {
                                lag_us,
                                ok: Some((micros(done - due), micros(done - sent), done)),
                                failure: None,
                            },
                            Err(f) => Done { lag_us, ok: None, failure: Some(f) },
                        };
                        in_flight.fetch_sub(1, Ordering::Relaxed);
                        let _ = tx.send(msg);
                    });
                }
                // The schedule's own end of the channel goes with this closure; each task holds
                // a clone, so the receiver below ends when the last request has finished.
                dropped
            })
            .expect("spawning the sender thread");
        for d in rx {
            m.lag.saturating_record(d.lag_us.max(1));
            if let Some((due_us, sent_us, at)) = d.ok {
                m.ok += 1;
                m.from_due.saturating_record(due_us.max(1));
                m.from_send.saturating_record(sent_us.max(1));
                last_ok = last_ok.max(at);
            } else if let Some(f) = d.failure {
                m.errors += 1;
                *m.failures.entry(f).or_default() += 1;
            }
        }
        m.dropped = schedule.join().expect("the sender thread panicked");
        let wall = duration.as_secs_f64().max((last_ok - start).as_secs_f64()).max(f64::EPSILON);
        m.achieved = m.ok as f64 / wall;
        m
    }
}
