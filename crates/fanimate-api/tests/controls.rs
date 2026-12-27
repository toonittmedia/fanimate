//! The camera, switch layers, lip sync, styles, key deletion, bone positions,
//! refused parameters and the ready-made movements.

use fanimate_api::{Api, ErrorCode, Permissions, rpc};
use fanimate_core::StylePreset;
use fanimate_editor::{Action, Editor};
use serde_json::{Value, json};

fn call(api: &mut Api, method: &str, params: Value) -> Value {
    rpc::call(api, method, &params).unwrap_or_else(|e| panic!("{method}: {e}"))
}

fn refused(api: &mut Api, method: &str, params: Value) -> String {
    let e = rpc::call(api, method, &params).expect_err(method);
    assert_eq!(e.code, ErrorCode::InvalidArgument, "{method}: {e}");
    e.message
}

fn id(value: Value) -> u64 {
    value.as_u64().expect("an id")
}

/// A side-on rig facing right, built through the calls.
fn rig(api: &mut Api) -> u64 {
    let rig = id(call(api, "add_bone_layer", json!({"name": "Rig"})));
    let mut add = |name: &str, parent: Option<u64>, x: f32, y: f32, length: f32, degrees: f32| {
        let bone = id(call(
            api,
            "add_bone",
            json!({"layer": rig, "name": name, "parent": parent, "x": x, "y": y, "length": length}),
        ));
        call(
            api,
            "set_bone_angle",
            json!({"layer": rig, "bone": bone, "degrees": degrees}),
        );
        bone
    };
    let hips = add("hips", None, 400.0, 400.0, 20.0, -90.0);
    let spine = add("spine", Some(hips), 20.0, 0.0, 100.0, 0.0);
    for side in ["L", "R"] {
        let thigh = add(&format!("thigh {side}"), Some(hips), 0.0, 0.0, 120.0, 180.0);
        let shin = add(&format!("shin {side}"), Some(thigh), 120.0, 0.0, 110.0, 0.0);
        let foot = add(&format!("foot {side}"), Some(shin), 110.0, 0.0, 50.0, -50.0);
        add(&format!("toe {side}"), Some(foot), 50.0, 0.0, 30.0, -40.0);
        let arm = add(&format!("arm {side}"), Some(spine), 90.0, 0.0, 70.0, 180.0);
        add(&format!("forearm {side}"), Some(arm), 70.0, 0.0, 70.0, 0.0);
    }
    rig
}

#[test]
fn a_misspelt_parameter_is_refused_with_the_names_the_call_takes() {
    let mut ed = Editor::untitled();
    let mut api = Api::new(&mut ed);
    let layer = id(call(
        &mut api,
        "add_layer",
        json!({"kind": "vector", "name": "a"}),
    ));
    let message = refused(&mut api, "set_layer_transform", json!({"id": layer, "scale": 2}));
    assert!(
        message.contains("\"scale\"") && message.contains("scale_x"),
        "{message}"
    );
    refused(&mut api, "layers", json!({"all": true}));
    refused(
        &mut api,
        "set_layer_keys",
        json!({"id": layer, "keys": [{"frame": 3, "opacicty": 1}]}),
    );
    refused(
        &mut api,
        "add_shape",
        json!({"layer": layer, "shape": {"kind": "ellipse", "colour": "#000000"}}),
    );
    // nothing was keyed by the refused calls
    assert!(
        call(&mut api, "curves", json!({"layer": layer}))
            .as_array()
            .unwrap()
            .is_empty()
    );
}

#[test]
fn every_method_takes_the_names_its_list_holds() {
    for method in rpc::METHODS.iter().chain(rpc::HOST_METHODS) {
        let first = method.params.split([':', ',', ' ', '?']).next().unwrap_or("");
        if !first.is_empty() {
            rpc::check_params(method.name, &json!({ first: null }))
                .unwrap_or_else(|e| panic!("{}: {e}", method.name));
        }
    }
    rpc::check_params(
        "set_document",
        &json!({"width": 1, "height": 1, "fps": 24, "end": 2}),
    )
    .unwrap();
    rpc::check_params(
        "bake_spring",
        &json!({"layer": 1, "bones": [], "wind": 1, "end": 4}),
    )
    .unwrap();
}

