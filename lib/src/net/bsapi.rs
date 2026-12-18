// Access to the BeatSaver API (beatsaver.com/api) without running into its rate limit (HTTP 429
// "Too Many Requests"):
// - one API request at a time, at least MIN_INTERVAL apart (all callers share the gate),
// - 429: waits for Retry-After (or an exponential backoff) and retries; long waits are reported
//   to the caller (BsApiError::RateLimited) so the UI can show them and retry by itself,
// - responses are cached for CACHE_TTL (the same search page or map lookup is not fetched again
//   when going back and forth),
// - covers of the CDN (cdn.beatsaver.com, not counted against the API limit) are loaded at most
//   CDN_PARALLEL at a time (see cdn_get()).
use std::collections::{HashMap, VecDeque};
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

use reqwest::{Client, Error as reqwest_Error, StatusCode};
use url::Url;

// Minimum time between two API requests.
pub const MIN_INTERVAL: Duration = Duration::from_millis(250);

// 429 without Retry-After: 2, 4, 8, ... s, at most MAX_BACKOFF.
const MAX_BACKOFF: u64 = 60; // [s]

// Waits up to this long are done inside the request (the UI shows "Suche ..."), longer ones are
// returned as BsApiError::RateLimited.
const MAX_INLINE_WAIT: u64 = 5; // [s]
const MAX_ATTEMPTS: u32 = 3;

pub const CACHE_TTL: Duration = Duration::from_secs(5 * 60);
const CACHE_MAX_ENTRIES: usize = 256;
const CACHE_MAX_BODY: usize = 2 * 1024 * 1024; // Larger responses are not cached.

pub const CDN_PARALLEL: usize = 4;

#[derive(Debug)]
pub enum BsApiError {
    Fetch(reqwest_Error),
    Status(u16),
    RateLimited(u64), // Retry after [s].
}

impl From<reqwest_Error> for BsApiError {
    fn from(value: reqwest_Error) -> Self {
        BsApiError::Fetch(value)
    }
}

impl std::fmt::Display for BsApiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            BsApiError::Fetch(e) => write!(f, "{}", e),
            BsApiError::Status(status) => write!(f, "HTTP {}", status),
            BsApiError::RateLimited(secs) => write!(f, "{}", rate_limited_message(*secs)),
        }
    }
}

impl BsApiError {
    pub fn retry_after(&self) -> Option<u64> {
        match self {
            BsApiError::RateLimited(secs) => Some(*secs),
            _ => None,
        }
    }
}

pub fn rate_limited_message(secs: u64) -> String {
    format!("BeatSaver: zu viele Anfragen, neuer Versuch in {} s", secs)
}

pub struct ApiResponse {
    pub status: StatusCode,
    pub body: bytes::Bytes,
}

impl ApiResponse {
    pub fn is_not_found(&self) -> bool {
        self.status == StatusCode::NOT_FOUND
    }

    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }

    // Body of a successful response (as the error_for_status() of reqwest).
    pub fn ok_body(&self) -> Result<&[u8], BsApiError> {
        if self.status.is_success() {
            Ok(&self.body)
        } else {
            Err(BsApiError::Status(self.status.as_u16()))
        }
    }
}

// Delay before the next attempt after a 429: Retry-After if given (seconds), else 2^attempt s.
pub fn backoff_delay(attempt: u32, retry_after: Option<u64>) -> u64 {
    retry_after.unwrap_or_else(|| 2u64.saturating_pow(attempt + 1)).clamp(1, MAX_BACKOFF)
}

// Retry-After in seconds (the HTTP-date form is not used by BeatSaver and is ignored).
pub fn parse_retry_after(value: &str) -> Option<u64> {
    let value = value.trim();
    value.parse::<u64>().ok().or_else(|| value.parse::<f64>().ok().filter(|secs| secs.is_finite() && *secs >= 0.0).map(|secs| secs.ceil() as u64))
}

// Comma separated id lists of at most max ids (maps/ids/{ids}, maps/hash/{hashes}), without
// duplicates (case-insensitive) and empty ids.
pub fn batch_ids(ids: &[String], max: usize) -> Vec<String> {
    let mut seen = Vec::new();
    let unique: Vec<String> = ids.iter()
        .map(|id| id.trim().to_lowercase())
        .filter(|id| !id.is_empty())
        .filter(|id| {
            if seen.contains(id) {
                false
            } else {
                seen.push(id.clone());
                true
            }
        })
        .collect();

    unique.chunks(max.max(1)).map(|chunk| chunk.join(",")).collect()
}

