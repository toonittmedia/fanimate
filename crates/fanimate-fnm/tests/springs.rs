//! A baked swing is remembered through saving, and a damaged record is tidied.

use fanimate_core::physics::{BakedBone, Collider, SpringBake, SpringParams};
use fanimate_core::{Document, Interpolation, Key, LayerKind, Skeleton, Vec2};

fn project() -> Document {
    let mut doc = Document::new("t", 100.0, 100.0, 24.0);
    let mut skeleton = Skeleton::default();
    let bone = skeleton.add("tail", None, Vec2::ZERO, 20.0, 0.0);
    let id = skeleton.bones[bone].id;
    skeleton.springs.push(SpringBake {
        bones: vec![BakedBone {
            bone: id,
            source: vec![Key {
                frame: 3,
                value: 0.5,
                interp: Interpolation::Smooth,
            }],
        }],
        settings: SpringParams::default(),
        start: 1,
        end: 24,
        whole: true,
        cycle: true,
        floor: Some(90.0),
        colliders: vec![Collider {
            bone: id,
            radius: 4.0,
        }],
        stamp: 0x000f_ffff_ffff_fff1,
    });
    let layer = doc.new_layer(
        "Rig",
        LayerKind::Bone {
            skeleton,
            children: vec![],
        },
    );
    doc.layers.push(layer);
    doc
}

fn springs(doc: &Document) -> &[SpringBake] {
    match &doc.layers[0].kind {
        LayerKind::Bone { skeleton, .. } => &skeleton.springs,
        _ => panic!("not a bone layer"),
    }
}

#[test]
fn a_spring_bake_round_trips_and_a_damaged_one_is_tidied() {
    let doc = project();
    let dir = std::env::temp_dir().join(format!("fanimate-springs-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("s.fnm");
    fanimate_fnm::save(&doc, &file).unwrap();
    let (read, report) = fanimate_fnm::load(&file).unwrap();
    std::fs::remove_dir_all(&dir).ok();
    assert_eq!(springs(&read), springs(&doc));
    assert!(report.issues.is_empty(), "{:?}", report.issues);

    let mut bad = project();
    if let LayerKind::Bone { skeleton, .. } = &mut bad.layers[0].kind {
        let mut lost = skeleton.springs[0].clone();
        lost.bones[0].bone = 99;
        skeleton.springs.push(lost);
        skeleton.springs[0].settings.stiffness = -5.0;
        skeleton.springs[0].floor = Some(f32::NAN);
        skeleton.springs[0].colliders.push(Collider {
            bone: 77,
            radius: 1.0,
        });
    }
    assert!(!fanimate_fnm::validate(&bad).issues.is_empty());
    fanimate_fnm::repair(&mut bad);
    let left = springs(&bad);
    assert_eq!(left.len(), 1);
    assert_eq!(left[0].settings.stiffness, 0.0);
    assert_eq!(left[0].floor, None);
    assert_eq!(left[0].colliders.len(), 1);
}
