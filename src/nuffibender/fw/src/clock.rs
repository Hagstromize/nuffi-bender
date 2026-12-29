//! External clock arithmetic. Pure functions, host-tested:
//! `rustc --test --edition 2021 fw/src/clock.rs`

/// External clock: TIME picks a division / multiplication (v1.2.0: with /3 and x6; x1 stays
/// in the middle, where TIME is by default).
pub const CLOCK_RATIOS: [(u32, u32); 11] =
    [(16, 1), (8, 1), (4, 1), (3, 1), (2, 1), (1, 1), (1, 2), (1, 3), (1, 4), (1, 6), (1, 8)];

pub fn clock_ratio(t: f32) -> (u32, u32) {
    let last = CLOCK_RATIOS.len() - 1;
    CLOCK_RATIOS[((t.max(0.0).min(1.0) * last as f32 + 0.5) as usize).min(last)]
}

/// Free-run timeout (frames) for the engine's buffer clock while it follows an external clock
/// with `interval` frames between edges, dividing by `div` / multiplying by `mul`.
/// `max_len`: longest buffer the delay line is used for.
pub fn ext_timeout(interval: u32, div: u32, mul: u32, max_len: u32) -> u32 {
    // 1/64 + 2 frames of slack: an edge that comes a little late still wins against the
    // free-running timeout. When multiplying, the slack is spread over the sub-buffers.
    let span = interval as u64 * div as u64;
    let limit = max_len as u64 + max_len as u64 / 64 + 2;
    (span + span / 64 + 2).div_ceil(mul as u64).min(limit) as u32
}

/// The last intervals between clock edges. An external clock need not be even (swing, a trigger
/// pattern): a single interval then says little about how long the next buffer lasts.
pub struct Tempo {
    iv: [u32; 16],
    len: usize,
    at: usize,
    long_seen: bool,
}

impl Tempo {
    pub const fn new() -> Self {
        Self { iv: [0; 16], len: 0, at: 0, long_seen: false }
    }

    pub fn push(&mut self, interval: u32) {
        // one very long gap is a stopped clock, two in a row are a new tempo
        if self.longest(16).is_some_and(|l| interval as u64 > 4 * l as u64) {
            if !self.long_seen {
                self.long_seen = true;
                return;
            }
            (self.len, self.at) = (0, 0);
        }
        self.long_seen = false;
        self.iv[self.at] = interval;
        self.at = (self.at + 1) % 16;
        self.len = (self.len + 1).min(16);
    }

    /// The newest `div` intervals, at least 4, newest first.
    fn recent(&self, div: u32) -> impl Iterator<Item = u32> + '_ {
        let k = (div.max(4) as usize).min(self.len);
        (1..=k).map(move |back| self.iv[(self.at + 16 - back) % 16])
    }

    /// Buffer length when dividing by `div` / multiplying by `mul`, from the mean interval.
    pub fn period(&self, div: u32, mul: u32) -> Option<u32> {
        let (sum, k) = self.recent(div).fold((0u64, 0u64), |(s, k), x| (s + x as u64, k + 1));
        (k > 0).then(|| (sum * div as u64 / (k * mul as u64)).min(u32::MAX as u64) as u32)
    }

    pub fn longest(&self, div: u32) -> Option<u32> {
        self.recent(div).max()
    }

    /// The step behind an uneven clock: every interval is taken as a whole number of the
    /// shortest one that occurs twice (a single glitch does not count).
    pub fn grid(&self) -> Option<u32> {
        let twice = |x: u32| self.recent(16).filter(|y| y.abs_diff(x) <= x / 16).count() >= 2;
        let base = self.recent(16).filter(|&x| x > 0 && twice(x)).min()
            .or_else(|| self.recent(16).max())?.max(1) as u64;
        let (sum, steps) = self.recent(16).fold((0u64, 0u64), |(s, n), x| {
            let k = (x as u64 + base / 2) / base;
            if k == 0 { (s, n) } else { (s + x as u64, n + k) }
        });
        (steps > 0).then(|| (sum / steps) as u32)
    }
}

