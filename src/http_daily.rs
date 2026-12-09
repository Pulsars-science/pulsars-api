//! The HTTP traffic kept day by day (`site.http_daily`), for the admin
//! dashboard: the Prometheus metrics live in memory only and restart at
//! zero with the process.
//!
//! - [`HttpDaily::record`] adds a request to an in-process accumulator, by
//!   UTC day: a count, a 5xx count, and its latency in one of the buckets of
//!   [`BOUNDS_MS`] (finer than Prometheus', for a useful p95).
//! - [`HttpDaily::flush`] adds the accumulator to the table, every
//!   [`FLUSH_EVERY`] and once more at shutdown (`main.rs`), with sums: every
//!   instance and every restart adds up. A failed flush puts its counts
//!   back, to be added by the next one.
//! - [`HttpDaily::record_error`] keeps where a 5xx response came from
//!   (`site.http_errors`): by UTC hour, method, route template and status,
//!   with the time and the path of the last one. The same flush writes it.
//! - [`HttpDaily::record_route`] keeps the traffic of each route
//!   (`site.http_routes`): by UTC day, method and route template, how many
//!   requests, how many 5xx, and the total and longest latency.
//! - [`p95`] reads a percentile back from summed buckets.
//!
//! WebSocket upgrades, `/metrics` and the health check are not counted
//! ([`counted`]): a match lasts minutes, and probes are not traffic.

use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use axum::http::StatusCode;
use chrono::{DateTime, DurationRound, NaiveDate, TimeDelta, Utc};
use sqlx::PgPool;

/// Upper bounds of the latency buckets, in milliseconds (a request of
/// exactly a bound falls in its bucket). One more bucket holds everything
/// slower than the last. Rows of `site.http_daily` are read with these: keep
/// them fixed.
pub const BOUNDS_MS: [u32; 15] = [
    5, 10, 25, 50, 75, 100, 150, 200, 300, 500, 750, 1000, 2000, 5000, 10000,
];

/// Number of buckets: one per bound and the overflow.
pub const BUCKETS: usize = BOUNDS_MS.len() + 1;

/// How often the accumulator is added to the table.
pub const FLUSH_EVERY: Duration = Duration::from_secs(60);

/// Routes that are not traffic: the match WebSocket (long-lived), the
/// health check and the metrics.
const NOT_COUNTED: [&str; 3] = ["/v1/game/ws", "/healthz", "/metrics"];

/// What a day adds up to.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Day {
    pub requests: i64,
    pub errors_5xx: i64,
    pub buckets: [i64; BUCKETS],
}

impl Day {
    fn add(&mut self, other: &Day) {
        self.requests += other.requests;
        self.errors_5xx += other.errors_5xx;
        for (mine, theirs) in self.buckets.iter_mut().zip(other.buckets) {
            *mine += theirs;
        }
    }
}

/// Longest path kept as the example of an error, in bytes.
pub const PATH_MAX: usize = 300;

/// Which 5xx responses are counted together: one row of `site.http_errors`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ErrorKey {
    /// The UTC hour the responses were sent in.
    pub hour: DateTime<Utc>,
    pub method: String,
    /// The route template (`/v1/courses/{slug}`), never the raw path.
    pub route: String,
    pub status: u16,
}

/// The 5xx responses of an [`ErrorKey`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ErrorCount {
    pub count: i64,
    pub last_at: DateTime<Utc>,
    /// The path of the last one, without its query string.
    pub last_path: String,
}

/// Which requests are counted together: one row of `site.http_routes`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct RouteKey {
    pub day: NaiveDate,
    pub method: String,
    /// The route template, or `unmatched`.
    pub route: String,
}

/// The requests of a [`RouteKey`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RouteCount {
    pub requests: i64,
    pub errors_5xx: i64,
    /// The sum of the latencies, in microseconds.
    pub total_us: i64,
    /// The longest latency, in microseconds.
    pub max_us: i64,
}

impl RouteCount {
    fn add(&mut self, other: &RouteCount) {
        self.requests += other.requests;
        self.errors_5xx += other.errors_5xx;
        self.total_us = self.total_us.saturating_add(other.total_us);
        self.max_us = self.max_us.max(other.max_us);
    }
}

