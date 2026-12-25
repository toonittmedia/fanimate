//! Posing, rigging and editing what is already drawn, through the call table.

use fanimate_api::rpc::call;
use fanimate_api::{Api, ErrorCode};
use fanimate_core::Document;
use fanimate_editor::Editor;
use serde_json::{Value, json};

fn editor() -> Editor {
    Editor::new(Document::new("t", 800.0, 600.0, 24.0))
}

fn run(ed: &mut Editor, method: &str, params: Value) -> Value {
    call(&mut Api::new(ed), method, &params).unwrap_or_else(|e| panic!("{method}: {e}"))
}

fn refused(ed: &mut Editor, method: &str, params: Value) -> ErrorCode {
    call(&mut Api::new(ed), method, &params).expect_err(method).code
}

fn id(value: Value) -> u32 {
    u32::try_from(value.as_u64().unwrap()).unwrap()
}

/// A leg hanging from hips that two legs branch from, the rig moved to (400, 100).
fn legs(ed: &mut Editor) -> (u32, [u32; 5]) {
    let rig = id(run(ed, "add_bone_layer", json!({"name": "Rig"})));
    let bone = |ed: &mut Editor, name: &str, parent: Option<u32>, x: f32, length: f32| {
        id(run(
            ed,
            "add_bone",
            json!({"layer": rig, "name": name, "parent": parent, "x": x, "y": 0, "length": length}),
        ))
    };
    let hips = bone(ed, "hips", None, 0.0, 10.0);
    let thigh = bone(ed, "thigh L", Some(hips), 0.0, 100.0);
    let shin = bone(ed, "shin L", Some(thigh), 100.0, 100.0);
    let other = bone(ed, "thigh R", Some(hips), 0.0, 100.0);
    let foot = bone(ed, "foot L", Some(shin), 100.0, 30.0);
    // a little bend, so the knee has a way to go
    for (b, degrees) in [(thigh, 70), (shin, 30)] {
        run(
            ed,
            "set_bone_angle",
            json!({"layer": rig, "bone": b, "degrees": degrees}),
        );
    }
    run(ed, "set_layer_transform", json!({"id": rig, "x": 400, "y": 100}));
    (rig, [hips, thigh, shin, other, foot])
}

#[test]
fn reach_puts_an_ankle_on_a_canvas_point_and_keys_only_the_limb() {
    let mut ed = editor();
    let (rig, [hips, thigh, shin, other, _]) = legs(&mut ed);
    let steps = ed.history.cursor();
    let got = run(
        &mut ed,
        "reach",
        json!({"layer": rig, "bone": shin, "x": 430, "y": 260, "frame": 12}),
    );
    assert!(got["off"].as_f64().unwrap() < 1.0, "{got}");
    let turned: Vec<u64> = got["bones"]
        .as_array()
        .unwrap()
        .iter()
        .map(|b| b["bone"].as_u64().unwrap())
        .collect();
    // it stops below the hips, which the two legs branch from
    assert_eq!(turned, [u64::from(shin), u64::from(thigh)]);
    assert_eq!(ed.history.cursor(), steps + 1);
    let at = run(&mut ed, "bones", json!({"layer": rig, "frame": 12}));
    let tip = |id: u32| {
        let b = at.as_array().unwrap().iter().find(|b| b["id"] == id).unwrap();
        (b["tip_x"].as_f64().unwrap(), b["tip_y"].as_f64().unwrap())
    };
    let (x, y) = tip(shin);
    assert!((x - 30.0).abs() < 1.0 && (y - 160.0).abs() < 1.0, "{x} {y}");
    // the rest pose is seeded, not moved
    let rest = run(&mut ed, "bones", json!({"layer": rig, "frame": 0}));
    assert!((rest[1]["degrees"].as_f64().unwrap() - 70.0).abs() < 0.01);
    for (bone, keyed) in [(thigh, true), (shin, true), (hips, false), (other, false)] {
        let curves = run(&mut ed, "curves", json!({"layer": rig}));
        let has = curves
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["channel"] == format!("bone:{bone}"));
        assert_eq!(has, keyed, "{bone}");
    }
    assert_eq!(run(&mut ed, "undo", json!({})), json!(true));
    let curves = run(&mut ed, "curves", json!({"layer": rig}));
    assert_eq!(curves, json!([]));
}

#[test]
fn reach_stops_at_a_pinned_bone_and_refuses_what_is_not_there() {
    let mut ed = editor();
    let (rig, [_, thigh, shin, _, _]) = legs(&mut ed);
    run(
        &mut ed,
        "set_bone_pinned",
        json!({"layer": rig, "bone": thigh, "pinned": true}),
    );
    let got = run(
        &mut ed,
        "reach",
        json!({"layer": rig, "bone": shin, "x": 430, "y": 260}),
    );
    assert_eq!(got["bones"].as_array().unwrap().len(), 1);
    assert!(got["off"].as_f64().unwrap() > 1.0, "{got}");
    let steps = ed.history.cursor();
    let code = refused(
        &mut ed,
        "reach",
        json!({"layer": rig, "bone": 999, "x": 0, "y": 0}),
    );
    assert_eq!(code, ErrorCode::NotFound);
    assert_eq!(ed.history.cursor(), steps);
}

