# SPDX-License-Identifier: CERN-OHL-S-2.0
#
# Out-of-tree Tiliqua bitstream, built on the Tiliqua SoC / DSP library
# by Seb Holzapfel (apfaudio).

"""
Nuffi Bender (v1.0.0): a circuit-bent audio buffer (mono)
with a round-screen view of what it does to the signal.

Audio on in0 is recorded continuously.
Every buffer period (TIME; hold out3 to time it by hand) a new buffer is taken:
the last TIME seconds of audio. SLICES cuts it into slices, one slice
plays over and over. SPEED and CHAOS change speed and direction and
shuffle the slices, DAMAGE degrades the result
(decimate, dropout, destroy, DJ filter), and a
reverb (VERB, DECAY) sits behind it. ORDER plays the slices
of a buffer in another sequence (reverse, pingpong, skip, shuffle,
random), one step per repeat.

SPEED sets the playback speed by hand (backwards, still, normal,
double). CHAOS is the chance per buffer that the module rolls the
dice: reverse, octave jumps, tape stops, slice jumps, stutter,
silence. SCRUB picks the slice by hand.

    .. code-block:: text

        ┌────┐
        │in0 │◄─ audio in (mono)
        │in1 │◄─ gate, latched: each pulse switches the sound on / off
        │in2 │◄─ CV (assignable, default speed)
        │in3 │◄─ CV (assignable, default slices) / touch = freeze
        └────┘
        ┌────┐
        │out0│──► audio out (mono)
        │out1│──► same signal as out0
        │out2│──► clock out (new buffer)
        │out3│──► repeat trigger / touch: hold = time the buffer
        └────┘

The screen: the outer ring is the captured buffer (one turn = TIME,
12 o'clock = the newest audio), cut into the SLICES. The lit
slice is playing, the bright needle is the playhead (its tail shows
speed and direction), red blocks are silence. In the middle a
cassette hub turns with the playback speed (backwards in
reverse, still at speed 0).

Turn the encoder to pick a row in the centre list, press to grab it,
turn to change it, press again to let go. Turning past decay opens the
setup page: damage type, window, freeze, CV targets, save.
The list hides 3 s after the last input; turn or press to bring it
back. While a value is grabbed it stays open.
"""

import os
import sys

from amaranth import *
from amaranth.lib import data, stream, wiring
from amaranth.lib.wiring import In, Out, connect, flipped
from amaranth.lib.memory import Memory
from amaranth_soc import csr

from tiliqua import dsp
from tiliqua.build.cli import top_level_cli
from tiliqua.build.types import BitstreamHelp
from tiliqua.dsp import ASQ
from tiliqua.periph import delay_line
from tiliqua.tiliqua_soc import TiliquaSoc


def _sat16(x):
    return Mux(x > 32767, 32767, Mux(x < -32768, -32768, x))


class Verb(wiring.Component):
    """
    Mono reverb: a 4-line feedback delay network (Householder mixing, one-pole damping in
    every loop) on small SRAM delay lines. Once per audio frame the engine hands over the wet
    sample (``strobe``); the result is held on ``out`` and added to the output by the engine on
    the next frame.

    ``send``: input gain (Q1.15), ``decay``: loop gain (Q1.15, 32767 = endless, used for freeze),
    ``damp``: one-pole coefficient (Q1.15, 32767 = bright), ``d0..d3``: loop lengths (samples).
    """

    SIZE = 4096

    def __init__(self):
        self.lines = [dsp.DelayLine(max_delay=self.SIZE, write_triggers_read=False) for _ in range(4)]
        self.taps = [dl.add_tap() for dl in self.lines]
        super().__init__({
            "send":   In(unsigned(16)),
            "decay":  In(unsigned(16)),
            "damp":   In(unsigned(16), init=32767),
            "d":      In(unsigned(12)).array(4),
            "x":      In(signed(16)),
            "strobe": In(1),
            "out":    Out(signed(16)),
        })

    def elaborate(self, platform):
        m = Module()
        for k, dl in enumerate(self.lines):
            m.submodules[f"line{k}"] = dl

        ma = Signal(signed(18))
        mb = Signal(signed(18))
        mz = Signal(signed(36))
        m.d.comb += mz.eq(ma * mb)

        xin = Signal(signed(16))
        y  = [Signal(signed(16), name=f"y{k}") for k in range(4)]
        lp = [Signal(signed(16), name=f"lp{k}") for k in range(4)]
        fb = Signal(signed(17))
        prod = Signal(signed(21))      # registered product: multiplier and adder in separate cycles
        ssum = Signal(signed(19))

        with m.FSM():
            with m.State('IDLE'):
                with m.If(self.strobe):
                    m.d.sync += xin.eq(self.x)
                    m.next = 'RD0'
            for k in range(4):
                tp = self.taps[k]
                with m.State(f'RD{k}'):
                    m.d.comb += [tp.i.valid.eq(1), tp.i.payload.eq(self.d[k])]
                    with m.If(tp.i.ready):
                        m.next = f'RW{k}'
                with m.State(f'RW{k}'):
                    m.d.comb += tp.o.ready.eq(1)
                    with m.If(tp.o.valid):
                        m.d.sync += y[k].eq(tp.o.payload.as_value())
                        m.next = f'RD{k+1}' if k < 3 else 'SUM'
            with m.State('SUM'):
                m.d.sync += [
                    ssum.eq(y[0] + y[1] + y[2] + y[3]),
                    self.out.eq(_sat16((y[0] + y[1] + y[2] + y[3]) >> 1)),
                ]
                m.next = 'DA0'
            for k in range(4):
                h = y[k] - (ssum >> 1)          # Householder: y - (2/N) * sum, N = 4
                with m.State(f'DA{k}'):
                    m.d.sync += [ma.eq(_sat16(h - lp[k])), mb.eq(self.damp)]
                    m.next = f'DB{k}'
                with m.State(f'DB{k}'):
                    m.d.sync += prod.eq(mz >> 15)
                    m.next = f'DL{k}'
                with m.State(f'DL{k}'):
                    nlp = _sat16(lp[k] + prod)
                    m.d.sync += [lp[k].eq(nlp), ma.eq(nlp), mb.eq(self.decay)]
                    m.next = f'DC{k}'
                with m.State(f'DC{k}'):
                    m.d.sync += [fb.eq(mz >> 15), ma.eq(xin), mb.eq(self.send)]
                    m.next = f'DD{k}'
                with m.State(f'DD{k}'):
                    m.d.sync += prod.eq(mz >> 15)
                    m.next = f'WR{k}'
                with m.State(f'WR{k}'):
                    dl = self.lines[k]
                    m.d.comb += [dl.i.valid.eq(1), dl.i.payload.as_value().eq(_sat16(fb + prod))]
                    with m.If(dl.i.ready):
                        m.next = f'DA{k+1}' if k < 3 else 'IDLE'
        return m


