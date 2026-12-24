//! Arithmetic for an observed count. No clock or storage is needed here.
use serde::{Deserialize, Serialize};

/// The observations and first promise for one count, suitable for storing as JSON.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Track {
    start_ms: Option<i64>,
    last_ms: Option<i64>,
    done: Option<u32>,
    total: u32,
    similar: bool,
    seen: u64,
    shortest_ms: f64,
    longest_ms: f64,
    // Defaults permit tracks stored by older versions to be read.
    #[serde(default)]
    sum_ms: f64,
    #[serde(default)]
    sum_squares_ms: f64,
    first_upper_ms: Option<i64>,
    slipped: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Estimate {
    pub low_ms: i64,
    pub high_ms: i64,
    pub at_ms: i64,
    pub slipped: bool,
}

impl Track {
    /// Record a report. Only progress between two reports is observed work.
    pub fn count(&mut self, count: Option<(u32, u32)>, similar: bool, now_ms: i64) {
        // Preserve a slip across subsequent reports, even if the new estimate improves.
        if self.left(now_ms).is_some_and(|e| e.slipped) {
            self.slipped = true;
        }
        self.similar = similar;
        let Some((done, total)) = count else {
            // Keep the previous observation as the anchor, but the latest report cannot
            // justify a displayed estimate.
            self.similar = false;
            return;
        };
        if self.done.is_none() || self.done.is_some_and(|old| done < old) {
            *self = Self {
                start_ms: Some(now_ms),
                last_ms: Some(now_ms),
                done: Some(done),
                total,
                similar,
                ..Self::default()
            };
        } else {
            let old = self.done.unwrap();
            if done > old {
                let elapsed = i128::from(now_ms) - i128::from(self.last_ms.unwrap_or(now_ms));
                if elapsed > 0 {
                    let steps = u64::from(done - old);
                    let duration = elapsed as f64 / steps as f64;
                    // Older serialized tracks had only extrema. Approximate their
                    // observations by the midpoint before adding new observations.
                    if self.seen > 0 && self.sum_ms == 0.0 {
                        let midpoint = (self.shortest_ms + self.longest_ms) / 2.0;
                        self.sum_ms = midpoint * self.seen as f64;
                        self.sum_squares_ms = midpoint * midpoint * self.seen as f64;
                    }
                    if self.seen == 0 {
                        self.shortest_ms = duration;
                        self.longest_ms = duration;
                    } else {
                        self.shortest_ms = self.shortest_ms.min(duration);
                        self.longest_ms = self.longest_ms.max(duration);
                    }
                    self.sum_ms += duration * steps as f64;
                    self.sum_squares_ms += duration * duration * steps as f64;
                    self.seen = self.seen.saturating_add(steps);
                }
                self.last_ms = Some(now_ms);
            }
            self.done = Some(done);
            self.total = total;
        }
        if self.first_upper_ms.is_none() {
            if let Some((_, high)) = self.range(now_ms) {
                self.first_upper_ms = Some(now_ms.saturating_add(high));
            }
        }
    }

    fn moments(&self) -> Option<(f64, f64)> {
        if self.seen < 2 {
            return None;
        }
        let n = self.seen as f64;
        // Old tracks did not store moments. Their extrema still give a useful,
        // conservative approximation until new reports arrive.
        if self.sum_ms == 0.0 {
            return Some((
                (self.shortest_ms + self.longest_ms) / 2.0,
                (self.longest_ms - self.shortest_ms) / 2.0,
            ));
        }
        let mean = self.sum_ms / n;
        let variance = ((self.sum_squares_ms - self.sum_ms * mean) / (n - 1.0)).max(0.0);
        Some((mean, variance.sqrt()))
    }

    // Predict the sum, including uncertainty in the observed mean as well as
    // variation among future steps. Do not extrapolate the most extreme step
    // across every remaining step.
    fn range(&self, now_ms: i64) -> Option<(i64, i64)> {
        let remaining = self.total.checked_sub(self.done?)?;
        if !self.similar || self.seen < 2 || remaining == 0 {
            return None;
        }
        let (mean, spread) = self.moments()?;
        let r = f64::from(remaining);
        // A couple of nearly equal steps are weak evidence about the variation in
        // future work. Start with a conservative spread and let it fade as more
        // steps are observed; use the measured sample spread whenever larger.
        let middle = (mean * r).min(i64::MAX as f64 / 2.0);
        let prior = mean * 0.28 * (2.0 / self.seen as f64).sqrt();
        let margin = (2.0 * spread.max(prior) * (r + r * r / self.seen as f64).sqrt())
            .max(middle * 0.15 + 30.0)
            .min(middle * 0.5);
        // Even an outlier cannot erase the estimate and its late timer. Bound the
        // uncertainty around the likely value to 3:1, including rounding and
        // tiny intervals; saturating arithmetic also handles very long jobs.
        let base_low = ((middle - margin).floor() as i64).max(1);
        let base_high = ((middle + margin).ceil() as i64)
            .max(base_low)
            .min(base_low.saturating_mul(3));
        let elapsed = (i128::from(now_ms) - i128::from(self.last_ms?)).max(0);
        // Credit whole milliseconds only. Integer arithmetic keeps the 3:1
        // bound exact even for durations beyond floating-point integer precision.
        let credit = elapsed
            .min((mean * 0.5) as i128)
            .min((3 * i128::from(base_low) - i128::from(base_high)) / 2)
            .min(i128::from(base_low - 1)) as i64;
        Some((base_low - credit, base_high - credit))
    }

