//! Nuffi Bender graphics for the round screen.
//!
//! Layout (720x720, everything centred):
//!   - r = 46 %: the radial menu labels (radial.rs)
//!   - r = 41 %: the BUFFER RING. One turn = the captured buffer (TIME), starting at
//!     12 o'clock (oldest) and running clockwise to the newest audio. Needles = level of the
//!     audio there. Slice boundaries are short ticks, the playing slice is lit, its BREAK
//!     silence is a red arc, the playhead is the bright needle with a tail for its speed.
//!   - r = 22 %: the CASSETTE HUB, a toothed ring with six inward teeth that turns with the playback speed.
//!   - centre: mode, time / repeats, speed, what MACRO just decided.
//!
//! Drawing limits (measured with Nuffi Grain on a Tiliqua R5 + round screen): only 1-px lines
//! and text are accelerated, ~100 k pixels/s in total, no FPU, 16 KB RAM for .bss + stack.
//! So: 1-px lines only, integer trig, black plates only when text changes.

use core::fmt::Write;
use core::sync::atomic::{AtomicI32, AtomicU32, Ordering};
use micromath::F32Ext;

use tiliqua_hal::dma_framebuffer::DMAFramebuffer;
use tiliqua_hal::embedded_graphics::prelude::*;
use tiliqua_hal::embedded_graphics::mono_font::{ascii::{FONT_6X10, FONT_7X13, FONT_9X15, FONT_9X15_BOLD, FONT_10X20}, MonoTextStyle};
use tiliqua_hal::embedded_graphics::primitives::{Line, PrimitiveStyle};
use tiliqua_hal::embedded_graphics::text::{Alignment, Text};
use tiliqua_lib::color::HI8;

use crate::bender::{View, Params};
use crate::options::*;
use crate::list;
use crate::spool;

// Hue roles (palette RAM index); UI = 15
pub const H_WAVE: u8 = 1;
pub const H_SLICE: u8 = 2;
pub const H_HEAD: u8 = 3;
pub const H_SIL: u8 = 4;
pub const H_ACC: u8 = 5;
pub const UI: u8 = 15;

pub const NEEDLES: usize = 96;
/// points of the cut wave (signed level of the buffer around the ring)
pub const WAVE_N: usize = 192;

#[derive(PartialEq, Eq)]
pub enum Band { CutWave, Mosaic }
/// what the outer ring shows (Seb, v0.4.2: the cut wave)
pub const BAND: Band = Band::CutWave;

fn c(h: u8, i: i32) -> HI8 {
    HI8::new(h, i.clamp(0, 15) as u8)
}

/// Base colours per palette: wave, slice, head, silence, accent, then the 4 CORRUPT colours
/// (decimate, dropout, destroy, filter), UI grey.
fn scheme(p: Palette) -> ([[u8; 3]; 9], [u8; 3]) {
    match p {
        // Coral (as in Nuffi Grain): teal buffer, coral slice and accent, white playhead
        Palette::Coral => ([
            [40, 200, 190], [255, 150, 120], [230, 245, 240], [255, 70, 80], [255, 150, 120],
            [70, 160, 255], [80, 230, 150], [255, 200, 70], [200, 120, 255]], [168, 186, 184]),
        Palette::Nuffi => ([
            [120, 110, 255], [255, 120, 220], [250, 245, 255], [255, 50, 60], [255, 120, 220],
            [70, 150, 255], [60, 230, 120], [255, 190, 40], [190, 90, 255]], [170, 165, 200]),
        Palette::Cobalt => ([
            [60, 120, 255], [255, 170, 60], [240, 245, 255], [255, 60, 40], [255, 170, 60],
            [90, 170, 255], [80, 230, 160], [255, 200, 80], [200, 120, 255]], [165, 175, 200]),
        Palette::Ember => ([
            [235, 70, 30], [255, 200, 70], [255, 245, 230], [120, 20, 255], [255, 200, 70],
            [80, 170, 255], [80, 230, 120], [255, 220, 60], [220, 100, 255]], [200, 175, 160]),
        Palette::Phosphor => ([
            [50, 220, 90], [200, 255, 120], [230, 255, 230], [255, 70, 40], [200, 255, 120],
            [60, 200, 255], [120, 255, 140], [255, 210, 60], [180, 120, 255]], [140, 190, 150]),
    }
}

