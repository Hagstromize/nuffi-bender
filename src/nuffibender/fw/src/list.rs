//! Encoder logic of the centre list, free of hardware types. Host-tested:
//! `rustc --test --edition 2021 fw/src/list.rs`

/// Entries on the first page (preset title + 10 parameter rows).
pub const PAGE1: usize = 11;

/// Page (0 = play, 1 = setup) that shows list entry `sel`.
pub fn page(sel: usize) -> usize {
    (sel >= PAGE1) as usize
}

/// Display row of list entry `sel` on its page (row 0 is the title).
pub fn row(sel: usize) -> usize {
    if sel < PAGE1 { sel } else { sel - PAGE1 + 1 }
}

/// The centre list is hidden this long (ms) after the last encoder input.
pub const SHOW_MS: u32 = 3000;

/// Is the centre list on screen? `last`: time of the last encoder input (ms). A grabbed value
/// keeps it open.
pub fn visible(edit: bool, now: u32, last: u32) -> bool {
    edit || now.wrapping_sub(last) < SHOW_MS
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Step {
    pub sel: usize,
    pub edit: bool,
    /// encoder ticks to apply to the value of `sel`
    pub apply: i32,
    /// fire the button option at `sel`
    pub press: bool,
}

/// One encoder poll. `is_button(i)`: entry `i` reacts to a press itself and is never grabbed.
pub fn step(sel: usize, edit: bool, ticks: i32, btn: bool, len: usize, is_button: impl Fn(usize) -> bool) -> Step {
    let mut s = Step { sel, edit, apply: 0, press: false };
    if edit {
        s.apply = ticks;
    } else if ticks != 0 {
        s.sel = (sel as i32 + ticks).rem_euclid(len as i32) as usize;
    }
    if btn {
        if !s.edit && is_button(s.sel) {
            s.press = true;
        } else {
            s.edit = !s.edit;
        }
    }
    s
}

/// Parameters that a patched CV jack is steering: nothing else may move them.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub struct Held {
    pub speed: bool,
    pub slices: bool,
    pub scrub: bool,
    pub mix: bool,
}

/// What the cable in in1 does (v1.1.0: setup row `in1`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct In1 {
    /// TIME is a division / multiplication of the pulses on in1
    pub clock: bool,
    /// pulses on in1 switch the sound on / off
    pub gate: bool,
}

pub fn in1_use(clock_mode: bool, patched: bool) -> In1 {
    In1 { clock: patched && clock_mode, gate: patched && !clock_mode }
}

/// Reverb send (Q15). The reverb return is added behind the dry / wet mix in the gateware, so
/// the send has to follow the wet gain: at MIX 0 nothing but the dry signal is heard (v1.1.0).
pub fn verb_send(verb: f32, wet: u16) -> u16 {
    (verb * verb * 0.8 * wet as f32) as u16
}

/// Latched gate on a CV jack (v1.2.0): every pulse switches the sound on / off, starting
/// off. Same 0.5 V / 0.25 V hysteresis as the gate on in1, but read by the firmware, so
/// pulses shorter than its 5 ms tick can be missed.
#[derive(Clone, Copy, Default)]
pub struct CvGate {
    hi: bool,
    open: bool,
}

impl CvGate {
    /// `used`: a cable is in and the jack's target is `gate`. Returns: mute the wet sound.
    pub fn muted(&mut self, used: bool, volts: f32) -> bool {
        if !used {
            *self = Self::default();
            return false;
        }
        if !self.hi && volts > 0.5 {
            self.hi = true;
            self.open = !self.open;
        } else if self.hi && volts < 0.25 {
            self.hi = false;
        }
        !self.open
    }
}

/// What a CHAOS roll does to the knobs' values.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Dice {
    pub speed: f32,
    pub slew_s: f32,
    pub stop_s: f32,
    pub rep_mul: u32,
    pub slice: u32,
    pub past: u32,
}