#[test]
fn the_camera_is_keyed_read_and_its_keys_deleted() {
    let mut ed = Editor::untitled();
    let mut api = Api::new(&mut ed);
    call(
        &mut api,
        "set_camera_keys",
        json!({"keys": [{"frame": 1, "zoom": 1}, {"frame": 25, "zoom": 2, "x": 100, "roll": 10}]}),
    );
    let at = call(&mut api, "camera", json!({"frame": 25}));
    assert_eq!((at["zoom"].as_f64(), at["x"].as_f64()), (Some(2.0), Some(100.0)));
    assert!((at["roll"].as_f64().unwrap() - 10.0).abs() < 0.01);
    assert_eq!(at["keys"], json!([0, 1, 25]));
    assert!(
        id(call(
            &mut api,
            "delete_keys",
            json!({"channel": "zoom", "frames": [25]})
        )) == 1
    );
    assert_eq!(
        call(&mut api, "camera", json!({"frame": 25}))["zoom"].as_f64(),
        Some(1.0)
    );
    refused(
        &mut api,
        "set_camera_keys",
        json!({"keys": [{"frame": 1, "zoom": 0}]}),
    );
}

#[test]
fn a_switch_is_keyed_and_lip_sync_follows_the_cues() {
    let mut ed = Editor::untitled();
    let mut api = Api::new(&mut ed);
    let mouth = id(call(
        &mut api,
        "add_layer",
        json!({"kind": "switch", "name": "mouth"}),
    ));
    for name in ["X", "D"] {
        call(
            &mut api,
            "add_layer",
            json!({"kind": "vector", "name": name, "parent": mouth}),
        );
    }
    call(
        &mut api,
        "set_switch_keys",
        json!({"layer": mouth, "keys": [{"frame": 1, "show": "x"}, {"frame": 9, "show": "D"}]}),
    );
    let message = refused(
        &mut api,
        "set_switch_keys",
        json!({"layer": mouth, "keys": [{"frame": 1, "show": "Q"}]}),
    );
    assert!(message.contains("X") && message.contains("D"), "{message}");
    let unmatched = call(
        &mut api,
        "lip_sync",
        json!({"layer": mouth, "start": 20, "cues": [{"time": 0, "shape": "D"}, {"time": 0.5, "shape": "X"}, {"time": 0.75, "shape": "B"}]}),
    );
    assert_eq!(unmatched, json!(1));
    refused(&mut api, "lip_sync", json!({"layer": mouth}));
}

#[test]
fn a_saved_style_and_a_text_colour_are_applied() {
    let mut ed = Editor::untitled();
    ed.doc.styles.push(StylePreset {
        name: "Pink".into(),
        line: fanimate_core::Color::from_hex("#DD8888").unwrap(),
        width: 6.0,
        fill: Some(fanimate_core::Color::from_hex("#112233").unwrap()),
        outline: true,
        smoothing: 0.5,
        taper: 20.0,
        pressure: true,
        hardness: None,
        flow: None,
        spacing: None,
        flow_pressure: None,
    });
    let mut api = Api::new(&mut ed);
    assert_eq!(call(&mut api, "styles", Value::Null)[0]["name"], "Pink");
    let layer = id(call(
        &mut api,
        "add_layer",
        json!({"kind": "vector", "name": "a"}),
    ));
    call(
        &mut api,
        "add_shape",
        json!({"layer": layer, "shape": {"kind": "ellipse", "x": 0, "y": 0, "width": 10, "height": 10}}),
    );
    assert_eq!(
        call(&mut api, "apply_style", json!({"layer": layer, "style": "pink"})),
        json!(1)
    );
    let text = id(call(
        &mut api,
        "add_text_layer",
        json!({"content": "Hi", "x": 0, "y": 0}),
    ));
    call(
        &mut api,
        "set_text_style",
        json!({"layer": text, "style": {"color": "#FF0000"}}),
    );
    refused(
        &mut api,
        "set_text_style",
        json!({"layer": text, "style": {"color": "red"}}),
    );
    refused(
        &mut api,
        "set_text_style",
        json!({"layer": text, "style": {"colour": "#FF0000"}}),
    );
    assert_eq!(
        ed.text(fanimate_core::LayerId(text as u32))
            .unwrap()
            .look()
            .fill
            .to_hex(),
        "#FF0000"
    );
}

#[test]
fn bones_say_where_they_are_and_how_far_they_turned() {
    let mut ed = Editor::untitled();
    let mut api = Api::new(&mut ed);
    let rig = rig(&mut api);
    let bones = call(&mut api, "bones", json!({"layer": rig}));
    let spine = &bones[1];
    assert!((spine["x"].as_f64().unwrap() - 400.0).abs() < 0.1, "{spine}");
    assert!((spine["y"].as_f64().unwrap() - 380.0).abs() < 0.1, "{spine}");
    assert!((spine["tip_y"].as_f64().unwrap() - 280.0).abs() < 0.1, "{spine}");
    call(
        &mut api,
        "set_bone_angle",
        json!({"layer": rig, "bone": spine["id"], "degrees": 30, "frame": 5}),
    );
    let posed = call(&mut api, "bones", json!({"layer": rig, "frame": 5}));
    assert_eq!(posed[1]["rest_degrees"].as_f64(), Some(0.0));
    assert!((posed[1]["degrees"].as_f64().unwrap() - 30.0).abs() < 0.01);
}