pub fn write_palette(fb: &mut impl DMAFramebuffer, p: Palette) {
    let (cols, ui) = scheme(p);
    for h in 0..16u8 {
        let base = match h {
            1..=5 => cols[h as usize - 1],
            8..=11 => cols[h as usize - 3],
            15 => ui,
            _ => [120, 120, 120],
        };
        for i in 0..16u8 {
            let lvl = if i == 0 { 0.0 } else { 0.10 + 0.90 * (i as f32 / 15.0).powf(1.2) };
            let bloom = ((i as f32 - 12.0) / 3.0).max(0.0) * 0.45;
            let ch = |v: u8| ((v as f32 + (255.0 - v as f32) * bloom) * lvl).min(255.0) as u8;
            fb.set_palette_rgb(i, h, ch(base[0]), ch(base[1]), ch(base[2]));
        }
    }
}

static SCREEN: AtomicU32 = AtomicU32::new((720 << 16) | 720);

fn screen() -> (i32, i32) {
    let s = SCREEN.load(Ordering::Relaxed);
    ((s >> 16) as i32, (s & 0xffff) as i32)
}

pub fn set_screen(w: u32, h: u32) {
    SCREEN.store((w << 16) | (h & 0xffff), Ordering::Relaxed);
}

/// 1-px line, both endpoints clamped onto the screen.
pub fn ln<D: DrawTarget<Color = HI8>>(d: &mut D, a: Point, b: Point, col: HI8) {
    let (w, h) = screen();
    let cl = |p: Point| Point::new(p.x.clamp(0, w - 1), p.y.clamp(0, h - 1));
    Line::new(cl(a), cl(b)).into_styled(PrimitiveStyle::with_stroke(col, 1)).draw(d).ok();
}

fn hline<D: DrawTarget<Color = HI8>>(d: &mut D, x0: i32, x1: i32, y: i32, col: HI8) {
    let (w, h) = screen();
    if y < 0 || y >= h || x1 < 0 || x0 >= w {
        return;
    }
    ln(d, Point::new(x0.max(0), y), Point::new(x1.min(w - 1), y), col);
}

/// Filled rectangle as horizontal spans (expensive: use only when text changes).
pub fn plate<D: DrawTarget<Color = HI8>>(d: &mut D, x: i32, y: i32, w: i32, h: i32, col: HI8) {
    for yy in y..y + h {
        hline(d, x, x + w - 1, yy, col);
    }
}

fn sinq(i: i32) -> i32 { crate::trig::SIN[(i & 1023) as usize] as i32 }
fn cosq(i: i32) -> i32 { sinq(i + 256) }

/// Point at angle index `a` (1024 per turn, 0 = 3 o'clock, clockwise) and radius `r`.
pub fn pol(c: Point, r: i32, a: i32) -> Point {
    Point::new(c.x + ((cosq(a) * r) >> 15), c.y + ((sinq(a) * r) >> 15))
}

/// Arc between angle indices as a polyline (~24 px per segment).
pub fn arc_idx<D: DrawTarget<Color = HI8>>(d: &mut D, c: Point, r: i32, a0: i32, a1: i32, col: HI8) {
    let segs = (((a1 - a0).abs() * r) / 3900).clamp(1, 64);
    let mut prev = pol(c, r, a0);
    for k in 1..=segs {
        let p = pol(c, r, a0 + (a1 - a0) * k / segs);
        ln(d, prev, p, col);
        prev = p;
    }
}

/// Cut wave: the buffer as one waveform around the ring that breaks apart at every slice
/// boundary. Pieces sit alternately a little out / in and are turned slightly; the playing piece
/// is bright in the slice colour, the others dim, BREAK silence inside the playing piece red.
/// ~192 short segments per frame (about 2.5 k pixels).
fn draw_cut_wave<D: DrawTarget<Color = HI8>>(d: &mut D, ctr: Point, m: i32, r1: i32, v: &View, g: &SliceGeo, wave: &[i16; WAVE_N]) {
    let n = (v.n.max(1) as usize).min(48);
    let base = r1 + 20;
    let amp = m * 28 / 1000;
    let gap = if n > 1 { 2 } else { 0 };
    let in_slice = |f: f32| {
        let x = (f - g.f0).rem_euclid(1.0);
        (x < g.flen, x >= g.faud && x < g.flen)
    };
    for k in 0..n {
        let i0 = k * WAVE_N / n;
        let i1 = ((k + 1) * WAVE_N / n).min(WAVE_N - 1);
        let (playing, _) = in_slice((k as f32 + 0.5) / n as f32);
        let playing = playing || n == 1;
        let dr = if n > 1 { if k % 2 == 1 { -5 } else { 5 } } else { 0 };
        let da = if n > 1 { ((k * 37) % 7) as i32 - 3 } else { 0 };
        let a_lo = -256 + (k * 1024 / n) as i32 + gap;
        let a_hi = -256 + ((k + 1) * 1024 / n) as i32 - gap;
        let mut prev: Option<Point> = None;
        for i in i0..=i1 {
            let a = (-256 + (i * 1024 / WAVE_N) as i32).clamp(a_lo, a_hi) + da;
            let r = base + dr + (wave[i] as i32 * amp >> 15);
            let pt = pol(ctr, r, a);
            if let Some(pp) = prev {
                let sil = playing && in_slice(i as f32 / WAVE_N as f32).1;
                let col = if sil { c(H_SIL, 13) } else if playing { c(if g.past { H_ACC } else { H_SLICE }, 14) } else { c(H_WAVE, 6) };
                ln(d, pp, pt, col);
            }
            prev = Some(pt);
        }
        // the cut edge: a short radial tick where the piece ends
        if n > 1 {
            let ae = a_hi + da;
            ln(d, pol(ctr, base + dr - amp, ae), pol(ctr, base + dr + amp, ae),
               c(if playing { H_SLICE } else { H_WAVE }, if playing { 10 } else { 4 }));
        }
    }
}

