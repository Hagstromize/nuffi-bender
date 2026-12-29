//! Radial option selector: the entries run around the outer edge of the round screen.
//! Turn the encoder = move the selection, press = grab (turn changes the value, press again
//! lets go). `MORE` opens a second ring with the rarely used options.

use opts::OptionTrait;
use crate::options::*;
use crate::list;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Entry {
    Time, Rpt, Mix, Bend, Brk, Corr, Ctyp, Mode, Frz, Clk, More,
    Win, Rev, Bmod, Cv, Palt, Tral, Rset, Save, Wipe, Help, Back, Pset, Ord, Verb, Dcy, Cv3, Chaos, In1,
}

pub const RING1: [Entry; 11] = [
    Entry::Time, Entry::Rpt, Entry::Mix, Entry::Bend, Entry::Brk, Entry::Corr,
    Entry::Ctyp, Entry::Mode, Entry::Frz, Entry::Clk, Entry::More,
];
pub const RING2: [Entry; 11] = [
    Entry::Win, Entry::Rev, Entry::Bmod, Entry::Cv, Entry::Palt, Entry::Tral,
    Entry::Rset, Entry::Save, Entry::Wipe, Entry::Help, Entry::Back,
];

impl Entry {
    pub fn label(self) -> &'static str {
        match self {
            Entry::Time => "TIME", Entry::Rpt => "RPT", Entry::Mix => "MIX", Entry::Bend => "BEND",
            Entry::Brk => "BRK", Entry::Corr => "CORR", Entry::Ctyp => "TYPE", Entry::Mode => "MODE",
            Entry::Frz => "FRZ", Entry::Clk => "CLK", Entry::More => "MORE",
            Entry::Win => "WIN", Entry::Rev => "REV", Entry::Bmod => "BMOD", Entry::Cv => "CV",
            Entry::Palt => "PALT", Entry::Tral => "TRAL", Entry::Rset => "RSET", Entry::Save => "SAVE",
            Entry::Wipe => "WIPE", Entry::Help => "HELP", Entry::Back => "BACK", Entry::Pset => "PSET", Entry::Ord => "ORD", Entry::Verb => "VERB", Entry::Dcy => "DCY", Entry::Cv3 => "CV3", Entry::Chaos => "CHAO", Entry::In1 => "IN1",
        }
    }

    /// Long name for the centre.
    pub fn title(self) -> &'static str {
        match self {
            Entry::Time => "time", Entry::Rpt => "repeats", Entry::Mix => "mix", Entry::Bend => "bend",
            Entry::Brk => "break", Entry::Corr => "corrupt", Entry::Ctyp => "corrupt type", Entry::Mode => "mode",
            Entry::Frz => "freeze", Entry::Clk => "clock", Entry::More => "more...",
            Entry::Win => "glitch window", Entry::Rev => "reverse (micro)", Entry::Bmod => "break (micro)",
            Entry::Cv => "in2 controls", Entry::Palt => "palette", Entry::Tral => "trail",
            Entry::Rset => "reset all", Entry::Save => "save", Entry::Wipe => "wipe", Entry::Help => "help",
            Entry::Back => "back", Entry::Pset => "preset", Entry::Ord => "order", Entry::Verb => "verb", Entry::Dcy => "decay", Entry::Cv3 => "in3 controls", Entry::Chaos => "chaos", Entry::In1 => "in1 is",
        }
    }

    /// Internal steps per encoder tick while grabbed.
    pub fn tick_mul(self) -> i32 {
        match self {
            Entry::Time => 2,
            e if e.is_numeric() => 2,
            _ => 1,
        }
    }

    pub fn is_numeric(self) -> bool {
        matches!(self, Entry::Time | Entry::Rpt | Entry::Mix | Entry::Bend | Entry::Brk | Entry::Corr
            | Entry::Win | Entry::Tral | Entry::Verb | Entry::Dcy | Entry::Chaos)
    }

    pub fn opt_ref<'a>(self, o: &'a Opts) -> Option<&'a dyn OptionTrait> {
        Some(match self {
            Entry::Time => &o.bender.time as &dyn OptionTrait,
            Entry::Rpt => &o.bender.repeats, Entry::Mix => &o.bender.mix, Entry::Bend => &o.bender.speed, Entry::Chaos => &o.bender.chaos,
            Entry::Brk => &o.bender.brk, Entry::Corr => &o.bender.corrupt, Entry::Ctyp => &o.bender.ctype,
            Entry::Mode => &o.bender.mode, Entry::Frz => &o.bender.freeze, Entry::Clk => &o.bender.clock,
            Entry::Win => &o.extra.window, Entry::Rev => &o.extra.reverse, Entry::Bmod => &o.extra.bmode,
            Entry::In1 => &o.extra.in1, Entry::Cv => &o.extra.cv2, Entry::Cv3 => &o.extra.cv3, Entry::Ord => &o.bender.order, Entry::Verb => &o.bender.verb, Entry::Dcy => &o.bender.decay, Entry::Save => &o.extra.save, Entry::Wipe => &o.extra.wipe,
            Entry::Palt => &o.view.palette, Entry::Tral => &o.view.trail, Entry::Pset => &o.extra.preset,
            Entry::More | Entry::Help | Entry::Back | Entry::Rset => return None,
        })
    }

    pub fn opt_mut<'a>(self, o: &'a mut Opts) -> Option<&'a mut dyn OptionTrait> {
        Some(match self {
            Entry::Time => &mut o.bender.time as &mut dyn OptionTrait,
            Entry::Rpt => &mut o.bender.repeats, Entry::Mix => &mut o.bender.mix, Entry::Bend => &mut o.bender.speed, Entry::Chaos => &mut o.bender.chaos,
            Entry::Brk => &mut o.bender.brk, Entry::Corr => &mut o.bender.corrupt, Entry::Ctyp => &mut o.bender.ctype,
            Entry::Mode => &mut o.bender.mode, Entry::Frz => &mut o.bender.freeze, Entry::Clk => &mut o.bender.clock,
            Entry::Win => &mut o.extra.window, Entry::Rev => &mut o.extra.reverse, Entry::Bmod => &mut o.extra.bmode,
            Entry::In1 => &mut o.extra.in1, Entry::Cv => &mut o.extra.cv2, Entry::Cv3 => &mut o.extra.cv3, Entry::Ord => &mut o.bender.order, Entry::Verb => &mut o.bender.verb, Entry::Dcy => &mut o.bender.decay, Entry::Save => &mut o.extra.save, Entry::Wipe => &mut o.extra.wipe,
            Entry::Palt => &mut o.view.palette, Entry::Tral => &mut o.view.trail, Entry::Pset => &mut o.extra.preset,
            Entry::More | Entry::Help | Entry::Back | Entry::Rset => return None,
        })
    }
}

