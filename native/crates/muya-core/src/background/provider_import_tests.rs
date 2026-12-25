use super::*;

/// A sentinel that must never come back.
const KEY: &str = "SENTINEL-KEY-4711";

struct Home(tempfile::TempDir);

impl Home {
    fn new() -> Self {
        Self(tempfile::tempdir().unwrap())
    }

    fn path(&self, rel: &str) -> PathBuf {
        self.0.path().join(rel)
    }

    fn write(&self, rel: &str, content: impl AsRef<[u8]>) {
        let path = self.path(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, content).unwrap();
    }

    fn env(&self, more: &[(&str, &str)]) -> Vec<(String, String)> {
        let home = self.0.path().to_string_lossy().into_owned();
        std::iter::once(("HOME".to_string(), home)).chain(more.iter().map(|(k, v)| (k.to_string(), v.to_string()))).collect()
    }

    fn import(&self, more: &[(&str, &str)]) -> Value {
        import(&self.env(more))
    }
}

fn result(answer: &Value, client: &str) -> String {
    answer["clients"].as_array().unwrap().iter().find(|c| c["client"] == client).unwrap()["result"].as_str().unwrap().into()
}

fn drafts(answer: &Value) -> Vec<Value> {
    answer["drafts"].as_array().unwrap().clone()
}

fn skipped(answer: &Value) -> Vec<(String, String, String)> {
    let of = |s: &Value, k: &str| s[k].as_str().unwrap().to_string();
    answer["skipped"].as_array().unwrap().iter().map(|s| (of(s, "client"), of(s, "name"), of(s, "reason"))).collect()
}

fn reason(answer: &Value, name: &str) -> String {
    skipped(answer).into_iter().find(|(_, n, _)| n == name).unwrap_or_else(|| panic!("{name} not skipped: {answer}")).2
}

fn draft<'a>(all: &'a [Value], name: &str) -> &'a Value {
    all.iter().find(|d| d["provider"]["name"] == name).unwrap_or_else(|| panic!("no draft {name}: {all:?}"))
}

#[test]
fn ac37_nothing_there_is_nothing_found() {
    let h = Home::new();
    let got = h.import(&[]);
    for client in ["codex", "opencode", "claude"] {
        assert_eq!(result(&got, client), "nothing found");
    }
    assert_eq!((drafts(&got), skipped(&got)), (vec![], vec![]));
    assert_eq!(import(&[])["drafts"], json!([]), "without HOME nothing is read");
}