/// Small integer hash for the mosaic's crumble pattern.
fn hash3(a: u32, b: u32, t: u32) -> u32 {
    let mut h = a.wrapping_add(1).wrapping_mul(73856093) ^ b.wrapping_add(7).wrapping_mul(19349663) ^ t.wrapping_add(13).wrapping_mul(83492791);
    h ^= h >> 13;
    h = h.wrapping_mul(0x5bd1e995);
    h ^ (h >> 15)
}

/// Buffer fraction (0 = oldest at 12 o'clock .. 1) -> angle index.
fn ang(f: f32) -> i32 {
    -256 + (f * 1024.0) as i32
}

/// Slice geometry on the ring, as buffer fractions.
pub struct SliceGeo {
    pub f0: f32,
    pub flen: f32,
    pub faud: f32,
    pub fhead: f32,
    pub past: bool,
}

pub fn slice_geo(v: &View) -> SliceGeo {
    let t = v.period.max(1) as i64;
    let start = v.start as i64;
    // slice start = `start` samples before the tick; the ring starts `t` before the tick
    let off = (t - start).rem_euclid(t);
    let f0 = off as f32 / t as f32;
    let flen = (v.len as f32 / t as f32).min(1.0);
    let faud = (v.alen as f32 / t as f32).min(flen);
    let fhead = f0 + (v.pos as f32 / t as f32);
    SliceGeo { f0, flen, faud, fhead, past: start > t }
}

