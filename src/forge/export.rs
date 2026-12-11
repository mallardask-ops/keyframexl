//! Files for a game: a sound and its variations as `name_01.wav`,
//! `name_02.wav`… (16/24-bit WAV or OGG), trimmed (except seamless loops),
//! optionally peak- or LUFS-normalized, at 44.1 or 48 kHz. Supports WYSIWYG
//! export of pre-auditioned variations and multi-channel Sound Pack batch export.

use super::{ForgePatch, Rendered, mutate};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileFormat {
    /// 16-bit PCM: every engine reads it.
    Wav,
    /// 24-bit PCM: studio mastering / high headroom.
    Wav24,
    /// Ogg Vorbis: small, what most engines stream.
    Ogg,
}

impl FileFormat {
    pub fn ext(self) -> &'static str {
        match self {
            FileFormat::Wav | FileFormat::Wav24 => "wav",
            FileFormat::Ogg => "ogg",
        }
    }
}

/// Output loudness target during export.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Loudness {
    /// Keep each sound's authored mix level (preserves UI vs Weapon balance).
    #[default]
    AsMixed,
    /// Normalize peak amplitude to target dBFS (e.g. −1.0 dB).
    PeakDb(f32),
    /// Normalize approximate integrated loudness to target LUFS (e.g. −14.0 LUFS),
    /// soft-clamped below −0.5 dBFS peak to prevent clipping.
    Lufs(f32),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Options {
    /// How many files: the sound itself, then variations of it.
    pub count: usize,
    pub format: FileFormat,
    /// 44_100 or 48_000.
    pub rate: u32,
    /// Legacy peak-normalize flag (−1 dBFS). Honoured when `loudness` is `AsMixed`.
    pub normalize: bool,
    /// Explicit loudness mode (`AsMixed`, `PeakDb`, `Lufs`).
    pub loudness: Loudness,
    /// Left and right averaged into one channel (positioned sounds in a game).
    pub mono: bool,
    /// File names start with this ("jump" → jump_01.wav).
    pub stem: String,
    /// Filename template without extension (`{name}` and `{nn}` / `{n}` placeholders).
    pub template: String,
    /// Seeds the variations.
    pub seed: u64,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            count: 5,
            format: FileFormat::Wav,
            rate: 48_000,
            normalize: false,
            loudness: Loudness::AsMixed,
            mono: false,
            stem: "sound".into(),
            template: "{name}_{nn}".into(),
            seed: 1,
        }
    }
}

impl Options {
    fn effective_loudness(&self) -> Loudness {
        match self.loudness {
            Loudness::AsMixed if self.normalize => Loudness::PeakDb(-1.0),
            other => other,
        }
    }
}

/// A file-name stem from a sound's name: lower case, `_` for spaces and
/// anything a file system or game engine might trip on.
pub fn stem_of(name: &str) -> String {
    let mut s = String::new();
    for c in name.trim().chars().flat_map(char::to_lowercase) {
        if c.is_alphanumeric() || c == '-' {
            s.push(c);
        } else if !s.ends_with('_') {
            s.push('_');
        }
    }
    let s = s.trim_matches('_').to_string();
    if s.is_empty() { "sound".into() } else { s }
}

/// Format an output filename from stem, 1-based index, template and extension.
pub fn format_filename(stem: &str, index_1based: usize, template: &str, ext: &str) -> String {
    let safe_stem = stem_of(stem);
    let tpl = if template.trim().is_empty() {
        "{name}_{nn}"
    } else {
        template.trim()
    };
    let rendered = tpl
        .replace("{name}", &safe_stem)
        .replace("{nn}", &format!("{index_1based:02}"))
        .replace("{n}", &index_1based.to_string());
    let clean = stem_of(&rendered);
    format!("{clean}.{ext}")
}

/// The patches an export writes: the sound as it is, then `count - 1` variations.
pub fn patches(p: &ForgePatch, opt: &Options) -> Vec<ForgePatch> {
    let mut v = vec![p.clone()];
    v.extend(mutate::variations(
        p,
        opt.count.saturating_sub(1),
        opt.seed,
        mutate::VARIATION,
    ));
    v.truncate(opt.count.max(1));
    v
}

/// Render and write every file into `dir`. Returns the paths written.
pub fn export(p: &ForgePatch, dir: &Path, opt: &Options) -> Result<Vec<PathBuf>, String> {
    export_patches(&patches(p, opt), dir, opt)
}