/// How long (ms) the centre keeps showing the value after the last turn / press.
pub const SHOW_MS: u32 = 4000;

pub struct Radial {
    pub more: bool,
    pub sel: usize,
    pub edit: bool,
    pub last: u32,
    /// RSET pressed: the main loop does the work
    pub action: Option<Entry>,
}

impl Radial {
    pub const fn new() -> Self {
        Self { more: false, sel: 0, edit: false, last: 0u32.wrapping_sub(SHOW_MS), action: None }
    }

    pub fn entries(&self) -> &'static [Entry] {
        if self.more { &RING2 } else { &RING1 }
    }

    pub fn current(&self) -> Entry {
        self.entries()[self.sel.min(self.entries().len() - 1)]
    }

    pub fn active(&self, now: u32) -> bool {
        self.edit || now.wrapping_sub(self.last) < SHOW_MS
    }

    pub fn input(&mut self, opts: &mut Opts, ticks: i32, btn: bool, now: u32) {
        if ticks == 0 && !btn {
            return;
        }
        self.last = now;
        if opts.tracker.page.value == Page::Help {
            if btn {
                opts.tracker.page.value = Page::Bender;
            }
            return;
        }
        if self.edit {
            let mul = self.current().tick_mul();
            if let Some(o) = self.current().opt_mut(opts) {
                for _ in 0..(ticks.max(0) * mul) { o.tick_up(); }
                for _ in 0..((-ticks).max(0) * mul) { o.tick_down(); }
            }
            if btn {
                self.edit = false;
            }
            return;
        }
        let n = self.entries().len() as i32;
        self.sel = (self.sel as i32 + ticks).rem_euclid(n) as usize;
        if btn {
            match self.current() {
                Entry::More => { self.more = true; self.sel = 0; }
                Entry::Back => { self.more = false; self.sel = RING1.len() - 1; }
                Entry::Help => { opts.tracker.page.value = Page::Help; }
                e @ Entry::Rset => { self.action = Some(e); }
                e => {
                    if let Some(o) = e.opt_mut(opts) {
                        if !o.button_press() {
                            self.edit = true;
                        }
                    }
                }
            }
        }
    }
}

/// Direct control: the encoder moves through the list in the centre. Turn = select, press =
/// grab, turn = change, press = let go. Freeze and save react to the press itself.
/// Page 1 (preset + 11 rows) plays, page 2 (from `Ctyp` on) is the setup page.
pub const LIST: [Entry; 18] = [
    Entry::Pset, Entry::Time, Entry::Mix, Entry::Rpt, Entry::Bend, Entry::Chaos, Entry::Brk, Entry::Corr, Entry::Ord, Entry::Verb, Entry::Dcy,
    Entry::Ctyp, Entry::Win, Entry::Frz, Entry::In1, Entry::Cv, Entry::Cv3, Entry::Save,
];

pub struct ListSel {
    pub sel: usize,
    pub edit: bool,
    /// time (ms) of the last encoder input; 0 at start, so the list shows after boot
    pub last: u32,
}

impl ListSel {
    pub const fn new() -> Self { Self { sel: 0, edit: false, last: 0 } }

    pub fn visible(&self, now: u32) -> bool {
        list::visible(self.edit, now, self.last)
    }

    pub fn input(&mut self, opts: &mut Opts, ticks: i32, btn: bool, now: u32) {
        if ticks != 0 || btn {
            self.last = now;
        }
        let s = list::step(self.sel, self.edit, ticks, btn, LIST.len(),
                           |i| matches!(LIST[i], Entry::Frz | Entry::Save));
        self.sel = s.sel;
        self.edit = s.edit;
        let e = LIST[self.sel];
        if let Some(o) = e.opt_mut(opts) {
            let mul = e.tick_mul();
            for _ in 0..(s.apply.max(0) * mul) { o.tick_up(); }
            for _ in 0..((-s.apply).max(0) * mul) { o.tick_down(); }
            if s.press { o.button_press(); }
        }
    }
}
