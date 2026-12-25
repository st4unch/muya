//! AC-13, AC-14, AC-27(d): the metadata tables and `validate_args`.

use std::collections::BTreeSet;

use muya_tool_catalog::{digest, entries, muya_tools_json, validate_args, MUYA_TOOL_META};
use serde_json::{json, Value};

fn names_of(list: &Value) -> Vec<String> {
    list["tools"].as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap().to_string()).collect()
}

fn set(names: &str) -> BTreeSet<String> {
    names.split_whitespace().map(str::to_string).collect()
}

fn tool(name: &str) -> Value {
    muya_tools_json()["tools"].as_array().unwrap().iter().find(|t| t["name"] == name).unwrap().clone()
}

#[test]
fn meta_covers_every_tool() {
    let tools = names_of(&muya_tools_json());
    let meta: Vec<String> = MUYA_TOOL_META.iter().map(|m| m.name.to_string()).collect();
    assert_eq!(tools.len(), 45);
    assert_eq!(meta.len(), 45);
    assert_eq!(tools.iter().collect::<BTreeSet<_>>(), meta.iter().collect::<BTreeSet<_>>());
    assert_eq!(tools, meta, "catalog order");
}

#[test]
fn the_literal_is_the_frozen_45_tool_golden() {
    let golden = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/golden/tools-list-45.json")).unwrap();
    let line = format!(r#"{{"jsonrpc":"2.0","id":2,"result":{}}}"#, muya_tools_json());
    assert_eq!(golden.strip_suffix('\n').unwrap(), line);
}

#[test]
fn hints_are_exactly_the_prd_tables() {
    let read_only: BTreeSet<String> = MUYA_TOOL_META.iter().filter(|m| m.read_only).map(|m| m.name.to_string()).collect();
    assert_eq!(
        read_only,
        set("ssh_list_servers ssh_list_psmp_profiles list_sessions read_session list_secrets list_operations schedules_list schedule_history bridge_peers usage")
    );
    let pick = |d: Option<bool>| -> BTreeSet<String> {
        MUYA_TOOL_META.iter().filter(|m| m.destructive == d).map(|m| m.name.to_string()).collect()
    };
    let yes = pick(Some(true));
    let unknown = pick(None);
    let no = pick(Some(false));
    assert_eq!(yes, set("ssh_remove_server close_session schedule_delete bridge_revoke ssh_session_close update_secret compact_session ssh_scp"));
    assert_eq!(unknown, set("ssh_run ssh_send ssh_session_exec send_terminal broadcast run_operation run_with_secrets http_request"));
    assert_eq!((yes.len(), unknown.len(), no.len()), (8, 8, 29));
    assert_eq!(yes.len() + unknown.len() + no.len(), 45);
    assert!(read_only.iter().all(|n| no.contains(n)), "the 10 read-only tools are among the 29");
}

#[test]
fn groups_match_the_prd_table() {
    let table: [(&str, &str); 7] = [
        ("ssh", "ssh_list_servers ssh_open ssh_send ssh_session_open ssh_session_exec ssh_session_close ssh_run ssh_add_server ssh_update_server ssh_remove_server ssh_list_psmp_profiles ssh_scp"),
        ("sessions", "open_session list_sessions read_session send_to_session close_session open_terminal send_terminal broadcast compact_session"),
        ("secrets", "list_secrets add_secret get_secret update_secret run_with_secrets http_request"),
        ("operations", "list_operations run_operation"),
        ("schedules", "schedules_list schedule_create schedule_update schedule_set_enabled schedule_delete schedule_run_now schedule_history"),
        ("bridge", "bridge_listen bridge_invite bridge_connect bridge_confirm bridge_peers bridge_send bridge_revoke"),
        ("misc", "usage track_plan"),
    ];
    let counts: Vec<usize> = table.iter().map(|(_, t)| t.split_whitespace().count()).collect();
    assert_eq!(counts, [12, 9, 6, 2, 7, 7, 2]);
    assert_eq!(counts.iter().sum::<usize>(), 45);
    for (group, tools) in table {
        for t in tools.split_whitespace() {
            let m = MUYA_TOOL_META.iter().find(|m| m.name == t).unwrap_or_else(|| panic!("no meta for {t}"));
            assert_eq!(m.group, group, "group of {t}");
        }
    }
}

fn required_of(t: &Value) -> Vec<String> {
    t["inputSchema"]["required"].as_array().map(|a| a.iter().map(|v| v.as_str().unwrap().to_string()).collect()).unwrap_or_default()
}

#[test]
fn destructive_tools_need_a_key() {
    for m in MUYA_TOOL_META.iter().filter(|m| m.destructive == Some(true)) {
        assert!(!required_of(&tool(m.name)).is_empty(), "{} has no required key", m.name);
    }
}

#[test]
fn tools_without_required_are_the_known_13() {
    let none: BTreeSet<String> = muya_tools_json()["tools"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|t| required_of(t).is_empty())
        .map(|t| t["name"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(
        none,
        set("ssh_list_servers list_sessions open_terminal broadcast usage bridge_listen bridge_invite bridge_confirm bridge_peers ssh_list_psmp_profiles list_secrets list_operations schedules_list")
    );
    assert_eq!(none.len(), 13);
}

#[test]
fn entries_carry_the_catalog_shape() {
    let e = entries();
    assert_eq!(e.len(), 68, "the 45 classic tools and the twenty-three Muya 5 ones");
    assert!(e.iter().all(|x| x.id == format!("muya.{}", x.name) && x.server == "muya"));
    let run = e.iter().find(|x| x.name == "ssh_run").unwrap();
    let j = run.to_json(false);
    assert!(j.get("readOnly").is_none() && j.get("destructive").is_none() && j.get("inputSchema").is_none());
    assert!(e.iter().find(|x| x.name == "usage").unwrap().to_json(true)["readOnly"] == json!(true));
}

#[test]
fn digest_is_short_and_names_server_count_and_groups() {
    let d = digest();
    assert!(d.len() <= 600, "{} bytes", d.len());
    assert!(d.contains("muya") && d.contains("68"));
    for g in ["ssh 12", "sessions 19", "secrets 6", "operations 2", "schedules 7", "bridge 7", "misc 2", "mcp 4", "resources 3", "crews 6"] {
        assert!(d.contains(g), "digest lacks {g}: {d}");
    }
    assert_eq!(d, digest());
}

/// An argument object built from the schema: every required key with a value of the declared type, the first
/// enum member where one exists, every optional key `null`.
fn built_args(schema: &Value) -> Value {
    let required = required_of(&json!({ "inputSchema": schema }));
    let mut o = serde_json::Map::new();
    if let Some(props) = schema["properties"].as_object() {
        for (k, p) in props {
            if !required.contains(k) {
                o.insert(k.clone(), Value::Null);
                continue;
            }
            let v = if let Some(first) = p["enum"].as_array().and_then(|e| e.first()) {
                first.clone()
            } else {
                match p["type"].as_str() {
                    Some("string") => json!("x"),
                    Some("integer") => json!(1),
                    Some("number") => json!(1.5),
                    Some("boolean") => json!(true),
                    Some("object") => json!({}),
                    Some("array") => json!([]),
                    other => panic!("unplanned type {other:?} for {k}"),
                }
            };
            o.insert(k.clone(), v);
        }
    }
    Value::Object(o)
}

#[test]
fn validate_args_reports_only() {
    for t in muya_tools_json()["tools"].as_array().unwrap() {
        let schema = &t["inputSchema"];
        assert_eq!(validate_args(schema, &built_args(schema)), Vec::<String>::new(), "{}", t["name"]);
    }
    let ssh_run = tool("ssh_run")["inputSchema"].clone();
    assert_eq!(validate_args(&ssh_run, &json!({})), ["alias"]);
    assert_eq!(validate_args(&ssh_run, &json!({"zz": 1})), ["alias"]);
    assert_eq!(validate_args(&ssh_run, &json!({"alias": 5})), ["alias"]);
    assert!(validate_args(&ssh_run, &json!("x")).is_empty(), "not an object");
    let plan = tool("track_plan")["inputSchema"].clone();
    assert_eq!(validate_args(&plan, &json!({"title": "t", "status": 5})), ["status"]);
    assert_eq!(validate_args(&plan, &json!({"title": "t", "status": "nope"})), ["status"]);
    assert!(validate_args(&plan, &json!({"title": "t", "status": "done"})).is_empty());
    for decl in [json!({}), json!({"type": "weird"}), json!({"type": ["string", "null"]}), json!({"type": "null"})] {
        let schema = json!({"type": "object", "properties": {"k": decl}, "required": ["k"]});
        assert!(validate_args(&schema, &json!({"k": 5})).is_empty(), "{schema}");
    }
    // An integer type accepts a number with a zero fraction; a fraction is a mismatch.
    let schema = json!({"type": "object", "properties": {"n": {"type": "integer"}}});
    assert!(validate_args(&schema, &json!({"n": 2.0})).is_empty());
    assert_eq!(validate_args(&schema, &json!({"n": 2.5})), ["n"]);
}

#[test]
fn the_muya_5_tools_follow_the_45_and_carry_their_meta() {
    use muya_tool_catalog::{native_tools_json, NATIVE_TOOL_META};
    let native = names_of(&native_tools_json());
    let background = ["start_background_agent", "read_background_agents", "send_to_background_agent", "stop_background_agent"];
    assert_eq!(native[..5], ["mcp_add_server", "mcp_update_server", "mcp_list_servers", "mcp_remove_server", "list_terminals"]);
    assert_eq!(native[5..9], background);
    let crews = ["list_crews", "save_crew", "run_crew", "read_crew_run", "continue_crew_run", "stop_crew_run"];
    assert_eq!(native[9..15], crews);
    assert!(NATIVE_TOOL_META[9..15].iter().all(|m| m.group == "crews"));
    assert_eq!(native[15..], ["search_resources", "read_resource", "load_resources", "muya_agent", "search_history", "read_history", "model_provider_propose", "background_agent_models"]);
    assert_eq!(native, NATIVE_TOOL_META.iter().map(|m| m.name).collect::<Vec<_>>());
    let all: Vec<String> = entries().into_iter().map(|e| e.name).collect();
    assert_eq!(&all[45..], native.as_slice(), "appended after the frozen 45, in order");
    assert!(NATIVE_TOOL_META.iter().filter(|m| m.name.starts_with("mcp_")).all(|m| m.group == "mcp"));
    assert!(NATIVE_TOOL_META.iter().filter(|m| background.contains(&m.name)).all(|m| m.group == "sessions"));
    for name in ["search_resources", "read_resource", "load_resources"] {
        let entry = NATIVE_TOOL_META.iter().find(|meta| meta.name == name).unwrap();
        assert_eq!((entry.read_only, entry.destructive, entry.group), (true, Some(false), "resources"));
    }
    for name in ["search_history", "read_history"] {
        let entry = NATIVE_TOOL_META.iter().find(|meta| meta.name == name).unwrap();
        assert_eq!((entry.read_only, entry.destructive, entry.group), (true, Some(false), "sessions"));
    }
    let lt = NATIVE_TOOL_META.iter().find(|m| m.name == "list_terminals").unwrap();
    assert_eq!((lt.read_only, lt.destructive, lt.group), (true, Some(false), "sessions"), "read-only, no arguments, in the sessions group");
    assert_eq!(native_tools_json()["tools"][4]["inputSchema"], json!({"type": "object", "additionalProperties": false}));
    let mut seen = BTreeSet::new();
    assert!(all.iter().all(|n| seen.insert(n.clone())), "no name twice");
    for t in native_tools_json()["tools"].as_array().unwrap() {
        assert_eq!(t["inputSchema"]["additionalProperties"], json!(false), "{}", t["name"]);
    }
    // A credential is a name: the schema has no field that could carry a value.
    let add = &native_tools_json()["tools"][0];
    let props: Vec<&str> = add["inputSchema"]["properties"].as_object().unwrap().keys().map(String::as_str).collect();
    assert!(props.iter().all(|p| !matches!(*p, "value" | "token" | "password" | "key" | "headers")), "{props:?}");
}

#[test]
fn ac46_the_provider_tools_are_the_last_of_muyas_own() {
    use muya_tool_catalog::{native_tools_json, NATIVE_TOOL_META};
    let meta: Vec<_> = NATIVE_TOOL_META.iter().rev().take(2).rev().map(|m| (m.name, m.read_only, m.destructive, m.group)).collect();
    assert_eq!(meta, [("model_provider_propose", false, Some(false), "sessions"), ("background_agent_models", true, Some(false), "sessions")]);
    let tools = native_tools_json()["tools"].as_array().unwrap().clone();
    let last: Vec<_> = tools[tools.len() - 2..].iter().map(|t| (t["name"].as_str().unwrap(), t["inputSchema"]["additionalProperties"] == json!(false))).collect();
    assert_eq!(last, [("model_provider_propose", true), ("background_agent_models", true)]);
}

#[test]
fn no_tool_description_names_a_model_version() {
    use muya_tool_catalog::{muya_tools_json, native_tools_json};
    // A family name with a version number behind it: such a name goes out of date.
    let families = ["claude", "opus", "sonnet", "haiku", "fable", "mythos", "gpt", "gemini", "llama", "mistral", "qwen", "deepseek"];
    let versioned = |text: &str| {
        let text = text.to_ascii_lowercase();
        families.iter().any(|f| text.match_indices(f).any(|(at, _)| text[at + f.len()..].trim_start_matches(['-', '_', ' ', '.']).starts_with(|c: char| c.is_ascii_digit())))
    };
    for name in ["gpt-6.2-sol", "Claude Opus 5", "claude-mythos-5-2"] {
        assert!(versioned(name), "{name}");
    }
    assert!(!versioned("opus, sonnet, haiku or a full model id"));
    fn texts<'a>(v: &'a serde_json::Value, out: &mut Vec<&'a str>) {
        match v {
            serde_json::Value::Object(o) => o.iter().for_each(|(k, v)| match v.as_str() {
                Some(t) if k == "description" => out.push(t),
                _ => texts(v, out),
            }),
            serde_json::Value::Array(a) => a.iter().for_each(|v| texts(v, out)),
            _ => {}
        }
    }
    // What else an agent reads about starting agents: the guides, the built-in crews and the crew writer's guide.
    for (at, text) in [
        ("muya-mcp skill", include_str!("../../../../claude-plugin/muya-mcp/skills/muya-mcp/SKILL.md")),
        ("muya-agents skill", include_str!("../../../../claude-plugin/muya-mcp/skills/muya-agents/SKILL.md")),
        ("crew.rs", include_str!("../../muya-core/src/background/crew.rs")),
        ("developer crew", include_str!("../../muya-core/src/background/crews/developer.json")),
        ("daily crew", include_str!("../../muya-core/src/background/crews/daily.json")),
        ("video crew", include_str!("../../muya-core/src/background/crews/video.json")),
    ] {
        assert!(!versioned(text), "{at}");
    }
    for list in [muya_tools_json(), native_tools_json()] {
        let mut all = vec![];
        texts(&list, &mut all);
        assert!(all.len() > 10);
        let bad: Vec<&&str> = all.iter().filter(|t| versioned(t)).collect();
        assert!(bad.is_empty(), "{bad:?}");
    }
}