pub fn draw_bender<D: DrawTarget<Color = HI8>>(
    d: &mut D, v: &View, p: &Params, needles: &[u8; NEEDLES], wave: &[i16; WAVE_N], spin: i32,
    w: u32, h: u32,
) {
    let m = w.min(h) as i32;
    let ctr = Point::new(w as i32 / 2, h as i32 / 2);
    let r1 = m * 41 / 100; // outer ring; wave and playhead reach r1 + 52, the screen ends at m / 2
    let r2 = m * 22 / 100;
    let g = slice_geo(v);
    let in_slice = |f: f32| {
        let x = (f - g.f0).rem_euclid(1.0);
        (x < g.flen, x >= g.faud && x < g.flen)
    };


    if BAND == Band::CutWave {
        draw_cut_wave(d, ctr, m, r1, v, &g, wave);
    } else {
    // --- glitch mosaic: the buffer as 48 segments x 3 layers of blocks ---
    // A block = two 1-px arcs (empty blocks inside the playing slice: one dim arc). Lit layers =
    // level of that stretch of buffer. Playing slice pink, others dim violet, BREAK silence red.
    // CORRUPT makes the blocks crumble, per type (pattern re-rolled with every new buffer):
    // decimate groups segments, dropout drops blocks, destroy pushes up/out, filter fades the top.
    const SEG: i32 = 48;
    const LAY: i32 = 3;
    let max_px = (m * 52 / 1000).max(1);
    let cq = if p.corrupt > 0.005 { (p.corrupt * 256.0) as u32 } else { 0 }; // 0..256
    let grp = if p.ctype == Corrupt::Decimate && cq > 0 { 1 + (cq * 4 / 257) as i32 } else { 1 };
    let t = v.ticks as u32;
    let seg_w = 1024 / SEG;
    let mut k = 0;
    while k < SEG {
        let lv = needles[(2 * k) as usize].max(needles[(2 * k + 1) as usize]) as i32;
        let mut lit = ((lv * LAY * 20 / max_px) + 18) / 20;
        if lit > LAY { lit = LAY; }
        if p.ctype == Corrupt::Destroy && cq > 0 && lit > 0 { lit = (lit + ((cq * 2 + 128) >> 8) as i32).min(LAY); }
        let f = (k as f32 + 0.5 * grp as f32) / SEG as f32;
        let (inside, silent) = in_slice(f);
        let hue = if silent { H_SIL } else if inside { if g.past { H_ACC } else { H_SLICE } } else { H_WAVE };
        for j in 0..LAY {
            let on = j < lit;
            if !on && !inside { continue; }
            let r = hash3(k as u32, j as u32, t) & 0xff;
            if cq > 0 && p.ctype == Corrupt::Dropout && r * 256 < cq * 154 { continue; }
            let mut da = 0;
            let mut dr = 0;
            if cq > 0 && r * 512 > (512 - cq) * 256 {
                da = ((hash3(j as u32, k as u32, t) & 0xff) as i32 - 128) * cq as i32 * 10 / (256 * 256);
            }
            if p.ctype == Corrupt::Destroy && cq > 0 { dr = ((hash3(k as u32, t, j as u32) & 0xff) * cq * 6 / (256 * 256)) as i32; }
            let mut int = if on { if inside { 14 - j } else { 6 - j } } else { 3 };
            if p.ctype == Corrupt::Filter && cq > 0 && j == LAY - 1 { int = (int - (cq as i32 * 9 / 256)).max(1); }
            let rb = r1 + 6 + j * 12 + dr;
            let a0 = -256 + k * seg_w + 1 + da;
            let a1 = -256 + (k + grp).min(SEG) * seg_w - 1 + da;
            let col = c(hue, int);
            arc_idx(d, ctr, rb, a0, a1, col);
            if on { arc_idx(d, ctr, rb + 3, a0, a1, col); }
        }
        k += grp;
    }

    }

    // --- slices as pie pieces between the scope ring and the buffer ring ---
    // every slice: a dim spoke at its start (up to 32 slices; more = only the lit piece).
    // the playing slice: both spokes and its outer + inner arc bright, BREAK silence red.
    let rin = r2 + m * 6 / 100;
    let rout = r1 - 3;
    // (no spokes for the other slices: Seb, v0.5.1 - only the playing piece is outlined)
    if g.flen < 0.999 {
        let lit = c(if g.past { H_ACC } else { H_SLICE }, 15);
        let (a0, aa, a1) = (ang(g.f0), ang(g.f0 + g.faud), ang(g.f0 + g.flen));
        ln(d, pol(ctr, rin, a0), pol(ctr, rout, a0), lit);
        ln(d, pol(ctr, rin, a1), pol(ctr, rout, a1), lit);
        arc_idx(d, ctr, rout, a0, aa, lit);
        arc_idx(d, ctr, rin, a0, aa, c(if g.past { H_ACC } else { H_SLICE }, 10));
        if g.faud < g.flen {
            arc_idx(d, ctr, rout, aa, a1, c(H_SIL, 13));
            arc_idx(d, ctr, rin, aa, a1, c(H_SIL, 9));
        }
    } else if g.faud < 0.999 {
        arc_idx(d, ctr, rout, ang(g.faud), ang(1.0), c(H_SIL, 13));
    }

    // --- playhead with a speed tail ---
    let ah = ang(g.fhead);
    let audible = !in_slice(g.fhead).1;
    ln(d, pol(ctr, r1 - 18, ah), pol(ctr, r1 + 48, ah), c(H_HEAD, if audible { 15 } else { 6 }));
    let sp = v.speed;
    if sp.abs() > 0.01 {
        let tail = ((sp.abs().min(8.0) * 18.0) as i32).clamp(4, 140);
        let dir = if sp > 0.0 { -1 } else { 1 };
        for (k, int) in [(0, 13), (1, 9), (2, 5)] {
            let a0 = ah + dir * tail * k / 3;
            let a1 = ah + dir * tail * (k + 1) / 3;
            arc_idx(d, ctr, r1 + 46, a0, a1, c(H_HEAD, int));
        }
    }
    // tick flash at 12 o'clock: a new buffer was just taken
    let since_ms = v.since / 48;
    if since_ms < 160 {
        let i = 15 - (since_ms / 12) as i32;
        ln(d, pol(ctr, r1 - 24, -256), pol(ctr, r1 + 52, -256), c(H_ACC, i));
    }

    // --- cassette hub: a toothed ring (one closed outline, in at every tooth), turning with
    // the tape. The outline of the last frame is painted black first, so the shape stays crisp.
    // (load + store: this core has no atomic swap; only the main loop draws)
    let last = LAST_SPIN.load(Ordering::Relaxed);
    LAST_SPIN.store(spin, Ordering::Relaxed);
    if last != spin {
        draw_hub(d, ctr, r2, last, HI8::new(0, 0));
    }
    draw_hub(d, ctr, r2, spin, c(UI, 14));
}

static LAST_SPIN: AtomicI32 = AtomicI32::new(0);

/// Depth of the hub's teeth (px).
const TOOTH_DEPTH: i32 = 20;

