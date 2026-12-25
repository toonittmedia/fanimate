//! The API as tools a model can call: one tool per method of the call table
//! (`fanimate_api::rpc::METHODS`), with a JSON Schema worked out from the
//! method's parameter list.
//!
//! The table stays the one source of truth. A method added to it appears here
//! without another list to keep, and its full parameter text is always in the
//! tool's description, so a schema that is looser than the text (the list is
//! written for people) never hides a parameter from the model.

use fanimate_api::rpc::{self, Method};
use serde_json::{Map, Value, json};

/// One tool: a name, what it does and the JSON Schema of its parameters.
#[derive(Clone, Debug, PartialEq)]
pub struct Tool {
    pub name: &'static str,
    pub description: String,
    pub schema: Value,
    /// Whether it changes the project (and so needs the `edit` permission).
    pub edits: bool,
}

/// Methods that are not tools: the table's own listing, and the ones that
/// belong to the host (saving is the user's to do, not the assistant's).
fn is_tool(m: &Method) -> bool {
    !m.name.contains('.') && !matches!(m.name, "save" | "quit" | "shutdown" | "auth")
}

/// Whether only the Fanimate window answers `name`, about its own
/// conversation and the person's folders. Everyone else is refused, so only
/// the Assistant's agents are offered it.
pub fn is_window_call(name: &str) -> bool {
    name != "render_frame" && rpc::HOST_METHODS.iter().any(|m| m.name == name)
}

/// Every tool, in the order of the call table.
pub fn tools() -> Vec<Tool> {
    rpc::METHODS
        .iter()
        .chain(rpc::HOST_METHODS)
        .filter(|m| is_tool(m))
        .map(|m| Tool {
            name: m.name,
            description: if m.params.is_empty() {
                m.about.to_owned()
            } else {
                format!("{}. Parameters: {}", m.about, m.params)
            },
            schema: schema_of(m.params),
            edits: m.edits,
        })
        .collect()
}

/// Whether `name` is a tool (the hosts refuse anything else a model invents).
pub fn is_tool_name(name: &str) -> bool {
    rpc::METHODS
        .iter()
        .chain(rpc::HOST_METHODS)
        .any(|m| m.name == name && is_tool(m))
}

/// The JSON Schema of a parameter list written like
/// `"id: number, name: string, frame: number (optional)"`.
///
/// Every name the list holds is a property. Names written one after another
/// before a `name: type` share its type (`"x, y, length: number"`), and
/// `(each optional)` after it covers them all. A type is only said when it is
/// sure: a choice between kinds of value is left to the description. A name
/// marked `(optional)` or `?` is not required. Extra properties are allowed.
pub fn schema_of(params: &str) -> Value {
    let mut properties = Map::new();
    let mut required = Vec::new();
    // names still waiting for the type that the next typed one gives them all
    let mut waiting: Vec<(&str, bool)> = Vec::new();
    let mut add = |name: &str, optional: bool, rest: &str| {
        let mut property = Map::new();
        // a list says what it holds or is left to the description: Google's
        // models refuse every tool when one has a list without `items`
        match (json_type(rest), array_items(rest)) {
            (Some(kind), Some(items)) if kind == "array" => {
                property.insert("type".into(), kind);
                property.insert("items".into(), items);
            }
            (Some(kind), _) if kind != "array" => {
                property.insert("type".into(), kind);
            }
            _ => {}
        }
        if properties
            .insert(name.to_owned(), Value::Object(property))
            .is_none()
            && !optional
        {
            required.push(Value::String(name.to_owned()));
        }
    };
    for part in split_top_level(params) {
        let (head, rest) = match part.split_once(':') {
            Some((head, rest)) => (head.trim(), Some(rest.trim())),
            None => (part.trim(), None),
        };
        let Some((name, mark, note)) = head_of(head) else {
            continue;
        };
        let optional = mark || is_optional(note) || rest.is_some_and(is_optional);
        let Some(rest) = rest else {
            waiting.push((name, optional));
            continue;
        };
        let all = rest.contains("(each optional");
        for (earlier, own) in waiting.drain(..) {
            add(earlier, own || all, rest);
        }
        add(name, optional, rest);
    }
    // nothing said their type
    for (name, optional) in waiting {
        add(name, optional, "");
    }
    json!({
        "type": "object",
        "properties": properties,
        "required": required,
        "additionalProperties": true,
    })
}