#[test]
fn ac37_codex_providers_profiles_and_what_is_left_out() {
    let h = Home::new();
    h.write(
        ".codex/config.toml",
        format!(
            r#"# a comment
model_provider = "proxy"
model = "example-model"
model_context_window = 200000

[model_providers.proxy]
name = "Example proxy"
base_url = "https://Models.Example.test:443/v1/"
env_key = "EXAMPLE_KEY"
query_params = {{ api-version = "2026-01-01", api_key = "{KEY}" }}
env_http_headers = {{ X-Team = "EXAMPLE_TEAM" }}

[model_providers.local]
base_url = "http://127.0.0.1:8080/v1"

[model_providers.filed]
base_url = "https://filed.example.test/v1"
experimental_bearer_token = "{KEY}"
http_headers = {{ x-literal = "{KEY}-header" }}

[model_providers.openai]
base_url = "https://reserved.example.test/v1"
[model_providers.signin]
base_url = "https://signin.example.test/v1"
requires_openai_auth = true
[model_providers.helper]
base_url = "https://helper.example.test/v1"
auth = {{ command = "/bin/sh" }}
[model_providers.cloud]
base_url = "https://cloud.example.test/v1"
aws = {{ region = "x" }}
[model_providers.nowhere]
env_key = "NOWHERE_KEY"
[model_providers.chat]
base_url = "https://chat.example.test/v1"
wire_api = "chat"
[model_providers.userinfo]
base_url = "https://user:{KEY}@userinfo.example.test/v1"
"#
        ),
    );
    h.write(".codex/fast.config.toml", "model_provider = \"filed\"\nmodel = \"second-model\"\n");
    h.write(".codex/same.config.toml", "model = \"profile-model\"\n");
    // A header variable without a word for a secret counts when it is set.
    let got = h.import(&[("EXAMPLE_TEAM", "docs")]);
    assert_eq!(result(&got, "codex"), "found");
    let all = drafts(&got);
    assert_eq!(all.len(), 3, "{got}");
    assert_eq!(
        draft(&all, "Example proxy"),
        &json!({"client": "codex", "needsKey": true, "keyHint": "your Codex setup reads it from EXAMPLE_KEY", "provider": {
            "name": "Example proxy", "api": "openai-responses", "baseUrl": "https://models.example.test/v1?api-version=2026-01-01",
            "auth": "bearer", "headerNames": ["x-team"], "envNames": ["EXAMPLE_KEY", "EXAMPLE_TEAM"], "source": "codex",
            "models": [{"id": "example-model", "contextWindow": 200000}, {"id": "profile-model"}]}})
    );
    let local = draft(&all, "local");
    assert_eq!((&local["provider"]["auth"], &local["needsKey"], &local["provider"]["models"]), (&json!("none"), &json!(false), &json!([])));
    assert!(local.get("keyHint").is_none());
    let filed = draft(&all, "filed");
    assert_eq!(filed["keyHint"], "your Codex setup has it in the file");
    assert_eq!(filed["provider"]["headerNames"], json!(["x-literal"]));
    assert_eq!(filed["provider"]["models"], json!([{"id": "second-model"}]));
    assert_eq!(reason(&got, "openai"), "Codex has this provider built in.");
    assert_eq!(reason(&got, "signin"), "It uses the ChatGPT or OpenAI sign-in of Codex.");
    assert_eq!(reason(&got, "helper"), HELPER);
    assert_eq!(reason(&got, "cloud"), "It uses Amazon Bedrock.");
    assert_eq!(reason(&got, "nowhere"), NO_ADDRESS);
    assert_eq!(reason(&got, "chat"), "It uses a format Codex no longer supports.");
    assert_eq!(reason(&got, "userinfo"), "Its address has a user name or a password in it.");
    assert!(!got.to_string().contains("4711"), "{got}");
}

const OLD_LAYOUT: &str = r#"{
  "$schema": "https://opencode.ai/config.json",
  "provider": {
    "acme": {"npm": "@ai-sdk/openai-compatible", "name": "Acme", "options": {"baseURL": "https://acme.example.test/v1",
      "apiKey": "{env:ACME_KEY}", "headers": {"X-Org": "{env:ACME_ORG}"}},
      "models": {"big": {"name": "Big one", "limit": {"context": 64000, "output": 8000}, "reasoning": true,
        "modalities": {"input": ["text", "image"]}}, "off": {"disabled": true}}},
    "openai": {"options": {"baseURL": "https://resp.example.test/v1", "apiKey": "{file:./secret}"}, "models": {"m": {}}},
    "anthropic": {"options": {"baseURL": "https://ant.example.test/v1", "apiKey": "SENTINEL-KEY-4711"}, "models": {"c": {}}},
    "other": {"npm": "@ai-sdk/google", "options": {"baseURL": "https://g.example.test"}},
    "noaddress": {"npm": "@ai-sdk/openai-compatible"},
    "variable": {"npm": "@ai-sdk/openai-compatible", "options": {"baseURL": "{env:WHERE}"}}
  }
}"#;

const NEW_LAYOUT: &str = r#"{
  // the newer layout, with comments
  "providers": {
    "newer": {"package": "aisdk:@ai-sdk/openai-compatible", "env": ["NEWER_KEY"],
      "settings": {"baseURL": "https://newer.example.test/v1"}, /* block */
      "models": {"alias": {"modelID": "real-id", "limit": {"context": 1000, "output": 100},
        "capabilities": {"input": ["image"]}},},
    },
  },
}"#;

