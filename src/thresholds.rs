//! Every threshold the report applies, in one place (plan, decision 9).

/// Distances a share is reported within, in metres.
pub const WITHIN_M: [u32; 3] = [10, 100, 1000];
/// Points of the distance curve drawn in report.html, in metres.
pub const CDF_M: [u32; 7] = [10, 25, 50, 100, 250, 1000, 5000];
/// No figure is given for a group smaller than this (FGDC NSSDA's minimum of check points).
pub const MIN_GROUP: usize = 20;
/// Two answers agree when within this many metres.
pub const AGREE_M: f64 = 100.0;
/// A house farther than this from the source's own point is not a house match, unless its
/// street and postcode are the ones sent.
pub const FAR_HOUSE_M: f64 = 1_000.0;

/// A rate holds when p99 latency is at most this ...
pub const HELD_P99_MS: f64 = 100.0;
/// ... and errors (including dropped requests) are at most this share.
pub const HELD_ERRORS: f64 = 0.001;
/// The rate ladder, requests a second.
pub const RATES: [u32; 5] = [100, 500, 1_000, 5_000, 20_000];
pub const RATE_SECONDS: u64 = 60;
pub const WARMUP_SECONDS: u64 = 30;
/// Default limit on outstanding requests during a speed test.
pub const MAX_INFLIGHT: usize = 4096;

/// Made-up house numbers: the real number raised by this much.
pub const MADE_UP_OFFSET: u64 = 100_000;
/// At most this share of a batch from one source (All The Places: a spider; Foursquare: a city).
pub const MAX_SOURCE_SHARE: f64 = 0.01;
/// At most this share of a batch from one country, when a batch draws on every country of a
/// worldwide corpus (atp, fsq, lei, openalex, uspto), which span countries unevenly (uspto: the
/// United States is 73% of owners). With it, a batch draws on at least 20 countries. Not applied
/// by default with `--country`, or to the US-only corpora, where it would starve the batch.
pub const MAX_COUNTRY_SHARE: f64 = 0.05;
/// Rows kept at one address by default, in every corpus: each address appears once.
pub const MAX_PER_ADDRESS: usize = 1;
/// Rows in a batch by default.
pub const SAMPLE_SIZE: usize = 50_000;
/// Made-up house numbers are tried on this share of a batch's rows, chosen by row id
/// ([`crate::row::Row::made_up_selected`]), so every system and every run is asked about the
/// same rows. About 3,000-4,000 numbers in a default open batch: enough for a rate near 0.1%
/// or 15% alike, and a quarter of the requests sending every row would add.
pub const MADE_UP_SHARE: f64 = 0.10;
