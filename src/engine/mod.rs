//! Voice engine: block rendering with stateful voices. The audio callback and
//! the offline export run this same code, so what you hear is what you export.
//!
//! Each block: collect the hits (drum steps, note starts) that fall inside it,
//! render the running voices up to each hit, start the hit's voices, continue.
//! Voices own their time, sample position, filter state and envelopes, so a
//! release rings across the loop seam without any special case.

mod automation;
mod mixer;
mod plugins;
mod process;
mod voices;

#[cfg(test)]
mod mixer_tests;
#[cfg(test)]
mod plugin_tests;
#[cfg(test)]
mod tests;

pub use automation::{LiveParam, MAX_LIVE_PARAMS};
pub use mixer::{MAX_TAPS, SCOPE_LEN, Scope, Tap};
pub use plugins::MAX_PLUGINS;
pub(crate) use process::Hit;
pub use process::render;
pub use voices::LIVE;

use crate::sequence::seconds_per_step;
use automation::LiveCtl;
use automation::MAX_LIVE_CTL;
use mixer::{MAX_SAMPLER_FX, MAX_SYNTH_FX, MAX_TRIGGER_STATES, ProgFxDsp, SamplerFx, SynthFx};
use voices::{MAX_PHRASES, MAX_VOICES, PhraseVoice, Voice};

pub struct Engine {
    rate: f64,
    pub(crate) clip_output: bool,
    /// Song-mode tempo map as frames (None: one tempo, the old formulas).
    /// Rebuilt only when the map changes; lookups never allocate.
    tempo: Option<crate::tempo::TempoTable>,
    block_at: u64,
    block_wrap: Option<(usize, u64)>,
    tempo_key: u64,
    /// Seconds per step at the playhead this block (map tempo).
    sps_block: f64,
    tables: &'static crate::synth::TableBank,
    voices: Vec<Voice>,
    hits: Vec<Hit>,
    /// Last key per instrument, for mono glide.
    last_key: Vec<(u64, u8)>,
    next_note: u64,
    transport: (bool, u64, u64),
    /// Frames rendered since the engine started (song clock for Free Run LFOs).
    clock: u64,
    /// One stereo buffer per mixer track (0 = Master) for the current block.
    buses: Vec<Vec<f32>>,
    /// Inserts in processing order (each after the inserts that feed it), and
    /// a done flag per insert: sized with the buses, reused every block.
    mix_order: Vec<usize>,
    mix_done: Vec<bool>,
    /// Unmixed inserts that still send into each insert (routing order).
    mix_feeds: Vec<u32>,
    /// Effect state per mixer track and slot.
    fx: Vec<Vec<Option<crate::fx::FxState>>>,
    /// Built-in strip EQ per mixer track.
    eq: Vec<Option<crate::fx::FxState>>,
    /// Fader gains reached at the end of the last block (smoothing).
    gain_state: Vec<Option<[f32; 2]>>,
    /// Wet/dry mix reached at the end of the last block per effect slot
    /// (`track * FX_SLOTS + slot`), for the ~5 ms mix smoother.
    fx_mix_state: Vec<Option<f32>>,
    /// The hosted plugin each slot's mix smoother last saw: a swap resets it.
    fx_mix_plugin: Vec<Option<u64>>,
    /// Smoothed built-in effect parameters per effect slot. An empty value
    /// list means "not started": the next block snaps to its target. The
    /// vectors are reserved in `grow_buses` and never freed on the audio
    /// thread (a reset only clears them).
    fx_param_state: Vec<Option<(crate::fx::FxKind, Vec<f32>)>>,
    /// Post-fader peak per mixer track for the last block.
    peaks: Vec<f32>,
    scratch: Vec<f32>,
    /// Extra output pairs of a multi-out plugin, `frames * 2` apart.
    extra: Vec<f32>,
    /// Latency compensation (PDC): the built-in instruments' share of each
    /// bus, delayed to the slowest plugin instrument (`src_latency`) …
    bus_pdc: Vec<crate::plugin::Pdc>,
    /// … and each insert's output, delayed to the slowest effect chain.
    track_pdc: Vec<crate::plugin::Pdc>,
    /// Each insert's effect latency this block.
    fx_latency: Vec<usize>,
    src_latency: usize,
    fx_latency_max: usize,
    /// Synth channels with their own effects: their voices render here, the
    /// chain runs once per block, then the result joins the channel's bus.
    synth_fx: Vec<SynthFx>,
    /// Live MIDI controllers per synth channel (sized once: no allocation).
    ctl: Vec<LiveCtl>,
    /// Gain reduction in dB of each built-in effect slot this block
    /// (`track * FX_SLOTS + slot`), for the compressor's meter.
    reduction: Vec<f32>,
    /// Armed mixer tracks being recorded: post-fader frames go to each tap.
    taps: Vec<Tap>,
    /// The track an open EQ is analysing.
    scope: std::sync::Arc<Scope>,
    /// Dedicated post-fader Master scope for the transport deck oscilloscope / spectrum.
    master_scope: std::sync::Arc<Scope>,
    /// Hosted plugins (instruments and effects), installed from the UI thread.
    plugins: Vec<crate::plugin::Instance>,
    /// Block offset and engine frame of the hit being triggered (plugin events).
    cursor: usize,
    hit_clock: u64,
    /// Transport handed to plugins for the current block.
    plugin_transport: crate::plugin::Transport,
    /// Automation values for the current block (song mode), reserved up front.
    auto: Vec<crate::automation::ValueAt>,
    /// An automated effect's parameters for one process call.
    auto_params: Vec<f32>,
    /// Live overrides from the UI (`link::ParamReceiver`): a fader or effect
    /// knob moved while the song plays or sits stopped. Automation wins over
    /// them; a newer song snapshot supersedes them (`clear_live_params`).
    live_params: Vec<LiveParam>,
    /// Rendered singing the UI side publishes; read without locking.
    pub vocal: std::sync::Arc<arc_swap::ArcSwap<crate::vocal::VocalMap>>,
    /// Lyric hash (`vocal::lyric_hash`) the next live vocal note sings; 0 = the channel's default.
    pub live_lyric: std::sync::Arc<std::sync::atomic::AtomicU64>,
    phrases: Vec<PhraseVoice>,
    hit_skip: usize,
    /// The transport mode of the hits being triggered (which vocal placements apply).
    vocal_song_mode: bool,
    /// Sampler channels with program effects (see `SamplerFx`).
    sampler_fx: Vec<SamplerFx>,
    /// Round robin: (channel, trigger group, notes counted, last zone played).
    trigger_state: Vec<(u64, u8, u32, u32)>,
    /// Mixer or synth effect tails still ringing while the transport is stopped.
    fx_ringing: bool,
    /// Quiet frames elapsed since the last dry input or audible effect output.
    fx_quiet: u64,
    /// Lazily synced hit index for offline `process` calls.
    hit_index: crate::hit_index::HitIndex,
    /// `true` once `reserve` ran (RT audio mode: never allocate in `process`).
    reserved: bool,
    /// Offline only: interleaved samples added to Master this block, the
    /// other tracks' sum in a multi-core export (`process_master_input`).
    master_input: Vec<f32>,
}

