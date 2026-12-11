use super::parse::le32;

/// A channel of the FL project as read.
#[derive(Debug, Clone, Default)]
pub struct FlpChannel {
    pub index: u32,
    pub name: String,
    /// FL's own plugin name ("FLEX", "Sytrus", "Fruity Wrapper" for VST), empty for samplers.
    pub plugin: String,
    pub kind: ChannelKind,
    pub sample: Option<String>,
    pub enabled: bool,
    pub data: Vec<u8>,
    pub color: Option<u32>,
    /// 0..12800 as FL keeps them (pan 6400 = centre, volume 10000 = default).
    pub pan: Option<u32>,
    pub volume: Option<u32>,
    /// The VST plugin of a "Fruity Wrapper" channel.
    pub vst: Option<FlpVst>,
    /// The instrument made from this channel, if any.
    pub instrument: Option<u64>,
    /// DirectWave: the program file (.dwp) it plays, by name.
    pub dwp: Option<String>,
    /// The mixer insert it plays into (FL: the channel's FX number).
    pub insert: Option<u32>,
    /// The channel's Pitch knob in cents (FL: ±range, default ±200).
    pub pitch: i32,
    /// Sampler time stretching (FL: the channel's sample settings).
    pub stretch: Option<FlpStretch>,
    /// An automation channel's points: beats since the previous point,
    /// value 0..1, tension of the curve into this point.
    pub points: Vec<(f64, f32, f32)>,
}

/// A sampler channel's stretch settings (event 215).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct FlpStretch {
    /// Pitch shift in cents.
    pub pitch: i32,
    /// Time multiplier as `10000 · log2(ratio)`.
    pub multiplier: i32,
    /// -1 Stretch, 0 Resample, 1.. the élastique/slice/auto modes.
    pub mode: i32,
}

impl FlpStretch {
    /// The pitch a sampler plays it at, in cents. Resample changes speed and
    /// pitch together (the multiplier is a pitch too); the other modes keep
    /// time, which a sampler cannot, so only their pitch is kept.
    pub fn cents(&self) -> f64 {
        if self.mode == 0 {
            self.pitch as f64 + 0.12 * self.multiplier as f64
        } else {
            self.pitch as f64
        }
    }
}

impl FlpChannel {
    pub fn in_native_bridge(&self) -> bool {
        self.kind == ChannelKind::Generator
            && self.vst.is_none()
            && (self.plugin.eq_ignore_ascii_case("FLEX")
                || self.plugin.eq_ignore_ascii_case("Sakura"))
    }

    /// A generator that plays inside FL Studio VSTi, which reads the
    /// channel's own settings (its pitch knob among them).
    pub fn in_fl_vsti(&self) -> bool {
        self.kind == ChannelKind::Generator
            && self.vst.is_none()
            && self.dwp.is_none()
            && !self.plugin.eq_ignore_ascii_case("FLEX")
            && !matches!(self.plugin.as_str(), "MIDI out" | "Fruity Wrapper")
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub enum ChannelKind {
    #[default]
    Sampler,
    Generator,
    Layer,
    Automation,
    Other(u32),
}

/// A VST hosted in FL's wrapper, with its state in KeyFrameXL's format.
#[derive(Debug, Clone, Default)]
pub struct FlpVst {
    pub name: String,
    pub vendor: String,
    /// The plugin file as FL saw it (Windows path).
    pub path: String,
    pub vst3: bool,
    /// VST2: `KFV2C` + the plugin's chunk (as the program stores VST2
    /// state); VST3: the component state (what the VST3 host restores).
    pub state: Vec<u8>,
}

/// Records of FL's VST wrapper data: `u32 id, u64 length, data`.
fn wrapper_records(d: &[u8], from: usize) -> Vec<(u32, &[u8])> {
    let mut out = Vec::new();
    let mut p = from;
    while p + 12 <= d.len() {
        let id = le32(d, p);
        let n = d
            .get(p + 4..p + 12)
            .map_or(0, |b| u64::from_le_bytes(b.try_into().unwrap_or([0; 8])))
            as usize;
        let Some(data) = d.get(p + 12..p + 12 + n) else {
            break;
        };
        out.push((id, data));
        p += 12 + n;
    }
    out
}

/// The VST in a "Fruity Wrapper" channel's plugin data (event 213): 54 name,
/// 55 path, 56 vendor, 50 kind (8 = VST3), 53 state. FL wraps the state:
/// VST2 as 21 header bytes (the chunk's length at byte 9), then the chunk;
/// VST3 as a version and records of their own, 3 being the component state.
pub(super) fn wrapper_vst(d: &[u8]) -> Option<FlpVst> {
    let recs = wrapper_records(d, 4);
    let get = |id: u32| recs.iter().find(|(i, _)| *i == id).map(|(_, v)| *v);
    let latin = |b: &[u8]| {
        b.iter()
            .map(|&c| c as char)
            .collect::<String>()
            .trim_end_matches('\0')
            .to_string()
    };
    let name = latin(get(54)?);
    let vst3 = get(50).and_then(|k| k.first()) == Some(&8);
    let raw = get(53).unwrap_or_default();
    let state = if vst3 {
        wrapper_records(raw, 4)
            .into_iter()
            .find(|(i, _)| *i == 3)
            .map(|(_, v)| v.to_vec())
            .unwrap_or_default()
    } else {
        let n = raw
            .get(9..17)
            .map_or(0, |b| u64::from_le_bytes(b.try_into().unwrap_or([0; 8])))
            as usize;
        raw.get(21..21 + n)
            .map(|chunk| [b"KFV2C".as_slice(), chunk].concat())
            .unwrap_or_default()
    };
    Some(FlpVst {
        name,
        vendor: get(56).map(latin).unwrap_or_default(),
        path: get(55).map(latin).unwrap_or_default(),
        vst3,
        state,
    })
}

/// The first ".dwp" file name in a DirectWave channel's plugin data.
pub(super) fn dwp_name(d: &[u8]) -> Option<String> {
    let at = d.windows(4).position(|w| w.eq_ignore_ascii_case(b".dwp"))?;
    let start = d[..at]
        .iter()
        .rposition(|b| !(b.is_ascii_graphic() || *b == b' ') || *b == b'\\' || *b == b'/')
        .map_or(0, |i| i + 1);
    let name = String::from_utf8_lossy(&d[start..at + 4])
        .trim()
        .to_string();
    (name.len() > 4).then_some(name)
}