#[test]
fn ac37_both_opencode_layouts_and_comments() {
    let h = Home::new();
    h.write(".config/opencode/opencode.json", OLD_LAYOUT);
    h.write(".config/opencode/opencode.jsonc", NEW_LAYOUT);
    let got = h.import(&[("ACME_ORG", "docs")]);
    assert_eq!(result(&got, "opencode"), "found");
    let all = drafts(&got);
    assert_eq!(all.len(), 4, "{got}");
    assert_eq!(
        draft(&all, "Acme"),
        &json!({"client": "opencode", "needsKey": true, "keyHint": "your opencode setup reads it from ACME_KEY", "provider": {
            "name": "Acme", "api": "openai-completions", "baseUrl": "https://acme.example.test/v1", "auth": "bearer",
            "headerNames": ["x-org"], "envNames": ["ACME_KEY", "ACME_ORG"], "source": "opencode",
            "models": [{"id": "big", "name": "Big one", "contextWindow": 64000, "maxTokens": 8000, "reasoning": true, "images": true}]}})
    );
    let openai = draft(&all, "openai");
    assert_eq!((&openai["provider"]["api"], &openai["keyHint"]), (&json!("openai-responses"), &json!("your opencode setup reads it from a file")));
    let anthropic = draft(&all, "anthropic");
    assert_eq!(anthropic["provider"]["baseUrl"], "https://ant.example.test");
    assert_eq!((&anthropic["provider"]["api"], &anthropic["provider"]["auth"]), (&json!("anthropic-messages"), &json!("x-api-key")));
    let newer = draft(&all, "newer");
    assert_eq!(newer["provider"]["models"], json!([{"id": "real-id", "contextWindow": 1000, "maxTokens": 100, "images": true}]));
    assert_eq!((&newer["keyHint"], &newer["provider"]["envNames"]), (&json!("your opencode setup reads it from NEWER_KEY"), &json!(["NEWER_KEY"])));
    assert_eq!(reason(&got, "other"), "Muya cannot use its package.");
    assert_eq!(reason(&got, "noaddress"), NO_ADDRESS);
    assert_eq!(reason(&got, "variable"), "Its address comes from a variable or a file.");
    assert!(!got.to_string().contains("4711"), "{got}");
}

#[test]
fn ac37_claude_settings_over_the_environment() {
    let h = Home::new();
    h.write(
        ".claude/settings.json",
        format!(
            r#"{{"env": {{"ANTHROPIC_BASE_URL": "https://gate.example.test/anthropic", "ANTHROPIC_API_KEY": "{KEY}",
            "ANTHROPIC_MODEL": "claude-example", "ANTHROPIC_CUSTOM_HEADERS": "X-Team: {KEY}-team\nAuthorization: Bearer {KEY}"}}}}"#
        ),
    );
    let got = h.import(&[("ANTHROPIC_BASE_URL", "https://env.example.test"), ("ANTHROPIC_DEFAULT_HAIKU_MODEL", "claude-small")]);
    assert_eq!(result(&got, "claude"), "found");
    assert_eq!(
        drafts(&got),
        vec![json!({"client": "claude", "needsKey": true, "keyHint": "your Claude Code setup has it in the file", "provider": {
            "name": "Claude Code gateway", "api": "anthropic-messages", "baseUrl": "https://gate.example.test/anthropic",
            "auth": "x-api-key", "headerNames": ["x-team"], "envNames": ["ANTHROPIC_API_KEY", "ANTHROPIC_CUSTOM_HEADERS"],
            "source": "claude", "models": [{"id": "claude-example"}, {"id": "claude-small"}]}})]
    );
    assert!(!got.to_string().contains("4711"), "{got}");
}

