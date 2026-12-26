//! The turning cassette hub in the middle of the screen. Pure functions, host-tested:
//! `rustc --test --edition 2021 fw/src/spool.rs`

/// Teeth of the hub.
pub const TEETH: i32 = 6;
/// Half the width of a tooth, as an angle index (1024 per turn): about 8.5 degrees.
pub const TOOTH_HALF: i32 = 24;

/// Angle index of the two flanks of tooth `k` when the hub is turned by `spin`.
pub fn tooth(k: i32, spin: i32) -> (i32, i32) {
    let mid = spin + k * 1024 / TEETH;
    (mid - TOOTH_HALF, mid + TOOTH_HALF)
}

/// One turn of the hub at normal speed (ms).
pub const TURN_MS: u32 = 8192;
/// Fastest turning shown (x1000): beyond this the eight teeth would seem to stand or run back
/// at the module's frame rate.
pub const SPIN_MAX: i32 = 4000;

/// The hub turns like a tape spool: with the playback speed, backwards in reverse.
pub struct Spool {
    /// position within one turn, in ms x speed x1000
    pos: i64,
    last_ms: u32,
}

impl Spool {
    pub const fn new() -> Self {
        Self { pos: 0, last_ms: 0 }
    }

    /// Advance to `now_ms` at `speed` (x1000, 1000 = normal) and return the angle index
    /// (0..1024 per turn, clockwise).
    pub fn turn(&mut self, now_ms: u32, speed: i32) -> i32 {
        let dt = now_ms.wrapping_sub(self.last_ms) as i64;
        self.last_ms = now_ms;
        let full = TURN_MS as i64 * 1000;
        self.pos = (self.pos + dt * speed.clamp(-SPIN_MAX, SPIN_MAX) as i64).rem_euclid(full);
        (self.pos * 1024 / full) as i32
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Six equal teeth, evenly spread over the full turn.
    #[test]
    fn six_equal_teeth_evenly_spread() {
        let mids: Vec<i32> = (0..TEETH).map(|k| { let (a, b) = tooth(k, 0); assert_eq!(b - a, 2 * TOOTH_HALF); (a + b) / 2 }).collect();
        let mut gaps: Vec<i32> = mids.windows(2).map(|w| w[1] - w[0]).collect();
        gaps.push(mids[0] + 1024 - mids[mids.len() - 1]);
        assert!(gaps.iter().all(|g| (170..=171).contains(g)), "{gaps:?}");
    }

    #[test]
    fn teeth_turn_with_the_hub() {
        for k in 0..TEETH {
            let ((a, b), (c, d)) = (tooth(k, 0), tooth(k, 100));
            assert_eq!((c - a, d - b), (100, 100));
        }
    }

    const Q: u32 = TURN_MS / 4;

    #[test]
    fn normal_speed_turns_once_per_turn_time() {
        let mut s = Spool::new();
        assert_eq!(s.turn(Q, 1000), 256);
        assert_eq!(s.turn(2 * Q, 1000), 512);
        assert_eq!(s.turn(4 * Q, 1000), 0);
    }

    #[test]
    fn follows_speed_reverse_and_standstill() {
        let mut s = Spool::new();
        assert_eq!(s.turn(Q, 2000), 512);
        assert_eq!(s.turn(2 * Q, 0), 512);
        assert_eq!(s.turn(3 * Q, -1000), 256);
        assert_eq!(s.turn(5 * Q, -1000), 768);
    }

    #[test]
    fn extreme_speed_is_limited() {
        let (mut a, mut b) = (Spool::new(), Spool::new());
        assert_eq!(a.turn(100, 8000), b.turn(100, SPIN_MAX));
    }

    /// Many small frame steps add up without drifting.
    #[test]
    fn small_steps_do_not_lose_motion() {
        let mut s = Spool::new();
        let mut a = 0;
        for ms in 1..=Q {
            a = s.turn(ms, 1000);
        }
        assert_eq!(a, 256);
    }

    #[test]
    fn millisecond_counter_wrap_causes_no_jump() {
        let mut s = Spool::new();
        s.turn(u32::MAX - 99, 0);
        assert_eq!(s.turn((Q - 100) as u32, 1000), 256);
    }
}
