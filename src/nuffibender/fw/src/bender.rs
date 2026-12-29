//! Nuffi Bender control logic: turns the "knobs" (menu values + CV) into slices, speeds and
//! CORRUPT settings for the gateware `BenderEngine`, and rolls the MACRO dice once per buffer.
//!
//! Engine model (see top.py): at every tick the engine takes the slice written to
//! n_start / n_len / n_alen (samples behind the write pointer at the tick). The firmware
//! therefore always keeps the *next* slice in those registers: when a tick has been seen,
//! the dice for the following one are rolled straight away.

use crate::pac;
use crate::options::*;
use crate::clock::{ext_timeout, phase_correction, Tempo};
pub use crate::clock::{clock_ratio, CLOCK_RATIOS};
use crate::list::{hold, slice_index, verb_send, Dice, Held};
use micromath::F32Ext;
use pac::constants::*;

pub const FS: f32 = AUDIO_FS as f32;
const ONE: f32 = (1u32 << SPEED_FRAC_BITS) as f32;
/// longest TIME (s), and the shortest slice the engine is asked to play (samples)
pub const T_MAX_S: f32 = 16.0;
const MIN_SLICE: u32 = 24;
const MAX_REPEATS: u32 = 64;

/// Effective "knob" values (0..1) after CV, plus the switches.
#[derive(Clone, Copy)]
pub struct Params {
    pub time: f32,
    pub repeats: f32,
    pub mix: f32,
    pub speed: f32,
    pub chaos: f32,
    pub brk: f32,
    pub corrupt: f32,
    pub ctype: Corrupt,
    pub freeze: bool,
    pub clock: ClockSrc,
    /// external clock with gaps: free-run on its grid instead of counting pulses
    pub grid: bool,
    pub window: f32,
    pub order: Order,
    /// in2 is a latched gate: the wet sound is only heard while the gate is latched open
    pub gate: bool,
    /// a CV jack with target `gate` is latched closed: the wet sound is muted
    pub mute: bool,
    /// SCRUB comes from a CV: take a new slice position at every repeat, not only per buffer
    pub scrub_cv: bool,
    /// parameters steered by a patched CV: CHAOS, ORDER and freeze leave them alone
    pub held: Held,
    pub verb: f32,
    pub decay: f32,
}

/// What MACRO BEND decided for the current buffer (for the view).
#[derive(Clone, Copy, Default, PartialEq)]
pub enum BendAct {
    #[default]
    None,
    Reverse,
    Octave,
    TapeStop,
    Slew,
    Wild,
}

#[derive(Clone, Copy, Default, PartialEq)]
pub enum BreakAct {
    #[default]
    None,
    Split,
    Stutter,
    AudioRate,
    Silence,
    Past,
}

impl BendAct {
    pub fn label(self) -> &'static str {
        match self {
            BendAct::None => "", BendAct::Reverse => "REVERSE", BendAct::Octave => "OCTAVE",
            BendAct::TapeStop => "TAPE STOP", BendAct::Slew => "SLEW", BendAct::Wild => "WILD",
        }
    }
}

impl BreakAct {
    pub fn label(self) -> &'static str {
        match self {
            BreakAct::None => "", BreakAct::Split => "SPLIT", 
            BreakAct::Stutter => "STUTTER", BreakAct::AudioRate => "AUDIO RATE",
            BreakAct::Silence => "SILENCE", BreakAct::Past => "PAST",
        }
    }
}

/// One buffer's worth of decisions.
#[derive(Clone, Copy)]
struct Plan {
    /// repeats multiplier (BREAK)
    rep_mul: u32,
    /// slice index (0 = oldest), clamped to the repeats count
    slice: u32,
    /// audible fraction of the slice (1.0 = no silence)
    duty: f32,
    /// extra distance back into the past (samples), BREAK "past"
    past: u32,
    speed: f32,
    /// speed slew: seconds for a change of 1.0, 0 = jump
    slew_s: f32,
    /// tape stop: ramp to 0 over this many seconds
    stop_s: f32,
    bend_act: BendAct,
    break_act: BreakAct,
}