/// Take back the parts of a roll that would move a CV-held parameter (v0.8.1).
pub fn hold(h: Held, mut d: Dice) -> Dice {
    if h.speed { d.speed = 1.0; d.slew_s = 0.0; d.stop_s = 0.0; }
    if h.slices { d.rep_mul = 1; }
    if h.scrub { d.slice = 0; d.past = 0; }
    d
}

/// SCRUB from a joystick CV (v0.7.5, Seb): the CV sets the position directly, the encoder
/// value is ignored while a cable is in. -5 V = first slice, 0 V = the middle, +5 V = last
/// slice; +-0.1 V around the centre counts as centred.
pub fn scrub_from_cv(volts: f32) -> f32 {
    if volts > -0.1 && volts < 0.1 { return 0.5; }
    (0.5 + volts * 0.1).max(0.0).min(1.0)
}

/// 2^x without the standard library (no FPU, no std on the module): integer part by
/// halving / doubling, fraction by a cubic, good to about 1e-4.
fn exp2(x: f32) -> f32 {
    let mut n = x as i32;
    if (n as f32) > x { n -= 1; }
    let f = x - n as f32;
    let mut r = 1.0 + f * (0.693_147 + f * (0.240_227 + f * 0.055_504));
    if n >= 0 { for _ in 0..n { r *= 2.0; } } else { for _ in 0..-n { r *= 0.5; } }
    r
}

/// Buffer length (ms) of TIME step `idx` (0..=200): 16 s .. 12.5 ms, exponential, the same
/// curve as `bender::time_s`.
pub fn time_ms(idx: u8) -> f32 {
    16000.0 * exp2(-(idx.min(200) as f32 / 200.0) * 10.321_928)
}

/// TIME step closest to a held touch of `ms` (out3 stopwatch, v0.8.0 as in Nuffi Grain).
pub fn time_index_from_ms(ms: u32) -> u8 {
    let target = ms as f32;
    let (mut lo, mut hi) = (0u8, 200u8);          // time_ms falls with the index
    while hi - lo > 1 {
        let mid = lo + (hi - lo) / 2;
        if time_ms(mid) > target { lo = mid; } else { hi = mid; }
    }
    // nearer of the two neighbours, on a ratio scale
    if time_ms(lo) / target < target / time_ms(hi) { lo } else { hi }
}

/// Which of `n` pieces plays. SCRUB picks one of the `n_base` slices and nothing rolled by CHAOS
/// leaves it: when an event cuts the buffer finer, `jitter` chooses a piece inside the picked one.
pub fn slice_index(brk: f32, n_base: u32, n: u32, jitter: u32) -> u32 {
    let nb = n_base.min(n).max(1);
    let pick = ((brk * (nb - 1) as f32 + 0.5) as u32).min(nb - 1);
    let first = pick * n / nb;
    let span = ((pick + 1) * n / nb - first).max(1);
    first + jitter % span
}

#[cfg(test)]
mod hold_tests {
    use super::*;

    /// a roll that touches everything
    fn wild() -> Dice {
        Dice { speed: -2.0, slew_s: 0.4, stop_s: 0.5, rep_mul: 8, slice: 5, past: 2 }
    }

    #[test]
    fn nothing_patched_leaves_the_roll_alone() {
        assert_eq!(hold(Held::default(), wild()), wild());
    }

    #[test]
    fn cv_on_speed_stops_every_tempo_roll() {
        let d = hold(Held { speed: true, ..Held::default() }, wild());
        assert_eq!(d, Dice { speed: 1.0, slew_s: 0.0, stop_s: 0.0, ..wild() });
    }

    #[test]
    fn cv_on_slices_keeps_the_slice_count() {
        let d = hold(Held { slices: true, ..Held::default() }, wild());
        assert_eq!(d, Dice { rep_mul: 1, ..wild() });
    }