#[derive(Debug, Default)]
struct Pending {
    days: HashMap<NaiveDate, Day>,
    errors: HashMap<ErrorKey, ErrorCount>,
    routes: HashMap<RouteKey, RouteCount>,
}

/// The accumulator, shared by every request of the process.
#[derive(Debug, Clone, Default)]
pub struct HttpDaily(Arc<Mutex<Pending>>);

/// Whether a request to `route` answered with `status` counts.
pub fn counted(route: &str, status: StatusCode) -> bool {
    status != StatusCode::SWITCHING_PROTOCOLS && !NOT_COUNTED.contains(&route)
}

/// The bucket of a latency.
pub fn bucket(latency: Duration) -> usize {
    let ms = latency.as_secs_f64() * 1000.0;
    BOUNDS_MS
        .iter()
        .position(|&bound| ms <= f64::from(bound))
        .unwrap_or(BOUNDS_MS.len())
}

impl HttpDaily {
    fn lock(&self) -> MutexGuard<'_, Pending> {
        // A panic while holding the lock leaves counts, not a broken state.
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Counts a request answered today (UTC).
    pub fn record(&self, status: StatusCode, latency: Duration) {
        self.record_on(Utc::now().date_naive(), status, latency);
    }

    pub fn record_on(&self, day: NaiveDate, status: StatusCode, latency: Duration) {
        let mut pending = self.lock();
        let entry = pending.days.entry(day).or_default();
        entry.requests += 1;
        if status.is_server_error() {
            entry.errors_5xx += 1;
        }
        entry.buckets[bucket(latency)] += 1;
    }

    /// Keeps where a 5xx response came from, now; any other status is
    /// ignored.
    pub fn record_error(&self, method: &str, route: &str, path: &str, status: StatusCode) {
        self.record_error_at(Utc::now(), method, route, path, status);
    }

    pub fn record_error_at(
        &self,
        at: DateTime<Utc>,
        method: &str,
        route: &str,
        path: &str,
        status: StatusCode,
    ) {
        if !status.is_server_error() {
            return;
        }
        let key = ErrorKey {
            hour: at.duration_trunc(TimeDelta::hours(1)).unwrap_or(at),
            method: method.to_owned(),
            route: route.to_owned(),
            status: status.as_u16(),
        };
        let mut end = path.len().min(PATH_MAX);
        while !path.is_char_boundary(end) {
            end -= 1;
        }
        let mut pending = self.lock();
        let entry = pending.errors.entry(key).or_insert_with(|| ErrorCount {
            count: 0,
            last_at: at,
            last_path: String::new(),
        });
        entry.count += 1;
        if entry.count == 1 || at >= entry.last_at {
            entry.last_at = at;
            entry.last_path = path[..end].to_owned();
        }
    }

    /// Counts a request to a route, answered today (UTC).
    pub fn record_route(&self, method: &str, route: &str, status: StatusCode, latency: Duration) {
        self.record_route_on(Utc::now().date_naive(), method, route, status, latency);
    }

    pub fn record_route_on(
        &self,
        day: NaiveDate,
        method: &str,
        route: &str,
        status: StatusCode,
        latency: Duration,
    ) {
        let us = i64::try_from(latency.as_micros()).unwrap_or(i64::MAX);
        let key = RouteKey {
            day,
            method: method.to_owned(),
            route: route.to_owned(),
        };
        self.lock().routes.entry(key).or_default().add(&RouteCount {
            requests: 1,
            errors_5xx: i64::from(status.is_server_error()),
            total_us: us,
            max_us: us,
        });
    }

    /// The requests by route waiting to be flushed.
    pub fn pending_routes(&self) -> HashMap<RouteKey, RouteCount> {
        self.lock().routes.clone()
    }

    /// What is waiting to be flushed.
    pub fn pending(&self) -> HashMap<NaiveDate, Day> {
        self.lock().days.clone()
    }

    /// The 5xx responses waiting to be flushed.
    pub fn pending_errors(&self) -> HashMap<ErrorKey, ErrorCount> {
        self.lock().errors.clone()
    }