/// Sound-pack manifest format (`manifest.json` beside the audio files).
pub const PACK_FORMAT: u32 = 1;
/// License line written into every pack manifest and README.
pub const PACK_LICENSE: &str =
    "Royalty-free: use in commercial and non-commercial projects, with or without attribution.";

/// One exported audio file in a [`PackManifest`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PackFile {
    pub file: String,
    /// 1-based variation index (`_01`, `_02`, …).
    pub index: usize,
    pub frames: usize,
    pub duration_s: f64,
    /// Peak level in dBFS, rounded to 0.1 dB (`-120.0` for silence).
    pub peak_db: f32,
    /// Approximate integrated loudness in LUFS, rounded to 0.1 dB.
    pub lufs: f32,
}

/// One sound (a channel and its variations) in a [`PackManifest`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PackSound {
    pub name: String,
    pub stem: String,
    /// Recipe category label, or `"Custom"` for sounds made from scratch.
    pub category: String,
    pub seamless_loop: bool,
    pub files: Vec<PackFile>,
}

/// A sound pack's inventory (`manifest.json`), written beside the audio files
/// on every folder export. Sounds and files are sorted, so exporting the same
/// pack twice yields byte-identical manifests.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PackManifest {
    pub format: u32,
    pub app: String,
    pub app_version: String,
    pub pack: String,
    /// `"wav16"`, `"wav24"` or `"ogg"`.
    pub format_kind: String,
    pub sample_rate: u32,
    pub channels: u32,
    /// `"as-mixed"`, `"peak -1.0 dBFS"` or `"-14.0 LUFS"`.
    pub loudness: String,
    pub license: String,
    pub sounds: Vec<PackSound>,
}

impl PackManifest {
    /// The `manifest.json` in `dir`, if present and readable.
    pub fn load(dir: &Path) -> Option<PackManifest> {
        let text = std::fs::read_to_string(dir.join("manifest.json")).ok()?;
        serde_json::from_str::<PackManifest>(&text).ok()
    }
}

/// One file just written by [`write_patches`], with its measured levels.
struct Written {
    name: String,
    stem: String,
    category: String,
    seamless_loop: bool,
    file: PackFile,
}

fn format_kind(format: FileFormat) -> &'static str {
    match format {
        FileFormat::Wav => "wav16",
        FileFormat::Wav24 => "wav24",
        FileFormat::Ogg => "ogg",
    }
}

fn loudness_label(opt: &Options) -> String {
    match opt.effective_loudness() {
        Loudness::AsMixed => "as-mixed".into(),
        Loudness::PeakDb(db) => format!("peak {db:.1} dBFS"),
        Loudness::Lufs(lufs) => format!("{lufs:.1} LUFS"),
    }
}

/// The recipe category a patch name belongs to, or `"Custom"`.
fn category_of(name: &str) -> String {
    let stem = stem_of(name);
    super::recipes::Recipe::ALL
        .iter()
        .find(|recipe| recipe.label() == name || recipe.stem() == stem)
        .map_or_else(
            || "Custom".to_string(),
            |recipe| recipe.category().label().to_string(),
        )
}

fn round1(v: f32) -> f32 {
    (v * 10.0).round() / 10.0
}

/// `(peak dBFS, integrated LUFS)` of finished frames, rounded to 0.1 dB.
fn measure(frames: &[[f32; 2]], rate: u32) -> (f32, f32) {
    let peak = frames
        .iter()
        .map(|f| f[0].abs().max(f[1].abs()))
        .fold(0.0, f32::max);
    let peak_db = if peak <= 1e-6 {
        -120.0
    } else {
        round1(20.0 * peak.log10())
    };
    let lufs = round1(super::render::integrated_lufs(frames, rate));
    (peak_db, lufs)
}

