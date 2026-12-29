use opts::*;
use strum_macros::{EnumIter, IntoStaticStr};
use serde_derive::{Serialize, Deserialize};

#[derive(Default, Clone, Copy, PartialEq, Eq, EnumIter, IntoStaticStr, Serialize, Deserialize)]
#[strum(serialize_all = "SCREAMING-KEBAB-CASE")]
pub enum Page {
    #[default]
    Help,
    Bender,
    Extra,
    View,
}

/// MACRO: BEND / BREAK are automated per clock. MICRO: direct control.
#[derive(Default, Clone, Copy, PartialEq, Eq, EnumIter, IntoStaticStr, Serialize, Deserialize)]
#[strum(serialize_all = "kebab-case")]
pub enum Mode {
    #[default]
    Macro,
    Micro,
}

#[derive(Default, Clone, Copy, PartialEq, Eq, EnumIter, IntoStaticStr, Serialize, Deserialize)]
#[strum(serialize_all = "kebab-case")]
pub enum ClockSrc {
    #[default]
    Internal,
    External,
}

/// What the cable in in1 does.
#[derive(Default, Clone, Copy, PartialEq, Eq, EnumIter, IntoStaticStr, Serialize, Deserialize)]
#[strum(serialize_all = "kebab-case")]
pub enum In1Mode {
    Gate,
    #[default]
    Clock,
    /// a clock with gaps: run on the step behind it
    Grid,
}

/// End-of-chain degradation (CORRUPT).
#[derive(Default, Clone, Copy, PartialEq, Eq, EnumIter, IntoStaticStr, Serialize, Deserialize)]
#[strum(serialize_all = "kebab-case")]
pub enum Corrupt {
    #[default]
    Decimate,
    Dropout,
    Destroy,
    Filter,
}

impl Corrupt {
    pub fn short(self) -> &'static str {
        match self {
            Corrupt::Decimate => "DECIMATE", Corrupt::Dropout => "DROPOUT",
            Corrupt::Destroy => "DESTROY", Corrupt::Filter => "DJ FILTER",
        }
    }
}

/// MICRO mode: what BREAK does.
#[derive(Default, Clone, Copy, PartialEq, Eq, EnumIter, IntoStaticStr, Serialize, Deserialize)]
#[strum(serialize_all = "kebab-case")]
pub enum BreakMode {
    #[default]
    Traverse,
    Silence,
}

/// What the CV on in2 controls (added to the menu value, +5 V = full range).
#[derive(Default, Clone, Copy, PartialEq, Eq, EnumIter, IntoStaticStr, Serialize, Deserialize)]
#[strum(serialize_all = "kebab-case")]
pub enum CvTarget {
    Off,
    Time,
    #[default]
    Slices,
    Mix,
    Speed,
    Chaos,
    Scrub,
    Damage,
    Verb,
    Decay,
    /// latched gate, see `list::CvGate` (last: saved settings keep their meaning)
    Gate,
}

/// In which order the slices of a buffer are played (one step per repeat).
#[derive(Default, Clone, Copy, PartialEq, Eq, EnumIter, IntoStaticStr, Serialize, Deserialize)]
#[strum(serialize_all = "kebab-case")]
pub enum Order {
    #[default]
    Straight,
    Reverse,
    Pingpong,
    Skip,
    Shuffle,
    Random,
}

/// Scenes from the recipes in the manual. Picking one sets all parameters it names.
#[derive(Default, Clone, Copy, PartialEq, Eq, EnumIter, IntoStaticStr, Serialize, Deserialize)]
#[strum(serialize_all = "kebab-case")]
pub enum Preset {
    #[default]
    Init,
    Glitch,
    BrokenCd,
    Tape,
    Oscillator,
    ClkStutter,
    FrzScrub,
}

impl Preset {
    pub fn label(self) -> &'static str {
        match self {
            Preset::Init => "init", Preset::Glitch => "first glitch", Preset::BrokenCd => "broken cd",
            Preset::Tape => "tape machine", Preset::Oscillator => "oscillator",
            Preset::ClkStutter => "clk stutter", Preset::FrzScrub => "frz scrub",
        }
    }

    /// Write this scene into the options (everything else back to its default).
    pub fn apply(self, o: &mut Opts) {
        let pal = o.view.palette.value;
        let trail = o.view.trail.value;
        let (cv2, cv3) = (o.extra.cv2.value, o.extra.cv3.value);
        o.bender = BenderOpts::default();
        o.extra = ExtraOpts::default();
        o.extra.cv2.value = cv2;
        o.extra.cv3.value = cv3;
        o.view.palette.value = pal;
        o.view.trail.value = trail;
        o.extra.preset.value = self;
        let b = &mut o.bender;
        match self {
            Preset::Init => {}
            Preset::Glitch => { b.repeats.value = 30; b.chaos.value = 50; }
            Preset::BrokenCd => {
                b.time.value = 97; b.repeats.value = 20; b.chaos.value = 60;
                b.corrupt.value = 30; b.ctype.value = Corrupt::Dropout;
            }
            Preset::Tape => {
                b.chaos.value = 70; b.corrupt.value = 35; b.ctype.value = Corrupt::Filter;
                o.extra.window.value = 40;
                b.verb.value = 30; b.decay.value = 60;
            }
            Preset::Oscillator => {
                b.time.value = 167; b.repeats.value = 60;
                b.corrupt.value = 30; b.ctype.value = Corrupt::Decimate;
                o.extra.window.value = 0;
            }
            Preset::ClkStutter => {
                o.extra.in1.value = In1Mode::Clock; b.time.value = 100; b.chaos.value = 20;
                o.extra.cv3.value = CvTarget::Slices;
            }
            Preset::FrzScrub => {
                b.freeze.value = true; b.repeats.value = 50;
                b.brk.value = 50; o.extra.window.value = 30;
            }
        }
    }
}