#[test]
fn a_walk_and_a_wave_are_one_undo_step_each_and_a_rig_without_legs_says_so() {
    let mut ed = Editor::untitled();
    let mut api = Api::new(&mut ed);
    let rig = rig(&mut api);
    let done = call(&mut api, "walk", json!({"layer": rig, "start": 1, "end": 48}));
    assert_eq!(
        (done["first"].as_i64(), done["last"].as_i64()),
        (Some(1), Some(48))
    );
    let curves = call(&mut api, "curves", json!({"layer": rig}));
    assert!(
        curves
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["channel"] == "position")
    );
    let done = call(
        &mut api,
        "wave",
        json!({"layer": rig, "start": 60, "side": "left"}),
    );
    assert!(done["last"].as_i64() > Some(60));
    // the other movements by their call names: this rig has legs and no spine
    for (method, params) in [
        ("jump", json!({"layer": rig, "start": 200})),
        ("run", json!({"layer": rig, "start": 300, "end": 380})),
    ] {
        let done = call(&mut api, method, params);
        assert!(done["last"].as_i64() > done["first"].as_i64(), "{method}");
    }
    let bare = id(call(&mut api, "add_bone_layer", json!({"name": "Tail"})));
    call(
        &mut api,
        "add_bone",
        json!({"layer": bare, "name": "tail", "x": 0, "y": 0, "length": 10}),
    );
    let message = refused(&mut api, "walk", json!({"layer": bare}));
    assert!(message.contains("thigh"), "{message}");
    let message = refused(&mut api, "idle", json!({"layer": bare}));
    assert!(message.contains("spine"), "{message}");

    let posed = ed.doc.clone();
    ed.run(Action::Undo);
    assert_ne!(ed.doc, posed);
    ed.run(Action::Undo);
    ed.run(Action::Undo);
    ed.run(Action::Undo);
}

#[test]
fn blinks_bounces_and_camera_moves_write_keys() {
    let mut ed = Editor::untitled();
    let mut api = Api::new(&mut ed);
    let eye = id(call(
        &mut api,
        "add_layer",
        json!({"kind": "vector", "name": "eye left"}),
    ));
    call(
        &mut api,
        "add_shape",
        json!({"layer": eye, "shape": {"kind": "ellipse", "x": 100, "y": 100, "width": 20, "height": 20}}),
    );
    call(&mut api, "blink", json!({"start": 1, "end": 120, "every": 2}));
    let curves = call(&mut api, "curves", json!({"layer": eye}));
    assert!(
        curves
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["channel"] == "opacity")
    );
    call(
        &mut api,
        "bounce",
        json!({"layer": eye, "start": 1, "height": 80, "bounces": 2}),
    );
    call(
        &mut api,
        "camera_move",
        json!({"kind": "push_in", "start": 1, "end": 24}),
    );
    assert!(call(&mut api, "camera", json!({"frame": 24}))["zoom"].as_f64() > Some(1.3));
    call(
        &mut api,
        "camera_move",
        json!({"kind": "frame_layer", "layer": eye, "start": 30, "end": 40}),
    );
    assert!(call(&mut api, "camera", json!({"frame": 40}))["zoom"].as_f64() > Some(3.0));
    refused(&mut api, "camera_move", json!({"kind": "spin"}));
    // a client that may only read cannot use them
    let line = r#"{"id":1,"method":"walk","params":{}}"#;
    let answer = rpc::handle_line_as(
        &mut api,
        line,
        Permissions::NONE.with(fanimate_api::Permission::Read),
    )
    .unwrap();
    assert!(answer.contains("permission_denied"), "{answer}");
}

#[test]
fn a_mouth_set_is_added_flipped_and_its_keys_cleared() {
    let mut editor = Editor::untitled();
    let mut api = Api::new(&mut editor);
    let mouth = id(call(
        &mut api,
        "add_mouth_set",
        json!({"set": "pencil, three-quarter"}),
    ));
    assert_eq!(
        call(&mut api, "flip_layer", json!({"id": mouth, "axis": "horizontal"})),
        json!(true)
    );
    assert!(refused(&mut api, "add_mouth_set", json!({"set": "none"})).contains("Ink brush"));
    call(
        &mut api,
        "set_switch_keys",
        json!({"layer": mouth, "keys": [{"frame": 5, "show": "D"}]}),
    );
    let cleared = id(call(
        &mut api,
        "clear_keys",
        json!({"layer": mouth, "from": 2, "to": 9}),
    ));
    assert_eq!(cleared, 1);
    for topic in ["Ink brush, three-quarter", "Cut paper"] {
        id(call(&mut api, "add_mouth_set", json!({"set": topic})));
    }
}