    #[test]
    fn cv_on_scrub_keeps_the_position() {
        let d = hold(Held { scrub: true, ..Held::default() }, wild());
        assert_eq!(d, Dice { slice: 0, past: 0, ..wild() });
    }
}

#[cfg(test)]
mod tap_tests {
    use super::*;

    #[test]
    fn held_time_becomes_the_nearest_time_step() {
        assert_eq!(time_index_from_ms(16000), 0);    // longest buffer
        assert_eq!(time_index_from_ms(447), 100);    // the default 0.45 s
        assert_eq!(time_index_from_ms(12), 200);     // shortest (12.5 ms)
        assert_eq!(time_index_from_ms(60000), 0);    // clipped
        assert_eq!(time_index_from_ms(1), 200);
    }

    #[test]
    fn tap_steps_are_close_to_the_held_time() {
        for ms in [200u32, 500, 1000, 2000, 4000, 8000] {
            let got = time_ms(time_index_from_ms(ms));
            assert!((got - ms as f32).abs() / (ms as f32) < 0.02, "{ms}: {got}");
        }
    }
}

#[cfg(test)]
mod scrub_tests {
    use super::*;

    #[test]
    fn centred_joystick_plays_the_middle_of_the_buffer() {
        assert_eq!(scrub_from_cv(0.0), 0.5);
        assert_eq!(scrub_from_cv(0.08), 0.5);     // centre drift
        assert_eq!(scrub_from_cv(-0.08), 0.5);
    }

    #[test]
    fn full_deflection_reaches_the_first_and_last_slice() {
        assert_eq!(scrub_from_cv(-5.0), 0.0);
        assert_eq!(scrub_from_cv(5.0), 1.0);
        assert_eq!(scrub_from_cv(-9.0), 0.0);
        assert_eq!(scrub_from_cv(9.0), 1.0);
        assert_eq!(scrub_from_cv(2.5), 0.75);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const LEN: usize = 18;
    fn buttons(i: usize) -> bool { i == 13 || i == 17 }

    #[test]
    fn turning_moves_and_wraps() {
        assert_eq!(step(0, false, -1, false, LEN, buttons).sel, LEN - 1);
        assert_eq!(step(LEN - 1, false, 1, false, LEN, buttons).sel, 0);
    }

    #[test]
    fn press_grabs_a_value_and_lets_go() {
        let a = step(3, false, 0, true, LEN, buttons);
        assert!(a.edit && !a.press);
        let b = step(3, true, 2, false, LEN, buttons);
        assert_eq!((b.sel, b.apply, b.edit), (3, 2, true));
        assert!(!step(3, true, 0, true, LEN, buttons).edit);
    }

    #[test]
    fn press_on_a_button_fires_without_grabbing() {
        for i in [13, 17] {
            let s = step(i, false, 0, true, LEN, buttons);
            assert!(s.press && !s.edit, "{s:?}");
        }
    }

    #[test]
    fn second_page_starts_after_decay() {
        assert_eq!((page(0), row(0)), (0, 0));
        assert_eq!((page(10), row(10)), (0, 10));
        assert_eq!((page(11), row(11)), (1, 1));
        assert_eq!((page(17), row(17)), (1, 7));
    }

    #[test]
    fn list_hides_after_three_seconds_without_input() {
        assert!(visible(false, 10_000, 10_000));
        assert!(visible(false, 12_999, 10_000));
        assert!(!visible(false, 13_000, 10_000));
        assert!(!visible(false, 60_000, 10_000));
    }

    #[test]
    fn grabbed_value_keeps_the_list_open() {
        assert!(visible(true, 60_000, 10_000));
    }

    #[test]
    fn millisecond_counter_may_wrap() {
        assert!(visible(false, 500, u32::MAX - 500));
        assert!(!visible(false, 5000, u32::MAX - 500));
    }
}

#[cfg(test)]
mod in1_tests {
    use super::*;