    /// Adds what was counted since the last flush to `site.http_daily`,
    /// `site.http_errors` and `site.http_routes`, in one transaction. On failure the counts go back
    /// into the accumulator (with what was counted meanwhile), for the next
    /// flush.
    pub async fn flush(&self, pool: &PgPool) -> Result<(), sqlx::Error> {
        let taken = std::mem::take(&mut *self.lock());
        if taken.days.is_empty() && taken.errors.is_empty() && taken.routes.is_empty() {
            return Ok(());
        }
        let written = write(pool, &taken).await;
        if written.is_err() {
            let mut pending = self.lock();
            for (day, counts) in &taken.days {
                pending.days.entry(*day).or_default().add(counts);
            }
            for (key, counts) in &taken.routes {
                pending.routes.entry(key.clone()).or_default().add(counts);
            }
            for (key, theirs) in taken.errors {
                match pending.errors.entry(key) {
                    Entry::Vacant(slot) => {
                        slot.insert(theirs);
                    }
                    Entry::Occupied(mut slot) => {
                        let mine = slot.get_mut();
                        mine.count += theirs.count;
                        if theirs.last_at > mine.last_at {
                            mine.last_at = theirs.last_at;
                            mine.last_path = theirs.last_path;
                        }
                    }
                }
            }
        }
        written
    }

    /// Flushes every [`FLUSH_EVERY`], forever; a failure is logged and
    /// retried at the next tick.
    pub async fn run_flusher(self, pool: PgPool) {
        let mut tick = tokio::time::interval(FLUSH_EVERY);
        // The first tick is immediate: nothing to flush yet.
        tick.tick().await;
        loop {
            tick.tick().await;
            if let Err(error) = self.flush(&pool).await {
                tracing::warn!(error = %error, "cannot write the daily HTTP counts, kept for the next try");
            }
        }
    }
}

