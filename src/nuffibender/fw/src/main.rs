#![no_std]
#![no_main]

use critical_section::Mutex;
use log::{info, error};
use riscv_rt::entry;
use irq::handler;
use core::cell::RefCell;

use core::sync::atomic::{AtomicU32, Ordering};

use micromath::F32Ext;

use tiliqua_fw::*;
use tiliqua_lib::*;
use pac::constants::*;
use tiliqua_lib::calibration::*;

use tiliqua_hal::embedded_graphics::prelude::*;
use tiliqua_lib::color::HI8;

use options::*;
use radial::ListSel;
use bender::{Bender, Params};
use visual::{DLine, NEEDLES, WAVE_N};
use hal::pca9635::Pca9635Driver;
use hal::i2c::{I2cBus, I2cDevice};
use static_cell::StaticCell;
use embassy_sync::blocking_mutex::{Mutex as FlashMutex, raw::NoopRawMutex};
use opts::persistence::*;
use tiliqua_hal::persist::Persist;
use tiliqua_hal::pmod::EurorackPmod;

pub const TICK_PERIOD_MS: u32 = 5;

/// Raw ADC counts per volt (ASQ: +/-1.0 == +/-8.192V, 16 bit).
const COUNTS_PER_V: f32 = 4000.0;
const TOUCH_THRESHOLD: u8 = 150;
/// in3: CV (patched) or touch freeze while held (unpatched)
const IN3_JACK: usize = 3;
/// in1: latched gate or clock input (setup row `in1`)
const IN1_JACK: usize = 1;
const CV_JACK: usize = 2;

static I2C0_BUS: StaticCell<I2cBus<I2c0>> = StaticCell::new();
type Ui = ui::UI<Encoder0, EurorackPmod0, I2cDevice<'static, I2c0>, Opts>;

static NOW_MS: AtomicU32 = AtomicU32::new(0);

struct App {
    ui: Ui,
    bender: Bender,
    params: Params,
    cv_v: f32,
    cv_patched: bool,
    /// latched gates of in2 / in3 (CV target `gate`)
    cv_gates: [list::CvGate; 2],
    in0_min: i32,
    in0_max: i32,
    /// out3 stopwatch (as in Nuffi Grain): touch starts it, letting go sets TIME
    sw_run: bool,
    sw_t0: u32,
    sw_ms: u32,
}