/// The hub outline: across each tooth on the inner radius, between the teeth on the rim.
fn draw_hub<D: DrawTarget<Color = HI8>>(d: &mut D, ctr: Point, rim: i32, spin: i32, col: HI8) {
    let tip = rim - TOOTH_DEPTH;
    for k in 0..spool::TEETH {
        let (a0, a1) = spool::tooth(k, spin);
        let (next, _) = spool::tooth(k + 1, spin);
        arc_idx(d, ctr, tip, a0, a1, col);
        ln(d, pol(ctr, tip, a1), pol(ctr, rim, a1), col);
        arc_idx(d, ctr, rim, a1, next, col);
        ln(d, pol(ctr, rim, next), pol(ctr, tip, next), col);
    }
}

/// Text in the centre: the mode, a list of the main parameters, and what MACRO just rolled.
pub const CENTRE_ROWS: usize = 12;
pub const ROW_LABELS: [&str; CENTRE_ROWS] = ["", "time", "mix", "slices", "speed", "chaos", "scrub", "damage", "order", "verb", "decay", ""];

/// Setup page: rows 1..8 under the title.
pub const SETUP_LABELS: [&str; CENTRE_ROWS] = ["", "type", "window", "freeze", "in1", "in2", "in3", "save", "", "", "", ""];

#[derive(Clone, Default, PartialEq)]
pub struct Centre {
    /// 0 = play page, 1 = setup page
    pub page: usize,
    pub rows: [heapless::String<20>; CENTRE_ROWS],
    /// per row: 0 = plain, 1 = selected, 2 = grabbed
    pub hl: [u8; CENTRE_ROWS],
}

impl Centre {
    /// Setup page: damage type, window, freeze, CV targets, save. `saved` is the
    /// result of a save that just happened.
    pub fn build_setup(o: &Opts, p: &Params, saved: Option<bool>, sel: usize, edit: bool) -> Self {
        let mut s = Centre { page: 1, ..Default::default() };
        s.hl[list::row(sel).min(CENTRE_ROWS - 2)] = if edit { 2 } else { 1 };
        let r = &mut s.rows;
        r[0].push_str("SETUP").ok();
        r[1].push_str(o.bender.ctype.value.into()).ok();
        write!(r[2], "{}%", o.extra.window.value).ok();
        r[3].push_str(if p.freeze { "on" } else { "off" }).ok();
        r[4].push_str(o.extra.in1.value.into()).ok();
        r[5].push_str(o.extra.cv2.value.into()).ok();
        r[6].push_str(o.extra.cv3.value.into()).ok();
        r[7].push_str(match saved { None => "press", Some(true) => "saved", Some(false) => "failed" }).ok();
        s
    }

    /// Row 0 is the preset (the title), rows 1..10 the parameters, row 11 what CHAOS rolled.
    pub fn build(v: &View, p: &Params, preset: &str, ext_label: Option<&str>, sel: usize, edit: bool) -> Self {
        let mut s = Centre::default();
        s.hl[list::row(sel).min(CENTRE_ROWS - 2)] = if edit { 2 } else { 1 };
        let r = &mut s.rows;
        for ch in preset.chars() { r[0].push(ch.to_ascii_uppercase()).ok(); }
        let t = v.period as f32 / 48.0;
        if let Some(l) = ext_label {
            write!(r[1], "{} clk", l).ok();
        } else if t >= 1000.0 {
            let ts = (t / 10.0).round() as u32;
            write!(r[1], "{}.{:02}s", ts / 100, ts % 100).ok();
        } else {
            write!(r[1], "{}ms", t.round() as u32).ok();
        }
        let pct = |x: f32| (x * 100.0).round() as u32;
        write!(r[2], "{}%", pct(p.mix)).ok();
        write!(r[3], "x{}", v.n).ok();
        let sp = (v.speed.abs() * 100.0).round() as u32;
        let arrow = if v.speed < 0.0 { "<" } else { ">" };
        write!(r[4], "{}{}.{:02}", arrow, sp / 100, sp % 100).ok();
        if p.chaos > 0.005 { write!(r[5], "{}%", pct(p.chaos)).ok(); } else { r[5].push_str("off").ok(); }
        // the hand-picked slice: a CHAOS split does not change the number
        let n = crate::bender::repeats_n(p.repeats).min(v.n).max(1);
        write!(r[6], "slice {}/{}", list::slice_index(p.brk, n, n, 0) + 1, n).ok();
        if p.corrupt > 0.005 {
            let short = match p.ctype { Corrupt::Decimate => "dec", Corrupt::Dropout => "drop", Corrupt::Destroy => "dest", Corrupt::Filter => "filt" };
            write!(r[7], "{}% {}", pct(p.corrupt), short).ok();
        } else {
            r[7].push_str("off").ok();
        }
        r[8].push_str(match p.order {
            Order::Straight => "straight", Order::Reverse => "reverse", Order::Pingpong => "pingpong",
            Order::Skip => "skip", Order::Shuffle => "shuffle", Order::Random => "random",
        }).ok();
        if p.verb > 0.005 { write!(r[9], "{}%", pct(p.verb)).ok(); } else { r[9].push_str("off").ok(); }
        write!(r[10], "{}%", pct(p.decay)).ok();
        let (a, b) = (v.bend_act.label(), v.break_act.label());
        if !a.is_empty() || !b.is_empty() {
            write!(r[11], "{}{}{}", a, if !a.is_empty() && !b.is_empty() { " + " } else { "" }, b).ok();
        }
        s
    }
}