async fn write(pool: &PgPool, pending: &Pending) -> Result<(), sqlx::Error> {
    let mut tx = pool.begin().await?;
    for (day, counts) in &pending.days {
        sqlx::query(
            "INSERT INTO site.http_daily AS h (day, requests, errors_5xx, buckets)
             VALUES ($1, $2, $3, $4)
             ON CONFLICT (day) DO UPDATE
                SET requests = h.requests + EXCLUDED.requests,
                    errors_5xx = h.errors_5xx + EXCLUDED.errors_5xx,
                    buckets = ARRAY(
                        SELECT coalesce(a, 0) + coalesce(b, 0)
                          FROM unnest(h.buckets, EXCLUDED.buckets) WITH ORDINALITY AS t(a, b, n)
                         ORDER BY n)",
        )
        .bind(day)
        .bind(counts.requests)
        .bind(counts.errors_5xx)
        .bind(counts.buckets.as_slice())
        .execute(&mut *tx)
        .await?;
    }
    for (key, error) in &pending.errors {
        sqlx::query(
            "INSERT INTO site.http_errors AS e (hour, method, route, status, count, last_at, last_path)
             VALUES ($1, $2, $3, $4, $5, $6, $7)
             ON CONFLICT (hour, method, route, status) DO UPDATE
                SET count = e.count + EXCLUDED.count,
                    last_path = CASE WHEN EXCLUDED.last_at >= e.last_at
                                     THEN EXCLUDED.last_path ELSE e.last_path END,
                    last_at = greatest(e.last_at, EXCLUDED.last_at)",
        )
        .bind(key.hour)
        .bind(&key.method)
        .bind(&key.route)
        .bind(i16::try_from(key.status).unwrap_or(i16::MAX))
        .bind(error.count)
        .bind(error.last_at)
        .bind(&error.last_path)
        .execute(&mut *tx)
        .await?;
    }
    for (key, counts) in &pending.routes {
        sqlx::query(
            "INSERT INTO site.http_routes AS r (day, method, route, requests, errors_5xx, total_us, max_us)
             VALUES ($1, $2, $3, $4, $5, $6, $7)
             ON CONFLICT (day, method, route) DO UPDATE
                SET requests = r.requests + EXCLUDED.requests,
                    errors_5xx = r.errors_5xx + EXCLUDED.errors_5xx,
                    total_us = r.total_us + EXCLUDED.total_us,
                    max_us = greatest(r.max_us, EXCLUDED.max_us)",
        )
        .bind(key.day)
        .bind(&key.method)
        .bind(&key.route)
        .bind(counts.requests)
        .bind(counts.errors_5xx)
        .bind(counts.total_us)
        .bind(counts.max_us)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await
}

/// The 95th percentile of the latencies counted in `buckets`, in whole
/// milliseconds: linear inside the bucket that crosses 95 %, the overflow
/// bucket read as its lower bound. `None` without any request. Buckets past
/// [`BUCKETS`] are read as overflow too.
pub fn p95(buckets: &[i64]) -> Option<i64> {
    let total: i64 = buckets.iter().map(|&n| n.max(0)).sum();
    if total == 0 {
        return None;
    }
    let target = total as f64 * 0.95;
    let mut below = 0i64;
    for (i, &n) in buckets.iter().enumerate() {
        let n = n.max(0);
        if n > 0 && (below + n) as f64 >= target {
            let lower = if i == 0 {
                0.0
            } else {
                f64::from(BOUNDS_MS[(i - 1).min(BOUNDS_MS.len() - 1)])
            };
            let Some(&upper) = BOUNDS_MS.get(i) else {
                return Some(lower as i64);
            };
            let share = (target - below as f64) / n as f64;
            return Some((lower + share * (f64::from(upper) - lower)).round() as i64);
        }
        below += n;
    }
    // Unreachable with `total > 0`; the last bound as a safe answer.
    Some(i64::from(BOUNDS_MS[BOUNDS_MS.len() - 1]))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with(pairs: &[(usize, i64)]) -> [i64; BUCKETS] {
        let mut buckets = [0; BUCKETS];
        for &(i, n) in pairs {
            buckets[i] = n;
        }
        buckets
    }

    #[test]
    fn latencies_fall_in_their_bucket() {
        assert_eq!(bucket(Duration::from_micros(0)), 0);
        assert_eq!(bucket(Duration::from_millis(5)), 0);
        assert_eq!(bucket(Duration::from_micros(5_001)), 1);
        assert_eq!(bucket(Duration::from_millis(120)), 6);
        assert_eq!(bucket(Duration::from_millis(10_000)), 14);
        assert_eq!(bucket(Duration::from_secs(60)), 15);
    }

    #[test]
    fn the_p95_is_interpolated_in_its_bucket() {
        assert_eq!(p95(&[0; BUCKETS]), None);
        assert_eq!(p95(&[]), None);
        // 100 requests between 0 and 5 ms: the 95th at 4.75 ms.
        assert_eq!(p95(&with(&[(0, 100)])), Some(5));
        // 90 fast ones, 10 between 100 and 150 ms: 95 is halfway in.
        assert_eq!(p95(&with(&[(0, 90), (6, 10)])), Some(125));
        // 95 exactly reached at the end of a bucket: its upper bound.
        assert_eq!(p95(&with(&[(1, 95), (9, 5)])), Some(10));
        // Empty buckets in between are skipped.
        assert_eq!(p95(&with(&[(0, 50), (12, 50)])), Some(1900));
    }

    #[test]
    fn the_overflow_bucket_is_its_lower_bound() {
        assert_eq!(p95(&with(&[(15, 1)])), Some(10_000));
        assert_eq!(p95(&with(&[(0, 10), (15, 90)])), Some(10_000));
        // A longer array (more buckets than known) is overflow too.
        let mut longer = vec![0; BUCKETS + 2];
        longer[BUCKETS + 1] = 3;
        assert_eq!(p95(&longer), Some(10_000));
    }

    #[test]
    fn upgrades_probes_and_metrics_are_not_counted() {
        assert!(counted("/v1/courses", StatusCode::OK));
        assert!(counted("unmatched", StatusCode::NOT_FOUND));
        assert!(!counted("/v1/game/ws", StatusCode::BAD_REQUEST));
        assert!(!counted("/v1/courses", StatusCode::SWITCHING_PROTOCOLS));
        assert!(!counted("/healthz", StatusCode::OK));
        assert!(!counted("/metrics", StatusCode::OK));
    }

    #[test]
    fn requests_add_up_by_day() {
        let daily = HttpDaily::default();
        let day = NaiveDate::from_ymd_opt(2026, 10, 29).unwrap();
        daily.record_on(day, StatusCode::OK, Duration::from_millis(3));
        daily.record_on(day, StatusCode::BAD_GATEWAY, Duration::from_millis(400));
        let pending = daily.pending();
        assert_eq!(pending[&day].requests, 2);
        assert_eq!(pending[&day].errors_5xx, 1);
        assert_eq!(pending[&day].buckets, with(&[(0, 1), (9, 1)]));
    }

    #[test]
    fn errors_add_up_by_hour_route_and_status() {
        let daily = HttpDaily::default();
        let at = |h, m| {
            NaiveDate::from_ymd_opt(2026, 12, 9)
                .unwrap()
                .and_hms_opt(h, m, 7)
                .unwrap()
                .and_utc()
        };
        let route = "/v1/courses/{slug}";
        let unavailable = StatusCode::SERVICE_UNAVAILABLE;
        daily.record_error_at(at(8, 56), "GET", route, "/v1/courses/b", unavailable);
        // Earlier in the same hour: counted, but not the last one.
        daily.record_error_at(at(8, 2), "GET", route, "/v1/courses/a", unavailable);
        daily.record_error_at(at(9, 0), "GET", route, "/v1/courses/c", unavailable);
        daily.record_error_at(
            at(9, 1),
            "GET",
            route,
            "/v1/courses/d",
            StatusCode::BAD_GATEWAY,
        );
        // Not a server error: nothing kept.
        daily.record_error_at(
            at(9, 2),
            "GET",
            route,
            "/v1/courses/e",
            StatusCode::NOT_FOUND,
        );

        let errors = daily.pending_errors();
        assert_eq!(errors.len(), 3);
        let key = |hour, status| ErrorKey {
            hour: at(hour, 0).duration_trunc(TimeDelta::hours(1)).unwrap(),
            method: "GET".to_owned(),
            route: route.to_owned(),
            status,
        };
        let eight = &errors[&key(8, 503)];
        assert_eq!(eight.count, 2);
        assert_eq!(eight.last_at, at(8, 56));
        assert_eq!(eight.last_path, "/v1/courses/b");
        assert_eq!(errors[&key(9, 503)].count, 1);
        assert_eq!(errors[&key(9, 502)].last_path, "/v1/courses/d");
    }

    #[test]
    fn routes_add_up_by_day_and_method() {
        let daily = HttpDaily::default();
        let day = NaiveDate::from_ymd_opt(2026, 12, 9).unwrap();
        let ok = StatusCode::OK;
        daily.record_route_on(day, "GET", "/v1/courses", ok, Duration::from_millis(4));
        daily.record_route_on(
            day,
            "GET",
            "/v1/courses",
            StatusCode::BAD_GATEWAY,
            Duration::from_millis(10),
        );
        daily.record_route_on(day, "POST", "/v1/courses", ok, Duration::from_millis(1));
        let routes = daily.pending_routes();
        assert_eq!(routes.len(), 2);
        let key = RouteKey {
            day,
            method: "GET".to_owned(),
            route: "/v1/courses".to_owned(),
        };
        assert_eq!(
            routes[&key],
            RouteCount {
                requests: 2,
                errors_5xx: 1,
                total_us: 14_000,
                max_us: 10_000
            }
        );
    }

    #[test]
    fn a_long_path_is_cut_on_a_character() {
        let daily = HttpDaily::default();
        let path = format!("/{}é", "a".repeat(PATH_MAX - 2));
        daily.record_error("GET", "unmatched", &path, StatusCode::INTERNAL_SERVER_ERROR);
        let errors = daily.pending_errors();
        let kept = &errors.values().next().unwrap().last_path;
        assert_eq!(kept.len(), PATH_MAX - 1);
        assert!(path.starts_with(kept.as_str()));
    }
}
