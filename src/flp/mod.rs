//! FL Studio projects (`.flp`), read-only: tempo, meter, channels, patterns
//! with their notes, and the playlist become a KeyFrameXL song.
//!
//! The format is an event stream ("FLhd" header, then "FLdt"): each event is
//! an id byte and a value whose size the id gives (0-63 byte, 64-127 word,
//! 128-191 dword, 192-255 varint-length data). Ids and record layouts follow
//! FL Studio 2025 files and the open PyFLP project; older playlist records
//! are told apart by size.
//!
//! The report lists settings that need FL Studio or an approximation.

mod automation;
mod channels;
#[cfg(test)]
mod corpus_dump;
mod host;
mod mixer;
mod parse;
mod playlist;
mod read;
mod report;
mod samples;
#[cfg(test)]
mod tests;

pub use channels::{ChannelKind, FlpChannel, FlpStretch, FlpVst};
pub use host::{FL_VSTI_HEADER, channel_flp, fl_vsti_state, native_host_flp, solo_channel_flp};
pub use mixer::{
    FlpInsert, FlpSlot, PLUGIN_KEY, channel_key, mixer_key, native_effect, resolve_plugin_keys,
};
pub use read::read_flp;
pub use report::FlpReport;
pub use samples::{
    AudioSlice, AudioSlices, find_file, resolve_native_path, resolve_path, slice_preset,
};
