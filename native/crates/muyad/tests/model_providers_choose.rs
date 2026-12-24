//! Which engine and model a start gets (docs/prd-agent-model-providers.md §7.7, AC-22): every combination, through the
//! manager with the stand-in Pi and a stand-in `claude`. No network.
#![cfg(feature = "test-hooks")]

mod common;
#[path = "common/model_rig.rs"]
mod rig;

use muya_core::background::claude;
use muya_core::background::manager::{Config, Manager, StartReq, Who};
use muya_core::background::model_proxy::{ModelProxy, ShellProxy};
use muya_core::background::pi;
use muya_core::background::pi_setup::PiHome;
use muya_core::background::providers::{self, Providers};
use muya_core::background::roles::{Change, Ready};
use muya_core::background::worker::Engine;
use muya_core::credstore::CredStore;
use serde_json::{json, Value};
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::sync::{Arc, Mutex};

const CUSTOM: &str = "muya-example-000000000001/example-model";
const OWN: &str = "muya-second-000000000002/example-model";
const NOT_SIGNED_IN: &str = "Pi is not signed in. Sign in with ChatGPT on the Agents page first.";
const NO_DEFAULT: &str = "Choose a default model under Agents › Configuration.";
const CLAUDE: &str = r#"#!/bin/sh
while IFS= read -r line; do
  uuid=$(printf '%s' "$line" | sed -n 's/.*"uuid":"\([^"]*\)".*/\1/p')
  case "$line" in *'"type":"user"'*) echo '{"type":"user","isReplay":true,"uuid":"'$uuid'"}'; echo '{"type":"result","subtype":"success","is_error":false,"result":"ok"}';; esac
done
"#;

/// What the start names.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Named {
    Model(&'static str),
    Claude,
    Pi,
    Nothing,
}
use Named::*;

/// The role's columns; `None` = none.
type Saved = (Option<&'static str>, Option<&'static str>);

#[derive(Debug, Clone, Copy, PartialEq)]
enum Default_ {
    Custom,
    ChatGpt,
    Lost,
}