/// A parameter's name, whether it ends in `?`, and what follows it in
/// parentheses. `None` for a part that is not a parameter, such as the second
/// half of `"vector" or "group"`.
fn head_of(head: &str) -> Option<(&str, bool, &str)> {
    let end = head
        .find(|c: char| !c.is_ascii_alphanumeric() && c != '_')
        .unwrap_or(head.len());
    let (name, after) = head.split_at(end);
    let mark = after.starts_with('?');
    let note = after.trim_start_matches('?').trim();
    (!name.is_empty() && (note.is_empty() || note.starts_with('('))).then_some((name, mark, note))
}

fn is_optional(text: &str) -> bool {
    text.contains("(optional") || text.contains("(each optional")
}

/// The JSON type a parameter's text starts with, when it is a plain one.
fn json_type(text: &str) -> Option<Value> {
    // what is in parentheses explains the type and does not change it
    let plain = text.split(" (").next().unwrap_or("").trim();
    // words to choose from, all in quotes, are a string
    if plain.starts_with('"') {
        return (!plain.contains(['{', '['])).then(|| Value::String("string".into()));
    }
    // "object or null", "number | [x, y]": a choice between kinds, so no single type
    if plain.contains(" or ") || plain.contains(" | ") {
        return None;
    }
    let first = plain
        .split(|c: char| !c.is_ascii_alphabetic() && c != '[')
        .next()?;
    let kind = match first {
        "number" => "number",
        "string" => "string",
        "bool" | "boolean" => "boolean",
        "object" => "object",
        _ if plain.starts_with('[') => "array",
        _ => return None,
    };
    Some(Value::String(kind.into()))
}

fn array_items(text: &str) -> Option<Value> {
    let inner = text.strip_prefix('[')?.split(']').next()?.trim();
    match inner {
        // a list of points
        "[x, y" => Some(json!({"type": "array", "items": {"type": "number"}})),
        "number" => Some(json!({"type": "number"})),
        "string" => Some(json!({"type": "string"})),
        "object" => Some(json!({"type": "object"})),
        _ => None,
    }
}