/// Render and write every patch; the manifest is built by the caller.
fn write_patches(list: &[ForgePatch], dir: &Path, opt: &Options) -> Result<Vec<Written>, String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let mut out = Vec::new();
    for (i, patch) in list.iter().enumerate() {
        let rendered = super::render::render(patch);
        let frames = finish(&rendered, opt);
        let fname = format_filename(&opt.stem, i + 1, &opt.template, opt.format.ext());
        let path = dir.join(&fname);
        write_audio(&path, &frames, opt)?;
        let (peak_db, lufs) = measure(&frames, opt.rate);
        out.push(Written {
            name: patch.name.clone(),
            stem: stem_of(&opt.stem),
            category: category_of(&patch.name),
            seamless_loop: rendered.seamless_loop,
            file: PackFile {
                file: fname,
                index: i + 1,
                frames: frames.len(),
                duration_s: frames.len() as f64 / opt.rate.max(1) as f64,
                peak_db,
                lufs,
            },
        });
    }
    Ok(out)
}

/// Group written files into a sorted [`PackManifest`] named `pack`.
fn build_manifest(pack: &str, written: &[Written], opt: &Options) -> PackManifest {
    let mut by_stem: BTreeMap<String, PackSound> = BTreeMap::new();
    for w in written {
        let sound = by_stem.entry(w.stem.clone()).or_insert_with(|| PackSound {
            name: w.name.clone(),
            stem: w.stem.clone(),
            category: w.category.clone(),
            seamless_loop: w.seamless_loop,
            files: Vec::new(),
        });
        sound.files.push(w.file.clone());
    }
    let mut sounds: Vec<PackSound> = by_stem.into_values().collect();
    for sound in &mut sounds {
        sound
            .files
            .sort_by(|a, b| a.index.cmp(&b.index).then_with(|| a.file.cmp(&b.file)));
    }
    sounds.sort_by(|a, b| a.stem.cmp(&b.stem).then_with(|| a.name.cmp(&b.name)));
    PackManifest {
        format: PACK_FORMAT,
        app: crate::project_io::APP_ID.to_string(),
        app_version: crate::version::VERSION.to_string(),
        pack: pack.to_string(),
        format_kind: format_kind(opt.format).to_string(),
        sample_rate: opt.rate,
        channels: if opt.mono { 1 } else { 2 },
        loudness: loudness_label(opt),
        license: PACK_LICENSE.to_string(),
        sounds,
    }
}

/// The human-readable summary that travels beside `manifest.json`.
pub fn pack_readme(m: &PackManifest) -> String {
    let mut text = format!(
        "KeyFrameXL sound pack\n\
         =====================\n\n\
         Pack: {} (made with {} {}, pack format {})\n\
         Audio: {} · {} Hz · {} channel(s) · loudness: {}\n\n",
        m.pack,
        m.app,
        m.app_version,
        m.format,
        m.format_kind,
        m.sample_rate,
        m.channels,
        m.loudness
    );
    text.push_str(&format!("Sounds: {}\n", m.sounds.len()));
    for sound in &m.sounds {
        let mode = if sound.seamless_loop {
            " (seamless loop)"
        } else {
            ""
        };
        text.push_str(&format!("\n{} [{}]{mode}\n", sound.name, sound.category));
        for f in &sound.files {
            text.push_str(&format!(
                "  {}  {:.2} s · peak {:.1} dBFS · {:.1} LUFS\n",
                f.file, f.duration_s, f.peak_db, f.lufs
            ));
        }
    }
    text.push_str(&format!(
        "\nLicense: {}\n\n\
         Made with KeyFrameXL {}. Audio was rendered exactly as auditioned;\n\
         variation files of one sound share the same authored level unless a\n\
         loudness target above says otherwise.\n",
        m.license, m.app_version
    ));
    text
}

/// Write `manifest.json` and `README.txt` describing `m` into `dir`.
pub fn write_pack_manifest(dir: &Path, m: &PackManifest) -> Result<Vec<PathBuf>, String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let json = serde_json::to_string_pretty(m).map_err(|e| e.to_string())?;
    let manifest_path = dir.join("manifest.json");
    std::fs::write(&manifest_path, format!("{json}\n"))
        .map_err(|e| format!("{}: {e}", manifest_path.display()))?;
    let readme_path = dir.join("README.txt");
    std::fs::write(&readme_path, pack_readme(m))
        .map_err(|e| format!("{}: {e}", readme_path.display()))?;
    Ok(vec![manifest_path, readme_path])
}

/// WYSIWYG export: render and write the exact approved patches into `dir`,
/// plus the pack `manifest.json` and `README.txt`.
pub fn export_patches(
    list: &[ForgePatch],
    dir: &Path,
    opt: &Options,
) -> Result<Vec<PathBuf>, String> {
    let written = write_patches(list, dir, opt)?;
    let manifest = build_manifest(&stem_of(&opt.stem), &written, opt);
    write_pack_manifest(dir, &manifest)?;
    Ok(written.iter().map(|w| dir.join(&w.file.file)).collect())
}