    /// Estimate as of the supplied time. Calling this never changes the observations.
    pub fn left(&self, now_ms: i64) -> Option<Estimate> {
        let (low_ms, high_ms) = self.range(now_ms)?;
        let threshold = self.slip_threshold()?;
        let (mean, _) = self.moments()?;
        let remaining = self.total.checked_sub(self.done?)?;
        let expected =
            (now_ms as f64).max(self.last_ms? as f64 + mean) + mean * f64::from(remaining - 1);
        Some(Estimate {
            low_ms,
            high_ms,
            at_ms: now_ms,
            slipped: self.slipped || expected > threshold as f64,
        })
    }

    fn slip_threshold(&self) -> Option<i128> {
        let upper = i128::from(self.first_upper_ms?);
        let start = i128::from(self.start_ms?);
        Some(upper + (upper - start).max(0) / 4)
    }

    /// Earliest millisecond at which silence alone makes the first promise slip.
    pub fn slips_at(&self) -> Option<i64> {
        if self.slipped {
            return None;
        }
        let anchor = self.last_ms?;
        let (_, high) = self.range(anchor)?;
        let threshold = self.slip_threshold()?;
        // The expected end is fixed until the typical current step duration
        // has elapsed, then moves with the clock. Find the first strict crossing.
        let mut lo = i128::from(anchor);
        let mut hi = threshold.max(lo) + i128::from(high) + 4;
        hi = hi.min(i128::from(i64::MAX));
        if hi < lo || !self.left(hi as i64)?.slipped {
            return None;
        }
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            if self.left(mid as i64)?.slipped {
                hi = mid;
            } else {
                lo = mid + 1;
            }
        }
        Some(lo as i64)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn left_observations_and_resets() {
        let mut t = Track::default();
        t.count(Some((3, 8)), true, 0);
        assert_eq!(t.left(0), None);
        t.count(Some((4, 8)), true, 500);
        assert_eq!(t.left(500), None);
        t.count(Some((5, 9)), true, 1000);
        let e = t.left(1000).unwrap();
        assert!(e.low_ms <= 2000 && e.high_ms >= 2000);
        assert!(t.left(1100).unwrap().high_ms < e.high_ms);
        t.count(Some((5, 9)), false, 1200);
        assert_eq!(t.left(1200), None);
        t.count(None, true, 1300);
        assert_eq!(t.left(1300), None);
        t.count(Some((1, 9)), true, 1400);
        assert_eq!(t.left(1400), None);
        t.count(Some((3, 9)), true, 2400);
        assert!(t.left(2400).is_some());
        t.count(Some((9, 9)), true, 5400);
        assert_eq!(t.left(5400), None);
    }

    #[test]
    fn left_uneven_and_hanging() {
        let mut t = Track::default();
        t.count(Some((0, 6)), true, 0);
        t.count(Some((1, 6)), true, 500);
        t.count(Some((2, 6)), true, 1300);
        let e = t.left(1300).unwrap();
        assert!(e.high_ms - e.low_ms > 1000);
        let at = t.slips_at().unwrap();
        assert!(!t.left(at - 1).unwrap().slipped);
        assert!(t.left(at).unwrap().slipped);
        t.count(Some((3, 6)), true, at);
        // A long step retains both the estimate and the already observed slip.
        assert!(t.left(at).unwrap().slipped);
        t.count(Some((0, 6)), true, at + 1);
        assert_eq!(t.slips_at(), None);
    }

    #[test]
    fn left_silence_and_steady_progress() {
        let mut t = Track::default();
        t.count(Some((0, 8)), true, 0);
        for done in 1..8 {
            let now = i64::from(done) * 600;
            t.count(Some((done, 8)), true, now);
            if done >= 2 {
                assert!(!t.left(now).unwrap().slipped);
            }
        }
        let at = t.slips_at().unwrap();
        assert!(!t.left(at - 1).unwrap().slipped);
        let late = t.left(at).unwrap();
        assert!(late.slipped);
        assert!(late.high_ms <= 3 * late.low_ms);
        assert!(t.left(at + 100_000).unwrap().slipped);
    }