const ROW_STEP: i32 = 13;

fn row_y(cy: i32, i: usize) -> i32 {
    cy - 74 + i as i32 * ROW_STEP
}

/// Menu went idle: wipe the whole centre list at once (the trail would keep it visible for
/// seconds otherwise).
pub fn clear_centre<D: DrawTarget<Color = HI8>>(d: &mut D, w: u32, h: u32) {
    plate(d, w as i32 / 2 - 92, h as i32 / 2 - 93, 184, 186, HI8::new(0, 0));
}

/// Draw the centre list. Black plates only behind rows whose text changed (`prev`), or all of
/// them when `full` (the menu text was there before).
pub fn draw_centre<D: DrawTarget<Color = HI8>>(d: &mut D, s: &Centre, prev: Option<&Centre>, full: bool, frozen: bool, w: u32, h: u32) {
    let cx = w as i32 / 2;
    let cy = h as i32 / 2;
    if full {
        plate(d, cx - 92, cy - 93, 184, 186, HI8::new(0, 0));
    } else if let Some(pv) = prev {
        for i in 0..CENTRE_ROWS {
            if pv.rows[i] != s.rows[i] || pv.hl[i] != s.hl[i] {
                let y = row_y(cy, i);
                plate(d, cx - 92, y - 10, 184, 13, HI8::new(0, 0));
            }
        }
    }
    let lab = MonoTextStyle::new(&FONT_7X13, c(UI, 9));
    let val = MonoTextStyle::new(&FONT_7X13, c(UI, 15));
    // title: the preset (selectable like a row: brighter + marker, bar while grabbed) or "SETUP"
    let labels = if s.page == 0 { &ROW_LABELS } else { &SETUP_LABELS };
    let tcol = if frozen { H_SIL } else if s.hl[0] != 0 { H_HEAD } else { H_ACC };
    Text::with_alignment(&s.rows[0], Point::new(cx, row_y(cy, 0)), MonoTextStyle::new(&FONT_9X15_BOLD, c(tcol, 15)), Alignment::Center)
        .draw(d).ok();
    let lab_sel = MonoTextStyle::new(&FONT_7X13, c(H_ACC, 15));
    if s.hl[0] != 0 {
        let half = 9 * s.rows[0].len() as i32 / 2;
        Text::with_alignment(">", Point::new(cx - half - 6, row_y(cy, 0)), lab_sel, Alignment::Right).draw(d).ok();
        if s.hl[0] == 2 { hline(d, cx - half, cx + half, row_y(cy, 0) + 4, c(H_ACC, 14)); }
    }
    for i in 1..CENTRE_ROWS - 1 {
        let y = row_y(cy, i);
        let (l, v) = match s.hl[i] { 0 => (lab, val), _ => (lab_sel, MonoTextStyle::new(&FONT_7X13, c(H_ACC, 15))) };
        Text::with_alignment(labels[i], Point::new(cx - 8, y), l, Alignment::Right).draw(d).ok();
        Text::with_alignment(&s.rows[i], Point::new(cx + 2, y), v, Alignment::Left).draw(d).ok();
        if s.hl[i] != 0 {
            // marker left of the label; grabbed: a bar under the value too
            Text::with_alignment(">", Point::new(cx - 58, y), lab_sel, Alignment::Right).draw(d).ok();
            if s.hl[i] == 2 {
                hline(d, cx + 2, cx + 2 + 7 * s.rows[i].len() as i32, y + 3, c(H_ACC, 14));
            }
        }
    }
    let last = CENTRE_ROWS - 1;
    if !s.rows[last].is_empty() {
        Text::with_alignment(&s.rows[last], Point::new(cx, row_y(cy, last) + 4), MonoTextStyle::new(&FONT_7X13, c(H_ACC, 14)), Alignment::Center)
            .draw(d).ok();
    }
}

static mut STATUS_KEY: u32 = u32::MAX;