class BenderEngine(wiring.Component):

    """
    Time-multiplexed buffer bender. Once per audio frame:

      1. take one input frame (L, R, CV, clock), detect clock edges, generate the
         buffer clock ("tick"),
      2. write the input (in0) into the delay line (skipped while frozen),
      3. read the playhead (linear interpolation), apply the repeat window
         and BREAK silence,
      4. run the CORRUPT chain (decimate, drive/clip, SVF filter, dropout),
      5. mix dry / wet, write the mono output into the view line, emit the frame.

    Playhead model: at every tick the engine forgets its age (samples written since
    the tick). The slice to play is ``[start, start - len)`` samples behind the write
    pointer *as it was at the tick*; ``pos`` (fixed point, ``FRAC`` bits) runs through
    the slice at ``speed`` and wraps. The read delay is ``start + age - pos``, so speed
    1.0 replays the recorded audio at its original pitch while recording goes on.

    ``start`` / ``len`` / ``alen`` (audible part of the slice, the rest is BREAK silence)
    are double buffered: the CPU writes the next values at any time, the engine takes them
    at the next tick (and, with ``apply_wrap``, also at every slice wrap).
    """

    FRAC = 12           # playhead fraction bits
    SPEED_FRAC = 20     # speed: 1.0 == 1 << 20

    def __init__(self, dl):
        self.dl = dl
        self.tap = dl.add_tap()
        self.aw = dl.address_width
        super().__init__({
            "i":         In(stream.Signature(data.ArrayLayout(ASQ, 4))),
            "o":         Out(stream.Signature(data.ArrayLayout(ASQ, 4))),
            "dl_w":      Out(stream.Signature(ASQ)),
            "dl_wv":     Out(stream.Signature(ASQ)),
            # live controls
            "freeze":    In(1),
            "apply_wrap": In(1),
            "hard_win":  In(1),
            "filt_mode": In(2),          # 0 off, 1 lowpass, 2 highpass
            "drop":      In(1),          # dropout: wet fades out while set
            "sync_en":   In(1),          # clock edges on in1 (re)start the buffer clock
            "gate_en":   In(1),          # in2 is a latched gate: each rising edge toggles the wet sound on / off
            "sync_div":  In(8),          # ... every sync_div-th edge
            "dry":       In(unsigned(16)),
            "wet":       In(unsigned(16)),
            "speed":     In(signed(32)),   # target speed, Q.SPEED_FRAC
            "slew":      In(unsigned(32)), # speed change per sample, Q.SPEED_FRAC; 0 = jump
            "win_k":     In(unsigned(16)), # window steepness (tri * win_k, saturating)
            "hold_n":    In(unsigned(8)),  # decimate: hold each sample n+1 frames
            "crush":     In(unsigned(16)), # decimate: bit mask
            "drive":     In(unsigned(16)), # destroy: gain Q8.8 (256 = unity) before clipping
            "cutoff":    In(unsigned(16)),
            "reso":      In(unsigned(16)),
            "period":    In(unsigned(32)), # buffer clock period in frames
            "force_tick": In(1),           # strobe: tick at the next frame
            # double-buffered slice
            "n_start":   In(unsigned(32)),
            "n_len":     In(unsigned(32)),
            "n_alen":    In(unsigned(32)),
            # slice order: a table of slice starts, 2 banks x 16 steps; taken at every wrap
            "ord_en":    In(1),
            "ord_len":   In(unsigned(5)),     # steps per round (1..16)
            "ord_bank":  In(1),               # bank to use from the next tick on
            "ord_we":    In(1),
            "ord_waddr": In(unsigned(5)),     # bank * 16 + step
            "ord_wdata": In(unsigned(24)),
            # reverb
            "v_send":    In(unsigned(16)),
            "v_decay":   In(unsigned(16)),
            "v_damp":    In(unsigned(16), init=32767),
            "v_d":       In(unsigned(12)).array(4),
            # status
            "s_pos":     Out(unsigned(32)),   # playhead, whole samples into the slice
            "s_age":     Out(unsigned(32)),
            "s_speed":   Out(signed(32)),
            "s_start":   Out(unsigned(32)),
            "s_len":     Out(unsigned(32)),
            "s_alen":    Out(unsigned(32)),
            "s_ticks":   Out(unsigned(16)),
            "s_wraps":   Out(unsigned(16)),
            "s_edges":   Out(unsigned(16)),
            "s_interval": Out(unsigned(32)),  # frames between the last two clock edges
            "s_since":   Out(unsigned(32)),   # frames since the last tick
            "s_gate":    Out(1),              # in2 gate latch state (1 = wet sound on)
        })

    def elaborate(self, platform):
        m = Module()
        FRAC, SF = self.FRAC, self.SPEED_FRAC
        max_delay = self.dl.max_delay

        # DJ filter
        m.submodules.svf = svf = dsp.SVF()

        # reverb behind the CORRUPT chain
        m.submodules.verb = verb = Verb()
        m.d.comb += [verb.send.eq(self.v_send), verb.decay.eq(self.v_decay), verb.damp.eq(self.v_damp)]
        for k in range(4):
            m.d.comb += verb.d[k].eq(self.v_d[k])

        # slice order table (written by the CPU, read at tick / wrap)
        m.submodules.ordmem = ordmem = Memory(shape=unsigned(24), depth=32, init=[])
        ord_wr = ordmem.write_port()
        ord_rd = ordmem.read_port()
        m.d.comb += [ord_wr.en.eq(self.ord_we), ord_wr.addr.eq(self.ord_waddr), ord_wr.data.eq(self.ord_wdata)]
        obank = Signal()
        ostep = Signal(4)
        omute = Signal()      # euclid rest: this repeat is silent (bit 23 of the table entry)
        ilay = svf.i.payload.shape()
        olay = svf.o.payload.shape()

        def fld(view, lay, name):
            f = lay[name]
            return view.as_value()[f.offset:f.offset + 16]

        # Shared registered multiplier: 18x18 signed.
        ma = Signal(signed(18))
        mb = Signal(signed(18))
        mz = Signal(signed(36))
        m.d.comb += mz.eq(ma * mb)

        # Applied slice
        start = Signal(unsigned(24))
        slen  = Signal(unsigned(24), init=4800)
        alen  = Signal(unsigned(24), init=4800)
        age   = Signal(unsigned(24))
        pos   = Signal(signed(self.aw + FRAC + 4))
        spd   = Signal(signed(32), init=1 << SF)
        since = Signal(unsigned(24))
        ticks = Signal(unsigned(16))
        wraps = Signal(unsigned(16))

        # Clock input
        clk_hi   = Signal()
        gate_hi  = Signal()
        glatch   = Signal()   # in2 gate latch: 1 = wet sound on
        edges    = Signal(unsigned(16))
        interval = Signal(unsigned(24))
        since_e  = Signal(unsigned(24))
        sdc      = Signal(unsigned(8))
        ftick    = Signal()

        m.d.comb += [
            self.s_pos.eq(pos >> FRAC),
            self.s_age.eq(age),
            self.s_speed.eq(spd),
            self.s_start.eq(start),
            self.s_len.eq(slen),
            self.s_alen.eq(alen),
            self.s_ticks.eq(ticks),
            self.s_wraps.eq(wraps),
            self.s_edges.eq(edges),
            self.s_interval.eq(interval),
            self.s_since.eq(since),
            self.s_gate.eq(glatch),
        ]

        with m.If(self.force_tick):
            m.d.sync += ftick.eq(1)

        in_a  = Signal(signed(16))     # in0: audio
        in_clk = Signal(signed(16))    # in1: clock
        in_gate = Signal(signed(16))   # in1: latched gate
        tick  = Signal()
        d     = Signal(signed(40))
        dint  = Signal(signed(28))
        frac  = Signal(FRAC)
        valid = Signal()
        posi  = Signal(unsigned(24))
        rem   = Signal(unsigned(25))
        q     = Signal(unsigned(8))
        dstep = Signal(range(9))
        env   = Signal(signed(18))
        s0    = Signal(signed(16))
        smp   = Signal(signed(16))
        w     = Signal(signed(16))
        h     = Signal(signed(16))
        hcnt  = Signal(unsigned(8))
        dgain = Signal(signed(18), init=32767)
        dry_v = Signal(signed(36))
        wet_v = Signal(signed(36))
        mix_s = Signal(signed(22))
        out   = Signal(signed(16))
        tpulse = Signal(range(1024))
        wpulse = Signal(range(1024))
        pulse_raw = round(5.0 / 8.192 * 32768)

        def apply_slice(reverse):
            nl = Mux(self.n_len < 16, 16, self.n_len)
            m.d.sync += [
                start.eq(self.n_start),
                slen.eq(nl),
                alen.eq(Mux((self.n_alen == 0) | (self.n_alen > nl), nl, self.n_alen)),
            ]
            return nl

        with m.FSM():
            with m.State('IDLE'):
                m.d.comb += self.i.ready.eq(1)
                with m.If(self.i.valid):
                    x = self.i.payload.as_value()
                    m.d.sync += [
                        in_a.eq(x[0:16].as_signed()),
                        in_clk.eq(x[16:32].as_signed()),
                        in_gate.eq(x[16:32].as_signed()),   # v0.8.0: the gate is on in1
                    ]
                    m.next = 'CLK'
            with m.State('CLK'):
                # clock in1: 0.5 V / 0.25 V hysteresis (4000 counts per volt)
                rising = Signal()
                m.d.comb += rising.eq(~clk_hi & (in_clk > 2000))
                with m.If(rising):
                    m.d.sync += [clk_hi.eq(1), edges.eq(edges + 1), interval.eq(since_e + 1), since_e.eq(0)]
                with m.Else():
                    with m.If(clk_hi & (in_clk < 1000)):
                        m.d.sync += clk_hi.eq(0)
                    m.d.sync += since_e.eq(Mux(since_e == 0xFFFFFF, since_e, since_e + 1))
                sync_hit = Signal()
                with m.If(rising & self.sync_en):
                    with m.If(sdc + 1 >= self.sync_div):
                        m.d.sync += sdc.eq(0)
                        m.d.comb += sync_hit.eq(1)
                    with m.Else():
                        m.d.sync += sdc.eq(sdc + 1)
                m.d.sync += tick.eq(sync_hit | ftick | (since + 1 >= self.period[:24]))
                # gate in1: 0.5 V / 0.25 V hysteresis; every rising edge toggles the latch
                with m.If(~gate_hi & (in_gate > 2000)):
                    m.d.sync += [gate_hi.eq(1), glatch.eq(~glatch)]
                with m.Elif(gate_hi & (in_gate < 1000)):
                    m.d.sync += gate_hi.eq(0)
                # gate not in use: start closed the next time it is switched on
                with m.If(~self.gate_en):
                    m.d.sync += glatch.eq(0)
                m.next = 'TICK'
            with m.State('TICK'):
                with m.If(tick):
                    nl = apply_slice(spd < 0)
                    m.d.sync += [
                        ftick.eq(0),
                        age.eq(0),
                        since.eq(0),
                        ticks.eq(ticks + 1),
                        pos.eq(Mux(spd < 0, (nl << FRAC) - 1, 0)),
                        tpulse.eq(480),
                    ]
                with m.Else():
                    m.d.sync += since.eq(since + 1)
                    with m.If(~self.freeze):
                        m.d.sync += age.eq(age + 1)
                m.d.comb += ord_rd.addr.eq(Cat(Const(0, 4), self.ord_bank))
                with m.If(tick & self.ord_en):
                    m.d.sync += [obank.eq(self.ord_bank), ostep.eq(Mux(self.ord_len > 1, 1, 0))]
                    m.next = 'ORDT'
                with m.Else():
                    m.next = 'WR'
            with m.State('ORDT'):
                m.d.sync += [start.eq(ord_rd.data[:23]), omute.eq(ord_rd.data[23])]
                m.next = 'WR'
            with m.State('WR'):
                m.d.comb += self.dl_w.payload.as_value().eq(in_a)
                with m.If(self.freeze):
                    m.next = 'PH'
                with m.Else():
                    m.d.comb += self.dl_w.valid.eq(1)
                    with m.If(self.dl_w.ready):
                        m.next = 'PH'
            with m.State('PH'):
                m.d.sync += [
                    d.eq(((start + age) << FRAC) - pos),
                    posi.eq(pos >> FRAC),
                ]
                m.next = 'PH2'
            with m.State('PH2'):
                m.d.sync += [
                    dint.eq(d >> FRAC),
                    frac.eq(d[:FRAC]),
                    rem.eq(posi),
                    q.eq(0),
                    dstep.eq(0),
                ]
                m.next = 'PH3'
            with m.State('PH3'):
                m.d.sync += valid.eq((dint >= 2) & (dint <= max_delay - 3) & (posi < alen) & ~(omute & self.ord_en))
                m.next = 'DIV'
            with m.State('DIV'):
                # q = floor(posi * 256 / alen), 8 restoring steps (posi < alen)
                r2 = rem << 1
                with m.If(r2 >= alen):
                    m.d.sync += [rem.eq(r2 - alen), q.eq((q << 1) | 1)]
                with m.Else():
                    m.d.sync += [rem.eq(r2), q.eq(q << 1)]
                m.d.sync += dstep.eq(dstep + 1)
                with m.If(dstep == 7):
                    m.next = 'ENV'
            with m.State('ENV'):
                tri = Mux(q < 128, q, 255 - q)
                m.d.sync += [ma.eq(tri), mb.eq(self.win_k)]
                m.next = 'ENV2'
            with m.State('ENV2'):
                with m.If(~valid):
                    m.d.sync += env.eq(0)
                with m.Elif(self.hard_win | (mz > 32767)):
                    m.d.sync += env.eq(32767)
                with m.Else():
                    m.d.sync += env.eq(mz)
                with m.If(valid):
                    m.next = 'T0A'
                with m.Else():
                    m.d.sync += smp.eq(0)
                    m.next = 'WIN'
            # --- read 2 samples, interpolate ---
            with m.State('T0A'):
                m.d.comb += [self.tap.i.valid.eq(1), self.tap.i.payload.eq(dint)]
                with m.If(self.tap.i.ready):
                    m.next = 'T0R'
            with m.State('T0R'):
                m.d.comb += self.tap.o.ready.eq(1)
                with m.If(self.tap.o.valid):
                    m.d.sync += s0.eq(self.tap.o.payload.as_value())
                    m.next = 'T1A'
            with m.State('T1A'):
                m.d.comb += [self.tap.i.valid.eq(1), self.tap.i.payload.eq(dint + 1)]
                with m.If(self.tap.i.ready):
                    m.next = 'T1R'
            with m.State('T1R'):
                m.d.comb += self.tap.o.ready.eq(1)
                with m.If(self.tap.o.valid):
                    # interpolate between dint (newer) and dint+1 (older)
                    m.d.sync += [
                        ma.eq(self.tap.o.payload.as_value() - s0),
                        mb.eq(Cat(Const(0, 15 - FRAC), frac)),
                    ]
                    m.next = 'INTERP'
            with m.State('INTERP'):
                m.d.sync += smp.eq(_sat16(s0 + (mz >> 15)))
                m.next = 'WIN'
            # --- window ---
            with m.State('WIN'):
                m.d.sync += [ma.eq(smp), mb.eq(env)]
                m.next = 'WIN2'
            with m.State('WIN2'):
                m.d.sync += w.eq(mz >> 15)
                m.next = 'DEC'
            # --- corrupt: decimate ---
            with m.State('DEC'):
                with m.If(hcnt == 0):
                    m.d.sync += [h.eq(w & self.crush.as_signed()), hcnt.eq(self.hold_n)]
                with m.Else():
                    m.d.sync += hcnt.eq(hcnt - 1)
                m.next = 'DRV'
            # --- corrupt: destroy (gain + hard clip) ---
            with m.State('DRV'):
                m.d.sync += [ma.eq(h), mb.eq(self.drive)]
                m.next = 'DRV2'
            with m.State('DRV2'):
                m.d.sync += w.eq(_sat16(mz >> 8))
                m.next = 'FILT'
            # --- corrupt: DJ filter ---
            with m.State('FILT'):
                with m.If(self.filt_mode == 0):
                    m.next = 'DROP'
                with m.Else():
                    m.d.comb += [
                        svf.i.valid.eq(1),
                        fld(svf.i.payload, ilay, "x").eq(w),
                        fld(svf.i.payload, ilay, "cutoff").eq(self.cutoff),
                        fld(svf.i.payload, ilay, "resonance").eq(self.reso),
                    ]
                    with m.If(svf.i.ready):
                        m.next = 'FILT_O'
            with m.State('FILT_O'):
                m.d.comb += svf.o.ready.eq(1)
                with m.If(svf.o.valid):
                    m.d.sync += w.eq(Mux(self.filt_mode == 1,
                                         fld(svf.o.payload, olay, "lp"),
                                         fld(svf.o.payload, olay, "hp")).as_signed())
                    m.next = 'DROP'
            # --- corrupt: dropout (10 ms fades) ---
            with m.State('DROP'):
                # dropout, or the in2 gate closed: the wet sound fades out (10 ms)
                with m.If(self.drop | (self.gate_en & ~glatch)):
                    m.d.sync += dgain.eq(Mux(dgain > 64, dgain - 64, 0))
                with m.Else():
                    m.d.sync += dgain.eq(Mux(dgain < 32767 - 64, dgain + 64, 32767))
                m.next = 'DROP2'
            with m.State('DROP2'):
                m.d.sync += [ma.eq(w), mb.eq(dgain)]
                m.next = 'DROP3'
            with m.State('DROP3'):
                m.d.sync += [w.eq(mz >> 15), ma.eq(self.dry), mb.eq(in_a)]
                m.next = 'MIX1'
            # --- mix: dry / wet, then the reverb on top ---
            with m.State('MIX1'):
                m.d.sync += [dry_v.eq(mz), ma.eq(self.wet), mb.eq(w)]
                m.next = 'MIX2'
            with m.State('MIX2'):
                m.d.sync += wet_v.eq(mz)
                m.next = 'MIX3'
            with m.State('MIX3'):
                m.d.sync += mix_s.eq((dry_v + wet_v) >> 15)
                m.next = 'MIX4'
            with m.State('MIX4'):
                # verb.out still holds the previous frame; the strobe starts the next one
                m.d.sync += out.eq(_sat16(mix_s + verb.out))
                m.d.comb += [verb.strobe.eq(1), verb.x.eq(w)]
                m.next = 'WRV'
            # --- view line: wet signal (always written, also while frozen) ---
            with m.State('WRV'):
                m.d.comb += [
                    self.dl_wv.payload.as_value().eq(w),
                    self.dl_wv.valid.eq(1),
                ]
                with m.If(self.dl_wv.ready):
                    m.next = 'SPD'
            # --- speed slew + playhead advance + wrap ---
            with m.State('SPD'):
                diff = self.speed - spd
                with m.If((self.slew == 0) | (diff == 0)):
                    m.d.sync += spd.eq(self.speed)
                with m.Elif(diff > 0):
                    m.d.sync += spd.eq(Mux(diff.as_unsigned() > self.slew, spd + self.slew, self.speed))
                with m.Else():
                    m.d.sync += spd.eq(Mux((-diff).as_unsigned() > self.slew, spd - self.slew, self.speed))
                m.next = 'ADV'
            with m.State('ADV'):
                m.d.sync += pos.eq(pos + (spd >> (SF - FRAC)))
                m.next = 'WRAP'
            with m.State('WRAP'):
                full = (slen << FRAC)
                wrapped = Signal()
                with m.If(pos >= full):
                    m.d.sync += pos.eq(pos - full)
                    m.d.comb += wrapped.eq(1)
                with m.Elif(pos < 0):
                    m.d.sync += pos.eq(pos + full)
                    m.d.comb += wrapped.eq(1)
                m.d.comb += ord_rd.addr.eq(Cat(ostep, obank))
                with m.If(wrapped):
                    m.d.sync += [wraps.eq(wraps + 1), wpulse.eq(240)]
                    with m.If(self.apply_wrap):
                        apply_slice(spd < 0)
                    with m.If(self.ord_en):
                        m.d.sync += ostep.eq(Mux(ostep + 1 >= self.ord_len, 0, ostep + 1))
                        m.next = 'WRAPO'
                    with m.Else():
                        m.next = 'WRAP2'
                with m.Else():
                    m.next = 'OUT'
            with m.State('WRAPO'):
                m.d.sync += [start.eq(ord_rd.data[:23]), omute.eq(ord_rd.data[23])]
                m.next = 'WRAP2'
            with m.State('WRAP2'):
                # a new (shorter) slice was taken at the wrap: keep the playhead inside it
                with m.If((pos >= (slen << FRAC)) | (pos < 0)):
                    m.d.sync += pos.eq(Mux(spd < 0, (slen << FRAC) - 1, 0))
                m.next = 'OUT'
            with m.State('OUT'):
                m.d.comb += [
                    self.o.valid.eq(1),
                    self.o.payload.as_value().eq(Cat(
                        out, out,
                        Mux(tpulse != 0, pulse_raw, 0)[:16],
                        Mux(wpulse != 0, pulse_raw, 0)[:16])),
                ]
                with m.If(self.o.ready):
                    with m.If(tpulse != 0):
                        m.d.sync += tpulse.eq(tpulse - 1)
                    with m.If(wpulse != 0):
                        m.d.sync += wpulse.eq(wpulse - 1)
                    m.next = 'IDLE'

        return m


