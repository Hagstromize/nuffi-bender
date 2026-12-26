//! External clock arithmetic. Pure functions, host-tested:
//! `rustc --test --edition 2021 fw/src/clock.rs`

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

#[cfg(test)]
mod tests {
    use super::*;
    const RATIOS: [(u32, u32); 9] = [(16, 1), (8, 1), (4, 1), (2, 1), (1, 1), (1, 2), (1, 3), (1, 4), (1, 8)];
    const INTERVALS: [u32; 6] = [480, 1000, 5999, 24000, 48001, 192000];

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
