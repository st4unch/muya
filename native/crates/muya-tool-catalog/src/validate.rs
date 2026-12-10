//! `validate_args`: compares an arguments object with a tool's schema and names the declared keys that do not
//! fit. It reports and refuses nothing (D39): the result feeds the audit field `schemaMismatch`.

use serde_json::Value;

fn type_fits(ty: &str, v: &Value) -> Option<bool> {
    Some(match ty {
        "string" => v.is_string(),
        "boolean" => v.is_boolean(),
        "object" => v.is_object(),
        "array" => v.is_array(),
        "number" => v.is_number(),
        // An integer type accepts any number with a zero fraction.
        "integer" => v.is_i64() || v.is_u64() || v.as_f64().is_some_and(|f| f.fract() == 0.0),
        _ => return None, // not one of the six JSON type names: never reported
    })
}

/// Names of declared keys that do not fit: a `required` key that is absent; a present value whose top-level
/// type differs from the declared one (`null` for a non-required property counts as absent); a value that is
/// not a member of the declared `enum`. Nested structure is not compared; an unknown construct is not reported.
/// `args` that is not an object gives `[]`.
pub fn validate_args(schema: &Value, args: &Value) -> Vec<String> {
    let Some(given) = args.as_object() else { return Vec::new() };
    let required: Vec<&str> = schema["required"]
        .as_array()
        .map(|a| a.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    let mut bad: Vec<String> = Vec::new();
    for r in &required {
        if !given.contains_key(*r) {
            bad.push((*r).to_string());
        }
    }
    let Some(props) = schema["properties"].as_object() else { return bad };
    for (key, decl) in props {
        let Some(v) = given.get(key) else { continue };
        if v.is_null() && !required.contains(&key.as_str()) {
            continue;
        }
        let type_bad = decl["type"].as_str().and_then(|t| type_fits(t, v)) == Some(false);
        let enum_bad = decl["enum"].as_array().is_some_and(|e| !e.contains(v));
        if (type_bad || enum_bad) && !bad.contains(key) {
            bad.push(key.clone());
        }
    }
    bad
}