/// Menu values + CV (in2, one target) + touch -> effective parameters.
fn params_from(opts: &Opts, cv: [i32; 4], jack: u8, touch: &[u8]) -> (Params, f32, bool) {
    let patched = |n: usize| jack & (1 << n) != 0;
    let k = |v: u8| v as f32 * 0.01;
    let mut time = opts.bender.time.value as f32 / 200.0;
    let mut repeats = k(opts.bender.repeats.value);
    let mut mix = k(opts.bender.mix.value);
    let mut speed = k(opts.bender.speed.value);
    let mut chaos = k(opts.bender.chaos.value);
    let mut brk = k(opts.bender.brk.value);
    let mut corrupt = k(opts.bender.corrupt.value);
    let mut verb = k(opts.bender.verb.value);
    let mut decay = k(opts.bender.decay.value);
    let cv_on = patched(CV_JACK);
    let v = if cv_on { cv[CV_JACK] as f32 / COUNTS_PER_V } else { 0.0 };
    // in2 and in3 each drive one target (in3 only while patched; unpatched it is touch freeze).
    // +5 V = the full knob range, added to the menu value; MICRO bend: 1 V/oct
    for (jn, target) in [(CV_JACK, opts.extra.cv2.value), (IN3_JACK, opts.extra.cv3.value)] {
        if !patched(jn) { continue; }
        let v = cv[jn] as f32 / COUNTS_PER_V;
        match target {
            CvTarget::Off => {}
            CvTarget::Time => time += v * 0.2,
            CvTarget::Slices => repeats += v * 0.2,
            CvTarget::Mix => mix += v * 0.2,
            CvTarget::Speed => speed += v * 0.2,
            CvTarget::Chaos => chaos += v * 0.2,
            CvTarget::Scrub => brk = list::scrub_from_cv(v), // absolute: joystick centre = middle
            CvTarget::Damage => corrupt += v * 0.2,
            CvTarget::Verb => verb += v * 0.2,
            CvTarget::Decay => decay += v * 0.2,
            CvTarget::Gate => {} // latched in the tick handler
        }
    }
    let held_by = |t: CvTarget| (patched(CV_JACK) && opts.extra.cv2.value == t)
        || (patched(IN3_JACK) && opts.extra.cv3.value == t);
    let held = list::Held {
        speed: held_by(CvTarget::Speed),
        slices: held_by(CvTarget::Slices),
        scrub: held_by(CvTarget::Scrub),
        mix: held_by(CvTarget::Mix),
    };
    let cl = |x: f32| x.max(0.0).min(1.0);
    let in1 = list::in1_use(opts.extra.in1.value != In1Mode::Gate, patched(IN1_JACK));
    let touch_frz = !patched(IN3_JACK) && touch[IN3_JACK] >= TOUCH_THRESHOLD;
    (Params {
        time: cl(time),
        repeats: cl(repeats),
        mix: cl(mix),
        speed: cl(speed),
        chaos: cl(chaos),
        brk: cl(brk),
        corrupt: cl(corrupt),
        ctype: opts.bender.ctype.value,
        freeze: opts.bender.freeze.value || touch_frz,
        // a patched in1 in clock mode; unpatched TIME is free (seconds, out3 stopwatch)
        clock: if in1.clock { ClockSrc::External } else { ClockSrc::Internal },
        window: k(opts.extra.window.value),
        grid: opts.extra.in1.value == In1Mode::Grid,
        order: opts.bender.order.value,
        // latched gate: only while a cable is in in1 (unpatched = sound always on)
        gate: in1.gate,
        mute: false, // set in the tick handler
        scrub_cv: held.scrub,
        held,
        verb: cl(verb),
        decay: cl(decay),
    }, v, cv_on)
}

fn tick_handler(app: &Mutex<RefCell<App>>) {
    critical_section::with(|cs| {
        let mut app = app.borrow_ref_mut(cs);
        let now = NOW_MS.load(Ordering::Relaxed).wrapping_add(TICK_PERIOD_MS);
        NOW_MS.store(now, Ordering::Relaxed);
        app.ui.update();
        let cv = app.ui.pmod.sample_i();
        app.in0_min = app.in0_min.min(cv[0]);
        app.in0_max = app.in0_max.max(cv[0]);
        let jack = app.ui.pmod.registers.jack().read().bits();
        let touch = app.ui.pmod.touch();
        app.ui.touch_led_mask((1 << IN3_JACK) | (1 << 7));
        // out3 stopwatch: touching (no cable) starts it at 0, letting go stops it; a hold of
        // 0.2 s or more becomes the new TIME (nearest step)
        let tap = jack & (1 << 7) == 0 && touch[7] >= TOUCH_THRESHOLD;
        if tap && !app.sw_run {
            app.sw_run = true;
            app.sw_t0 = now;
        }
        if app.sw_run {
            let el = now.wrapping_sub(app.sw_t0);
            app.sw_ms = el.min(16000);
            if !tap || el >= 16000 {
                app.sw_run = false;
                if el >= 200 {
                    app.ui.opts.bender.time.value = list::time_index_from_ms(el.min(16000));
                }
            }
        }
        let (mut params, cv_v, cv_on) = params_from(&app.ui.opts, cv, jack, &touch);
        let targets = [(CV_JACK, app.ui.opts.extra.cv2.value), (IN3_JACK, app.ui.opts.extra.cv3.value)];
        for (i, (jn, target)) in targets.into_iter().enumerate() {
            let used = target == CvTarget::Gate && jack & (1 << jn) != 0;
            params.mute |= app.cv_gates[i].muted(used, cv[jn] as f32 / COUNTS_PER_V);
        }
        app.params = params;
        app.cv_v = cv_v;
        app.cv_patched = cv_on;
        app.bender.tick(&params, TICK_PERIOD_MS as f32 * 0.001);
    });
}