    #[test]
    fn left_reads_older_tracks() {
        let mut t: Track = serde_json::from_str(r#"{"start_ms":0,"last_ms":1000,"done":2,"total":8,"similar":true,"seen":2,"shortest_ms":400.0,"longest_ms":600.0,"first_upper_ms":5000,"slipped":false}"#).unwrap();
        assert!(t.left(1000).is_some());
        t.count(Some((3, 8)), true, 1500);
        assert!(t.left(1500).is_some());
        let restored: Track = serde_json::from_str(&serde_json::to_string(&t).unwrap()).unwrap();
        assert_eq!(t, restored);
    }

    #[test]
    fn left_retains_estimate_after_a_three_times_longer_step() {
        let mut t = Track::default();
        t.count(Some((0, 6)), true, 0);
        t.count(Some((1, 6)), true, 600);
        t.count(Some((2, 6)), true, 1200);
        let original = t.left(1200).unwrap();
        assert!(t.slips_at().is_some());
        t.count(Some((3, 6)), true, 3000);
        let uneven = t.left(3000).unwrap();
        assert!(uneven.slipped);
        assert!(t.slips_at().is_some());
        assert!(uneven.high_ms <= 3 * uneven.low_ms);
        assert!(uneven.high_ms - uneven.low_ms > original.high_ms - original.low_ms);
        t.count(Some((4, 6)), true, 3600);
        assert!(t.left(3600).unwrap().slipped);
    }

    #[test]
    fn left_first_and_later_ranges_cover_seeded_variation() {
        let mut seed = 348732_u64;
        let checkpoints = [2_usize, 6, 10, 24];
        let runs = 2000;
        for spread in [0.1, 0.3, 0.5] {
            let mut covered = [0; 4];
            for _ in 0..runs {
                let mut steps = [0_i64; 30];
                for step in &mut steps {
                    seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
                    let u = (seed >> 32) as f64 / u32::MAX as f64;
                    *step = (600.0 * (1.0 + spread * (2.0 * u - 1.0))) as i64;
                }
                let mut t = Track::default();
                let mut now = 0;
                t.count(Some((0, 30)), true, now);
                for (i, step) in steps.iter().enumerate().take(24) {
                    now += step;
                    t.count(Some(((i + 1) as u32, 30)), true, now);
                    if let Some(index) = checkpoints.iter().position(|&n| n == i + 1) {
                        let estimate = t.left(now).expect("similar steps always have an estimate");
                        assert!(estimate.low_ms > 0 && estimate.high_ms <= 3 * estimate.low_ms);
                        let actual: i64 = steps[i + 1..].iter().sum();
                        covered[index] +=
                            usize::from(estimate.low_ms <= actual && actual <= estimate.high_ms);
                    }
                }
            }
            for (index, &count) in covered.iter().enumerate() {
                assert!(
                    count * 100 >= runs * 85,
                    "spread {spread}, after {} steps: {count}/{runs}",
                    checkpoints[index]
                );
            }
        }
    }

    #[test]
    fn left_small_intervals_remain_valid_during_silence() {
        let mut t = Track::default();
        t.count(Some((0, 3)), true, 0);
        t.count(Some((2, 3)), true, 1);
        for now in [1, 2, 1000] {
            let e = t.left(now).unwrap();
            assert!(e.low_ms > 0 && e.high_ms >= e.low_ms && e.high_ms <= 3 * e.low_ms);
        }
        assert!(t.slips_at().is_some());
    }

    #[test]
    fn left_steady_steps_narrow_with_experience() {
        let mut t = Track::default();
        t.count(Some((0, 30)), true, 0);
        let mut first_width = 0.0;
        for done in 1..=24 {
            t.count(Some((done, 30)), true, i64::from(done) * 600);
            if done == 2 || done == 24 {
                let e = t.left(i64::from(done) * 600).unwrap();
                let relative_width = (e.high_ms - e.low_ms) as f64 / f64::from(30 - done);
                if done == 2 {
                    first_width = relative_width;
                } else {
                    assert!(relative_width < first_width * 0.6);
                }
            }
        }
    }

    #[test]
    fn left_seeded_simulation() {
        let mut seed = 42_u64;
        for (spread, slow_first) in [(0.1, false), (0.5, false), (0.5, true)] {
            let mut covered = 0;
            let mut estimated = 0;
            for _ in 0..1000 {
                let mut t = Track::default();
                let mut now = 0_i64;
                t.count(Some((0, 10)), true, now);
                let mut steps = [0_i64; 10];
                for step in &mut steps {
                    seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
                    let u = (seed >> 32) as f64 / u32::MAX as f64;
                    *step = (600.0 * (1.0 + spread * (2.0 * u - 1.0))) as i64;
                }
                if slow_first {
                    steps[0] = 900;
                }
                for (i, step) in steps.iter().enumerate().take(5) {
                    now += step;
                    t.count(Some(((i + 1) as u32, 10)), true, now);
                }
                if let Some(e) = t.left(now) {
                    estimated += 1;
                    let actual: i64 = steps[5..].iter().sum();
                    covered += usize::from(e.low_ms <= actual && actual <= e.high_ms);
                }
            }
            assert!(estimated >= 900, "estimated {estimated}");
            assert!(covered >= 800, "{covered}/{estimated}");
        }
    }
}