/// Split at commas that are not inside quotes, brackets, braces or
/// parentheses.
fn split_top_level(text: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut depth = 0i32;
    let mut quoted = false;
    let mut escaped = false;
    let mut start = 0;
    for (i, c) in text.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        match c {
            '\\' => escaped = true,
            '"' => quoted = !quoted,
            '[' | '{' | '(' if !quoted => depth += 1,
            ']' | '}' | ')' if !quoted => depth -= 1,
            ',' if !quoted && depth == 0 => {
                parts.push(&text[start..i]);
                start = i + 1;
            }
            _ => {}
        }
    }
    if start <= text.len() {
        parts.push(&text[start..]);
    }
    parts.into_iter().filter(|p| !p.trim().is_empty()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn props(schema: &Value) -> &Map<String, Value> {
        schema["properties"].as_object().unwrap()
    }

    #[test]
    fn plain_types_and_required() {
        let s = schema_of("id: number, name: string");
        assert_eq!(props(&s)["id"]["type"], "number");
        assert_eq!(props(&s)["name"]["type"], "string");
        assert_eq!(s["required"], json!(["id", "name"]));
    }

    #[test]
    fn optional_marks_both_styles() {
        let s = schema_of("layer: number, blend?: string, frame: number (optional), unmasked?: bool");
        assert_eq!(s["required"], json!(["layer"]));
        assert_eq!(props(&s)["unmasked"]["type"], "boolean");
        assert_eq!(props(&s)["frame"]["type"], "number");
    }

    #[test]
    fn words_to_choose_from_are_strings_and_mixed_choices_have_no_type() {
        let s =
            schema_of("layer: number, kind: \"slider\" or \"pad\", interp: \"smooth\" | {\"ease\": name}");
        assert_eq!(props(&s)["kind"]["type"], "string");
        assert!(props(&s)["interp"].get("type").is_none());
        assert_eq!(s["required"], json!(["layer", "kind", "interp"]));
    }

    #[test]
    fn names_before_a_typed_one_share_its_type() {
        let s = schema_of("layer: number, x, y, length: number");
        assert_eq!(s["required"], json!(["layer", "x", "y", "length"]));
        assert_eq!(props(&s)["x"]["type"], "number");
        let s = schema_of("layer: number, x, y: number (each optional), rotation (degrees): number");
        assert_eq!(s["required"], json!(["layer", "rotation"]));
        assert_eq!(props(&s)["x"]["type"], "number");
        assert!(props(&s).contains_key("rotation"));
        let s = schema_of("tolerance: number (optional, 0 to 1, default 0.1), end (optional)");
        assert_eq!(s["required"], json!([]));
    }

    #[test]
    fn no_method_loses_a_parameter_or_its_type() {
        // a value that may be of more than one kind
        let choices = [
            ("set_layer_provenance", "provenance"),
            ("set_key_interpolation", "interp"),
            ("set_text_animator_interpolation", "interp"),
            ("set_text_animator_value", "value"),
        ];
        for method in rpc::METHODS.iter().chain(rpc::HOST_METHODS) {
            let schema = schema_of(method.params);
            for part in split_top_level(method.params) {
                let part = part.trim();
                // the rest of a list of choices, not a parameter of its own
                if part.starts_with(['"', '[', '{']) {
                    continue;
                }
                let name: String = part
                    .chars()
                    .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
                    .collect();
                let property = &schema["properties"][&name];
                assert!(property.is_object(), "{}: {name} is lost", method.name);
                assert_eq!(
                    property["type"].is_string(),
                    !choices.contains(&(method.name, name.as_str())),
                    "{}: {name} {property}",
                    method.name
                );
            }
        }
    }

    #[test]
    fn what_a_call_needs_is_required_and_no_more() {
        let required = |name: &str| {
            let tool = tools().into_iter().find(|t| t.name == name).unwrap();
            tool.schema["required"].clone()
        };
        assert_eq!(required("add_bone"), json!(["layer", "name", "x", "y", "length"]));
        assert_eq!(required("fill"), json!(["layer", "x", "y", "color"]));
        assert_eq!(required("set_document"), json!([]));
        assert_eq!(required("bake_spring"), json!(["layer", "bones"]));
        assert_eq!(required("set_layer_transform"), json!(["id"]));
        let tool = tools().into_iter().find(|t| t.name == "set_document").unwrap();
        assert_eq!(tool.schema["properties"]["end"]["type"], "number");
        assert_eq!(tool.schema["properties"]["name"]["type"], "string");
    }

    #[test]
    fn arrays_and_commas_inside_brackets() {
        let s = schema_of("layer: number, bones: [number], stiffness, damping (each optional)");
        assert_eq!(props(&s)["bones"]["type"], "array");
        assert_eq!(props(&s)["bones"]["items"]["type"], "number");
        assert!(props(&s).contains_key("stiffness"));
        let t = schema_of("layer: number, shape: object (kind, x, y, width)");
        assert_eq!(props(&t)["shape"]["type"], "object");
        assert!(
            !props(&t).contains_key("width"),
            "a list inside parentheses is one part"
        );
    }

    #[test]
    fn every_list_in_every_tool_says_what_it_holds() {
        fn check(tool: &str, schema: &Value) {
            if schema["type"] == "array" {
                assert!(schema["items"]["type"].is_string(), "{tool}: {schema}");
                check(tool, &schema["items"]);
            }
        }
        for tool in tools() {
            for schema in props(&tool.schema).values() {
                check(tool.name, schema);
            }
        }
        let s = schema_of("points: [[x, y]], odd: [thing]");
        assert_eq!(props(&s)["points"]["items"]["items"]["type"], "number");
        assert!(props(&s)["odd"].get("type").is_none());
    }

    #[test]
    fn empty_list_is_an_empty_object() {
        let s = schema_of("");
        assert!(props(&s).is_empty());
        assert_eq!(s["type"], "object");
    }

    #[test]
    fn every_method_becomes_a_tool_with_a_valid_name() {
        let all = tools();
        assert!(all.len() > 50, "the table has many tools, got {}", all.len());
        for t in &all {
            assert!(
                t.name.len() <= 64 && t.name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'),
                "{} is not a name every provider accepts",
                t.name
            );
            assert_eq!(t.schema["type"], "object");
            assert!(t.description.starts_with(|c: char| c.is_alphabetic()));
        }
        // the host's own methods and the listing are not tools
        for hidden in ["save", "quit", "shutdown", "auth", "api.version", "api.methods"] {
            assert!(!is_tool_name(hidden), "{hidden}");
        }
        assert!(is_tool_name("add_layer") && is_tool_name("undo") && !is_tool_name("delete_everything"));
    }

    #[test]
    fn a_known_method_has_the_expected_schema() {
        let t = tools()
            .into_iter()
            .find(|t| t.name == "set_layer_transform")
            .unwrap();
        assert!(t.edits);
        assert_eq!(t.schema["required"], json!(["id"]));
        assert!(t.description.contains("keyed after frame 0"));
    }

    #[test]
    fn hostile_parameter_text_does_not_panic() {
        for text in [
            "",
            ",,,",
            "::",
            "a:",
            ":b",
            "\"",
            "[[[",
            "}}}",
            "x: [",
            "é: number",
            "a: number (optional",
        ] {
            let s = schema_of(text);
            assert_eq!(s["type"], "object", "{text:?}");
        }
    }
}