/// Grid mode: the engine runs on its own and is pulled towards the pulses. `since`: samples
/// since its last tick, read `latency` samples after an edge; `unit`: distance of the places a
/// tick may sit at. Returns what to add to the running buffer's length.
pub fn phase_correction(since: u32, latency: u32, unit: u32) -> i32 {
    let u = unit.max(1) as i64;
    let mut e = (since as i64 - latency as i64).rem_euclid(u);
    if e > u / 2 {
        e -= u;
    }
    (e / 2).clamp(-u / 8, u / 8) as i32
}

#[cfg(test)]
mod tests {
    use super::*;
    const RATIOS: [(u32, u32); 11] = CLOCK_RATIOS;
    const INTERVALS: [u32; 6] = [480, 1000, 5999, 24000, 48001, 192000];

    #[test]
    fn x1_sits_in_the_middle_of_time_with_triplets_on_both_sides() {
        assert_eq!(clock_ratio(0.5), (1, 1));        // TIME default
        assert_eq!(clock_ratio(0.0), (16, 1));
        assert_eq!(clock_ratio(1.0), (1, 8));
        assert_eq!(clock_ratio(0.3), (3, 1));
        assert_eq!(clock_ratio(0.9), (1, 6));
    }

    /// An edge that comes up to ~0.8 % late must still beat the free-running timeout,
    /// otherwise the engine ticks twice.
    #[test]
    fn late_edge_does_not_double_tick() {
        for n in INTERVALS {
            for (div, mul) in RATIOS {
                let p = ext_timeout(n, div, mul, u32::MAX / 2) as u64;
                let late = (n as u64 * div as u64) + (n as u64 * div as u64) / 128 + 1;
                assert!(p * mul as u64 > late, "n {n} /{div} x{mul}: timeout {p}");
            }
        }
    }

    /// Multiplying: all `mul` sub-buffers start before the next edge, and the last one is
    /// not a stub.
    #[test]
    fn multiplied_buffers_fit_between_edges() {
        for n in INTERVALS {
            for (div, mul) in RATIOS.into_iter().filter(|r| r.1 > 1) {
                let p = ext_timeout(n, div, mul, u32::MAX / 2);
                assert!((mul - 1) * p < n, "n {n} x{mul}: {p}");
                if n >= 5999 {
                    assert!(n - (mul - 1) * p >= p * 3 / 4, "n {n} x{mul}: last buffer too short, {p}");
                }
            }
        }
    }

    /// Clocks slower than the longest buffer: free-run after about that length, so the read
    /// position stays inside the delay line.
    #[test]
    fn never_far_beyond_the_longest_buffer() {
        const MAX: u32 = 768_000;
        for (n, div, mul) in [(96_000, 16, 1), (4_000_000, 1, 1), (u32::MAX, 16, 1)] {
            assert_eq!(ext_timeout(n, div, mul, MAX), MAX + MAX / 64 + 2);
        }
    }

    /// A lost clock keeps (almost) the last tempo: at most 2 % + 2 frames slower.
    #[test]
    fn lost_clock_keeps_tempo() {
        for n in INTERVALS {
            for (div, mul) in RATIOS {
                let nom = n as u64 * div as u64 / mul as u64;
                assert!(ext_timeout(n, div, mul, u32::MAX / 2) as u64 <= nom + nom / 50 + 2);
            }
        }
    }
}

#[cfg(test)]
mod tempo_tests {
    use super::*;
    // measured on the module: short, short, long, long
    const PATTERN: [u32; 4] = [5904, 5898, 11802, 11801];
    const BAR: u32 = 5904 + 5898 + 11802 + 11801;

    fn feed(t: &mut Tempo, from: usize, count: usize) {
        for i in from..from + count {
            t.push(PATTERN[i % 4]);
        }
    }

    #[test]
    fn steady_clock_is_taken_as_is() {
        let mut t = Tempo::new();
        for _ in 0..20 { t.push(6000); }
        assert_eq!(t.period(4, 1), Some(24000));
        assert_eq!(t.period(1, 2), Some(3000));
        assert_eq!(t.longest(4), Some(6000));
    }

    #[test]
    fn uneven_clock_gives_one_length_at_every_edge() {
        let mut t = Tempo::new();
        feed(&mut t, 0, 8);
        for i in 8..20 {
            feed(&mut t, i, 1);
            assert_eq!(t.period(4, 1), Some(BAR));
            assert_eq!(t.period(1, 1), Some(BAR / 4));
            assert_eq!(t.period(8, 1), Some(BAR * 2));
        }
    }