/// Batch Sound Pack export: export multiple `(stem, approved_patches)` channels
/// into `dir` using shared format/rate/loudness settings, plus one
/// `manifest.json` and `README.txt` describing the whole pack.
pub fn export_sound_pack(
    channels: &[(String, Vec<ForgePatch>)],
    dir: &Path,
    opt: &Options,
) -> Result<Vec<PathBuf>, String> {
    let mut written = Vec::new();
    for (stem, list) in channels {
        if list.is_empty() {
            continue;
        }
        let mut ch_opt = opt.clone();
        ch_opt.stem = stem.clone();
        written.extend(write_patches(list, dir, &ch_opt)?);
    }
    let manifest = build_manifest(&stem_of(&opt.stem), &written, opt);
    write_pack_manifest(dir, &manifest)?;
    Ok(written.iter().map(|w| dir.join(&w.file.file)).collect())
}

fn write_audio(path: &Path, frames: &[[f32; 2]], opt: &Options) -> Result<(), String> {
    match opt.format {
        FileFormat::Wav if opt.mono => write_mono_wav(path, frames, opt.rate, 16),
        FileFormat::Wav => {
            crate::render::write_wav_at(path, frames, crate::render::Format::Wav16, true, opt.rate)
        }
        FileFormat::Wav24 if opt.mono => write_mono_wav(path, frames, opt.rate, 24),
        FileFormat::Wav24 => {
            crate::render::write_wav_at(path, frames, crate::render::Format::Wav24, false, opt.rate)
        }
        FileFormat::Ogg => write_ogg(path, frames, opt.rate, opt.mono),
    }
}

/// The rendered sound as the file gets it: silence trimmed from the front
/// (unless seamless loop), resampled, mono-folded, and loudness-matched.
pub fn finish(r: &Rendered, opt: &Options) -> Vec<[f32; 2]> {
    let first = if r.seamless_loop {
        0
    } else {
        r.frames
            .iter()
            .position(|f| f[0].abs().max(f[1].abs()) > 1e-3)
            .unwrap_or(0)
    };
    let mut frames = resample(&r.frames[first..], r.rate, opt.rate);
    if opt.mono {
        for f in &mut frames {
            let m = (f[0] + f[1]) * 0.5;
            *f = [m, m];
        }
    }
    match opt.effective_loudness() {
        Loudness::AsMixed => {}
        Loudness::PeakDb(target_db) => {
            let peak = frames
                .iter()
                .map(|f| f[0].abs().max(f[1].abs()))
                .fold(0.0, f32::max);
            if peak > 1e-6 {
                let target = 10f32.powf(target_db.clamp(-24.0, 0.0) / 20.0);
                let g = target / peak;
                for f in &mut frames {
                    f[0] *= g;
                    f[1] *= g;
                }
            }
        }
        Loudness::Lufs(target_lufs) => {
            let cur = super::render::integrated_lufs(&frames, opt.rate);
            if cur > -90.0 {
                let mut g = 10f32.powf((target_lufs.clamp(-36.0, -4.0) - cur) / 20.0);
                let peak = frames
                    .iter()
                    .map(|f| f[0].abs().max(f[1].abs()))
                    .fold(0.0, f32::max);
                // Guard against clipping above −0.5 dBFS.
                if peak * g > 0.944 {
                    g = 0.944 / peak.max(1e-6);
                }
                for f in &mut frames {
                    f[0] *= g;
                    f[1] *= g;
                }
            }
        }
    }
    frames
}