// When the next request may be sent: MIN_INTERVAL after the previous one and not before the end
// of a 429 wait.
#[derive(Default)]
struct Gate {
    last: Option<Instant>,
    blocked_until: Option<Instant>,
}

impl Gate {
    fn wait_time(&self, now: Instant) -> Duration {
        let interval = self.last.map_or(Duration::ZERO, |last| (last + MIN_INTERVAL).saturating_duration_since(now));
        let blocked = self.blocked_until.map_or(Duration::ZERO, |until| until.saturating_duration_since(now));
        interval.max(blocked)
    }
}

// Held during an API request: one at a time.
static GATE: LazyLock<tokio::sync::Mutex<Gate>> = LazyLock::new(|| tokio::sync::Mutex::new(Gate::default()));

// Small time based cache (url -> response). Only successful responses and 404 are cached.
struct Cache {
    entries: HashMap<String, (Instant, StatusCode, bytes::Bytes)>,
    order: VecDeque<String>,
}

impl Cache {
    fn new() -> Self {
        Self {
            entries: HashMap::new(),
            order: VecDeque::new(),
        }
    }

    fn get(&mut self, key: &str, now: Instant) -> Option<(StatusCode, bytes::Bytes)> {
        match self.entries.get(key) {
            Some((time, status, body)) if now.saturating_duration_since(*time) < CACHE_TTL => Some((*status, body.clone())),
            Some(_) => {
                self.entries.remove(key);
                self.order.retain(|k| k != key);
                None
            },
            None => None,
        }
    }

    fn put(&mut self, key: String, now: Instant, status: StatusCode, body: bytes::Bytes) {
        if body.len() > CACHE_MAX_BODY {
            return;
        }

        if self.entries.insert(key.clone(), (now, status, body)).is_none() {
            self.order.push_back(key);
        }

        while self.order.len() > CACHE_MAX_ENTRIES {
            if let Some(oldest) = self.order.pop_front() {
                self.entries.remove(&oldest);
            }
        }
    }
}

static CACHE: LazyLock<Mutex<Cache>> = LazyLock::new(|| Mutex::new(Cache::new()));

// GET of the BeatSaver API (url with its query), through the gate and the cache.
pub async fn api_get(client: &Client, url: Url) -> Result<ApiResponse, BsApiError> {
    let key = url.as_str().to_string();

    if let Some((status, body)) = CACHE.lock().unwrap().get(&key, Instant::now()) {
        return Ok(ApiResponse { status, body });
    }

    let mut gate = GATE.lock().await;

    // Another request may have fetched it while waiting for the gate.
    if let Some((status, body)) = CACHE.lock().unwrap().get(&key, Instant::now()) {
        return Ok(ApiResponse { status, body });
    }

    let mut attempt = 0;

    loop {
        let wait = gate.wait_time(Instant::now());
        if wait > Duration::from_secs(MAX_INLINE_WAIT) {
            return Err(BsApiError::RateLimited(wait.as_secs_f64().ceil() as u64));
        }
        if !wait.is_zero() {
            tokio::time::sleep(wait).await;
        }

        gate.last = Some(Instant::now());
        let response = client.get(url.clone()).send().await?;
        let status = response.status();

        if status == StatusCode::TOO_MANY_REQUESTS {
            let retry_after = response.headers().get(reqwest::header::RETRY_AFTER)
                .and_then(|value| value.to_str().ok())
                .and_then(parse_retry_after);
            let delay = backoff_delay(attempt, retry_after);

            gate.blocked_until = Some(Instant::now() + Duration::from_secs(delay));
            attempt += 1;

            if attempt >= MAX_ATTEMPTS || delay > MAX_INLINE_WAIT {
                return Err(BsApiError::RateLimited(delay));
            }

            continue;
        }

        let body = response.bytes().await?;

        if status.is_success() || status == StatusCode::NOT_FOUND {
            CACHE.lock().unwrap().put(key, Instant::now(), status, body.clone());
        }

        return Ok(ApiResponse { status, body });
    }
}

// Limit for parallel CDN requests (covers).
static CDN: LazyLock<tokio::sync::Semaphore> = LazyLock::new(|| tokio::sync::Semaphore::new(CDN_PARALLEL));