impl Plan {
    const fn plain() -> Self {
        Self { rep_mul: 1, slice: 0, duty: 1.0, past: 0, speed: 1.0, slew_s: 0.0, stop_s: 0.0,
               bend_act: BendAct::None, break_act: BreakAct::None }
    }

    /// Drop what would move a CV-held parameter, and the label of an event that is then gone.
    fn hold(&mut self, h: Held) {
        let d = hold(h, Dice { speed: self.speed, slew_s: self.slew_s, stop_s: self.stop_s,
                               rep_mul: self.rep_mul, slice: self.slice, past: self.past });
        (self.speed, self.slew_s, self.stop_s) = (d.speed, d.slew_s, d.stop_s);
        (self.rep_mul, self.slice, self.past) = (d.rep_mul, d.slice, d.past);
        if h.speed {
            self.bend_act = BendAct::None;
        }
        if self.rep_mul == 1 && self.slice == 0 && self.past == 0 && self.duty >= 1.0 {
            self.break_act = BreakAct::None;
        }
    }
}

/// Snapshot for drawing.
#[derive(Clone, Copy, Default)]
pub struct View {
    pub period: u32,     // buffer length T (samples)
    pub n: u32,          // slices in the buffer (after BREAK)
    pub start: u32,      // playing slice: samples behind the write pointer at the tick
    pub len: u32,
    pub alen: u32,
    pub pos: u32,        // playhead, samples into the slice
    pub age: u32,        // samples written since the tick
    pub since: u32,      // samples since the tick
    pub speed: f32,
    pub ticks: u16,
    pub wraps: u16,
    pub bend_act: BendAct,
    pub break_act: BreakAct,
    pub dropping: bool,
    pub ext_ok: bool,    // external clock: pulses are arriving
    pub gate_closed: bool, // in2 gate in use and latched closed (wet sound muted)
}

pub struct Bender {
    tempo: Tempo,
    /// grid mode: what is added to the running buffer to meet the pulses
    corr: i32,
    regs: pac::BENDER_PERIPH,
    rng: fastrand::Rng,
    last_ticks: u16,
    cur: Plan,
    next: Plan,
    period: u32,
    n_base: u32,
    // dropout state
    drop_left: f32,
    drop_gap: f32,
    last_edges: u16,
    edge_age_s: f32,
    // memo of the expensive (soft-float powf / sin) results, recomputed only when an input
    // changes: the tick interrupt must stay cheap, the CPU has no FPU and runs from PSRAM
    m_time: (u32, u32),
    m_speed: (u32, u32, f32),
    m_win: (u32, u16),
    m_corr: (u32, u8, u8, u16, u16, u8, u16),
    m_mix: (u32, u16, u16),
    m_verb: (u32, u32, u16),
    // slice order table: key of what is in the bank the engine will take next, and that bank
    ord_key: u32,
    ord_bank: bool,
    eng_bank: bool,
    ord_ticks: u16,
    // TIME turned by hand: start a new buffer at once (at most every 60 ms) instead of
    // finishing the old one, so the new length is heard and seen right away
    restart_period: u32,
    restart_wait: f32,
}

/// TIME knob (0..1) -> buffer length in seconds: 16 s .. 12.5 ms (80 Hz), exponential.
pub fn time_s(t: f32) -> f32 {
    T_MAX_S * (1.0f32 / 1280.0).powf(t.max(0.0).min(1.0))
}

pub fn ratio_label(r: (u32, u32)) -> &'static str {
    match r {
        (16, 1) => "/16", (8, 1) => "/8", (4, 1) => "/4", (3, 1) => "/3", (2, 1) => "/2", (1, 1) => "x1",
        (1, 2) => "x2", (1, 3) => "x3", (1, 4) => "x4", (1, 6) => "x6", _ => "x8",
    }
}

