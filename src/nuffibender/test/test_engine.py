"""Simulation checks for BenderEngine (SRAM-backed delay lines, small buffers)."""
import math, sys
import numpy as np
from amaranth import *
from amaranth.lib import wiring
from amaranth.sim import Simulator
from tiliqua import dsp
sys.path.insert(0, __file__.rsplit('/test/', 1)[0])
from top import BenderEngine

SF = BenderEngine.SPEED_FRAC
FRAME_GAP = 80


def run(n_frames, period, start, slen, alen=0, speed=1.0, freeze_at=None, hard=True, win_k=0,
        hold=0, crush=0xFFFF, drive=256, filt=0, drop=False, sig=None, order=None, verb=None, dry=0, wet=32767, gate=None):
    m = Module()
    dl_l = dsp.DelayLine(max_delay=8192, write_triggers_read=False)
    dl_v = dsp.DelayLine(max_delay=1024, write_triggers_read=False)
    eng = BenderEngine(dl_l)
    m.submodules += [dl_l, dl_v, eng]
    wiring.connect(m, eng.dl_w, dl_l.i)
    wiring.connect(m, eng.dl_wv, dl_v.i)
    sim = Simulator(m)
    sim.add_clock(1e-6)
    if sig is None:
        sig = lambda k: int(12000 * math.sin(2 * math.pi * k / 97.0))
    outs = []
    async def tb(ctx):
        ctx.set(eng.dry, 0); ctx.set(eng.wet, 32767)
        ctx.set(eng.speed, int(speed * (1 << SF)))
        ctx.set(eng.period, period)
        ctx.set(eng.n_start, start); ctx.set(eng.n_len, slen); ctx.set(eng.n_alen, alen)
        ctx.set(eng.hard_win, 1 if hard else 0); ctx.set(eng.win_k, win_k)
        ctx.set(eng.hold_n, hold); ctx.set(eng.crush, crush); ctx.set(eng.drive, drive)
        ctx.set(eng.filt_mode, filt); ctx.set(eng.cutoff, 3000); ctx.set(eng.reso, 20000)
        ctx.set(eng.drop, 1 if drop else 0)
        ctx.set(eng.dry, dry); ctx.set(eng.wet, wet)
        if order is not None:
            # bank 0: the slice starts for this order
            for i, st in enumerate(order):
                ctx.set(eng.ord_we, 1); ctx.set(eng.ord_waddr, i); ctx.set(eng.ord_wdata, st)
                await ctx.tick()
            ctx.set(eng.ord_we, 0)
            ctx.set(eng.ord_en, 1); ctx.set(eng.ord_len, len(order)); ctx.set(eng.ord_bank, 0)
        if verb is not None:
            send, decay = verb
            ctx.set(eng.v_send, send); ctx.set(eng.v_decay, decay); ctx.set(eng.v_damp, 30000)
            for k, d in enumerate([601, 787, 1013, 1291]):
                ctx.set(eng.v_d[k], d)
        if gate is not None:
            ctx.set(eng.gate_en, 1)
        ctx.set(eng.o.ready, 1)
        for k in range(n_frames):
            if freeze_at is not None and k == freeze_at:
                ctx.set(eng.freeze, 1)
            x = sig(k)
            g = gate(k) if gate is not None else 0.0
            ctx.set(eng.i.payload, [x / 32768.0, g, 0, 0])   # gate on in1
            ctx.set(eng.i.valid, 1)
            while True:
                *_, rdy = await ctx.tick().sample(eng.i.ready)
                if rdy:
                    break
            ctx.set(eng.i.valid, 0)
            while True:
                *_, v, o = await ctx.tick().sample(eng.o.valid, eng.o.payload)
                if v:
                    break
            outs.append([x.as_float() for x in o])
            # on the module a frame comes every ~1250 clocks; leave the reverb time to finish
            for _ in range(FRAME_GAP):
                await ctx.tick()
    sim.add_testbench(tb)
    sim.run()
    return np.array(outs) * 32768.0, sig


def check_delay_loop():
    # N = 1, speed 1: the wet output is the input, one period late
    T = 600
    out, sig = run(3 * T + 50, period=T, start=T, slen=T)
    k = np.arange(2 * T, 3 * T)
    best = min(range(-3, 4), key=lambda L: np.max(np.abs(out[k, 0] - np.array([sig(i - T + L) for i in k]))))
    exp = np.array([sig(i - T + best) for i in k])
    err = np.max(np.abs(out[k, 0] - exp))
    print("delay loop lag offset", best, "max err", err)
    assert err < 300, err
    # mono engine: audio comes from in0 only, in1 is the clock; without reverb right == left
    assert np.max(np.abs(out[k, 1] - out[k, 0])) == 0