#[derive(Default, Clone, Copy, PartialEq, Eq, EnumIter, IntoStaticStr, Serialize, Deserialize)]
#[strum(serialize_all = "kebab-case")]
pub enum Palette {
    #[default]
    Coral,
    Nuffi,
    Cobalt,
    Ember,
    Phosphor,
}

int_params!(ScrollParams<u8>  { step: 1, min: 0, max: 60 });
// the "knobs": 0..100 %, the centre of the ring shows what they mean
int_params!(KnobParams<u8>    { step: 1, min: 0, max: 100, format: IntFormat::Scaled { divisor: 1, precision: 0, suffix: "%" } });
// TIME has twice the resolution (16 s .. 12.5 ms is a wide range)
int_params!(TimeParams<u8>    { step: 1, min: 0, max: 200 });
int_params!(TrailParams<u8>   { step: 1, min: 1, max: 80 });

button_params!(ToggleButtonParams { mode: ButtonMode::Toggle });
button_params!(OneShotButtonParams { mode: ButtonMode::OneShot });

#[derive(OptionPage, Clone)]
pub struct HelpOpts {
    #[option(0)]
    pub scroll: IntOption<ScrollParams>,
}

#[derive(OptionPage, Clone)]
pub struct BenderOpts {
    #[option(100)]
    pub time: IntOption<TimeParams>,
    #[option(0)]
    pub repeats: IntOption<KnobParams>,
    #[option(100)]
    pub mix: IntOption<KnobParams>,
    /// playback speed: 0 = backwards, 25 % = standing still, 50 % = normal, 100 % = double
    #[option(50)]
    pub speed: IntOption<KnobParams>,
    /// chance per buffer that something is rolled (reverse, octave, jump, stutter, ...)
    #[option(0)]
    pub chaos: IntOption<KnobParams>,
    #[option(0)]
    pub brk: IntOption<KnobParams>,
    #[option(0)]
    pub corrupt: IntOption<KnobParams>,
    #[option]
    pub ctype: EnumOption<Corrupt>,
    #[option]
    pub mode: EnumOption<Mode>,
    #[option(false)]
    pub freeze: ButtonOption<ToggleButtonParams>,
    #[option]
    pub clock: EnumOption<ClockSrc>,
    #[option]
    pub order: EnumOption<Order>,
    #[option(0)]
    pub verb: IntOption<KnobParams>,
    #[option(50)]
    pub decay: IntOption<KnobParams>,
}

#[derive(OptionPage, Clone)]
pub struct ExtraOpts {
    #[option]
    pub preset: EnumOption<Preset>,
    /// glitch windowing: 0 = hard edges (clicks), 100 = fully windowed
    #[option(10)]
    pub window: IntOption<KnobParams>,
    /// MICRO: play backwards
    #[option(false)]
    pub reverse: ButtonOption<ToggleButtonParams>,
    /// MICRO: what BREAK does
    #[option]
    pub bmode: EnumOption<BreakMode>,
    /// what the CV on in2 / in3 controls (in3 unpatched = touch freeze)
    #[option]
    pub in1: EnumOption<In1Mode>,
    #[option(CvTarget::Speed)]
    pub cv2: EnumOption<CvTarget>,
    #[option(CvTarget::Slices)]
    pub cv3: EnumOption<CvTarget>,
    #[option(false)]
    pub save: ButtonOption<OneShotButtonParams>,
    #[option(false)]
    pub wipe: ButtonOption<OneShotButtonParams>,
}

#[derive(OptionPage, Clone)]
pub struct ViewOpts {
    #[option]
    pub palette: EnumOption<Palette>,
    // 64+: slow decay and a long DMA holdoff (low values sweep the framebuffer constantly
    // and starve the CPU, which runs from the same PSRAM)
    #[option(66)]
    pub trail: IntOption<TrailParams>,
}

#[derive(Options, Clone)]
pub struct Opts {
    pub tracker: ScreenTracker<Page>,
    #[page(Page::Help)]
    pub help: HelpOpts,
    #[page(Page::Bender)]
    pub bender: BenderOpts,
    #[page(Page::Extra)]
    pub extra: ExtraOpts,
    #[page(Page::View)]
    pub view: ViewOpts,
}