#[test]
fn ac37_claude_from_the_login_environment_alone() {
    let h = Home::new();
    let got = h.import(&[("ANTHROPIC_BASE_URL", "https://env.example.test"), ("ANTHROPIC_AUTH_TOKEN", KEY)]);
    assert_eq!(result(&got, "claude"), "found");
    let all = drafts(&got);
    assert_eq!(all[0]["provider"]["auth"], "bearer");
    assert_eq!(all[0]["keyHint"], "your Claude Code setup reads it from ANTHROPIC_AUTH_TOKEN");
    assert!(!got.to_string().contains("4711"));
}

#[test]
fn ac37_claude_sign_ins_that_cannot_be_imported() {
    let h = Home::new();
    h.write(".claude/settings.json", r#"{"apiKeyHelper": "/bin/true", "env": {"ANTHROPIC_BASE_URL": "https://gate.example.test"}}"#);
    let got = h.import(&[]);
    assert_eq!((drafts(&got).len(), reason(&got, "Claude Code gateway")), (0, HELPER.to_string()));
    h.write(".claude/settings.json", r#"{"env": {"CLAUDE_CODE_USE_BEDROCK": "1", "CLAUDE_CODE_USE_VERTEX": "true", "CLAUDE_CODE_USE_FOUNDRY": "1", "ANTHROPIC_BASE_URL": "https://gate.example.test"}}"#);
    let got = h.import(&[]);
    assert_eq!(drafts(&got), Vec::<Value>::new());
    assert_eq!(skipped(&got).iter().map(|s| s.1.as_str()).collect::<Vec<_>>(), ["Amazon Bedrock", "Google Vertex AI", "Microsoft Foundry"]);
}

#[test]
fn a_plan_token_is_never_offered() {
    let token = format!("sk-ant-{}-{KEY}", "oat01");
    let h = Home::new();
    h.write(".claude/settings.json", json!({"env": {"ANTHROPIC_BASE_URL": "https://gate.example.test", "ANTHROPIC_AUTH_TOKEN": token}}).to_string());
    h.write(".codex/config.toml", format!("[model_providers.plan]\nbase_url = \"https://c.example.test/v1\"\nexperimental_bearer_token = \"{token}\"\n"));
    h.write(".config/opencode/opencode.json", json!({"provider": {"plan": {"npm": "@ai-sdk/anthropic", "options": {"baseURL": "https://o.example.test/v1", "apiKey": token}}}}).to_string());
    let got = h.import(&[]);
    assert_eq!(drafts(&got), Vec::<Value>::new(), "{got}");
    assert_eq!(skipped(&got).iter().map(|s| (s.0.as_str(), s.2.as_str())).collect::<Vec<_>>(), [("codex", PLAN), ("opencode", PLAN), ("claude", PLAN)]);
    assert!(!got.to_string().contains("sk-ant"));
}

#[test]
fn a_gateway_key_beside_a_plan_token_is_still_offered() {
    let h = Home::new();
    let oauth = format!("sk-ant-{}-x", "oat01");
    let got = h.import(&[("ANTHROPIC_BASE_URL", "https://gate.example.test"), ("ANTHROPIC_API_KEY", KEY), ("CLAUDE_CODE_OAUTH_TOKEN", &oauth)]);
    assert_eq!(drafts(&got).len(), 1);
    assert!(!got.to_string().contains("sk-ant"));
}

/// A key pasted where a name, a model or a variable belongs.
#[test]
fn a_key_in_the_wrong_field_does_not_come_back() {
    let h = Home::new();
    let pasted = format!("sk-{KEY}");
    h.write(
        ".codex/config.toml",
        format!(
            "model_provider = \"a\"\nmodel = \"{pasted}\"\n[model_providers.a]\nname = \"{pasted}\"\nbase_url = \"https://a.example.test/v1\"\nenv_key = \"{}\"\n\
             [model_providers.b]\nname = \"{KEY}\"\nbase_url = \"https://b.example.test/v1\"\nexperimental_bearer_token = \"{KEY}\"\n\
             [model_providers.c]\nbase_url = \"https://c.example.test/{pasted}/v1?code={pasted}\"\n",
            "a1b2c3d4e5f6a7b8c9d0e1f2"
        ),
    );
    let got = h.import(&[]);
    assert!(!got.to_string().contains("4711") && !got.to_string().contains("a1b2c3d4"), "{got}");
    assert_eq!(reason(&got, "c"), HOLDS_KEY);
}

#[test]
fn ac37_a_file_that_configures_no_provider_is_nothing_found() {
    let h = Home::new();
    h.write(".codex/config.toml", "model = \"example-model\"\n[projects.\"/x\"]\ntrust_level = \"trusted\"\n");
    h.write(".config/opencode/opencode.json", r#"{"$schema": "https://opencode.ai/config.json", "model": "a/b"}"#);
    h.write(".claude/settings.json", r#"{"permissions": {"allow": []}, "env": {"ANTHROPIC_MODEL": "claude-example"}}"#);
    let got = h.import(&[]);
    for client in ["codex", "opencode", "claude"] {
        assert_eq!(result(&got, client), "nothing found", "{got}");
    }
    assert_eq!((drafts(&got), skipped(&got)), (vec![], vec![]));
}

#[test]
fn a_profile_that_changes_a_provider_gives_its_own_draft() {
    let h = Home::new();
    h.write(".codex/config.toml", "model_provider = \"p\"\nmodel = \"first\"\n[model_providers.p]\nbase_url = \"https://one.example.test/v1\"\nenv_key = \"ONE_KEY\"\n");
    h.write(".codex/two.config.toml", "model = \"second\"\n[model_providers.p]\nbase_url = \"https://two.example.test/v1\"\n");
    h.write(".codex/same.config.toml", "model = \"third\"\n");
    let got: Vec<_> = drafts(&h.import(&[])).iter().map(|d| json!([d["provider"]["baseUrl"], d["provider"]["envNames"], d["provider"]["models"]])).collect();
    assert_eq!(
        got,
        [
            json!(["https://one.example.test/v1", ["ONE_KEY"], [{"id": "first"}, {"id": "third"}]]),
            json!(["https://two.example.test/v1", ["ONE_KEY"], [{"id": "second"}]]),
        ]
    );
}

#[test]
fn ac37_what_is_no_known_layout() {
    let h = Home::new();
    h.write(".codex/config.toml", format!("this is not toml = = {KEY}"));
    h.write(".config/opencode/opencode.json", "[1, 2, 3]");
    h.write(".claude/settings.json", r#"{"env": "text"}"#);
    let got = h.import(&[]);
    for client in ["codex", "opencode", "claude"] {
        assert_eq!(result(&got, client), "format not recognised", "{got}");
    }
    assert!(skipped(&got).iter().all(|s| s.2 == NOT_KNOWN) && !got.to_string().contains("4711"), "{got}");
    h.write(".codex/config.toml", "unrelated = 1\n");
    h.write(".config/opencode/opencode.json", r#"{"unrelated": 1}"#);
    h.write(".claude/settings.json", [0xff, 0xfe, 0x00]);
    let got = h.import(&[]);
    for client in ["codex", "opencode", "claude"] {
        assert_eq!(result(&got, client), "format not recognised", "{got}");
    }
}

#[test]
fn a_broken_client_does_not_stop_the_others() {
    let h = Home::new();
    h.write(".codex/config.toml", "= broken");
    h.write(".config/opencode/opencode.json", OLD_LAYOUT);
    let got = h.import(&[]);
    assert_eq!((result(&got, "codex").as_str(), result(&got, "opencode").as_str()), ("format not recognised", "found"));
    assert!(!drafts(&got).is_empty());
}

fn padded(len: u64) -> String {
    let start = r#"{"provider": {"p": {"npm": "@ai-sdk/openai-compatible", "options": {"baseURL": "https://p.example.test/v1"}}}} //"#;
    format!("{start}{}", " ".repeat(len as usize - start.len()))
}

#[test]
fn a_file_over_the_limit_is_refused() {
    let h = Home::new();
    h.write(".config/opencode/opencode.json", padded(MAX_FILE));
    assert_eq!(drafts(&h.import(&[])).len(), 1, "1 MiB is read");
    h.write(".config/opencode/opencode.json", padded(MAX_FILE + 1));
    let got = h.import(&[]);
    assert_eq!((drafts(&got).len(), result(&got, "opencode").as_str()), (0, "found"));
    assert_eq!(reason(&got, "opencode.json"), "It is larger than 1 MiB.");
}

#[test]
fn links_pipes_folders_and_locked_files() {
    let outside = Home::new();
    outside.write("opencode.json", OLD_LAYOUT);
    let h = Home::new();
    std::fs::create_dir_all(h.path(".config/opencode")).unwrap();
    std::os::unix::fs::symlink(outside.path("opencode.json"), h.path(".config/opencode/opencode.json")).unwrap();
    let got = h.import(&[]);
    assert_eq!((drafts(&got).len(), reason(&got, "opencode.json").as_str()), (0, "It is a link that leads out of your home folder."));

    // A link that stays inside the home folder is followed.
    h.write("dotfiles/opencode.jsonc", NEW_LAYOUT);
    std::os::unix::fs::symlink(h.path("dotfiles/opencode.jsonc"), h.path(".config/opencode/opencode.jsonc")).unwrap();
    assert_eq!(drafts(&h.import(&[])).len(), 1);

    std::fs::create_dir_all(h.path(".claude/settings.json")).unwrap();
    std::fs::create_dir_all(h.path(".codex")).unwrap();
    let pipe = std::ffi::CString::new(h.path(".codex/config.toml").to_str().unwrap()).unwrap();
    // SAFETY: a valid path that lives for the call.
    assert_eq!(unsafe { libc::mkfifo(pipe.as_ptr(), 0o600) }, 0);
    h.write(".codex/locked.config.toml", "model = \"m\"");
    std::fs::set_permissions(h.path(".codex/locked.config.toml"), std::os::unix::fs::PermissionsExt::from_mode(0)).unwrap();
    let got = h.import(&[]);
    assert_eq!(reason(&got, "settings.json"), "It is not a regular file.");
    assert_eq!(reason(&got, "config.toml"), "It is not a regular file.");
    assert_eq!(reason(&got, "locked.config.toml"), "It could not be read.");
}

#[test]
fn folders_named_by_variables() {
    let h = Home::new();
    let other = Home::new();
    let file = "[model_providers.x]\nbase_url = \"https://named.example.test/v1\"\n";
    other.write("config.toml", file);
    let named = other.0.path().to_string_lossy().into_owned();
    assert_eq!(drafts(&h.import(&[("CODEX_HOME", &named)])).len(), 1, "a folder the user named may lie elsewhere");
    other.write("opencode/opencode.json", OLD_LAYOUT);
    other.write("settings.json", r#"{"env": {"ANTHROPIC_BASE_URL": "https://named.example.test"}}"#);
    let got = h.import(&[("XDG_CONFIG_HOME", &named), ("CLAUDE_CONFIG_DIR", &named)]);
    assert_eq!(drafts(&got).len(), 4, "{got}");
    // A variable that names a folder inside the home folder does not let a link lead out of it.
    let elsewhere = Home::new();
    elsewhere.write("opencode.json", OLD_LAYOUT);
    std::fs::create_dir_all(h.path(".config")).unwrap();
    std::os::unix::fs::symlink(elsewhere.0.path(), h.path(".config/opencode")).unwrap();
    let config = h.path(".config").to_string_lossy().into_owned();
    let got = h.import(&[("XDG_CONFIG_HOME", &config)]);
    assert_eq!(reason(&got, "opencode.json"), "It is a link that leads out of your home folder.");
    // A relative name would be read against the daemon's own folder.
    h.write(".codex/config.toml", file);
    assert_eq!(drafts(&h.import(&[("CODEX_HOME", "relative")])).len(), 1);
}

/// A file of nothing but nesting must end as a broken file, not take the daemon's stack with it.
#[test]
fn a_deeply_nested_file_is_refused() {
    let h = Home::new();
    let deep = |open: &str, close: &str| format!("{}1{}", open.repeat(100_000), close.repeat(100_000));
    for toml in [format!("model_providers = {}", deep("{a=", "}")), format!("x = {}", deep("[", "]")), format!("model{} = 1", ".a".repeat(400_000)), format!("[model_providers{}]", ".a".repeat(400_000))] {
        h.write(".codex/config.toml", toml);
        h.import(&[]);
    }
    h.write(".config/opencode/opencode.json", format!("{}1{}", "{\"provider\":".repeat(50_000), "}".repeat(50_000)));
    h.write(".claude/settings.json", deep("[", "]"));
    let got = h.import(&[]);
    for client in ["opencode", "claude"] {
        assert_eq!(result(&got, client), "format not recognised", "{got}");
    }
}

#[test]
fn a_file_with_more_than_64_provider_tables_is_refused() {
    let tables = |n: usize| (0..n).map(|i| format!("[model_providers.p{i}]\nbase_url = \"https://p{i}.example.test/v1\"\n")).collect::<String>();
    let h = Home::new();
    h.write(".codex/config.toml", tables(MAX_ENTRIES));
    assert_eq!(drafts(&h.import(&[])).len(), MAX_ENTRIES, "64 are read");
    h.write(".codex/config.toml", tables(MAX_ENTRIES + 1));
    h.write(".codex/two.config.toml", tables(1));
    let got = h.import(&[]);
    assert_eq!(reason(&got, "config.toml"), TOO_MANY);
    assert_eq!(drafts(&got).len(), 1, "the other files are still read: {got}");
}

/// Each field for the name of a variable, with something there that is no conventional name.
#[test]
fn what_is_no_conventional_name_is_never_shown_as_one() {
    // Made up, and put together here so that no scanner takes them for real.
    let odd = |n: usize| format!("{}{n}", ["qz7", "Lm2x", "Kd4t"].concat());
    let shaped = [["AKIA", "IOSFODNN7EXAMPLE"].concat(), ["GHP_", "QA7LM2ZX9KD4"].concat(), ["Q7W8E9R0T1", "Y2U3I4O5P6"].concat(), "lower_case_name".into()];
    let h = Home::new();
    let codex = shaped.iter().enumerate().map(|(i, n)| format!("[model_providers.s{i}]\nbase_url = \"https://s{i}.example.test/v1\"\nenv_key = \"{n}\"\n")).collect::<String>();
    h.write(
        ".codex/config.toml",
        format!("{codex}[model_providers.h]\nbase_url = \"https://h.example.test/v1\"\nenv_http_headers = {{ x-team = \"{}\" }}\n", odd(1)),
    );
    h.write(
        ".config/opencode/opencode.json",
        json!({"provider": {
            "r": {"npm": "@ai-sdk/openai-compatible", "options": {"baseURL": "https://r.example.test/v1", "apiKey": format!("{{env:{}}}", odd(2))},
                "headers": {"x-team": format!("{{env:{}}}", odd(3))}},
            "l": {"npm": "@ai-sdk/openai-compatible", "env": [odd(4)], "options": {"baseURL": "https://l.example.test/v1"}},
        }})
        .to_string(),
    );
    let got = h.import(&[]);
    let all = drafts(&got);
    assert_eq!(all.len(), 7, "{got}");
    let text = got.to_string();
    assert!(!shaped.iter().cloned().chain((1..5).map(odd)).any(|v| text.contains(&v)), "{got}");
    for d in &all {
        assert_eq!((&d["needsKey"], &d["provider"]["envNames"]), (&json!(true), &json!([])), "{d}");
        assert_eq!(d["keyHint"], format!("your {} setup reads it from a variable", if d["client"] == "codex" { "Codex" } else { "opencode" }), "{d}");
    }
}

/// The last guard sees what was rejected, wherever else it turns up, also when its own entry gives nothing.
#[test]
fn a_rejected_name_does_not_come_back_in_another_field() {
    let odd = ["qz7", "Lm2x", "Kd4t"].concat();
    let fields = [
        format!("[model_providers.a]\nenv_key = \"{odd}\"\n"),
        format!("[model_providers.a]\nenv_http_headers = {{ x-team = \"{odd}\" }}\n"),
    ];
    let other = |h: &Home| h.write(".config/opencode/opencode.json", json!({"provider": {"o": {"npm": "@ai-sdk/openai-compatible", "name": odd, "options": {"baseURL": "https://o.example.test/v1"}}}}).to_string());
    for codex in fields {
        let h = Home::new();
        h.write(".codex/config.toml", codex);
        other(&h);
        let got = h.import(&[]);
        assert!(drafts(&got).is_empty() && !got.to_string().contains(&odd), "{got}");
    }
    for entry in [json!({"options": {"apiKey": format!("{{env:{odd}}}")}}), json!({"env": [odd]})] {
        let h = Home::new();
        h.write(".config/opencode/opencode.json", json!({"provider": {"a": entry}}).to_string());
        h.write(".codex/config.toml", format!("[model_providers.b]\nname = \"{odd}\"\nbase_url = \"https://b.example.test/v1\"\n"));
        let got = h.import(&[]);
        assert!(drafts(&got).is_empty() && !got.to_string().contains(&odd), "{got}");
    }
}

#[test]
fn conventional_names_work_and_a_word_of_a_field_name_drops_nothing() {
    for name in ["OPENAI_API_KEY", "ANTHROPIC_AUTH_TOKEN", "EXAMPLE_KEY", "_KEY", "KEY2", "HF_TOKEN", "AZURE_OPENAI_API_KEY_2", "ANTHROPIC_CUSTOM_HEADERS", "TOKEN"] {
        assert!(env_name_form(name) && secret_word_last(name), "{name}");
    }
    let h = Home::new();
    h.write(".codex/config.toml", "[model_providers.a]\nbase_url = \"https://a.example.test/v1\"\nenv_key = \"provider\"\n");
    assert_eq!(drafts(&h.import(&[])).len(), 1, "a field name is no leak");
}

/// Capitals and digits alone do not make a name: a key can be written like that.
#[test]
fn capitals_alone_are_not_taken_for_a_variable() {
    let odd = ["QZ7LM2X_", "KD4TN8VB"].concat();
    let h = Home::new();
    let codex = |n: &str| format!("[model_providers.a]\nbase_url = \"https://a.example.test/v1\"\nenv_key = \"{n}\"\n");
    h.write(".codex/config.toml", codex(&odd));
    let got = h.import(&[]);
    let d = &drafts(&got)[0];
    assert_eq!((&d["provider"]["envNames"], &d["keyHint"]), (&json!([]), &json!("your Codex setup reads it from a variable")), "{got}");
    assert!(!got.to_string().contains(&odd), "{got}");
    // It counts as a secret, so it leaves in no other field either.
    h.write(".config/opencode/opencode.json", json!({"provider": {"o": {"npm": "@ai-sdk/openai-compatible", "name": odd, "options": {"baseURL": "https://o.example.test/v1"}}}}).to_string());
    let got = h.import(&[]);
    assert!(!got.to_string().contains(&odd), "{got}");
    // Set in the login environment, it is a variable's name; so are the usual forms, set or not.
    for (name, more) in [(odd.as_str(), vec![(odd.as_str(), "x")]), ("HF_TOKEN", vec![]), ("OPENAI_API_KEY", vec![]), ("AZURE_OPENAI_API_KEY_2", vec![])] {
        let h = Home::new();
        h.write(".codex/config.toml", codex(name));
        let got = h.import(&more);
        assert_eq!(drafts(&got)[0]["provider"]["envNames"], json!([name]), "{got}");
    }
}