/// Always-on status at the bottom of the circle.
pub fn draw_status<D: DrawTarget<Color = HI8>>(d: &mut D, frozen: bool, ext: Option<bool>, gate_closed: bool, tap: Option<u32>, w: u32, h: u32) {
    let m = w.min(h) as i32;
    let cx = w as i32 / 2;
    let y = h as i32 / 2 + m * 340 / 1000; // inside the slice band, clear of the outer ring
    let key = (frozen as u32) | (match ext { None => 0, Some(false) => 2, Some(true) => 4 }) | ((gate_closed as u32) << 3) | tap.map(|ms| ((ms / 10) << 4) | (1 << 31)).unwrap_or(0);
    unsafe {
        if STATUS_KEY != key {
            plate(d, cx - 70, y - 12, 140, 18, HI8::new(0, 0));
            STATUS_KEY = key;
        }
    }
    let mut s = heapless::String::<24>::new();
    if frozen { s.push_str("FROZEN").ok(); }
    if gate_closed { if !s.is_empty() { s.push_str("  ").ok(); } s.push_str("GATE").ok(); }
    // out3 held: live stopwatch for the new TIME
    if let Some(ms) = tap { if !s.is_empty() { s.push_str("  ").ok(); } write!(s, "TIME {}.{:02}s", ms / 1000, (ms % 1000) / 10).ok(); }
    match ext {
        Some(true) => { if !s.is_empty() { s.push_str("  ").ok(); } s.push_str("EXT CLK").ok(); }
        Some(false) => { if !s.is_empty() { s.push_str("  ").ok(); } s.push_str("NO CLOCK").ok(); }
        None => {}
    }
    if !s.is_empty() {
        Text::with_alignment(&s, Point::new(cx, y), MonoTextStyle::new(&FONT_6X10, c(if frozen || gate_closed { H_SIL } else { UI }, 14)),
                             Alignment::Center).draw(d).ok();
    }
}

static mut RING_KEY: (bool, usize) = (false, usize::MAX);

pub fn draw_radial_ring<D: DrawTarget<Color = HI8>>(d: &mut D, rm: &crate::radial::Radial, pct: Option<f32>, w: u32, h: u32) {
    let m = w.min(h) as i32;
    let ctr = Point::new(w as i32 / 2, h as i32 / 2);
    let rl = m * 46 / 100;
    let pos = |i: usize, sel: usize, n: i32| -> Point {
        pol(ctr, rl, 256 + ((i as i32 - sel as i32) * 1024) / n)
    };
    let key = (rm.more, rm.sel);
    unsafe {
        if RING_KEY != key {
            if RING_KEY.1 != usize::MAX {
                let old: &[crate::radial::Entry] = if RING_KEY.0 { &crate::radial::RING2 } else { &crate::radial::RING1 };
                let n = old.len() as i32;
                for i in 0..old.len() {
                    let p = pos(i, RING_KEY.1, n);
                    plate(d, p.x - 23, p.y - 12, 46, 26, HI8::new(0, 0));
                }
            }
            RING_KEY = key;
        }
    }
    let ents = rm.entries();
    let n = ents.len() as i32;
    let (dim, lit) = if rm.more { (c(UI, 12), c(UI, 15)) } else { (c(UI, 7), c(H_ACC, 15)) };
    for (i, e) in ents.iter().enumerate() {
        let p = pos(i, rm.sel, n);
        if i == rm.sel {
            Text::with_alignment(e.label(), Point::new(p.x, p.y + 7), MonoTextStyle::new(&FONT_10X20, lit), Alignment::Center).draw(d).ok();
        } else {
            Text::with_alignment(e.label(), Point::new(p.x, p.y + 5), MonoTextStyle::new(&FONT_9X15, dim), Alignment::Center).draw(d).ok();
        }
    }
    let mcol = if rm.more { c(UI, 15) } else { c(H_ACC, 15) };
    ln(d, pol(ctr, rl - 32, 256), pol(ctr, rl - 20, 256), mcol);
    if rm.edit {
        ln(d, pol(ctr, rl - 33, 263), pol(ctr, rl - 33, 249), mcol);
    }
    if let Some(p) = pct {
        let a1 = -256 + (p.max(0.0).min(1.0) * 1023.0) as i32;
        if a1 > -250 {
            let col = c(UI, if rm.edit { 15 } else { 11 });
            for k in -1..=1 {
                arc_idx(d, ctr, m * 43 / 100 + k, -256, a1, col);
            }
        }
    }
}