def check_repeats():
    # 4 repeats: the output repeats with period T/4 within a buffer
    T = 800
    out, _ = run(3 * T + 10, period=T, start=T, slen=T // 4)
    seg = out[2 * T + 5: 2 * T + 5 + T // 4, 0]
    seg2 = out[2 * T + 5 + T // 4: 2 * T + 5 + T // 2, 0]
    err = np.max(np.abs(seg - seg2))
    print("repeats max diff", err)
    assert err < 300, err


def check_reverse():
    T = 600
    out, sig = run(3 * T + 10, period=T, start=T, slen=T, speed=-1.0)
    # reversed: output at t0 + j ~ input at (tick - 1 - j) -> correlate against reversed input
    t0 = 2 * T + 2
    seg = out[t0:t0 + 200, 0]
    exp = np.array([sig(2 * T - 1 - j) for j in range(200)])
    c = np.corrcoef(seg, exp)[0, 1]
    print("reverse corr", c)
    assert c > 0.95, c


def check_octave_up():
    T = 1200
    out, sig = run(3 * T, period=T, start=T, slen=T, speed=2.0)
    seg = out[2 * T + 10:2 * T + 400, 0]
    # sine period 97 -> 48.5 at double speed: count zero crossings
    zc = np.sum((seg[:-1] < -1000) & (seg[1:] >= -1000))
    print("octave up rising crossings in 390 samples", zc)
    assert 7 <= zc <= 9, zc


def check_silence():
    T = 800
    out, _ = run(3 * T, period=T, start=T, slen=T, alen=T // 2)
    a = np.max(np.abs(out[2 * T + 10: 2 * T + T // 2 - 10, 0]))
    b = np.max(np.abs(out[2 * T + T // 2 + 5: 3 * T - 5, 0]))
    print("silence: audible", a, "silent", b)
    assert a > 5000 and b < 10


def check_freeze():
    # frozen buffer keeps replaying the same slice
    T = 500
    out, _ = run(5 * T + 10, period=T, start=T, slen=T, freeze_at=T + 250,
                 sig=lambda k: int(12000 * math.sin(2 * math.pi * k / (40.0 + k * 0.05))))
    a = out[3 * T + 5: 4 * T - 5, 0]
    b = out[4 * T + 5: 5 * T - 5, 0]
    err = np.max(np.abs(a - b))
    print("freeze replay diff", err)
    assert err < 300, err


def check_window():
    T = 1000
    out, _ = run(3 * T, period=T, start=T, slen=T, hard=False, win_k=258)
    edge = np.max(np.abs(out[2 * T + 1: 2 * T + 6, 0]))
    mid = np.max(np.abs(out[2 * T + 400: 2 * T + 600, 0]))
    print("window edge", edge, "mid", mid)
    assert edge < 2000 and mid > 10000


def check_crush_drive():
    T = 600
    out, _ = run(3 * T, period=T, start=T, slen=T, crush=0xF000)
    vals = np.unique(out[2 * T:3 * T, 0].astype(int))
    print("crush distinct values", len(vals))
    assert len(vals) <= 16
    out, _ = run(3 * T, period=T, start=T, slen=T, drive=256 * 8)
    print("drive peak", np.max(out[2 * T:3 * T, 0]))
    assert np.max(out[2 * T:3 * T, 0]) > 32000


def check_filter_drop():
    T = 600
    hf = lambda k: int(12000 * math.sin(2 * math.pi * k / 6.0))
    ref, _ = run(3 * T, period=T, start=T, slen=T, sig=hf)
    lp, _ = run(3 * T, period=T, start=T, slen=T, filt=1, sig=hf)
    a, b = np.max(np.abs(ref[2 * T:, 0])), np.max(np.abs(lp[2 * T:, 0]))
    print("lowpass on 8 kHz: ref", a, "filtered", b)
    assert b < a * 0.5
    dr, _ = run(3 * T, period=T, start=T, slen=T, drop=True)
    print("dropout peak", np.max(np.abs(dr[2 * T:, 0])))
    assert np.max(np.abs(dr[2 * T:, 0])) < 10


def check_order():
    # 4 slices of 200, played 3, 2, 1, 0 instead of 0..3
    T, L = 800, 200
    ref, sig = run(3 * T + 10, period=T, start=T, slen=L, sig=lambda k: int(12000 * math.sin(2 * math.pi * k / (31.0 + (k % 800) * 0.1))))
    out, _ = run(3 * T + 10, period=T, start=T, slen=L, order=[T - i * L for i in (3, 2, 1, 0)], sig=sig)
    # straight playback with N = 1 slice len T gives every slice in order: compare piecewise
    full, _ = run(3 * T + 10, period=T, start=T, slen=T, sig=sig)
    t0 = 2 * T + 2
    errs = []
    for j, src in enumerate((3, 2, 1, 0)):
        a = out[t0 + j * L + 5: t0 + (j + 1) * L - 5, 0]
        b = full[t0 + src * L + 5: t0 + (src + 1) * L - 5, 0]
        errs.append(np.max(np.abs(a - b)))
    print("order errs", [int(e) for e in errs])
    assert max(errs) < 400, errs


def check_euclid():
    # 4 steps, step 1 and 3 muted (bit 23): those repeats are silent
    T, L = 800, 200
    M = 1 << 23
    out, _ = run(3 * T + 10, period=T, start=T, slen=L, order=[T, (T - L) | M, T - 2 * L, (T - 3 * L) | M])
    t0 = 2 * T + 2
    lv = [np.max(np.abs(out[t0 + j * L + 5: t0 + (j + 1) * L - 5, 0])) for j in range(4)]
    print("euclid step levels", [int(x) for x in lv])
    assert lv[0] > 5000 and lv[2] > 5000 and lv[1] < 10 and lv[3] < 10


def check_verb():
    T = 600
    dry, _ = run(4 * T, period=T, start=T, slen=T, wet=0)
    rv, _ = run(4 * T, period=T, start=T, slen=T, wet=0, verb=(32767, 22000))
    a = np.sqrt(np.mean(dry[2 * T:, 0] ** 2)); b = np.sqrt(np.mean(rv[2 * T:, 0] ** 2))
    print("verb: rms without", a, "with", b)
    assert a < 10 and b > 1000
    # mono: out0 and out1 carry the same signal, reverb included
    assert np.max(np.abs(rv[:, 0] - rv[:, 1])) == 0


def clock_ticks(N, div, mul, frames):
    """Pulses every N frames on in1; the buffer period follows s_interval like the firmware."""
    m = Module()
    dls = [dsp.DelayLine(max_delay=n, write_triggers_read=False) for n in (8192, 1024)]
    eng = BenderEngine(dls[0])
    m.submodules += dls + [eng]
    for src, dl in zip((eng.dl_w, eng.dl_wv), dls):
        wiring.connect(m, src, dl.i)
    sim = Simulator(m)
    sim.add_clock(1e-6)
    ticks, intervals = [], []
    async def tb(ctx):
        ctx.set(eng.sync_en, 1); ctx.set(eng.sync_div, div)
        ctx.set(eng.period, 100000); ctx.set(eng.n_start, 100); ctx.set(eng.n_len, 100)
        ctx.set(eng.o.ready, 1)
        last = 0
        for k in range(frames):
            ctx.set(eng.i.payload, [0, 0.5 if k % N < 10 else 0.0, 0, 0])
            ctx.set(eng.i.valid, 1)
            while not (await ctx.tick().sample(eng.i.ready))[-1]:
                pass
            ctx.set(eng.i.valid, 0)
            while not (await ctx.tick().sample(eng.o.valid))[-1]:
                pass
            t = ctx.get(eng.s_ticks)
            if t != last:
                ticks.append(k); last = t
            iv = ctx.get(eng.s_interval)
            if k > 2 * N:
                intervals.append(iv)
            if iv:
                ctx.set(eng.period, max(iv * div // mul, 24))
    sim.add_testbench(tb)
    sim.run()
    return np.diff(ticks), intervals


def check_clock():
    N = 200
    for div, mul, frames, want in ((1, 1, 1600, N), (4, 1, 5200, 4 * N), (1, 4, 1200, N // 4)):
        spacing, intervals = clock_ticks(N, div, mul, frames)
        tail = [int(x) for x in spacing[-5:]]
        print(f"clock /{div} x{mul}: interval {intervals[-1]}, tick spacing {tail}")
        assert set(intervals) == {N}, set(intervals)
        assert tail == [want] * 5, tail


def check_gate():
    # in1 as latched gate: silent until the first pulse, audible after it, silent after the next
    T = 600
    pulse = lambda k: 0.5 if (1300 <= k < 1310 or 2600 <= k < 2610) else 0.0   # 0.5 = ~4 V
    out, _ = run(3600, period=T, start=T, slen=T, gate=pulse)
    a = np.max(np.abs(out[700:1290, 0]))
    b = np.max(np.abs(out[1900:2500, 0]))
    c = np.max(np.abs(out[3200:3590, 0]))
    print("gate: closed", a, "latched", b, "released", c)
    assert a < 10 and b > 5000 and c < 10


if __name__ == "__main__":
    check_delay_loop()
    check_repeats()
    check_reverse()
    check_octave_up()
    check_silence()
    check_freeze()
    check_window()
    check_crush_drive()
    check_filter_drop()
    check_order()
    check_euclid()
    check_verb()
    check_clock()
    check_gate()
    print("all ok")