class BenderPeripheral(wiring.Component):

    class Flags(csr.Register, access="rw"):
        freeze:     csr.Field(csr.action.RW, unsigned(1))
        apply_wrap: csr.Field(csr.action.RW, unsigned(1))
        hard_win:   csr.Field(csr.action.RW, unsigned(1))
        filt_mode:  csr.Field(csr.action.RW, unsigned(2))
        drop:       csr.Field(csr.action.RW, unsigned(1))
        sync_en:    csr.Field(csr.action.RW, unsigned(1))
        sync_div:   csr.Field(csr.action.RW, unsigned(8))
        gate_en:    csr.Field(csr.action.RW, unsigned(1))

    class Gain(csr.Register, access="rw"):
        value: csr.Field(csr.action.RW, unsigned(16))

    class UnityGain(csr.Register, access="rw"):
        value: csr.Field(csr.action.RW, unsigned(16), init=32767)

    class Word(csr.Register, access="rw"):
        value: csr.Field(csr.action.RW, unsigned(32))

    class Decimate(csr.Register, access="rw"):
        hold:  csr.Field(csr.action.RW, unsigned(8))
        crush: csr.Field(csr.action.RW, unsigned(16), init=0xFFFF)

    class Drive(csr.Register, access="rw"):
        value: csr.Field(csr.action.RW, unsigned(16), init=256)

    class Filter(csr.Register, access="rw"):
        cutoff: csr.Field(csr.action.RW, unsigned(16))
        reso:   csr.Field(csr.action.RW, unsigned(16))

    class Period(csr.Register, access="rw"):
        value: csr.Field(csr.action.RW, unsigned(32), init=48000)

    class Tick(csr.Register, access="w"):
        now: csr.Field(csr.action.W, unsigned(1))

    class Status(csr.Register, access="r"):
        value: csr.Field(csr.action.R, unsigned(32))

    class OrdCtl(csr.Register, access="rw"):
        en:   csr.Field(csr.action.RW, unsigned(1))
        len:  csr.Field(csr.action.RW, unsigned(5))
        bank: csr.Field(csr.action.RW, unsigned(1))

    class OrdWr(csr.Register, access="w"):
        addr: csr.Field(csr.action.W, unsigned(5))
        data: csr.Field(csr.action.W, unsigned(24))

    class VGain(csr.Register, access="rw"):
        send:  csr.Field(csr.action.RW, unsigned(16))
        decay: csr.Field(csr.action.RW, unsigned(16))

    class VDamp(csr.Register, access="rw"):
        damp: csr.Field(csr.action.RW, unsigned(16), init=32767)

    class VLen(csr.Register, access="rw"):
        a: csr.Field(csr.action.RW, unsigned(12), init=1499)
        b: csr.Field(csr.action.RW, unsigned(12), init=2111)

    class Counts(csr.Register, access="r"):
        ticks: csr.Field(csr.action.R, unsigned(16))
        wraps: csr.Field(csr.action.R, unsigned(16))

    def __init__(self, engine):
        self.engine = engine
        regs = csr.Builder(addr_width=8, data_width=8)
        self._flags    = regs.add("flags",    self.Flags(),     offset=0x00)
        self._dry      = regs.add("dry",      self.Gain(),      offset=0x04)
        self._wet      = regs.add("wet",      self.UnityGain(), offset=0x08)
        self._speed    = regs.add("speed",    self.Word(),      offset=0x0C)
        self._slew     = regs.add("slew",     self.Word(),      offset=0x10)
        self._win      = regs.add("win",      self.Gain(),      offset=0x14)
        self._dec      = regs.add("dec",      self.Decimate(),  offset=0x18)
        self._drive    = regs.add("drive",    self.Drive(),     offset=0x1C)
        self._filter   = regs.add("filter",   self.Filter(),    offset=0x20)
        self._period   = regs.add("period",   self.Period(),    offset=0x24)
        self._tick     = regs.add("tick",     self.Tick(),      offset=0x28)
        self._n_start  = regs.add("n_start",  self.Word(),      offset=0x2C)
        self._n_len    = regs.add("n_len",    self.Word(),      offset=0x30)
        self._n_alen   = regs.add("n_alen",   self.Word(),      offset=0x34)
        self._s_pos    = regs.add("s_pos",    self.Status(),    offset=0x40)
        self._s_age    = regs.add("s_age",    self.Status(),    offset=0x44)
        self._s_speed  = regs.add("s_speed",  self.Status(),    offset=0x48)
        self._s_start  = regs.add("s_start",  self.Status(),    offset=0x4C)
        self._s_len    = regs.add("s_len",    self.Status(),    offset=0x50)
        self._s_alen   = regs.add("s_alen",   self.Status(),    offset=0x54)
        self._s_counts = regs.add("s_counts", self.Counts(),    offset=0x58)
        self._s_edges  = regs.add("s_edges",  self.Status(),    offset=0x5C)
        self._s_intv   = regs.add("s_interval", self.Status(),  offset=0x60)
        self._s_since  = regs.add("s_since",  self.Status(),    offset=0x64)
        self._ord_ctl  = regs.add("ord_ctl",  self.OrdCtl(),    offset=0x68)
        self._ord_wr   = regs.add("ord_wr",   self.OrdWr(),     offset=0x6C)
        self._v_gain   = regs.add("v_gain",   self.VGain(),     offset=0x70)
        self._v_damp   = regs.add("v_damp",   self.VDamp(),     offset=0x74)
        self._v_d01    = regs.add("v_d01",    self.VLen(),      offset=0x78)
        self._v_d23    = regs.add("v_d23",    self.VLen(),      offset=0x7C)
        self._s_gate   = regs.add("s_gate",   self.Status(),    offset=0x80)
        self._bridge = csr.Bridge(regs.as_memory_map())
        super().__init__({
            "bus": In(csr.Signature(addr_width=regs.addr_width, data_width=regs.data_width)),
        })
        self.bus.memory_map = self._bridge.bus.memory_map

    def elaborate(self, platform):
        m = Module()
        m.submodules.bridge = self._bridge
        connect(m, flipped(self.bus), self._bridge.bus)
        e = self.engine
        f = self._flags.f
        m.d.comb += [
            e.freeze.eq(f.freeze.data),
            e.apply_wrap.eq(f.apply_wrap.data),
            e.hard_win.eq(f.hard_win.data),
            e.filt_mode.eq(f.filt_mode.data),
            e.drop.eq(f.drop.data),
            e.sync_en.eq(f.sync_en.data),
            e.sync_div.eq(f.sync_div.data),
            e.gate_en.eq(f.gate_en.data),
            e.dry.eq(self._dry.f.value.data),
            e.wet.eq(self._wet.f.value.data),
            e.speed.eq(self._speed.f.value.data),
            e.slew.eq(self._slew.f.value.data),
            e.win_k.eq(self._win.f.value.data),
            e.hold_n.eq(self._dec.f.hold.data),
            e.crush.eq(self._dec.f.crush.data),
            e.drive.eq(self._drive.f.value.data),
            e.cutoff.eq(self._filter.f.cutoff.data),
            e.reso.eq(self._filter.f.reso.data),
            e.period.eq(self._period.f.value.data),
            e.force_tick.eq(self._tick.f.now.w_stb & self._tick.f.now.w_data),
            e.n_start.eq(self._n_start.f.value.data),
            e.n_len.eq(self._n_len.f.value.data),
            e.n_alen.eq(self._n_alen.f.value.data),
            self._s_pos.f.value.r_data.eq(e.s_pos),
            self._s_age.f.value.r_data.eq(e.s_age),
            self._s_speed.f.value.r_data.eq(e.s_speed),
            self._s_start.f.value.r_data.eq(e.s_start),
            self._s_len.f.value.r_data.eq(e.s_len),
            self._s_alen.f.value.r_data.eq(e.s_alen),
            self._s_counts.f.ticks.r_data.eq(e.s_ticks),
            self._s_counts.f.wraps.r_data.eq(e.s_wraps),
            self._s_edges.f.value.r_data.eq(e.s_edges),
            self._s_intv.f.value.r_data.eq(e.s_interval),
            self._s_since.f.value.r_data.eq(e.s_since),
            self._s_gate.f.value.r_data.eq(e.s_gate),
            e.ord_en.eq(self._ord_ctl.f.en.data),
            e.ord_len.eq(self._ord_ctl.f.len.data),
            e.ord_bank.eq(self._ord_ctl.f.bank.data),
            e.ord_we.eq(self._ord_wr.f.data.w_stb),
            e.ord_waddr.eq(self._ord_wr.f.addr.w_data),
            e.ord_wdata.eq(self._ord_wr.f.data.w_data),
            e.v_send.eq(self._v_gain.f.send.data),
            e.v_decay.eq(self._v_gain.f.decay.data),
            e.v_damp.eq(self._v_damp.f.damp.data),
            e.v_d[0].eq(self._v_d01.f.a.data),
            e.v_d[1].eq(self._v_d01.f.b.data),
            e.v_d[2].eq(self._v_d23.f.a.data),
            e.v_d[3].eq(self._v_d23.f.b.data),
        ]
        return m