#[derive(Debug, PartialEq)]
enum Result_ {
    Starts(&'static str, String),
    Refused(&'static str),
}

/// The table of §7.7 as the PRD words it, row by row; the first row that fits counts.
fn table(start: Named, role: bool, (engine, pi_model): Saved, default: Default_, signed_in: bool) -> Result_ {
    use Result_::*;
    let starts = |engine: &'static str, model: &str| Starts(engine, model.into());
    let custom = |m: &str| m.starts_with("muya-");
    let pi_or_nothing = matches!(start, Pi | Nothing);
    let none_or_claude = engine.is_none_or(|e| e == "claude");
    let builtin = pi_model.is_some_and(|m| !custom(m));
    let claude_model = if role { "sonnet" } else { "" };
    let pi_default = |row_needs_sign_in: bool| match default {
        Default_::Custom => starts("pi", CUSTOM),
        _ if row_needs_sign_in && !signed_in => Refused(NOT_SIGNED_IN),
        _ => starts("pi", ""),
    };
    match start {
        // 1
        Model(m) if custom(m) => starts("pi", m),
        Model(m) if role && m.contains('/') => starts("pi", m),
        Model(m) => starts("claude", m),
        // 2 and 3
        Claude => starts("claude", claude_model),
        Nothing if engine == Some("claude") => starts("claude", claude_model),
        // 4
        _ if pi_or_nothing && pi_model.is_some_and(custom) => starts("pi", pi_model.unwrap()),
        // 5
        _ if pi_or_nothing && engine == Some("pi") && builtin => starts("pi", pi_model.unwrap()),
        // 6
        _ if pi_or_nothing && none_or_claude && default == Default_::Custom => starts("pi", CUSTOM),
        // 7
        _ if pi_or_nothing && engine == Some("pi") && pi_model.is_none() && default != Default_::Lost => pi_default(true),
        // 8
        Pi if none_or_claude && builtin && default == Default_::ChatGpt => starts("pi", pi_model.unwrap()),
        // 9
        Pi if none_or_claude && pi_model.is_none() && default == Default_::ChatGpt => pi_default(true),
        // 10: Claude and ChatGPT are ready, and ChatGPT's plan is used up.
        Nothing if engine.is_none() && default == Default_::ChatGpt => starts("claude", claude_model),
        // 11
        _ => {
            assert!(default == Default_::Lost, "no row for {start:?} {engine:?} {pi_model:?}");
            Refused(NO_DEFAULT)
        }
    }
}

struct Fx {
    manager: Arc<Manager>,
    /// The engines that were given a process.
    made: Arc<Mutex<Vec<String>>>,
    pi_home: std::path::PathBuf,
    work: std::path::PathBuf,
    _runtime: tokio::runtime::Runtime,
}

fn fx(dir: &Path, default: Default_) -> Fx {
    let root = dir.join(format!("{default:?}"));
    let (state, work) = (root.join("state"), root.join("work"));
    let bundle = state.join("pi/app-1.11.0/node_modules/@earendil-works/pi-coding-agent/dist/bundle");
    for d in [&bundle, &work, &state.join("pi/agent")] {
        std::fs::create_dir_all(d).unwrap();
    }
    std::fs::write(bundle.join("cli.js"), include_str!("fixtures/pi_standin.mjs")).unwrap();
    std::fs::write(bundle.join("package.json"), r#"{"type":"module"}"#).unwrap();
    let bin = root.join("claude");
    std::fs::write(&bin, CLAUDE).unwrap();
    std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
    let record = |id: &str| {
        json!({"id": id, "name": "Example proxy", "enabled": true, "api": "openai-completions", "baseUrl": "http://127.0.0.1:9/v1", "auth": "none",
            "network": "auto", "source": "manual", "models": [{"id": "example-model", "name": "m", "contextWindow": 1000, "maxTokens": 100, "reasoning": false, "images": false}], "createdAt": 1, "changedAt": 1})
    };
    let chosen = if default == Default_::Custom { CUSTOM } else { "" };
    let saved = json!({"schema": 1, "providers": [record("muya-example-000000000001"), record("muya-second-000000000002")], "piDefaultModel": chosen, "defaultLost": default == Default_::Lost});
    std::fs::write(state.join("agent-config.json"), saved.to_string()).unwrap();
    let runtime = tokio::runtime::Builder::new_multi_thread().worker_threads(1).enable_all().build().unwrap();
    let providers = Providers::open(providers::Config {
        state_dir: state.clone(),
        audit_dir: root.join("audit"),
        vault: Arc::new(CredStore::default()),
        proxy: ModelProxy::new(&state, runtime.handle().clone()).unwrap(),
        shell: Box::new(ShellProxy::default),
        login: Box::new(Vec::new),
        claude: Box::new(|| Value::Null),
        changed: Box::new(|| {}),
    });
    let (made, bin) = (Arc::new(Mutex::new(Vec::new())), bin.to_string_lossy().into_owned());
    let (into, pi_home) = (made.clone(), PiHome::new(&state.join("pi")));
    let config = Config {
        providers: Some(providers),
        unlisted: Box::new(|_, _| None),
        max_running: 10_000,
        ready: Box::new(|engine| if engine == "pi" { Ready::Full } else { Ready::Yes }),
        make_spec: Box::new(move |w| {
            into.lock().unwrap().push(w.engine.clone());
            Ok(match w.engine.as_str() {
                "pi" => Box::new(pi::Spec::for_user(pi_home.clone(), w)?) as Box<dyn Engine>,
                _ => Box::new(claude::Spec {
                    bin: bin.clone(),
                    muya: None,
                    cwd: w.cwd.clone(),
                    env: vec![("PATH".into(), "/usr/bin:/bin".into())],
                    model: w.model.clone(),
                    project_rules: false,
                    permission: w.permission,
                    role_text: String::new(),
                    files: w.files,
                }),
            })
        }),
        ..Config::standard(&state)
    };
    Fx { manager: Manager::open(config, || {}), made, pi_home: state.join("pi"), work: std::fs::canonicalize(work).unwrap(), _runtime: runtime }
}

impl Fx {
    fn sign_in(&self, on: bool) {
        let auth = self.pi_home.join("agent/auth.json");
        match on {
            true => std::fs::write(auth, r#"{"openai":{"type":"oauth"}}"#).unwrap(),
            false => drop(std::fs::remove_file(auth)),
        }
    }

    /// What the start came to: the record's engine and model, or the refusal. The agent is closed again.
    fn start(&self, name: String, start: Named, role: bool) -> Result<(String, String), String> {
        let (engine, model) = match start {
            Model(m) => ("", m),
            Claude => ("claude", ""),
            Pi => ("pi", ""),
            Nothing => ("", ""),
        };
        let request = StartReq {
            name,
            task: "hello".into(),
            cwd: self.work.to_string_lossy().into_owned(),
            engine: engine.into(),
            model: model.into(),
            role: if role { "worker".into() } else { String::new() },
            ..Default::default()
        };
        let v = self.manager.start(Who::Operator, request)?;
        let id = v["id"].as_str().unwrap().to_string();
        let _ = self.manager.stop(Who::Operator, &id, true);
        Ok((v["engine"].as_str().unwrap().into(), v["model"].as_str().unwrap().into()))
    }
}

#[test]
fn ac22_every_combination_has_the_result_of_the_first_row_that_fits() {
    common::fake_home();
    let dir = rig::short_dir();
    let starts = [Model("sonnet"), Model("openai/example-large"), Model(CUSTOM), Claude, Pi, Nothing];
    let (mut with_role, mut without) = (0, 0);
    for default in [Default_::Custom, Default_::ChatGpt, Default_::Lost] {
        let f = fx(dir.path(), default);
        f.sign_in(true);
        let mut check = |start: Named, role: bool, saved: Saved, signed_in: bool| {
            let before = f.made.lock().unwrap().len();
            let got = f.start(format!("a{with_role}-{without}-{signed_in}"), start, role);
            let what = format!("{start:?} role={role} {saved:?} {default:?} signed_in={signed_in}");
            let made = f.made.lock().unwrap()[before..].to_vec();
            match table(start, role, saved, default, signed_in) {
                Result_::Starts(engine, model) => {
                    assert_eq!(got, Ok((engine.to_string(), model)), "{what}");
                    assert_eq!(made, [engine], "{what}");
                }
                Result_::Refused(text) => {
                    assert_eq!(got.unwrap_err(), text, "{what}");
                    // Row 11 starts nothing; a missing sign-in is found while Pi is made ready.
                    assert!(made.iter().all(|e| e == "pi" && text == NOT_SIGNED_IN), "{what}: {made:?}");
                }
            }
            if role {
                with_role += 1;
            } else {
                without += 1;
            }
        };
        for start in starts {
            check(start, false, (None, None), true);
            for engine in [None, Some("claude"), Some("pi")] {
                for pi_model in [None, Some("openai/example-large"), Some(OWN)] {
                    let change = Change { engine: engine.unwrap_or_default().into(), pi_model: pi_model.unwrap_or_default().into(), ..Default::default() };
                    f.manager.roles().set("worker", change).unwrap();
                    check(start, true, (engine, pi_model), true);
                }
            }
        }
        // Rows 7 and 9 without a ChatGPT sign-in.
        if default == Default_::ChatGpt {
            f.sign_in(false);
            f.manager.roles().set("worker", Change { engine: "pi".into(), ..Default::default() }).unwrap();
            check(Nothing, true, (Some("pi"), None), false);
            check(Pi, true, (Some("pi"), None), false);
            f.manager.roles().set("worker", Change::default()).unwrap();
            check(Pi, true, (None, None), false);
            check(Pi, false, (None, None), false);
        }
    }
    // 108 with a role and 12 without one, with "a model" tried as three; and the four without a sign-in.
    assert_eq!((with_role, without), (6 * 3 * 3 * 3 + 3, 6 * 3 + 1));
}