/// REPEATS knob (0..1) -> slices: 1..64, finer at the bottom.
pub fn repeats_n(r: f32) -> u32 {
    let r = r.max(0.0).min(1.0);
    (1.0 + r * r * (MAX_REPEATS - 1) as f32).round() as u32
}

/// MICRO BEND (0..1, 0.5 = 1x) -> speed factor: -3 .. +3 octaves, snapping onto whole octaves.
/// SPEED knob (0..1): 0 = backwards at normal speed, 0.25 = standing still, 0.5 = normal,
/// 1 = double speed. Snaps onto 0 and 1x near those points.
pub fn manual_speed(v: f32) -> f32 {
    let v = v.max(0.0).min(1.0);
    let s = if v < 0.5 { (v - 0.25) * 4.0 } else { 2.0f32.powf((v - 0.5) * 2.0) };
    if (v - 0.25).abs() < 0.015 { 0.0 } else if (v - 0.5).abs() < 0.015 { 1.0 } else { s }
}

impl Bender {
    pub fn new(regs: pac::BENDER_PERIPH) -> Self {
        Self {
            regs,
            rng: fastrand::Rng::with_seed(0x0B3D_D47A),
            last_ticks: 0,
            cur: Plan::plain(),
            next: Plan::plain(),
            period: 48000,
            n_base: 1,
            drop_left: 0.0,
            drop_gap: 0.0,
            tempo: Tempo::new(),
            corr: 0,
            last_edges: 0,
            edge_age_s: 99.0,
            m_time: (u32::MAX, 48000),
            m_speed: (u32::MAX, u32::MAX, 1.0),
            m_win: (u32::MAX, 5840),
            m_corr: (u32::MAX, 0, 0, 0xFFFF, 256, 0, 0),
            m_mix: (u32::MAX, 0, 32767),
            m_verb: (u32::MAX, u32::MAX, 0),
            ord_key: u32::MAX,
            ord_bank: false,
            eng_bank: false,
            ord_ticks: 0xFFFF,
            restart_period: 0,
            restart_wait: 0.0,
        }
    }

    /// MACRO: roll the dice for one buffer.
    /// Roll the dice for one buffer. CHAOS is both the chance that anything happens and how
    /// wild it may get: each step of the knob unlocks one more tempo and one more slice event.
    fn roll(&mut self, p: &Params) -> Plan {
        let r = &mut self.rng;
        let mut plan = Plan::plain();
        let c = p.chaos;
        if c <= 0.01 || r.f32() >= c {
            return plan;
        }
        let zones = ((c * 6.0).ceil() as usize).clamp(1, 6);
        let (mut tempo, mut slice) = (r.f32() < 0.6, r.f32() < 0.6);
        if !tempo && !slice { if r.bool() { tempo = true } else { slice = true } }
        if tempo {
            match r.usize(0..zones) {
                0 => { plan.speed = -1.0; plan.bend_act = BendAct::Reverse; }
                1 | 2 => {
                    let set: &[f32] = if zones >= 3 { &[0.25, 0.5, 2.0, 4.0] } else { &[0.5, 2.0] };
                    plan.speed = set[r.usize(0..set.len())] * if r.bool() { 1.0 } else { -1.0 };
                    plan.bend_act = BendAct::Octave;
                }
                3 => { plan.stop_s = 0.3 + r.f32() * 0.7; plan.bend_act = BendAct::TapeStop; }
                4 => {
                    plan.speed = [0.5f32, 2.0, -1.0, -0.5, 1.5][r.usize(0..5)];
                    plan.slew_s = 0.2 + r.f32() * 0.6;
                    plan.bend_act = BendAct::Slew;
                }
                _ => {
                    plan.speed = 2.0f32.powf(r.f32() * 4.0 - 2.0) * if r.f32() < 0.4 { -1.0 } else { 1.0 };
                    plan.slew_s = if r.bool() { r.f32() * 0.5 } else { 0.0 };
                    plan.bend_act = BendAct::Wild;
                }
            }
        }
        if slice {
            match r.usize(0..zones) {
                0 | 1 => { plan.rep_mul = 2; plan.slice = r.u32(0..2); plan.break_act = BreakAct::Split; }
                2 => { plan.rep_mul = r.u32(2..=4); plan.slice = r.u32(0..64); plan.break_act = BreakAct::Stutter; }
                3 => { plan.duty = 1.0 - 0.9 * r.f32(); plan.break_act = BreakAct::Silence; }
                4 => { plan.rep_mul = r.u32(8..=32); plan.slice = r.u32(0..256); plan.break_act = BreakAct::AudioRate; }
                _ => { plan.past = r.u32(1..=4); plan.slice = r.u32(0..64); plan.break_act = BreakAct::Past; }
            }
        }
        plan
    }

