/// `KFXL_FLP_DUMP="hyper chorus" cargo test --lib corpus_dump -- --ignored --nocapture`:
/// the plugin data of every slot or channel with that FL plugin, over every .flp under $HOME.
#[test]
#[ignore]
fn dump_plugin_data() {
    let want = std::env::var("KFXL_FLP_DUMP")
        .unwrap_or_default()
        .to_lowercase();
    let out = std::process::Command::new("find")
        .args([
            std::env::var("HOME").unwrap().as_str(),
            "-name",
            "*.flp",
            "-not",
            "-path",
            "*/.cache/*",
        ])
        .output()
        .unwrap();
    let mut seen = 0;
    for path in String::from_utf8_lossy(&out.stdout).lines() {
        let Ok(bytes) = std::fs::read(path) else {
            continue;
        };
        let Ok((song, _)) = super::read_flp(&bytes) else {
            continue;
        };
        for i in &song.instruments {
            if let Some(fp) = &i.fl_plugin
                && fp.name.to_lowercase() == want
                && seen < 40
            {
                seen += 1;
                let d = fp.data();
                if want == "flex" {
                    let text = |a: usize| {
                        d.get(a..a + 1024)
                            .map(|b| {
                                String::from_utf8_lossy(
                                    &b[..b.iter().position(|&c| c == 0).unwrap_or(b.len())],
                                )
                                .into_owned()
                            })
                            .unwrap_or_default()
                    };
                    println!(
                        "FLEX len {} pack {:?} preset {:?}",
                        d.len(),
                        text(0x10),
                        text(0x411)
                    );
                    continue;
                }
                let ints: Vec<i32> = d
                    .chunks_exact(4)
                    .take(60)
                    .map(|b| i32::from_le_bytes([b[0], b[1], b[2], b[3]]))
                    .collect();
                println!(
                    "{} [ch {}] len {} {:?}",
                    path.rsplit('/').next().unwrap(),
                    i.name,
                    d.len(),
                    ints
                );
            }
        }
        for m in &song.mixer {
            for s in &m.fl_slots {
                if s.plugin.name.to_lowercase() == want && seen < 40 {
                    seen += 1;
                    let d = s.plugin.data();
                    let ints: Vec<i32> = d
                        .chunks_exact(4)
                        .take(60)
                        .map(|b| i32::from_le_bytes([b[0], b[1], b[2], b[3]]))
                        .collect();
                    println!(
                        "{} [{}] len {} {:?}",
                        path.rsplit('/').next().unwrap(),
                        m.name,
                        d.len(),
                        ints
                    );
                }
            }
        }
    }
}

/// Mixer automation over the corpus: what became targets, what did not.
#[test]
#[ignore]
fn mixer_automation_over_the_corpus() {
    let out = std::process::Command::new("find")
        .args([
            std::env::var("HOME").unwrap().as_str(),
            "-name",
            "*.flp",
            "-not",
            "-path",
            "*/.cache/*",
        ])
        .output()
        .unwrap();
    let (mut enabled, mut sends) = (0, 0);
    let mut notes = std::collections::BTreeMap::<String, usize>::new();
    for path in String::from_utf8_lossy(&out.stdout).lines() {
        let Ok(bytes) = std::fs::read(path) else {
            continue;
        };
        let Ok((song, report)) = super::read_flp(&bytes) else {
            continue;
        };
        song.validate().unwrap();
        for p in &song.patterns {
            match p.automation.as_ref().map(|a| a.target) {
                Some(crate::automation::Target::FxEnabled { .. }) => enabled += 1,
                Some(crate::automation::Target::SendLevel { .. }) => sends += 1,
                _ => {}
            }
        }
        for n in &report.automation_notes {
            let key = n.split(": ").last().unwrap_or(n).to_string();
            *notes.entry(key).or_default() += 1;
        }
    }
    println!("slot switches {enabled}, send levels {sends}");
    for (n, c) in notes {
        println!("{c:5}  {n}");
    }
}

#[test]
fn resolve_native_path_expands_fl_variables_and_normalizes_separators() {
    let dir = tempfile::tempdir().unwrap();
    let install = dir.path().join("FL Studio 2025");
    let user = dir.path().join("Image-Line");
    let kick = install
        .join("Data")
        .join("Patches")
        .join("Packs")
        .join("Kick.wav");
    let rec = user.join("FL Studio").join("Audio").join("Take1.wav");
    std::fs::create_dir_all(kick.parent().unwrap()).unwrap();
    std::fs::create_dir_all(rec.parent().unwrap()).unwrap();
    std::fs::write(&kick, b"wav").unwrap();
    std::fs::write(&rec, b"wav").unwrap();

    assert_eq!(
        super::resolve_native_path(
            r"%FLStudioFactoryData%\Data\Patches\Packs\Kick.wav",
            Some(&install),
            Some(&user),
        ),
        Some(kick.clone()),
    );
    // Case-insensitive variable prefix and forward slashes.
    assert_eq!(
        super::resolve_native_path(
            "%flstudiofactorydata%/Data/Patches/Packs/Kick.wav",
            Some(&install),
            Some(&user),
        ),
        Some(kick),
    );
    assert_eq!(
        super::resolve_native_path(
            r"%FLStudioUserData%\FL Studio\Audio\Take1.wav",
            Some(&install),
            Some(&user),
        ),
        Some(rec.clone()),
    );
    // Direct native path.
    assert_eq!(
        super::resolve_native_path(&rec.to_string_lossy(), Some(&install), Some(&user),),
        Some(rec),
    );
    // Missing file returns None.
    assert_eq!(
        super::resolve_native_path(
            r"%FLStudioFactoryData%\Data\Patches\Packs\Missing.wav",
            Some(&install),
            Some(&user),
        ),
        None,
    );
}