/// Windowed-sinc (Lanczos, 16 lobes) rate conversion; a copy when the rates match.
pub fn resample(frames: &[[f32; 2]], from: u32, to: u32) -> Vec<[f32; 2]> {
    if from == to || frames.is_empty() {
        return frames.to_vec();
    }
    const A: f64 = 16.0;
    let step = from as f64 / to as f64;
    // Going down, the filter narrows to the new Nyquist.
    let cut = (to as f64 / from as f64).min(1.0);
    let n = ((frames.len() as f64) / step).floor() as usize;
    let sinc = |x: f64| {
        if x.abs() < 1e-9 {
            1.0
        } else {
            let px = std::f64::consts::PI * x;
            px.sin() / px
        }
    };
    (0..n)
        .map(|i| {
            let c = i as f64 * step;
            let reach = (A / cut).ceil() as isize;
            let base = c.floor() as isize;
            let mut acc = [0.0f64; 2];
            for k in base - reach + 1..=base + reach {
                if k < 0 || k as usize >= frames.len() {
                    continue;
                }
                let x = (c - k as f64) * cut;
                if x.abs() >= A {
                    continue;
                }
                let w = cut * sinc(x) * sinc(x / A);
                let f = frames[k as usize];
                acc[0] += f[0] as f64 * w;
                acc[1] += f[1] as f64 * w;
            }
            [acc[0] as f32, acc[1] as f32]
        })
        .collect()
}

/// One channel, 16- or 24-bit PCM (the left of `frames`, already the mix).
fn write_mono_wav(path: &Path, frames: &[[f32; 2]], rate: u32, bits: u16) -> Result<(), String> {
    let err = |e: hound::Error| format!("{}: {e}", path.display());
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: rate,
        bits_per_sample: bits,
        sample_format: hound::SampleFormat::Int,
    };
    let mut w = hound::WavWriter::create(path, spec).map_err(err)?;
    if bits == 24 {
        for f in frames {
            w.write_sample((f[0].clamp(-1.0, 1.0) * 8_388_607.0).round() as i32)
                .map_err(err)?;
        }
    } else {
        for f in frames {
            w.write_sample((f[0].clamp(-1.0, 1.0) * 32767.0).round() as i16)
                .map_err(err)?;
        }
    }
    w.finalize().map_err(err)
}