    #[test]
    fn timeout_from_the_longest_interval_never_fires_before_the_edge() {
        let mut t = Tempo::new();
        feed(&mut t, 0, 8);
        for (div, mul) in CLOCK_RATIOS.into_iter().filter(|r| r.1 == 1) {
            let worst: u32 = (0..div as usize).map(|i| PATTERN[(i + 2) % 4]).sum();
            assert!(ext_timeout(t.longest(div).unwrap(), div, 1, u32::MAX / 2) > worst, "/{div}");
        }
    }

    #[test]
    fn a_pause_is_ignored_but_a_new_slow_tempo_is_taken() {
        let mut t = Tempo::new();
        for _ in 0..8 { t.push(6000); }
        t.push(900_000);                                // clock stopped and started again
        assert_eq!(t.period(4, 1), Some(24000));
        t.push(6000);
        t.push(60_000);                                 // ten times slower, for good
        t.push(60_000);
        assert_eq!(t.period(4, 1), Some(240_000));
    }

    #[test]
    fn nothing_measured_yet() {
        assert_eq!(Tempo::new().period(4, 1), None);
        assert_eq!(Tempo::new().longest(4), None);
    }
}

#[cfg(test)]
mod grid_tests {
    use super::*;
    const G: u32 = 5901;
    // gaps in grid steps, irregular as measured from the sequencer
    const GAPS: [u32; 13] = [1, 1, 2, 2, 1, 1, 2, 1, 1, 1, 1, 2, 2];

    #[test]
    fn grid_is_the_step_behind_the_gaps() {
        let mut t = Tempo::new();
        for i in 0..40 { t.push(GAPS[i % 13] * G + (i as u32 % 3)); }
        assert!(t.grid().unwrap().abs_diff(G) <= 2, "{:?}", t.grid());
    }

    #[test]
    fn a_single_glitch_does_not_become_the_grid() {
        let mut t = Tempo::new();
        for i in 0..20 { t.push(GAPS[i % 13] * G); }
        t.push(448);
        assert!(t.grid().unwrap().abs_diff(G) < 100, "{:?}", t.grid());
    }

    #[test]
    fn correction_pulls_towards_the_edge() {
        assert!(phase_correction(1000, 0, G) > 0);      // ticked early: longer
        assert!(phase_correction(G - 1000, 0, G) < 0);  // tick still to come: shorter
        assert_eq!(phase_correction(120, 120, G), 0);
        assert_eq!(phase_correction(G / 2, 0, G), (G / 8) as i32);
    }

    /// The engine free-runs on the grid: every buffer is as long as the last, and starts on a
    /// grid step, whatever pulses are missing. The firmware only looks every 240 samples.
    #[test]
    fn buffers_stay_even_and_on_the_grid() {
        for (div, mul) in [(4u32, 1u32), (1, 1), (8, 1), (1, 2), (3, 1)] {
            let mut t = Tempo::new();
            let (mut next_edge, mut gap, mut seen) = (3000u32, 0usize, 0u32);
            let (mut since, mut period, mut corr) = (0u32, 20_000u32, 0i32);
            let (mut last_edge, mut interval) = (0u32, 0u32);
            let mut edges = 0u32;
            let nom_true = G * div / mul;
            for now in 0..3_000_000u32 {
                since += 1;
                if since >= period {
                    (since, corr) = (0, 0);
                    if now > 1_500_000 {
                        let u = G.min(nom_true);
                        // against the last real pulse, which sits on the grid
                        let off = (now - last_edge) % u;
                        assert!(off.min(u - off) < 500, "/{div} x{mul}: tick {off} off the grid");
                        assert!(period.abs_diff(nom_true) < 300, "/{div} x{mul}: length {period}");
                    }
                }
                if now == next_edge {
                    interval = now - last_edge;
                    last_edge = now;
                    edges += 1;
                    next_edge += GAPS[gap % 13] * G;
                    gap += 1;
                }
                if now % 240 == 0 {
                    if edges != seen {
                        seen = edges;
                        if edges > 1 { t.push(interval); }
                        if let Some(g) = t.grid() {
                            corr = phase_correction(since, 120, g.min(g * div / mul));
                        }
                    }
                    if let Some(g) = t.grid() {
                        period = (g * div / mul).saturating_add_signed(corr);
                    }
                }
            }
        }
    }
}
