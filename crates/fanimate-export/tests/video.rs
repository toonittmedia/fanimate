//! Placed video end to end, with the user's own FFmpeg: a clip made here is
//! read, given a proxy, and exported from the original. Skipped where there
//! is no FFmpeg or graphics adapter.

use std::path::{Path, PathBuf};

use fanimate_core::{Document, LayerKind, Video};
use fanimate_export::video::{self, originals::Originals, proxy};
use fanimate_export::{ffmpeg, sound};

/// Two seconds: red then blue, with a tone.
fn clip(ffmpeg: &Path, out: &Path) -> bool {
    ffmpeg::command(ffmpeg)
        .args(["-loglevel", "error", "-y"])
        .args(["-f", "lavfi", "-i", "color=red:size=320x180:rate=10:duration=1"])
        .args(["-f", "lavfi", "-i", "color=blue:size=320x180:rate=10:duration=1"])
        .args(["-f", "lavfi", "-i", "sine=frequency=500:duration=2"])
        .args(["-filter_complex", "[0:v][1:v]concat=n=2:v=1:a=0[v]"])
        .args([
            "-map", "[v]", "-map", "2:a", "-c:v", "mpeg4", "-q:v", "2", "-c:a", "aac",
        ])
        .arg(out)
        .status()
        .is_ok_and(|s| s.success())
}

/// Sound that runs on past the last picture, as phones and screen recorders
/// write it.
#[test]
fn a_clip_whose_sound_is_longer_than_its_picture_is_read_to_the_end() {
    let (Some(tool), Ok(gpu)) = (ffmpeg::find(None), fanimate_render::Gpu::headless()) else {
        eprintln!("no FFmpeg or no graphics adapter; skipping");
        return;
    };
    let dir = std::env::temp_dir().join(format!("fanimate-long-sound-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let source = dir.join("long.mp4");
    let made = ffmpeg::command(&tool)
        .args(["-loglevel", "error", "-y"])
        .args(["-f", "lavfi", "-i", "color=red:size=64x64:rate=10:duration=1"])
        .args(["-f", "lavfi", "-i", "sine=frequency=500:duration=2"])
        .args(["-c:v", "mpeg4", "-c:a", "aac"])
        .arg(&source)
        .status()
        .unwrap();
    assert!(made.success());
    let probe = video::probe(&tool, &source).unwrap();
    let times = video::sheet::times(&probe, None, None, video::sheet::FRAMES).unwrap();
    video::sheet::sheet(&tool, &source, &probe, &times).expect("a sheet of the whole clip");

    let mut doc = Document::new("v", 64.0, 64.0, 10.0);
    let layer = doc.new_layer(
        "take",
        LayerKind::Video(Video {
            source: source.display().to_string(),
            fingerprint: video::fingerprint(&source).unwrap(),
            width: 64.0,
            height: 64.0,
            pixels: [64, 64],
            source_fps: 10.0,
            duration: probe.duration,
            start: 1,
            trim_in: 0.0,
            trim_out: probe.duration,
            sound: true,
            volume: 1.0,
        }),
    );
    doc.layers.push(layer);
    let shot = video::originals::render_to_rgba(&gpu, &doc, 19.0, 64, 64, None).expect("the last frames");
    assert!(shot[0] > 200 && shot[2] < 60, "{:?}", &shot[..4]);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_clip_is_read_proxied_and_exported_from_the_original() {
    let Some(tool) = ffmpeg::find(None) else {
        eprintln!("no FFmpeg; skipping");
        return;
    };
    let dir = std::env::temp_dir().join(format!("fanimate-clip-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    // a name FFmpeg would read as something else without care
    let source: PathBuf = dir.join("take 1, 100%.mp4");
    assert!(clip(&tool, &source), "the test clip could not be made");

    let probe = video::probe(&tool, &source).unwrap();
    assert_eq!((probe.width, probe.height, probe.sound), (320, 180, true));
    assert!((probe.fps - 10.0).abs() < 0.01 && (probe.duration - 2.0).abs() < 0.2);
    let print = video::fingerprint(&source).unwrap();
    let cache = dir.join("cache");
    let cancelled = proxy::build(&tool, &source, &probe, &cache, &print, &mut |_| false);
    assert!(matches!(cancelled, Err(video::VideoError::Cancelled)));
    assert!(!proxy::is_built(&cache, &print, true));
    assert_eq!(
        std::fs::read_dir(&cache).unwrap().count(),
        0,
        "nothing half made is left"
    );

    proxy::build(&tool, &source, &probe, &cache, &print, &mut |_| true).unwrap();
    assert!(proxy::is_built(&cache, &print, true));
    let mut reader = proxy::Reader::open(&proxy::picture_path(&cache, &print).unwrap()).unwrap();
    assert!((19..=21).contains(&reader.len()), "{}", reader.len());
    let first = reader.frame(reader.index_at(0.5)).unwrap();
    assert!(first[0] > 200 && first[2] < 60, "red: {:?}", &first[..4]);
    let second = reader.frame(reader.index_at(1.5)).unwrap();
    assert!(second[2] > 200 && second[0] < 60, "blue: {:?}", &second[..4]);

    let mut doc = Document::new("v", 320.0, 180.0, 10.0);
    let mut clip = Video {
        source: source.display().to_string(),
        fingerprint: print,
        width: 320.0,
        height: 180.0,
        pixels: [320, 180],
        source_fps: probe.fps,
        duration: probe.duration,
        start: 1,
        trim_in: 0.5,
        trim_out: 2.0,
        sound: true,
        volume: 1.0,
    };
    let layer = doc.new_layer("take", LayerKind::Video(clip.clone()));
    doc.layers.push(layer);

    // the sound is trimmed with the picture
    let voices = sound::voices(&doc);
    assert_eq!((voices[0].offset, voices[0].length), (0.5, 1.5));
    let open = Originals::open(&doc, 1, 15, None, None).unwrap().unwrap();
    let sounds = open.sounds(&doc).unwrap();
    let mixed = sound::mix_with(&doc, 1, 20, 8000, &sounds).unwrap();
    assert!(mixed[..2 * 11_200].iter().any(|s| s.abs() > 0.05));
    assert!(mixed[2 * 12_800..].iter().all(|s| *s == 0.0));

    if let Ok(gpu) = fanimate_render::Gpu::headless() {
        let at = |doc: &Document, frame: f32| {
            video::originals::render_to_rgba(&gpu, doc, frame, 320, 180, None).unwrap()
        };
        let middle = (90 * 320 + 160) * 4;
        // frame 1 is half a second in (red), frame 8 is past one second (blue)
        assert!(at(&doc, 1.0)[middle] > 200);
        assert!(at(&doc, 8.0)[middle + 2] > 200);
        // past the trim the clip is gone
        assert_eq!(
            at(&doc, 16.0)[middle..middle + 3],
            at(&Document::new("e", 320.0, 180.0, 10.0), 1.0)[middle..middle + 3]
        );
    }

    // a file that is gone, or changed, stops the export and says what to do
    clip.source = dir.join("gone.mp4").display().to_string();
    doc.layers[0].kind = LayerKind::Video(clip);
    let out = dir.join("out.gif");
    let settings = fanimate_export::Settings::for_doc(&doc, fanimate_export::Format::Gif);
    let refused = fanimate_export::export(&doc, &settings, &out, &mut |_, _| true).unwrap_err();
    assert!(refused.to_string().contains("Relink"), "{refused}");
    assert!(!out.exists());
    std::fs::remove_dir_all(dir).unwrap();
}