#[test]
fn bones_are_reparented_and_removed() {
    let mut ed = editor();
    let (rig, [hips, thigh, shin, other, foot]) = legs(&mut ed);
    let code = refused(
        &mut ed,
        "set_bone_parent",
        json!({"layer": rig, "bone": thigh, "parent": shin}),
    );
    assert_eq!(code, ErrorCode::InvalidArgument);
    let moved = run(
        &mut ed,
        "set_bone_parent",
        json!({"layer": rig, "bone": other, "parent": thigh}),
    );
    assert_eq!(moved, json!(true));
    run(&mut ed, "remove_bone", json!({"layer": rig, "bone": shin}));
    let bones = run(&mut ed, "bones", json!({"layer": rig}));
    let ids: Vec<u64> = bones
        .as_array()
        .unwrap()
        .iter()
        .map(|b| b["id"].as_u64().unwrap())
        .collect();
    assert_eq!(ids.len(), 4);
    assert!(!ids.contains(&u64::from(shin)));
    let parent =
        |id: u32| bones.as_array().unwrap().iter().find(|b| b["id"] == id).unwrap()["parent"].clone();
    assert_eq!(parent(foot), json!(thigh));
    assert_eq!(parent(thigh), json!(hips));
    run(&mut ed, "undo", json!({}));
    assert_eq!(
        run(&mut ed, "bones", json!({"layer": rig}))
            .as_array()
            .unwrap()
            .len(),
        5
    );
}

#[test]
fn shapes_are_added_together_changed_and_removed() {
    let mut ed = editor();
    let layer = id(run(&mut ed, "add_layer", json!({"kind": "vector", "name": "A"})));
    let square = json!({"kind": "rectangle", "x": 0, "y": 0, "width": 10, "height": 10, "fill": "#ff0000"});
    let wrong = json!({"kind": "star", "x": 0, "y": 0, "width": 10, "height": 10});
    let steps = ed.history.cursor();
    refused(
        &mut ed,
        "add_shape",
        json!({"layer": layer, "shapes": [square.clone(), wrong]}),
    );
    assert_eq!(run(&mut ed, "shapes", json!({"layer": layer})), json!([]));
    assert_eq!(ed.history.cursor(), steps);
    refused(&mut ed, "add_shape", json!({"layer": layer}));
    let made = run(
        &mut ed,
        "add_shape",
        json!({"layer": layer, "shapes": [square.clone(), square.clone(), square]}),
    );
    assert_eq!(made, json!([0, 1, 2]));
    assert_eq!(ed.history.cursor(), steps + 1);

    run(
        &mut ed,
        "set_shape",
        json!({"layer": layer, "index": 1, "change": {
        "name": "Door", "fill": "none", "stroke": "#0000ff", "x": 20, "width": 40}}),
    );
    let shapes = run(&mut ed, "shapes", json!({"layer": layer}));
    let door = &shapes[1];
    assert_eq!(door["name"], "Door");
    assert_eq!(door["fill"], Value::Null);
    assert!(door["stroke"].as_str().unwrap().eq_ignore_ascii_case("#0000ff"));
    assert_eq!(
        (
            door["x"].as_f64(),
            door["width"].as_f64(),
            door["height"].as_f64()
        ),
        (Some(20.0), Some(40.0), Some(10.0))
    );
    assert_eq!(door["stroke_width"].as_f64(), Some(4.0));

    // a colour on a later frame is a key: the first frame keeps its own
    run(
        &mut ed,
        "set_shape",
        json!({"layer": layer, "index": 0, "change": {"fill": "#00ff00"}, "frame": 10}),
    );
    ed.frame = 0.0;
    let at_rest = run(&mut ed, "shapes", json!({"layer": layer}));
    assert!(
        at_rest[0]["fill"]
            .as_str()
            .unwrap()
            .eq_ignore_ascii_case("#ff0000")
    );

    refused(
        &mut ed,
        "remove_shapes",
        json!({"layer": layer, "shapes": [0, 9]}),
    );
    assert_eq!(
        run(
            &mut ed,
            "remove_shapes",
            json!({"layer": layer, "shapes": [2, 0]})
        ),
        json!(2)
    );
    let left = run(&mut ed, "shapes", json!({"layer": layer}));
    assert_eq!(left.as_array().unwrap().len(), 1);
    assert_eq!(left[0]["name"], "Door");
    run(&mut ed, "undo", json!({}));
    assert_eq!(
        run(&mut ed, "shapes", json!({"layer": layer}))
            .as_array()
            .unwrap()
            .len(),
        3
    );
}

#[test]
fn pivots_and_loops_are_set() {
    let mut ed = editor();
    let layer = id(run(&mut ed, "add_layer", json!({"kind": "vector", "name": "A"})));
    let steps = ed.history.cursor();
    assert_eq!(
        run(&mut ed, "set_layer_pivot", json!({"id": layer, "x": 5, "y": 6})),
        json!(true)
    );
    assert_eq!(ed.history.cursor(), steps + 1);

    let code = refused(
        &mut ed,
        "set_loop",
        json!({"layer": layer, "channel": "rotation", "mode": "absolute"}),
    );
    assert_eq!(code, ErrorCode::InvalidArgument, "nothing is keyed yet");
    run(
        &mut ed,
        "set_layer_transform",
        json!({"id": layer, "frame": 8, "rotation": 30}),
    );
    let set = json!({"layer": layer, "channel": "rotation", "mode": "absolute"});
    assert_eq!(run(&mut ed, "set_loop", set.clone()), json!(true));
    assert_eq!(run(&mut ed, "set_loop", set), json!(false));
    refused(
        &mut ed,
        "set_loop",
        json!({"layer": layer, "channel": "rotation", "mode": "forever"}),
    );
}

#[test]
fn the_guides_are_listed_and_read() {
    let mut ed = editor();
    let list = run(&mut ed, "guide", json!({}));
    assert!(list.as_str().unwrap().contains("rigging"));
    assert!(
        run(&mut ed, "guide", json!({"topic": "walk"}))
            .as_str()
            .unwrap()
            .contains("`walk`")
    );
    refused(&mut ed, "guide", json!({"topic": "swim"}));
}