impl Engine {
    pub fn new(rate: u32) -> Self {
        static TABLES: std::sync::OnceLock<crate::synth::TableBank> = std::sync::OnceLock::new();
        Self {
            rate: rate as f64,
            clip_output: true,
            tables: TABLES.get_or_init(crate::synth::TableBank::new),
            voices: Vec::with_capacity(MAX_VOICES),
            hits: Vec::with_capacity(256),
            last_key: Vec::with_capacity(32),
            next_note: 0,
            transport: (false, 0, 0),
            clock: 0,
            buses: Vec::new(),
            mix_order: Vec::new(),
            mix_done: Vec::new(),
            mix_feeds: Vec::new(),
            fx: Vec::new(),
            gain_state: Vec::new(),
            fx_mix_state: Vec::new(),
            fx_mix_plugin: Vec::new(),
            fx_param_state: Vec::new(),
            eq: Vec::new(),
            peaks: Vec::new(),
            scratch: Vec::new(),
            extra: Vec::new(),
            bus_pdc: Vec::new(),
            track_pdc: Vec::new(),
            fx_latency: Vec::new(),
            src_latency: 0,
            fx_latency_max: 0,
            reduction: Vec::new(),
            ctl: Vec::with_capacity(MAX_LIVE_CTL),
            synth_fx: (0..MAX_SYNTH_FX)
                .map(|_| SynthFx {
                    inst: None,
                    buf: Vec::new(),
                    states: Vec::with_capacity(crate::synth::FX_KINDS.len()),
                })
                .collect(),
            taps: Vec::with_capacity(MAX_TAPS),
            scope: Default::default(),
            master_scope: Default::default(),
            plugins: Vec::with_capacity(MAX_PLUGINS),
            cursor: 0,
            hit_clock: 0,
            plugin_transport: crate::plugin::Transport {
                rate,
                tempo: 120.0,
                playing: false,
                frame: 0,
            },
            tempo: None,
            block_at: 0,
            block_wrap: None,
            tempo_key: 0,
            sps_block: seconds_per_step(120.0),
            auto: Vec::with_capacity(128),
            auto_params: Vec::with_capacity(64),
            live_params: Vec::new(),
            vocal: std::sync::Arc::new(arc_swap::ArcSwap::from_pointee(
                crate::vocal::VocalMap::default(),
            )),
            live_lyric: Default::default(),
            phrases: Vec::with_capacity(MAX_PHRASES),
            hit_skip: 0,
            vocal_song_mode: false,
            sampler_fx: (0..MAX_SAMPLER_FX)
                .map(|_| SamplerFx {
                    inst: None,
                    buf: Vec::new(),
                    ringing: false,
                    quiet: 0,
                    dsp: ProgFxDsp::new(rate as f64),
                })
                .collect(),
            trigger_state: Vec::with_capacity(MAX_TRIGGER_STATES),
            fx_ringing: false,
            fx_quiet: 0,
            hit_index: crate::hit_index::HitIndex::default(),
            reserved: false,
            master_input: Vec::new(),
        }
    }
}