    #[test]
    fn gate_mode_uses_a_patched_in1_as_gate() {
        assert_eq!(in1_use(false, true), In1 { clock: false, gate: true });
    }

    #[test]
    fn clock_mode_uses_a_patched_in1_as_clock_and_never_mutes() {
        assert_eq!(in1_use(true, true), In1 { clock: true, gate: false });
    }

    #[test]
    fn without_a_cable_time_is_free_and_the_sound_is_on() {
        assert_eq!(in1_use(false, false), In1 { clock: false, gate: false });
        assert_eq!(in1_use(true, false), In1 { clock: false, gate: false });
    }
}

#[cfg(test)]
mod verb_tests {
    use super::*;

    #[test]
    fn mix_zero_sends_nothing_into_the_reverb() {
        assert_eq!(verb_send(1.0, 0), 0);
        assert_eq!(verb_send(0.5, 0), 0);
    }

    #[test]
    fn fully_wet_keeps_the_old_send_level() {
        assert_eq!(verb_send(1.0, 32767), (0.8f32 * 32767.0) as u16);
        assert_eq!(verb_send(0.0, 32767), 0);
    }

    #[test]
    fn the_send_follows_the_wet_gain() {
        let (full, half) = (verb_send(1.0, 32767), verb_send(1.0, 16384));
        assert!((half as i32 - full as i32 / 2).abs() <= 2, "{full} {half}");
    }
}

#[cfg(test)]
mod cv_gate_tests {
    use super::*;

    #[test]
    fn silent_until_the_first_pulse_then_each_pulse_toggles() {
        let mut g = CvGate::default();
        assert!(g.muted(true, 0.0));
        assert!(!g.muted(true, 5.0));
        assert!(!g.muted(true, 0.0));   // latched: stays open after the pulse
        assert!(g.muted(true, 5.0));
    }

    #[test]
    fn hysteresis_like_the_in1_gate() {
        let mut g = CvGate::default();
        assert!(g.muted(true, 0.4));    // below 0.5 V: no edge
        assert!(!g.muted(true, 0.6));
        assert!(!g.muted(true, 0.3));   // still high (above 0.25 V)
        assert!(!g.muted(true, 0.6));   // so this is no new edge
    }

    #[test]
    fn unused_never_mutes_and_starts_closed_again() {
        let mut g = CvGate::default();
        g.muted(true, 5.0);
        assert!(!g.muted(false, 0.0));
        assert!(g.muted(true, 0.0));
    }
}

#[cfg(test)]
mod slice_tests {
    use super::slice_index;

    #[test]
    fn plain_buffer_plays_the_picked_slice() {
        assert_eq!(slice_index(0.66, 4, 4, 0), 2);      // "3/4"
        assert_eq!(slice_index(0.66, 4, 4, 57), 2);     // dice cannot move it
        assert_eq!(slice_index(0.0, 4, 4, 9), 0);
        assert_eq!(slice_index(1.0, 4, 4, 9), 3);
    }

    #[test]
    fn subdivided_buffers_stay_inside_the_picked_slice() {
        for n_base in 1..=64u32 {
            for mul in [2u32, 3, 4, 8, 17, 32] {
                let n = (n_base * mul).min(256);
                for step in 0..=20 {
                    let brk = step as f32 / 20.0;
                    let pick = slice_index(brk, n_base, n_base, 0);
                    for jitter in [0u32, 1, 5, 63, 255] {
                        let i = slice_index(brk, n_base, n, jitter);
                        // piece [i, i+1) of n lies inside piece [pick, pick+1) of n_base,
                        // up to one small piece of rounding when n is not a multiple
                        assert!(i < n);
                        assert!(i * n_base + n_base > pick * n);
                        assert!(i * n_base < (pick + 1) * n);
                    }
                }
            }
        }
    }

    #[test]
    fn fewer_pieces_than_picked_slices() {
        assert!(slice_index(1.0, 64, 8, 3) < 8);        // short TIME caps the count
    }
}