    /// Slice registers for a plan.
    fn slice_for(&self, plan: &Plan, p: &Params) -> (u32, u32, u32, u32) {
        let t = self.period.max(MIN_SLICE);
        let mut n = (self.n_base * plan.rep_mul).min(t / MIN_SLICE).max(1);
        if n > 256 { n = 256; }
        let len = (t / n).max(MIN_SLICE);
        // SCRUB picks the slice by hand; CHAOS stays inside it
        let (slice, duty) = (slice_index(p.brk, self.n_base, n, plan.slice), plan.duty);
        // whole buffers further back (BREAK "past"), as far as the line holds
        let room = (BUF_SIZE_SAMPLES as u32).saturating_sub(2 * t + 4096);
        let past = (plan.past * t).min(room / t * t);
        let start = t - slice * len + past;
        let alen = ((len as f32 * duty) as u32).max(MIN_SLICE / 2).min(len);
        (start, len, alen, n)
    }

    pub fn tick(&mut self, p: &Params, dt: f32) {
        // --- buffer clock ---
        let edges = self.regs.s_edges().read().bits() as u16;
        if edges != self.last_edges {
            self.last_edges = edges;
            self.edge_age_s = 0.0;
            self.tempo.push(self.regs.s_interval().read().bits().max(1));
        } else {
            self.edge_age_s += dt;
        }
        let interval = self.regs.s_interval().read().bits().max(1);
        let ext = p.clock == ClockSrc::External;
        let (div, mul) = clock_ratio(p.time);
        let step = if ext && p.grid { self.tempo.grid() } else { None };
        let period = if let Some(g) = step {
            (g as u64 * div as u64 / mul as u64).min((T_MAX_S * FS) as u64).max(MIN_SLICE as u64) as u32
        } else if ext {
            self.tempo.period(div, mul).unwrap_or((interval as u64 * div as u64 / mul as u64) as u32)
                .max(MIN_SLICE).min((T_MAX_S * FS) as u32)
        } else {
            if self.m_time.0 != p.time.to_bits() {
                self.m_time = (p.time.to_bits(), (time_s(p.time) * FS) as u32);
            }
            self.m_time.1
        };
        self.period = period.max(MIN_SLICE);
        self.restart_wait = (self.restart_wait - dt).max(0.0);
        let diff = self.period.abs_diff(self.restart_period);
        if !ext && diff > self.restart_period / 50 && self.restart_wait == 0.0 {
            if self.restart_period != 0 { self.restart(); }
            self.restart_period = self.period;
            self.restart_wait = 0.06;
        }
        self.n_base = repeats_n(p.repeats);
        // slices follow the nominal length; the engine's free-run timeout gets some slack on an
        // external clock, so that it only fires when an edge is really missing
        // (dividing: the longest recent interval, so no extra tick falls between two edges;
        // multiplying: the mean, which gives even sub-buffers)
        let base = if mul == 1 { self.tempo.longest(div) } else { self.tempo.period(1, 1) }.unwrap_or(interval);
        let timeout = if ext { ext_timeout(base, div, mul, (T_MAX_S * FS) as u32).max(self.period) } else { self.period };
        // grid: a fresh buffer starts uncorrected; every pulse says how far off it runs
        if self.regs.s_counts().read().ticks().bits() != self.last_ticks {
            self.corr = 0;
        }
        let timeout = match step {
            Some(g) => {
                if self.edge_age_s == 0.0 {
                    // read on average half a control period after the edge
                    let since = self.regs.s_since().read().bits();
                    self.corr = phase_correction(since, (dt * FS * 0.5) as u32, g.min(self.period));
                }
                self.period.saturating_add_signed(self.corr)
            }
            None => timeout,
        };
        self.regs.period().write(|w| unsafe { w.value().bits(timeout) });

        // --- MACRO dice: a tick happened -> the slice for the next one ---
        let ticks = self.regs.s_counts().read().ticks().bits();
        if ticks != self.last_ticks {
            self.last_ticks = ticks;
            self.eng_bank = self.ord_bank;
            self.cur = self.next;
            self.next = self.roll(p);
        }
        // also the buffer that is already running: a cable may have just been plugged in
        self.cur.hold(p.held);
        self.next.hold(p.held);
        let (start, len, alen, _) = self.slice_for(&self.next, p);
        self.regs.n_start().write(|w| unsafe { w.value().bits(start) });
        self.regs.n_len().write(|w| unsafe { w.value().bits(len) });
        self.regs.n_alen().write(|w| unsafe { w.value().bits(alen) });

        // --- speed ---
        // SPEED by hand, times what CHAOS rolled for this buffer
        if self.m_speed.0 != p.speed.to_bits() {
            self.m_speed = (p.speed.to_bits(), 0, manual_speed(p.speed));
        }
        let cur = &self.cur;
        let (speed, slew_s) = if cur.stop_s > 0.0 {
            (0.0, cur.stop_s)
        } else {
            (self.m_speed.2 * cur.speed, if cur.slew_s > 0.0 { cur.slew_s } else { 0.02 })
        };
        let slew = if slew_s > 0.0 { (ONE / (slew_s * FS)).max(1.0) as u32 } else { 0 };
        self.regs.speed().write(|w| unsafe { w.value().bits((speed * ONE) as i32 as u32) });
        self.regs.slew().write(|w| unsafe { w.value().bits(slew) });

        // --- window: 0 = hard edges; 1 = triangle over the whole slice ---
        let hard = p.window < 0.005;
        // tri runs 0..127; full window at win_k = 258, minimal (a few % ramps) at ~8000
        if self.m_win.0 != p.window.to_bits() {
            self.m_win = (p.window.to_bits(), (258.0 * (32.0f32).powf(1.0 - p.window)).min(65535.0) as u16);
        }
        let win_k = self.m_win.1;
        self.regs.win().write(|w| unsafe { w.value().bits(win_k) });

        // --- CORRUPT ---
        let c = p.corrupt;
        let on = c > 0.005;
        let ckey = p.corrupt.to_bits() ^ ((p.ctype as u32) << 28);
        let mut drop = false;
        if self.m_corr.0 != ckey {
            let (mut hold, mut crush, mut drive, mut filt, mut cutoff) = (0u8, 0xFFFFu16, 256u16, 0u8, 0u16);
            match p.ctype {
                Corrupt::Decimate if on => {
                    hold = (c * c * 30.0) as u8;
                    crush = 0xFFFFu16 << ((c * 12.0) as u16).min(14);
                }
                Corrupt::Destroy if on => {
                    drive = (256.0 * (1.0 + c * c * 31.0)) as u16;
                }
                Corrupt::Filter if (c - 0.5).abs() > 0.02 => {
                    let fc = if c < 0.5 {
                        filt = 1;
                        60.0 * (20000.0f32 / 60.0).powf(c / 0.48)
                    } else {
                        filt = 2;
                        20.0 * (8000.0f32 / 20.0).powf((c - 0.52) / 0.48)
                    };
                    let k = 2.0 * (core::f32::consts::PI * fc.min(20000.0) / (2.0 * FS)).sin();
                    cutoff = (k.min(0.99) * 32768.0) as u16;
                }
                _ => {}
            }
            self.m_corr = (ckey, hold, 0, crush, drive, filt, cutoff);
            self.regs.dec().write(|w| unsafe { w.hold().bits(hold).crush().bits(crush) });
            self.regs.drive().write(|w| unsafe { w.value().bits(drive) });
            self.regs.filter().write(|w| unsafe { w.cutoff().bits(cutoff).reso().bits(18000) });
        }
        let filt = self.m_corr.5;
        if p.ctype == Corrupt::Dropout && on {
            // fewer, longer dropouts on the left of the knob; many short ones on the right
            if self.drop_left > 0.0 {
                self.drop_left -= dt;
                drop = true;
            } else {
                self.drop_gap -= dt;
                if self.drop_gap <= 0.0 {
                    self.drop_left = 0.02 + 0.4 * (1.0 - c) * self.rng.f32();
                    let rate = 0.5 + 14.0 * c;
                    self.drop_gap = (0.5 + self.rng.f32()) / rate;
                }
            }
        }
        if p.ctype != Corrupt::Dropout || !on {
            self.drop_left = 0.0;
        }
        // --- mix (equal power); freeze with a fully dry mix plays fully wet ---
        let mix = if p.freeze && p.mix < 0.01 && !p.held.mix { 1.0 } else { p.mix };
        if self.m_mix.0 != mix.to_bits() {
            let a = mix * core::f32::consts::FRAC_PI_2;
            let q = |x: f32| (x.max(0.0).min(1.0) * 32767.0) as u16;
            self.m_mix = (mix.to_bits(), q(a.cos()), q(a.sin()));
            self.regs.dry().write(|w| unsafe { w.value().bits(self.m_mix.1) });
            self.regs.wet().write(|w| unsafe { w.value().bits(self.m_mix.2) });
        }

        // --- reverb: send from VERB, loop gain / room size / damping from DECAY ---
        let wet = self.m_mix.2;
        if self.m_verb != (p.verb.to_bits(), p.decay.to_bits(), wet) {
            self.m_verb = (p.verb.to_bits(), p.decay.to_bits(), wet);
            let send = verb_send(p.verb, wet);
            let decay = ((0.55 + 0.42 * p.decay) * 32767.0) as u16;
            let damp = ((0.85 - 0.45 * p.decay) * 32767.0) as u16;
            let sz = 0.45 + 0.55 * p.decay;
            let d = [1499.0f32, 2111.0, 2887.0, 3557.0].map(|x| (x * sz) as u16);
            self.regs.v_gain().write(|w| unsafe { w.send().bits(send).decay().bits(decay) });
            self.regs.v_damp().write(|w| unsafe { w.damp().bits(damp) });
            self.regs.v_d01().write(|w| unsafe { w.a().bits(d[0]).b().bits(d[1]) });
            self.regs.v_d23().write(|w| unsafe { w.a().bits(d[2]).b().bits(d[3]) });
        }

        // --- slice order: a table of slice starts the engine steps through at every repeat ---
        let (start0, len0, _, n) = self.slice_for(&self.next, p);
        let order = if p.held.scrub { Order::Straight } else { p.order };
        if order == Order::Straight || n < 2 {
            self.regs.ord_ctl().write(|w| unsafe { w.en().bit(false).len().bits(1).bank().bit(self.ord_bank) });
            self.ord_key = u32::MAX;
        } else {
            // the playing slice (from BREAK) is the pattern's offset; slice k starts (k - base) lengths later
            let t = self.period.max(MIN_SLICE);
            let room = (BUF_SIZE_SAMPLES as u32).saturating_sub(2 * t + 4096);
            let top = t + (self.next.past * t).min(room / t * t);      // start of slice 0 (+ past)
            let base = (top.saturating_sub(start0) / len0) % n;        // index of the playing slice
            let random = matches!(order, Order::Shuffle | Order::Random);
            let key = (order as u32) ^ (n << 4) ^ (len0 << 12) ^ top.rotate_left(7) ^ (base << 26);
            if key != self.ord_key || (random && ticks != self.ord_ticks) {
                self.ord_key = key;
                self.ord_ticks = ticks;
                let m = n.min(16) as usize;
                let mut idx = [0u32; 16];
                let steps = match order {
                    Order::Straight | Order::Reverse | Order::Skip | Order::Shuffle | Order::Random => {
                        for i in 0..m { idx[i] = i as u32 * n / m as u32; }
                        if order == Order::Straight { idx = [0; 16]; }
                        if order == Order::Reverse { idx[..m].reverse(); }
                        if order == Order::Skip { for i in 0..m { idx[i] = ((i * 2 + (i * 2) / m) % m) as u32 * n / m as u32; } }
                        if order == Order::Shuffle { for i in (1..m).rev() { let j = self.rng.usize(0..=i); idx.swap(i, j); } }
                        if order == Order::Random { for i in 0..m { if self.rng.bool() { idx[i] = self.rng.u32(0..n); } } }
                        m
                    }
                    Order::Pingpong => {
                        let up = m.min(9);
                        let mut k = 0;
                        for i in 0..up { idx[k] = i as u32 * n / up as u32; k += 1; }
                        for i in (1..up - 1).rev() { if k < 16 { idx[k] = i as u32 * n / up as u32; k += 1; } }
                        k
                    }
                };
                // always fill the bank the engine is not reading; it takes it at the next tick
                let bank = !self.eng_bank;
                for (i, &k) in idx[..steps].iter().enumerate() {
                    let st = top - ((k + base) % n) * len0;
                    let addr = (bank as u8) << 4 | i as u8;
                    self.regs.ord_wr().write(|w| unsafe { w.addr().bits(addr).data().bits(st) });
                }
                self.ord_bank = bank;
                self.regs.ord_ctl().write(|w| unsafe { w.en().bit(true).len().bits(steps as u8).bank().bit(bank) });
            }
        }

        let (sdiv, sync) = if ext && step.is_none() { (div.min(255) as u8, true) } else { (1u8, false) };
        self.regs.flags().write(|w| unsafe {
            w.freeze().bit(p.freeze)
             .apply_wrap().bit(p.scrub_cv)
             .hard_win().bit(hard)
             .filt_mode().bits(filt)
             .drop().bit(drop || p.mute)
             .sync_en().bit(sync)
             .sync_div().bits(sdiv)
             .gate_en().bit(p.gate)
        });
    }

    /// Start a new buffer right now (e.g. TIME changed a lot).
    pub fn restart(&mut self) {
        self.regs.tick().write(|w| w.now().bit(true));
    }

    pub fn view(&self, p: &Params) -> View {
        let r = &self.regs;
        let (_, _, _, n) = self.slice_for(&self.cur, p);
        View {
            period: self.period,
            n,
            start: r.s_start().read().bits(),
            len: r.s_len().read().bits(),
            alen: r.s_alen().read().bits(),
            pos: r.s_pos().read().bits(),
            age: r.s_age().read().bits(),
            since: r.s_since().read().bits(),
            speed: r.s_speed().read().bits() as i32 as f32 / ONE,
            ticks: r.s_counts().read().ticks().bits(),
            wraps: r.s_counts().read().wraps().bits(),
            bend_act: self.cur.bend_act,
            break_act: self.cur.break_act,
            dropping: self.drop_left > 0.0,
            ext_ok: self.edge_age_s < 4.0 * (r.s_interval().read().bits().max(1) as f32 / FS).max(0.05),
            gate_closed: p.mute || (p.gate && r.s_gate().read().bits() & 1 == 0),
        }
    }
}