class NuffiBenderSoc(TiliquaSoc):

    module_docstring = sys.modules[__name__].__doc__

    bitstream_help = BitstreamHelp(
        brief="v1.1.0 circuit-bent buffer + round view",
        io_left=['audio in', 'gate / clock in', 'cv speed', 'cv slices, touch frz',
                 'audio out', 'audio out', 'clock out', 'repeat, touch: time'],
        io_right=['navigate menu', '', 'video out', '', '', '']
    )

    # Buffers in PSRAM (16 MiB): framebuffer at 0, firmware at 0x200000 (~250 KB),
    # bootinfo in the last 4 KiB. 0x800000..0xBFFFFF is unused since v0.6.0 (mono).
    BUF_SIZE    = 0x200000   # samples (~43.7 s @ 48 kHz), 4 MiB
    BUF_L_START = 0x400000
    VIEW_SIZE   = 0x10000    # samples (~1.4 s) of the output, for the scope ring
    VIEW_START  = 0xC00000
    PERIPH_BASE = 0x00001000

    def __init__(self, **kwargs):
        super().__init__(finalize_csr_bridge=False, **kwargs)

        def line(size, base, name, addr):
            dl = dsp.DelayLine(
                max_delay=size, psram_backed=True,
                addr_width_o=self.psram_periph.bus.addr_width,
                base=base, write_triggers_read=False)
            self.psram_periph.add_master(dl.bus)
            p = delay_line.Peripheral(dl, psram_base=self.psram_base)
            self.csr_decoder.add(p.csr_bus, addr=addr, name=name)
            return dl, p

        self.dl_l, self.dl_l_periph = line(self.BUF_SIZE, self.BUF_L_START, "delayln_l", self.PERIPH_BASE + 0x200)
        self.dl_v, self.dl_v_periph = line(self.VIEW_SIZE, self.VIEW_START, "delayln_v", self.PERIPH_BASE + 0x240)

        self.engine = BenderEngine(self.dl_l)
        self.bender_periph = BenderPeripheral(self.engine)
        self.csr_decoder.add(self.bender_periph.bus, addr=self.PERIPH_BASE, name="bender_periph")

        self.add_rust_constant(f"pub const BUF_SIZE_SAMPLES: usize = 0x{self.BUF_SIZE:x};\n")
        self.add_rust_constant(f"pub const VIEW_SIZE_SAMPLES: usize = 0x{self.VIEW_SIZE:x};\n")
        self.add_rust_constant(f"pub const POS_FRAC_BITS: u32 = {BenderEngine.FRAC};\n")
        self.add_rust_constant(f"pub const SPEED_FRAC_BITS: u32 = {BenderEngine.SPEED_FRAC};\n")

        self.finalize_csr_bridge()

    def elaborate(self, platform):
        m = Module()
        m.submodules.dl_l = self.dl_l
        m.submodules.dl_v = self.dl_v
        m.submodules.dl_l_periph = self.dl_l_periph
        m.submodules.dl_v_periph = self.dl_v_periph
        m.submodules.engine = self.engine
        m.submodules.bender_periph = self.bender_periph

        m.submodules += super().elaborate(platform)

        pmod0 = self.pmod0_periph.pmod
        wiring.connect(m, pmod0.o_cal, self.engine.i)
        wiring.connect(m, self.engine.o, pmod0.i_cal)
        wiring.connect(m, self.engine.dl_w, self.dl_l.i)
        wiring.connect(m, self.engine.dl_wv, self.dl_v.i)

        return m


if __name__ == "__main__":
    this_path = os.path.dirname(os.path.realpath(__file__))
    top_level_cli(NuffiBenderSoc, path=this_path,
                  archiver_callback=lambda archiver: archiver.with_option_storage())
