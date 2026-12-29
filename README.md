# Nuffi Bender

Circuit-bent audio buffer with a round-screen view, as a custom bitstream for the
[apf.audio Tiliqua](https://github.com/apfaudio/tiliqua) (hardware R5).

Version **1.2.0**.

Nuffi Bender records the signal on `in0` continuously. Every buffer period a new
buffer is taken, the last TIME seconds of audio, cut into slices. One slice plays
over and over. Speed, direction, order and chance (CHAOS) bend the playback, DAMAGE
degrades it, and a reverb sits behind it. The round video output shows the buffer
as a ring with the playing slice and the playhead. Two CV inputs with selectable
targets (one of them a latched gate), a clock input with a grid mode for clocks
with gaps, touch freeze, a touch stopwatch for the buffer time and a
clock output are built in.

## Install

The release archive `nuffi-bender-v1.2.0-r5.tar.gz` goes into one of the Tiliqua's
8 bitstream slots.

- Web flasher: open
  [apfaudio.github.io/tiliqua-webflash](https://apfaudio.github.io/tiliqua-webflash)
  in Chrome, choose the archive and a free slot.
- Command line, from the `gateware` folder of the Tiliqua repository:
  `pdm flash archive nuffi-bender-v1.2.0-r5.tar.gz --slot 6`

Then pick NUFFI-BENDER in the bootloader menu.

## Manual

The full manual is in [docs/manual.md](docs/manual.md).

## Source code

Nuffi Bender is built inside the
[apfaudio/tiliqua](https://github.com/apfaudio/tiliqua) source tree, based on
upstream commit `c9efdf7`.

- `src/nuffibender/`: gateware (`top.py`), Rust firmware (`fw/`) and tests.
- `src/tiliqua.patch`: the changes to upstream files (menu UI, option
  persistence, build alias).
- `LICENSE` (and `src/LICENSE`): CERN-OHL-S-2.0, the same licence as upstream.

### Build

With the upstream toolchain set up, from this repository's root:

```sh
git clone https://github.com/apfaudio/tiliqua.git ../tiliqua
git -C ../tiliqua checkout c9efdf7
git -C ../tiliqua apply "$PWD/src/tiliqua.patch"
cp -r src/nuffibender ../tiliqua/gateware/src/top/
cd ../tiliqua/gateware
git submodule update --init --recursive
pdm install
pdm nuffibender build --name NUFFI-BENDER
```

If a clock misses timing, rerun place-and-route with another nextpnr `--seed`.

### Tests

From the `gateware` folder (the test is a plain script, not pytest):

```sh
pdm run python src/top/nuffibender/test/test_engine.py
```

The Rust control logic has host tests: `rustc --test --edition 2021
src/top/nuffibender/fw/src/list.rs -o /tmp/list_test && /tmp/list_test`, and
the same with `clock.rs`.

## Licence

CERN-OHL-S-2.0, see [LICENSE](LICENSE). Nuffi Bender builds on the Tiliqua SoC
and DSP library by Seb Holzapfel (apf.audio).

## How it was made

Nuffi Bender was developed with the help of Claude (Anthropic), an AI assistant.
It lives outside the upstream Tiliqua repository, which asks that AI-written
code stays out of its shared libraries and documentation.
