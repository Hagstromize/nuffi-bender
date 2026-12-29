# Nuffi Bender 1.1.0: manual

Nuffi Bender is a circuit-bent audio buffer for the apf.audio Tiliqua (hardware
R5), with a round-screen view of what it does to the signal. The mono input is
recorded all the time. Every buffer period the module takes the last TIME seconds
of audio as a new buffer, cuts it into slices and plays one slice over and over.
Speed, direction and slice order are bent by hand, by CV or by chance, and a
damage stage and a reverb finish the sound.

Archive: `nuffi-bender-v1.1.0-r5.tar.gz`. Bootloader name: NUFFI-BENDER.

## Jacks

| Jack | Function |
|------|----------|
| in0 | Audio in (mono). |
| in1 | Gate or clock, set by `in1` on the setup page. Gate (default), latched: each pulse switches the sound on or off; without a cable the sound is always on. Clock: see below. |
| in2 | CV, target selectable (default SPEED). |
| in3 | CV, target selectable (default SLICES). Without a cable, touching the jack freezes the buffer. |
| out0 | Audio out (mono). |
| out1 | The same signal as out0. |
| out2 | Clock out: a pulse for every new buffer. |
| out3 | Repeat trigger: a pulse for every repeat. Without a cable, touch and hold it to time the buffer (see below). |

The encoder (right side of the module) controls the menu. The video output shows
the screen.

## The screen

The outer ring is the captured buffer. One full turn is TIME, 12 o'clock is the
newest audio. The ring is cut into the slices. The lit slice is the one that is
playing, the bright needle is the playhead, its tail shows speed and direction.
Red blocks are silence. In the middle a cassette hub turns with the playback
speed: backwards in reverse, still at speed 0.

The colours are fixed (the Coral palette). The trail is not adjustable.

## Menu

Turn the encoder to pick a row in the list in the centre, press to grab it, turn
to change the value, press again to let go. Turning past DECAY opens the setup
page. The list hides 3 s after the last input; turn or press to bring it back.
While a value is grabbed it stays open.

### Play page

| Row | What it does |
|-----|--------------|
| preset (title) | Picks a scene that sets all parameters it names (see Scenes). |
| time | Length of the buffer, 16 s down to 12.5 ms (exponential, 201 steps). |
| mix | Dry/wet. At 0 % only the dry signal is heard (a reverb tail rings out); with freeze on, 0 % plays fully wet. |
| slices | Number of slices the buffer is cut into, 1 to 64, finer at the bottom. |
| speed | Playback speed by hand: 0 % backwards, 25 % still, 50 % normal, 100 % double. Snaps onto 0 and 1x. |
| chaos | Chance per buffer that the module rolls the dice: reverse, octave jumps, tape stops, slice jumps, stutter, silence. The last roll is shown. |
| scrub | Picks the slice by hand. |
| damage | Amount of the damage stage (type on the setup page). |
| order | In which order the slices of a buffer play, one step per repeat: straight, reverse, pingpong, skip, shuffle, random. |
| verb | Reverb level. It follows the wet share of mix. |
| decay | Reverb decay. |

### Setup page

| Row | What it does |
|-----|--------------|
| type | The damage type: decimate, dropout, destroy or DJ filter. |
| window | Glitch windowing: 0 gives hard edges (clicks), 100 % fully windowed slices. |
| freeze | Holds the current buffer. Press toggles it. |
| in1 | What in1 is: gate or clock. |
| in2 | What the CV on in2 controls: off, time, slices, mix, speed, chaos, scrub, damage, verb or decay. |
| in3 | The same for in3. |
| save | Press to store all settings in flash. The row shows "saved" or "failed". |

A CV is added to the menu value, +5 V is the full range of the knob. A target
with a cable in its jack is not changed by CHAOS rolls, ORDER or the freeze mix.

### Scenes

The preset title row sets a whole scene. Everything else goes back to its default
first, only the CV targets stay.
`in1` goes back to gate, except in clk stutter.

| Scene | Idea |
|-------|------|
| init | All defaults. |
| first glitch | Slices 30 %, chaos 50 %. |
| broken cd | Buffer of about 0.5 s, slices 20 %, chaos 60 %, damage 30 % with the dropout type. |
| tape machine | Chaos 70 %, damage 35 % with the DJ filter, window 40 %, reverb 30 % with decay 60 %. |
| oscillator | Buffer of about 40 ms, slices 60 %, damage 30 % with decimate, window 0 %. |
| clk stutter | in1 as clock at x1 (about 0.45 s without a clock), chaos 20 %, in3 on slices. |
| frz scrub | Frozen buffer, slices 50 %, scrub 50 %, window 30 %. |

## Timing the buffer by hand

Touch out3 (no cable in it) and hold: a stopwatch runs while you touch. Let go
and the held time becomes TIME (nearest step), if you held it for 0.2 s or more,
up to 16 s.

## Following a clock

Set `in1` to clock and patch a clock into in1. TIME then picks the ratio to the
clock: /16, /8, /4, /2, x1, x2, x3, x4, x8. The gate is off, the sound stays on.
Without a cable TIME is a length in seconds again.

## Saving

Press `save` on the setup page. The settings load again at the next start. The
palette is always Coral.

## Tips

- Gate on in1 plus a short TIME gives stutters that follow a sequencer.
- Patch a CV to in3 and set its target to SLICES for slices that move with the
  patch, or to SCRUB to play through a buffer.
- If the sound seems silent, check in1: a cable there is a latched gate, and a
  pulse switches the sound off.
