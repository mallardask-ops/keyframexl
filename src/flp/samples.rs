/// The part of a sample an audio clip plays, in seconds into the sample.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct AudioSlice {
    pub start: f64,
    /// Where the clip's window ends; kept only for a fade-out to end there.
    pub end: Option<f64>,
    pub fade_in: f64,
    pub fade_out: f64,
}

impl AudioSlice {
    pub fn at(start: f64) -> Self {
        Self {
            start,
            ..Default::default()
        }
    }

    pub(super) fn same(&self, o: &Self) -> bool {
        let near = |a: f64, b: f64| (a - b).abs() < 1e-4;
        near(self.start, o.start)
            && near(self.end.unwrap_or(-1.0), o.end.unwrap_or(-1.0))
            && near(self.fade_in, o.fade_in)
            && near(self.fade_out, o.fade_out)
    }
}

/// How a sampler's audio clips cut its sample, and its pitch.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AudioSlices {
    /// Index 0 is the whole sample (key 60); index k plays slice k on key
    /// 60 + k.
    pub slices: Vec<AudioSlice>,
    /// FL's stretch pitch, in cents.
    pub tune_cents: f64,
}

/// A file named `name` under `root` (any depth, case ignored).
pub fn find_file(root: &std::path::Path, name: &str) -> Option<std::path::PathBuf> {
    let want = name.to_lowercase();
    let mut dirs = vec![root.to_path_buf()];
    while let Some(dir) = dirs.pop() {
        for e in std::fs::read_dir(&dir).ok()?.flatten() {
            let p = e.path();
            if p.is_dir() {
                dirs.push(p);
            } else if e.file_name().to_string_lossy().to_lowercase() == want {
                return Some(p);
            }
        }
    }
    None
}

/// Resolve an FL Studio path natively (without a Wine prefix): expands
/// `%FLStudioFactoryData%` and `%FLStudioUserData%`, normalizes separators,
/// and returns the path if it exists on disk.
pub fn resolve_native_path(
    fl_path: &str,
    fl_install: Option<&std::path::Path>,
    user_data: Option<&std::path::Path>,
) -> Option<std::path::PathBuf> {
    let lower = fl_path.to_ascii_lowercase();
    let candidate = if lower.starts_with("%flstudiofactorydata%") {
        let mut p = fl_install?.to_path_buf();
        let rest = &fl_path["%FLStudioFactoryData%".len()..];
        for seg in rest.split(['\\', '/']).filter(|s| !s.is_empty()) {
            p.push(seg);
        }
        p
    } else if lower.starts_with("%flstudiouserdata%") {
        let mut p = user_data?.to_path_buf();
        let rest = &fl_path["%FLStudioUserData%".len()..];
        for seg in rest.split(['\\', '/']).filter(|s| !s.is_empty()) {
            p.push(seg);
        }
        p
    } else if cfg!(target_os = "windows") {
        std::path::PathBuf::from(fl_path.replace('/', "\\"))
    } else {
        std::path::PathBuf::from(fl_path.replace('\\', "/"))
    };
    candidate.exists().then_some(candidate)
}

/// Where a path FL saved lives on this computer: FL's variables
/// (`%FLStudioFactoryData%` = the FL install, `%FLStudioUserData%` = the user's
/// Image-Line folder) and native Windows drives (or Wine `dosdevices` on Linux).
pub fn resolve_path(
    fl_path: &str,
    prefix: &std::path::Path,
    fl_install: Option<&std::path::Path>,
) -> Option<std::path::PathBuf> {
    #[cfg(target_os = "windows")]
    {
        let _ = prefix;
        let user_data = dirs::document_dir().map(|d| d.join("Image-Line"));
        resolve_native_path(fl_path, fl_install, user_data.as_deref())
    }
    #[cfg(not(target_os = "windows"))]
    {
        let user = std::env::var("USER").unwrap_or_default();
        let mut s = fl_path.replace('/', "\\");
        let lower = s.to_ascii_lowercase();
        if lower.starts_with("%flstudiofactorydata%") {
            let install = fl_install?.to_string_lossy().into_owned();
            s = format!("{install}{}", &s["%FLStudioFactoryData%".len()..]);
        } else if lower.starts_with("%flstudiouserdata%") {
            s = format!(
                "C:\\users\\{user}\\Documents\\Image-Line{}",
                &s["%FLStudioUserData%".len()..]
            );
        }
        let unix = if s.starts_with('/') {
            std::path::PathBuf::from(s.replace('\\', "/"))
        } else {
            let (drive, rest) = s.split_once(':')?;
            let root = match drive.to_ascii_lowercase().as_str() {
                "z" => std::path::PathBuf::from("/"),
                d => prefix.join("dosdevices").join(format!("{d}:")),
            };
            root.join(rest.trim_start_matches('\\').replace('\\', "/"))
        };
        if unix.exists() {
            return Some(unix);
        }
        // Wine paths are case-insensitive: find each part ignoring case.
        let mut found = std::path::PathBuf::from("/");
        for part in unix.components().skip(1) {
            let want = part.as_os_str().to_string_lossy().to_lowercase();
            let next = std::fs::read_dir(&found)
                .ok()?
                .flatten()
                .find(|e| e.file_name().to_string_lossy().to_lowercase() == want)?;
            found = next.path();
        }
        Some(found)
    }
}

/// An imported audio clip channel's sample, cut at the clip start points
/// (from `FlpReport::audio_slices`): key 60 plays it from the beginning, key
/// 60 + k from start point k, all at the channel's stretch pitch.
pub fn slice_preset(
    mut preset: crate::sequence::SamplePreset,
    slices: &AudioSlices,
) -> crate::sequence::SamplePreset {
    let whole = [AudioSlice::at(0.0)];
    let cuts: &[AudioSlice] = if slices.slices.is_empty() {
        &whole
    } else {
        &slices.slices
    };
    let Some(first) = preset.zones.first().cloned() else {
        return preset;
    };
    if preset.zones.len() != 1 {
        return preset;
    }
    preset.zones.clear();
    for (k, cut) in cuts.iter().enumerate().take(68) {
        let mut z = first.clone();
        let key = 60 + k as u8;
        (z.root, z.low, z.high) = (key, key, key);
        let frames = |s: f64| (s * z.sample_rate as f64) as usize;
        z.offset = frames(cut.start).min(z.end.saturating_sub(1));
        if let Some(end) = cut.end {
            z.end = frames(end).clamp(z.offset + 1, z.end);
            z.loop_end = z.loop_end.min(z.end);
        }
        z.loop_start = z.loop_start.max(z.offset).min(z.loop_end);
        z.fade_in = frames(cut.fade_in);
        z.fade_out = frames(cut.fade_out);
        z.tune_cents += slices.tune_cents;
        preset.zones.push(z);
    }
    preset
}
