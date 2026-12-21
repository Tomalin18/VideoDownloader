//! A small, time-injectable retry orchestrator.
//!
//! [`run`] drives up to `delays.len() + 1` attempts of some fallible step. The
//! caller supplies the step and the sleep, so tests inject a fake clock and
//! assert the number of attempts, the backoff schedule and cancellation without
//! waiting in real time. Backoff and jitter for the real engine live in
//! [`schedule`].

use std::time::Duration;

/// Base backoff before the 1st, 2nd and 3rd retry. Chosen so an intermittent
/// YouTube 403 (which the investigation cleared in ~12s) is almost always past
/// by the second retry, while a genuinely dead source gives up quickly.
pub const BASE_DELAYS: [Duration; 3] =
    [Duration::from_secs(5), Duration::from_secs(15), Duration::from_secs(45)];

/// What one attempt decided.
pub enum Step<T> {
    /// The step succeeded; stop.
    Done,
    /// The step failed in a way worth retrying after a backoff.
    Retry(T),
    /// The step failed permanently; stop without retrying.
    Fatal(T),
}

/// The result of the whole retry sequence.
pub struct Outcome<T> {
    /// How many attempts ran (1-based; always ≥ 1).
    pub attempts: u32,
    /// `None` on success, otherwise the last failure payload.
    pub failure: Option<T>,
    /// True when a sleep was cut short (the job was cancelled or shutting down).
    pub aborted: bool,
}

/// Runs `attempt` until it succeeds, fails permanently, or the retries run out.
///
/// `attempt(n)` runs attempt number `n` (1-based). After a retryable failure on
/// attempt `n` (with `n <= delays.len()`), `sleep(delays[n-1])` is called; if it
/// returns `false` the sequence stops immediately (cancellation) and the last
/// failure is returned with `aborted = true`.
pub fn run<T>(
    delays: &[Duration],
    mut sleep: impl FnMut(Duration) -> bool,
    mut attempt: impl FnMut(u32) -> Step<T>,
) -> Outcome<T> {
    let max = delays.len() as u32 + 1;
    for n in 1..=max {
        match attempt(n) {
            Step::Done => return Outcome { attempts: n, failure: None, aborted: false },
            Step::Fatal(f) => return Outcome { attempts: n, failure: Some(f), aborted: false },
            Step::Retry(f) => {
                if n == max {
                    return Outcome { attempts: n, failure: Some(f), aborted: false };
                }
                if !sleep(delays[(n - 1) as usize]) {
                    return Outcome { attempts: n, failure: Some(f), aborted: true };
                }
            }
        }
    }
    unreachable!("loop returns on the final attempt")
}

/// The real backoff for retry `n` (1-based): the base delay plus up to ~20%
/// random jitter, so many simultaneously-throttled jobs do not retry in lockstep.
/// Jitter is drawn from the wall-clock nanoseconds — no crypto strength needed,
/// only that two jobs failing at once are unlikely to wake together.
pub fn schedule(n: u32, delays: &[Duration]) -> Duration {
    let base = delays.get((n - 1) as usize).copied().unwrap_or(Duration::ZERO);
    let span = base.as_millis() as u64 / 5; // 20%
    if span == 0 {
        return base;
    }
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.subsec_nanos() as u64)
        .unwrap_or(0);
    base + Duration::from_millis(nanos % (span + 1))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn succeeds_on_first_attempt_without_sleeping() {
        let mut slept = Vec::new();
        let out = run::<&str>(
            &BASE_DELAYS,
            |d| {
                slept.push(d);
                true
            },
            |_| Step::Done,
        );
        assert_eq!(out.attempts, 1);
        assert!(out.failure.is_none());
        assert!(slept.is_empty(), "no backoff when the first attempt works");
    }

    #[test]
    fn retries_then_succeeds_following_the_backoff_schedule() {
        let mut slept = Vec::new();
        let mut calls = 0;
        let out = run::<&str>(
            &BASE_DELAYS,
            |d| {
                slept.push(d);
                true
            },
            |n| {
                calls = n;
                if n < 3 {
                    Step::Retry("temporary")
                } else {
                    Step::Done
                }
            },
        );
        assert_eq!(out.attempts, 3, "two retries then success");
        assert!(out.failure.is_none());
        assert_eq!(slept, vec![BASE_DELAYS[0], BASE_DELAYS[1]], "slept 5s then 15s");
    }

    #[test]
    fn gives_up_after_all_retries_and_reports_the_last_failure() {
        let mut sleeps = 0;
        let out = run::<&str>(
            &BASE_DELAYS,
            |_| {
                sleeps += 1;
                true
            },
            |_| Step::Retry("temporary"),
        );
        assert_eq!(out.attempts, 4, "1 initial + 3 retries");
        assert_eq!(out.failure, Some("temporary"));
        assert_eq!(sleeps, 3, "slept before each of the 3 retries, not after the last");
        assert!(!out.aborted);
    }

    #[test]
    fn backoff_follows_the_five_fifteen_fortyfive_baseline() {
        // The full schedule a repeatedly-failing transient job sees.
        let mut slept = Vec::new();
        let out = run::<&str>(&BASE_DELAYS, |d| { slept.push(d); true }, |_| Step::Retry("temporary"));
        assert_eq!(out.attempts, 4, "1 initial + 3 retries");
        assert_eq!(
            slept,
            vec![Duration::from_secs(5), Duration::from_secs(15), Duration::from_secs(45)],
            "backoff baseline is 5s, 15s, 45s",
        );
    }

    #[test]
    fn permanent_failure_stops_immediately_without_sleeping() {
        let mut sleeps = 0;
        let out = run::<&str>(
            &BASE_DELAYS,
            |_| {
                sleeps += 1;
                true
            },
            |_| Step::Fatal("removed"),
        );
        assert_eq!(out.attempts, 1);
        assert_eq!(out.failure, Some("removed"));
        assert_eq!(sleeps, 0, "permanent errors never back off");
    }

    #[test]
    fn cancellation_during_backoff_stops_and_marks_aborted() {
        // The sleep returns false (cancelled) before the first retry.
        let out = run::<&str>(&BASE_DELAYS, |_| false, |_| Step::Retry("temporary"));
        assert_eq!(out.attempts, 1, "no second attempt after a cancelled backoff");
        assert!(out.aborted, "a cancelled backoff is reported as aborted");
        assert_eq!(out.failure, Some("temporary"));
    }

    #[test]
    fn schedule_adds_real_jitter() {
        // The backoff must not be a fixed value: many calls produce more than one
        // distinct delay, so simultaneously-throttled jobs don't retry in lockstep.
        // (Removing the jitter would make every call equal and fail this.)
        let mut seen = std::collections::HashSet::new();
        for _ in 0..500 {
            seen.insert(schedule(1, &BASE_DELAYS));
            std::thread::sleep(Duration::from_micros(50));
        }
        assert!(seen.len() > 1, "schedule must add jitter, got a single value {seen:?}");
    }

    #[test]
    fn schedule_stays_within_base_and_twenty_percent() {
        // Every real retry's jittered delay sits in [base, base + 20%].
        for n in 1..=3u32 {
            let base = BASE_DELAYS[(n - 1) as usize];
            let ceiling = base + base / 5;
            for _ in 0..200 {
                let d = schedule(n, &BASE_DELAYS);
                assert!(d >= base, "retry {n} never shorter than its base {base:?}, got {d:?}");
                assert!(d <= ceiling, "retry {n} at most ~20% over {base:?}, got {d:?}");
            }
        }
    }
}