pub(crate) fn write_ogg(
    path: &Path,
    frames: &[[f32; 2]],
    rate: u32,
    mono: bool,
) -> Result<(), String> {
    use std::num::{NonZeroU8, NonZeroU32};
    let err = |e: vorbis_rs::VorbisError| format!("{}: {e}", path.display());
    let file = std::fs::File::create(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut enc = vorbis_rs::VorbisEncoderBuilder::new_with_serial(
        NonZeroU32::new(rate).ok_or("bad sample rate")?,
        NonZeroU8::new(if mono { 1 } else { 2 }).unwrap(),
        std::io::BufWriter::new(file),
        // A fixed stream serial: the same sound writes the same file.
        0x4B46_584C,
    )
    .build()
    .map_err(err)?;
    for chunk in frames.chunks(4096) {
        let l: Vec<f32> = chunk.iter().map(|f| f[0]).collect();
        if mono {
            enc.encode_audio_block([l]).map_err(err)?;
        } else {
            let r: Vec<f32> = chunk.iter().map(|f| f[1]).collect();
            enc.encode_audio_block([l, r]).map_err(err)?;
        }
    }
    enc.finish().map_err(err)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::recipes::Recipe;
    use super::*;

    #[test]
    fn stems_are_file_safe() {
        assert_eq!(stem_of("UI click"), "ui_click");
        assert_eq!(stem_of("  Boss / Roar!! "), "boss_roar");
        assert_eq!(stem_of("Стрибок 2"), "стрибок_2");
        assert_eq!(stem_of("///"), "sound");
    }

    #[test]
    fn five_different_files_in_each_format() {
        let dir = tempfile::tempdir().unwrap();
        for (format, rate) in [
            (FileFormat::Wav, 44_100),
            (FileFormat::Wav24, 48_000),
            (FileFormat::Ogg, 48_000),
        ] {
            let opt = Options {
                format,
                rate,
                stem: "Step".into(),
                ..Options::default()
            };
            let paths = export(&Recipe::Step.patch(), dir.path(), &opt).unwrap();
            assert_eq!(paths.len(), 5);
            assert!(paths[0].ends_with(format!("step_01.{}", format.ext())));
            let bytes: Vec<Vec<u8>> = paths.iter().map(|p| std::fs::read(p).unwrap()).collect();
            for (i, b) in bytes.iter().enumerate() {
                assert!(b.len() > 1000);
                assert!(!bytes[..i].contains(b), "file {i} repeats an earlier one");
            }
        }
        let r = hound::WavReader::open(dir.path().join("step_01.wav")).unwrap();
        assert_eq!(r.spec().sample_rate, 48_000);
        assert_eq!(r.spec().bits_per_sample, 24);
        assert_eq!(r.spec().channels, 2);
    }

    #[test]
    fn normalising_peaks_just_under_full_scale() {
        let r = super::super::render::render(&Recipe::UiClick.patch());
        let opt = Options {
            normalize: true,
            ..Options::default()
        };
        let f = finish(&r, &opt);
        let peak = f
            .iter()
            .map(|f| f[0].abs().max(f[1].abs()))
            .fold(0.0, f32::max);
        assert!((peak - 0.891).abs() < 2e-3);
        // Starts on the sound, not on silence.
        assert!(f[0][0].abs() > 1e-3 || f[0][1].abs() > 1e-3);
    }

    #[test]
    fn lufs_normalization_and_sound_pack_export_work() {
        let r = super::super::render::render(&Recipe::Hum.patch());
        let opt = Options {
            loudness: Loudness::Lufs(-16.0),
            ..Options::default()
        };
        let f = finish(&r, &opt);
        let lufs = super::super::render::integrated_lufs(&f, opt.rate);
        assert!((lufs - (-16.0)).abs() < 1.0, "got {lufs} LUFS");

        let dir = tempfile::tempdir().unwrap();
        let pack = vec![
            ("Jump".into(), vec![Recipe::Jump.patch()]),
            (
                "Coin".into(),
                vec![
                    Recipe::Coin.patch(),
                    mutate::variation_at(&Recipe::Coin.patch(), 1, 7, 0.2),
                ],
            ),
        ];
        let paths = export_sound_pack(&pack, dir.path(), &Options::default()).unwrap();
        assert_eq!(paths.len(), 3);
        assert!(dir.path().join("jump_01.wav").is_file());
        assert!(dir.path().join("coin_01.wav").is_file());
        assert!(dir.path().join("coin_02.wav").is_file());
    }

    #[test]
    fn a_set_keeps_its_levels_and_mono_is_one_channel() {
        let peak = |r: Recipe| {
            let f = finish(
                &super::super::render::render(&r.patch()),
                &Options::default(),
            );
            f.iter()
                .map(|f| f[0].abs().max(f[1].abs()))
                .fold(0.0, f32::max)
        };
        let (click, shot) = (peak(Recipe::UiClick), peak(Recipe::Shot));
        assert!(
            shot > 2.0 * click,
            "a click ({click}) sits well under a shot ({shot})"
        );
        let dir = tempfile::tempdir().unwrap();
        let opt = Options {
            count: 1,
            mono: true,
            stem: "hover".into(),
            ..Options::default()
        };
        export(&Recipe::Lib(0).patch(), dir.path(), &opt).unwrap();
        let r = hound::WavReader::open(dir.path().join("hover_01.wav")).unwrap();
        assert_eq!(r.spec().channels, 1);
        let ogg = Options {
            format: FileFormat::Ogg,
            ..opt
        };
        export(&Recipe::Lib(0).patch(), dir.path(), &ogg).unwrap();
        assert!(dir.path().join("hover_01.ogg").is_file());
    }

    #[test]
    fn sound_pack_writes_a_deterministic_manifest_and_readme() {
        let opt = Options {
            stem: "testpack".into(),
            loudness: Loudness::PeakDb(-1.0),
            ..Options::default()
        };
        let pack = vec![
            ("Jump".into(), vec![Recipe::Jump.patch()]),
            (
                "Coin".into(),
                vec![
                    Recipe::Coin.patch(),
                    mutate::variation_at(&Recipe::Coin.patch(), 1, 7, 0.2),
                ],
            ),
        ];
        let dir_a = tempfile::tempdir().unwrap();
        let dir_b = tempfile::tempdir().unwrap();
        let paths_a = export_sound_pack(&pack, dir_a.path(), &opt).unwrap();
        export_sound_pack(&pack, dir_b.path(), &opt).unwrap();
        assert_eq!(paths_a.len(), 3);

        let manifest_path = dir_a.path().join("manifest.json");
        let readme_path = dir_a.path().join("README.txt");
        assert!(manifest_path.is_file() && readme_path.is_file());
        // Same pack, same bytes: manifests sort their sounds and files.
        assert_eq!(
            std::fs::read(&manifest_path).unwrap(),
            std::fs::read(dir_b.path().join("manifest.json")).unwrap()
        );
        assert_eq!(
            std::fs::read(&readme_path).unwrap(),
            std::fs::read(dir_b.path().join("README.txt")).unwrap()
        );

        let manifest = PackManifest::load(dir_a.path()).expect("manifest parses");
        assert_eq!(manifest.format, PACK_FORMAT);
        assert_eq!(manifest.app, crate::project_io::APP_ID);
        assert_eq!(manifest.app_version, crate::version::VERSION);
        assert_eq!(manifest.pack, "testpack");
        assert_eq!(manifest.format_kind, "wav16");
        assert_eq!(manifest.sample_rate, 48_000);
        assert_eq!(manifest.channels, 2);
        assert_eq!(manifest.loudness, "peak -1.0 dBFS");
        assert_eq!(manifest.license, PACK_LICENSE);
        let stems: Vec<&str> = manifest.sounds.iter().map(|s| s.stem.as_str()).collect();
        assert_eq!(stems, ["coin", "jump"], "sounds sorted by stem");
        let coin = &manifest.sounds[0];
        assert_eq!(coin.category, "Pickups");
        assert_eq!(coin.files.len(), 2);
        assert_eq!(coin.files[0].file, "coin_01.wav");
        assert_eq!(coin.files[1].index, 2);
        for f in coin.files.iter().chain(&manifest.sounds[1].files) {
            assert!(dir_a.path().join(&f.file).is_file());
            assert!(f.frames > 0 && f.duration_s > 0.0);
            assert!(
                (f.peak_db + 1.0).abs() < 0.2,
                "normalized peak: {}",
                f.peak_db
            );
            assert!(f.lufs > -50.0 && f.lufs <= 0.0, "loudness: {}", f.lufs);
        }
        // The pretty JSON round-trips through the same struct.
        let text = std::fs::read_to_string(&manifest_path).unwrap();
        let reparsed: PackManifest = serde_json::from_str(&text).unwrap();
        assert_eq!(reparsed, manifest);

        let readme = std::fs::read_to_string(&readme_path).unwrap();
        for needle in [
            "testpack",
            crate::version::VERSION,
            "coin_01.wav",
            "coin_02.wav",
            "jump_01.wav",
            "Pickups",
            "peak -1.0 dBFS",
            "48000",
            PACK_LICENSE,
        ] {
            assert!(
                readme.contains(needle),
                "README lacks {needle:?}:\n{readme}"
            );
        }
        assert!(PackManifest::load(&dir_a.path().join("missing")).is_none());
    }

    #[test]
    fn single_sound_export_also_writes_manifest() {
        let dir = tempfile::tempdir().unwrap();
        let opt = Options {
            count: 2,
            stem: "step".into(),
            ..Options::default()
        };
        let paths = export(&Recipe::Step.patch(), dir.path(), &opt).unwrap();
        assert_eq!(paths.len(), 2, "returned paths stay the audio files");
        let manifest = PackManifest::load(dir.path()).expect("manifest parses");
        assert_eq!(manifest.sounds.len(), 1);
        assert_eq!(manifest.sounds[0].stem, "step");
        assert_eq!(manifest.sounds[0].category, "Footsteps");
        assert_eq!(manifest.sounds[0].files.len(), 2);
        assert!(dir.path().join("README.txt").is_file());
    }

    #[test]
    fn resampling_keeps_a_tone() {
        let tone: Vec<[f32; 2]> = (0..48_000)
            .map(|i| {
                let v = (i as f32 * 1000.0 * std::f32::consts::TAU / 48_000.0).sin() * 0.5;
                [v, v]
            })
            .collect();
        let out = resample(&tone, 48_000, 44_100);
        assert!((out.len() as i64 - 44_100).abs() <= 1);
        // Same frequency: zero crossings per second stay ~2000.
        let crossings = out[1000..43_000]
            .windows(2)
            .filter(|w| (w[0][0] < 0.0) != (w[1][0] < 0.0))
            .count() as f64
            / (42_000.0 / 44_100.0);
        assert!((crossings - 2000.0).abs() < 10.0, "{crossings}");
        let peak = out[1000..43_000]
            .iter()
            .map(|f| f[0].abs())
            .fold(0.0, f32::max);
        assert!((peak - 0.5).abs() < 0.01, "{peak}");
    }
}
