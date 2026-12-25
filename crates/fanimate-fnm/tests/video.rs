//! Video layers in a project: saved by reference, refused by readers that do
//! not know them, repaired when damaged.

use std::path::PathBuf;

use fanimate_core::{Document, LayerKind, Video};

fn dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("fanimate-video-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn with_video() -> Document {
    let mut doc = Document::new("v", 640.0, 360.0, 24.0);
    let video = Video {
        source: "C:\\footage\\take.mp4".into(),
        fingerprint: "00ff00ff00ff00ff-1a2b".into(),
        width: 640.0,
        height: 360.0,
        pixels: [1920, 1080],
        source_fps: 29.97,
        duration: 12.5,
        start: 3,
        trim_in: 1.0,
        trim_out: 10.0,
        sound: true,
        volume: 0.5,
    };
    let layer = doc.new_layer("take", LayerKind::Video(video));
    doc.layers.push(layer);
    doc
}

#[test]
fn a_video_layer_round_trips_in_both_forms_and_is_required() {
    let d = dir("round");
    let doc = with_video();
    assert_eq!(fanimate_fnm::required_features(&doc), ["video@1"]);
    for (name, folder) in [("file.fnm", false), ("folder.fnm", true)] {
        let path = d.join(name);
        if folder {
            fanimate_fnm::save_folder(&doc, &path).unwrap();
        } else {
            fanimate_fnm::save(&doc, &path).unwrap();
        }
        let (loaded, report) = fanimate_fnm::load(&path).unwrap();
        assert!(report.is_clean(), "{report}");
        assert_eq!(loaded.layers, doc.layers);
        // the footage is referenced, never stored
        assert!(loaded.media.is_empty());
    }
    let manifest = std::fs::read_to_string(d.join("folder.fnm/manifest.json")).unwrap();
    assert!(manifest.contains("video@1"), "{manifest}");
    std::fs::remove_dir_all(d).unwrap();
}

#[test]
fn damaged_values_are_reported_and_repaired_and_damaged_files_never_panic() {
    let d = dir("damaged");
    let mut doc = with_video();
    if let LayerKind::Video(v) = &mut doc.layers[0].kind {
        v.fingerprint = "../../evil".into();
        v.width = -1.0;
        v.pixels = [0, 0];
        v.source_fps = 0.0;
        v.duration = -5.0;
        v.trim_in = 80.0;
        v.volume = 40.0;
    }
    assert!(!fanimate_fnm::validate(&doc).is_clean());
    fanimate_fnm::repair(&mut doc);
    assert!(
        fanimate_fnm::validate(&doc).is_clean(),
        "{}",
        fanimate_fnm::validate(&doc)
    );

    let path = d.join("folder.fnm");
    fanimate_fnm::save_folder(&with_video(), &path).unwrap();
    let layer = std::fs::read_dir(path.join("layers"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let good = std::fs::read_to_string(&layer).unwrap();
    for (from, to) in [
        ("\"duration\"", "\"durations\""),
        ("12.5", "\"long\""),
        ("12.5", "1e99"),
        ("1920", "-3"),
        ("\"video\"", "\"vidoe\""),
        ("\"trim_out\"", "\"trim_in\""),
    ] {
        std::fs::write(&layer, good.replacen(from, to, 1)).unwrap();
        // an error or a repaired project, never a panic
        if let Ok((mut loaded, _)) = fanimate_fnm::load(&path) {
            fanimate_fnm::repair(&mut loaded);
        }
    }
    for cut in (0..good.trim_end().len()).step_by(17) {
        std::fs::write(&layer, &good[..cut]).unwrap();
        assert!(fanimate_fnm::load(&path).is_err(), "cut at {cut}");
    }
    std::fs::remove_dir_all(d).unwrap();
}
