//! Springs, angle limits and pins through the JSON calls.

use fanimate_api::{Api, rpc};
use fanimate_core::Document;
use fanimate_editor::Editor;
use serde_json::{Value, json};

fn call(api: &mut Api<'_>, method: &str, params: Value) -> Value {
    rpc::call(api, method, &params).unwrap_or_else(|e| panic!("{method}: {}", e.message))
}

#[test]
fn a_rig_is_limited_pinned_sprung_and_freed_from_json() {
    let mut editor = Editor::new(Document::new("t", 800.0, 600.0, 24.0));
    let mut api = Api::new(&mut editor);
    let api = &mut api;
    let layer = call(api, "add_bone_layer", json!({"name": "Rig"}));
    let layer = layer.get("id").cloned().unwrap_or(layer);
    let root = call(
        api,
        "add_bone",
        json!({"layer": layer, "name": "hip", "x": 100, "y": 100, "length": 60}),
    );
    let tail = call(
        api,
        "add_bone",
        json!({"layer": layer, "name": "tail", "parent": root, "x": 60, "y": 0, "length": 60}),
    );

    call(
        api,
        "set_bone_limits",
        json!({"layer": layer, "bone": tail, "min": -30, "max": 30}),
    );
    call(
        api,
        "set_bone_pinned",
        json!({"layer": layer, "bone": root, "pinned": true}),
    );
    let bones = call(api, "bones", json!({"layer": layer}));
    assert_eq!(bones[0]["pinned"], json!(true));
    assert_eq!(bones[0]["limits"], Value::Null);
    assert!((bones[1]["limits"][1].as_f64().unwrap() - 30.0).abs() < 0.01);
    for bad in [
        json!({"layer": layer, "bone": tail, "min": 5}),
        json!({"layer": layer, "bone": tail, "min": 5, "max": -5}),
    ] {
        assert!(rpc::call(api, "set_bone_limits", &bad).is_err());
    }

    let keys = call(
        api,
        "bake_spring",
        json!({
            "layer": layer, "bones": [tail], "preset": "cloth", "cycle": true, "floor": 500,
            "colliders": [{"bone": root, "radius": 10}], "start": 1, "end": 24,
        }),
    );
    assert_eq!(keys, json!(24));
    let springs = call(api, "springs", json!({"layer": layer}));
    assert_eq!(springs[0]["bones"], json!([tail]));
    assert_eq!(springs[0]["stiffness"], json!(70.0));
    assert_eq!(springs[0]["out_of_date"], json!(false));
    call(
        api,
        "set_bone_angle",
        json!({"layer": layer, "bone": root, "degrees": 40, "frame": 12}),
    );
    let springs = call(api, "springs", json!({"layer": layer}));
    assert_eq!(springs[0]["out_of_date"], json!(true));
    for bad in [
        json!({"layer": layer, "bones": [tail], "preset": "jelly"}),
        json!({"layer": layer, "bones": [tail], "colliders": [{"bone": 99, "radius": 1}]}),
        json!({"layer": layer, "bones": [tail], "movement": 99}),
    ] {
        assert!(rpc::call(api, "bake_spring", &bad).is_err(), "{bad}");
    }
    assert_eq!(
        call(api, "remove_spring", json!({"layer": layer, "bones": [tail]})),
        json!(1)
    );
    assert_eq!(call(api, "springs", json!({"layer": layer})), json!([]));
    call(api, "set_bone_limits", json!({"layer": layer, "bone": tail}));
    assert_eq!(
        call(api, "bones", json!({"layer": layer}))[1]["limits"],
        Value::Null
    );
}