/// Menu went idle: wipe its labels, marker and value arc at once (the trail would keep
/// them visible for seconds otherwise).
pub fn clear_radial<D: DrawTarget<Color = HI8>>(d: &mut D, rm: &crate::radial::Radial, w: u32, h: u32) {
    let m = w.min(h) as i32;
    let ctr = Point::new(w as i32 / 2, h as i32 / 2);
    let rl = m * 46 / 100;
    let ents = rm.entries();
    let n = ents.len() as i32;
    let black = HI8::new(0, 0);
    for i in 0..ents.len() {
        let p = pol(ctr, rl, 256 + ((i as i32 - rm.sel as i32) * 1024) / n);
        plate(d, p.x - 26, p.y - 13, 52, 28, black);
    }
    for k in -2..=2 {
        arc_idx(d, ctr, m * 43 / 100 + k, -256, 768, black);
    }
    plate(d, ctr.x - 9, ctr.y + rl - 34, 18, 16, black);
    unsafe { RING_KEY = (false, usize::MAX); }
}

pub fn draw_radial_centre<D: DrawTarget<Color = HI8>>(d: &mut D, title: &str, value: &str, sub: &str, editing: bool, fresh: bool, w: u32, h: u32) {
    let cx = w as i32 / 2;
    let cy = h as i32 / 2;
    if fresh {
        plate(d, cx - 92, cy - 93, 184, 186, HI8::new(0, 0));
    }
    Text::with_alignment(title, Point::new(cx, cy - 14), MonoTextStyle::new(&FONT_9X15, c(UI, 11)), Alignment::Center).draw(d).ok();
    let col = if editing { c(H_ACC, 15) } else { c(UI, 15) };
    Text::with_alignment(value, Point::new(cx, cy + 12), MonoTextStyle::new(&FONT_10X20, col), Alignment::Center).draw(d).ok();
    if editing {
        let half = 5 * value.len() as i32;
        hline(d, cx - half, cx + half, cy + 19, c(H_ACC, 13));
    }
    if !sub.is_empty() {
        Text::with_alignment(sub, Point::new(cx, cy + 38), MonoTextStyle::new(&FONT_7X13, c(UI, 10)), Alignment::Center).draw(d).ok();
    }
}

/// Read-only views of the delay lines in PSRAM.
pub struct DLine {
    pub base: *const i16,
    pub size: usize,
    wr: fn() -> usize,
}

impl DLine {
    pub fn new(base: u32, size: u32, wr: fn() -> usize) -> Self {
        Self { base: base as *const i16, size: size as usize, wr }
    }

    pub fn wr(&self) -> usize { (self.wr)() }

    /// Drop the CPU's cached copy of samples [idx, idx + n): the gateware writes PSRAM behind the
    /// data cache's back (cbo.inval, Zicbom, 32-byte steps so no line is skipped).
    pub fn inval(&self, idx: usize, n: usize) {
        let mut k = 0;
        while k < n + 16 {
            let p = unsafe { self.base.add((idx + k) % self.size) } as usize;
            unsafe { core::arch::asm!(".insn i 0x0F, 2, x0, 0({0})", in(reg) p) };
            k += 16;
        }
    }

    #[inline]
    pub fn at(&self, idx: usize) -> i16 {
        unsafe { self.base.add(idx % self.size).read_volatile() }
    }

    /// Needle lengths (px, 0..max_px) for the buffer that starts `back` samples behind the
    /// write pointer and is `len` long. Mean |x| over 32 contiguous samples per needle.
    pub fn needles(&self, back: usize, len: usize, out: &mut [f32; NEEDLES]) {
        let wr = self.wr();
        let size = self.size;
        let step = (len / NEEDLES).max(1);
        let begin = (wr + size - (back % size)) % size;
        for (i, o) in out.iter_mut().enumerate() {
            let s0 = (begin + i * step + step / 2) % size & !31;
            let mut sum = 0u32;
            let n = step.min(32);
            self.inval(s0, n);
            for j in 0..n {
                sum += (self.at(s0 + j) as i32).unsigned_abs();
            }
            *o = sum as f32 / n as f32 / 32768.0;
        }
    }

    /// Signed level of the buffer that starts `back` samples behind the write pointer, `len` long:
    /// per point the sample with the largest |x| out of 16 spread over that stretch.
    pub fn wave(&self, back: usize, len: usize, out: &mut [i16; WAVE_N]) {
        let wr = self.wr();
        let size = self.size;
        let step = (len / WAVE_N).max(1);
        let sub = (step / 16).max(1);
        let begin = (wr + size - (back % size)) % size;
        for (i, o) in out.iter_mut().enumerate() {
            let s0 = (begin + i * step) % size;
            let mut best = 0i16;
            for j in 0..16.min(step) {
                let idx = (s0 + j * sub) % size;
                if j % 8 == 0 { self.inval(idx, 8 * sub); }
                let x = self.at(idx);
                if (x as i32).abs() > (best as i32).abs() { best = x; }
            }
            *o = best;
        }
    }
}