// GET of a file of the CDN (covers), at most CDN_PARALLEL at a time and cached like the API.
pub async fn cdn_get(client: &Client, url: Url) -> Result<bytes::Bytes, BsApiError> {
    let key = url.as_str().to_string();

    if let Some((_, body)) = CACHE.lock().unwrap().get(&key, Instant::now()) {
        return Ok(body);
    }

    let _permit = CDN.acquire().await.expect("Semaphore closed");

    let response = client.get(url).send().await?;
    let status = response.status();

    if status == StatusCode::TOO_MANY_REQUESTS {
        let retry_after = response.headers().get(reqwest::header::RETRY_AFTER).and_then(|value| value.to_str().ok()).and_then(parse_retry_after);
        return Err(BsApiError::RateLimited(backoff_delay(0, retry_after)));
    }
    if !status.is_success() {
        return Err(BsApiError::Status(status.as_u16()));
    }

    let body = response.bytes().await?;
    CACHE.lock().unwrap().put(key, Instant::now(), status, body.clone());
    Ok(body)
}

// Calls of the search while typing: only the last one runs (Debounce::bump() for every key, the
// timer checks Debounce::is_current() after DEBOUNCE).
pub const DEBOUNCE: Duration = Duration::from_millis(400);

#[derive(Default)]
pub struct Debounce {
    generation: std::sync::atomic::AtomicU64,
}

impl Debounce {
    pub const fn new() -> Self {
        Self {
            generation: std::sync::atomic::AtomicU64::new(0),
        }
    }

    pub fn current(&self) -> u64 {
        self.generation.load(std::sync::atomic::Ordering::SeqCst)
    }

    pub fn bump(&self) -> u64 {
        self.generation.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1
    }

    pub fn is_current(&self, generation: u64) -> bool {
        self.generation.load(std::sync::atomic::Ordering::SeqCst) == generation
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_backoff() {
        assert_eq!(backoff_delay(0, None), 2);
        assert_eq!(backoff_delay(1, None), 4);
        assert_eq!(backoff_delay(2, None), 8);
        assert_eq!(backoff_delay(10, None), MAX_BACKOFF);
        assert_eq!(backoff_delay(0, Some(3)), 3);
        assert_eq!(backoff_delay(0, Some(0)), 1);
        assert_eq!(backoff_delay(5, Some(500)), MAX_BACKOFF);
    }

    #[test]
    fn test_retry_after() {
        assert_eq!(parse_retry_after("5"), Some(5));
        assert_eq!(parse_retry_after(" 12 "), Some(12));
        assert_eq!(parse_retry_after("1.2"), Some(2));
        assert_eq!(parse_retry_after("Wed, 21 Oct 2015 07:28:00 GMT"), None);
        assert_eq!(parse_retry_after("-1"), None);
    }

    #[test]
    fn test_batch_ids() {
        let ids: Vec<String> = (0..120).map(|i| format!("{:x}", i)).collect();
        let batches = batch_ids(&ids, 50);
        assert_eq!(batches.len(), 3);
        assert_eq!(batches[0].split(',').count(), 50);
        assert_eq!(batches[2].split(',').count(), 20);

        let ids = vec!["1A".to_string(), "1a".to_string(), " ".to_string(), "2b".to_string()];
        assert_eq!(batch_ids(&ids, 50), vec!["1a,2b".to_string()]);
        assert!(batch_ids(&[], 50).is_empty());
    }

    #[test]
    fn test_gate() {
        let now = Instant::now();
        let mut gate = Gate::default();
        assert_eq!(gate.wait_time(now), Duration::ZERO);

        gate.last = Some(now);
        assert_eq!(gate.wait_time(now), MIN_INTERVAL);
        assert_eq!(gate.wait_time(now + MIN_INTERVAL), Duration::ZERO);

        gate.blocked_until = Some(now + Duration::from_secs(3));
        assert_eq!(gate.wait_time(now), Duration::from_secs(3));
    }

    #[test]
    fn test_cache() {
        let now = Instant::now();
        let mut cache = Cache::new();
        cache.put("a".into(), now, StatusCode::OK, bytes::Bytes::from_static(b"x"));
        assert!(cache.get("a", now + Duration::from_secs(10)).is_some());
        assert!(cache.get("a", now + CACHE_TTL).is_none());
        assert!(cache.get("a", now).is_none()); // Expired entry was removed.

        for i in 0..CACHE_MAX_ENTRIES + 10 {
            cache.put(i.to_string(), now, StatusCode::OK, bytes::Bytes::new());
        }
        assert_eq!(cache.entries.len(), CACHE_MAX_ENTRIES);
        assert!(cache.get("0", now).is_none());
    }

    #[test]
    fn test_debounce() {
        let debounce = Debounce::default();
        let first = debounce.bump();
        let second = debounce.bump();
        assert!(!debounce.is_current(first));
        assert!(debounce.is_current(second));
    }
}