#[entry]
fn main() -> ! {
    let peripherals = pac::Peripherals::take().expect("unable to take peripherals");
    let serial = Serial0::new(peripherals.UART0);
    let mut persist = Persist0::new(peripherals.PERSIST_PERIPH);
    let spiflash = SPIFlash0::new(peripherals.SPIFLASH_CTRL, SPIFLASH_BASE, SPIFLASH_SZ_BYTES);

    tiliqua_fw::handlers::logger_init(serial);
    info!("Hello from Tiliqua NUFFI BENDER v1.2.0!");

    let bootinfo = unsafe { bootinfo::BootInfo::from_addr(BOOTINFO_BASE) }.expect("invalid bootinfo");
    let modeline = bootinfo.modeline.maybe_override_fixed(FIXED_MODELINE, CLOCK_DVI_HZ);
    let mut display = hal::new_framebuffer!(peripherals, modeline.clone());

    let mut i2c1 = I2c1::new(peripherals.I2C1);
    let mut pmod = EurorackPmod0::new(peripherals.PMOD0_PERIPH);
    CalibrationConstants::load_or_default(&mut i2c1, &mut pmod);

    let mut opts = Opts::default();
    let flash = FlashMutex::<NoopRawMutex, _>::new(RefCell::new(spiflash));
    let mut flash_persist_opt = FlashOptionsPersistence::open_partition(
        &flash, bootinfo.manifest.get_option_storage_window(), &mut opts);
    opts.tracker.page.value = Page::Bender; // the radial selector replaces the page menu
    opts.view.palette.value = Palette::Coral; // always Coral (not selectable any more)
    opts.bender.freeze.value = false;       // never start frozen
    visual::write_palette(&mut display, opts.view.palette.value);

    let i2c0 = I2C0_BUS.init(hal::i2c::bus(I2c0::new(peripherals.I2C0)));
    let mut ui = ui::UI::new(opts, TICK_PERIOD_MS, Encoder0::new(peripherals.ENCODER0),
                             Pca9635Driver::new(I2cDevice::new(i2c0)), pmod);
    ui.intercept = true;
    let bender = Bender::new(peripherals.BENDER_PERIPH);
    let params = params_from(&ui.opts, [0; 4], 0, &[0; 8]).0;
    let app = Mutex::new(RefCell::new(App { ui, bender, params, cv_v: 0.0, cv_patched: false, cv_gates: Default::default(), in0_min: i32::MAX, in0_max: i32::MIN, sw_run: false, sw_t0: 0, sw_ms: 0 }));

    let dl = &peripherals.DELAYLN_L;
    let line_l = DLine::new(dl.base().read().base().bits(), dl.size().read().size_samples().bits(),
        || unsafe { pac::DELAYLN_L::steal() }.wrpointer().read().wrpointer().bits() as usize);

    handler!(tick_isr = || tick_handler(&app));

    irq::scope(|s| {
        s.register(tick::Interrupt::TICK, tick_isr);
        tick::enable(TICK_PERIOD_MS);

        let mut ls = ListSel::new();
        let mut last_palette = opts_palette(&app);
        let mut needles_f = [0f32; NEEDLES];
        let mut needles = [0u8; NEEDLES];
        let mut wave = [0i16; WAVE_N];
        let mut wave_raw = [0i16; WAVE_N];
        let mut wpeak = 1000i32;
        let mut spool = spool::Spool::new();
        let mut peak_hold = 0.05f32;
        let mut last_ticks = 0xFFFFu16;
        let mut last_period = 0u32;
        let mut centre_t = 0u32;
        let mut shown: Option<visual::Centre> = None;
        let mut frame = 0u32;
        let mut frames = 0u32;
        let mut fps_t0 = 0u32;
        let mut us = [0u32; 4];
        // result of the last save and when it happened (shown for 1.5 s)
        let mut saved: Option<(bool, u32)> = None;

        loop {
            let w = display.size().width;
            let h = display.size().height;
            let now = NOW_MS.load(Ordering::Relaxed);

            let (opts, params, view, save, wipe, tap) = critical_section::with(|cs| {
                let mut app = app.borrow_ref_mut(cs);
                let save = app.ui.opts.extra.save.poll();
                let wipe = app.ui.opts.extra.wipe.poll();
                if wipe {
                    app.ui.opts = Opts::default();
                    app.ui.opts.tracker.page.value = Page::Bender;
                }
                let (rt, rb) = (core::mem::take(&mut app.ui.pend_ticks), core::mem::take(&mut app.ui.pend_btn));
                let pset = app.ui.opts.extra.preset.value;
                ls.input(&mut app.ui.opts, rt, rb, NOW_MS.load(Ordering::Relaxed));
                if app.ui.opts.extra.preset.value != pset {
                    let p = app.ui.opts.extra.preset.value;
                    p.apply(&mut app.ui.opts);
                }
                let p = app.params;
                let tap = if app.sw_run { Some(app.sw_ms) } else { None };
                (app.ui.opts.clone(), p, app.bender.view(&p), save, wipe, tap)
            });

            if save {
                let ok = flash_persist_opt.as_mut().map(|fp| {
                    fp.save_all(&opts)
                        .map_err(|e| error!("failed to save options: {e:?}")).is_ok()
                }).unwrap_or(false);
                saved = Some((ok, now));
            }
            if wipe {
                if let Some(ref mut fp) = flash_persist_opt {
                    if let Err(e) = fp.erase_all() { error!("failed to erase options: {e:?}"); }
                }
            }
            if saved.map(|(_, t)| now.wrapping_sub(t) >= 1500).unwrap_or(false) {
                saved = None;
            }

            visual::set_screen(w, h);
            if opts.view.palette.value != last_palette {
                visual::write_palette(&mut display, opts.view.palette.value);
                last_palette = opts.view.palette.value;
            }

            if opts.tracker.page.value == Page::Help {
                draw::draw_options(&mut display, &opts, w / 2 - 30, h - 100, visual::UI).ok();
                draw::draw_help_page(&mut display, MODULE_DOCSTRING,
                    bootinfo.manifest.help.as_ref(), w, h, opts.help.scroll.value, visual::UI).ok();
                persist.set_persistence(64);
                continue;
            }
            persist.set_persistence(opts.view.trail.value);
            frame = frame.wrapping_add(1);

            // needles: the captured buffer changes only at a tick (or when TIME changes);
            // short buffers are re-measured every 3rd frame
            let t0 = Clint::mtime();
            let fresh_buf = view.ticks != last_ticks || view.period != last_period
                || (view.period < 12000 && frame % 3 == 0);
            if fresh_buf {
                last_ticks = view.ticks;
                last_period = view.period;
                let back = view.age as usize + view.period as usize;
                line_l.wave(back, view.period as usize, &mut wave_raw);
                // auto gain for the cut wave: slowly falling peak, scaled to full Q15
                let pk = wave_raw.iter().map(|x| (*x as i32).abs()).max().unwrap_or(0);
                wpeak = pk.max(wpeak * 9 / 10).max(600);
                for (o, x) in wave.iter_mut().zip(wave_raw.iter()) {
                    *o = ((*x as i32 * 32767 / wpeak).clamp(-32767, 32767)) as i16;
                }
                line_l.needles(back, view.period as usize, &mut needles_f);
                let peak = needles_f.iter().cloned().fold(0.0f32, f32::max);
                // noise floor (~ -48 dBFS) is cut off, so silence shows as an empty ring
                peak_hold = peak.max(peak_hold * 0.9).max(0.05);
                let max_px = (w.min(h) as f32 * 0.052) as f32;
                for (o, e) in needles.iter_mut().zip(needles_f.iter()) {
                    let x = (*e - 0.004).max(0.0) / peak_hold;
                    *o = (x.min(1.0).sqrt() * max_px) as u8;
                }
            }
            let t1 = Clint::mtime();
            let t2 = Clint::mtime();
            visual::draw_bender(&mut display, &view, &params, &needles, &wave, spool.turn(NOW_MS.load(Ordering::Relaxed), (view.speed * 1000.0) as i32), w, h);
            let t3 = Clint::mtime();

            // centre: the parameter list, driven directly by the encoder
            let ext = if params.clock == ClockSrc::External {
                Some(bender::ratio_label(bender::clock_ratio(params.time)))
            } else { None };
            let cen = if list::page(ls.sel) == 0 {
                visual::Centre::build(&view, &params, opts.extra.preset.value.label(), ext, ls.sel, ls.edit)
            } else {
                visual::Centre::build_setup(&opts, &params, saved.map(|s| s.0), ls.sel, ls.edit)
            };
            if !ls.visible(NOW_MS.load(Ordering::Relaxed)) {
                // standby: only the buffer ring and the hub
                if shown.take().is_some() {
                    visual::clear_centre(&mut display, w, h);
                }
            } else if shown.as_ref() != Some(&cen) && (now.wrapping_sub(centre_t) >= 150 || shown.as_ref().map(|s| s.hl != cen.hl).unwrap_or(true)) {
                centre_t = now;
                // other page = other labels: clear the whole list
                let full = shown.as_ref().map(|s| s.page != cen.page).unwrap_or(true);
                visual::draw_centre(&mut display, &cen, shown.as_ref(), full, params.freeze, w, h);
                shown = Some(cen);
            } else if let Some(ref s) = shown {
                visual::draw_centre(&mut display, s, None, false, params.freeze, w, h);
            }
            let ext = if params.clock == ClockSrc::External { Some(view.ext_ok) } else { None };
            visual::draw_status(&mut display, params.freeze, ext, view.gate_closed, tap, w, h);
            let t4 = Clint::mtime();
            us[0] += (t1 - t0) as u32; us[1] += (t2 - t1) as u32; us[2] += (t3 - t2) as u32; us[3] += (t4 - t3) as u32;

            frames += 1;
            if now.wrapping_sub(fps_t0) >= 2000 {
                let ms = now.wrapping_sub(fps_t0).max(1);
                // diagnostics: in0 range seen by the CPU, raw buffer samples, CPU and PSRAM speed
                let (imin, imax) = critical_section::with(|cs| {
                    let mut a = app.borrow_ref_mut(cs);
                    let r = (a.in0_min, a.in0_max);
                    a.in0_min = i32::MAX; a.in0_max = i32::MIN;
                    r
                });
                let wr = line_l.wr();
                line_l.inval(wr + line_l.size - 4200, 4200);
                let (mut bmin, mut bmax) = (i16::MAX, i16::MIN);
                for k in 0..4096 { let x = line_l.at(wr + line_l.size - 4100 + k); bmin = bmin.min(x); bmax = bmax.max(x); }
                let c0 = Clint::mtime();
                let mut acc = 0u32;
                for k in 0..20000u32 { acc = acc.wrapping_mul(1664525).wrapping_add(k); }
                let c1 = Clint::mtime();
                let mut sum = 0i32;
                for k in 0..1024 { sum += line_l.at(wr + line_l.size - 200000 + k * 37) as i32; }
                let c2 = Clint::mtime();
                info!("diag in0 {}..{} | bufL newest 4k {}..{} | cpu 20k-loop {}us | psram 1k reads {}us | {} {}",
                      imin, imax, bmin, bmax, c1 - c0, c2 - c1, acc & 1, sum & 1);
                info!("peak {}/1000 | fps {} | us/frame needles {} hub {} draw {} text {} | T {} n {} start {} len {} alen {} pos {} speed {}/100 | ticks {} wraps {}",
                      (peak_hold * 1000.0) as u32,
                      frames * 1000 / ms, us[0] / frames, us[1] / frames, us[2] / frames, us[3] / frames, view.period, view.n, view.start, view.len, view.alen, view.pos,
                      (view.speed * 100.0) as i32, view.ticks, view.wraps);
                frames = 0;
                us = [0; 4];
                fps_t0 = now;
            }
            let _ = HI8::new(0, 0);
        }
    })
}

fn opts_palette(app: &Mutex<RefCell<App>>) -> Palette {
    critical_section::with(|cs| app.borrow_ref(cs).ui.opts.view.palette.value)
}
