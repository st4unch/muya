//! Client hook installation. Edits only Muya's tagged PostToolUse handler.

use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use super::{client_json, relay_binary, safe_read, write_edit, Client, Failure, Result, MIGRATION};

const TAG: &str = "--muya-gateway-audit-v1";
const MATCHER: &str = "mcp__.*";
const PATH: &[&str] = &["hooks", "PostToolUse"];

fn hook_file(home: &Path, client: Client) -> Result<PathBuf> {
    match client {
        Client::Claude => Ok(home.join(".claude/settings.json")),
        Client::Codex => Ok(client.config(home).with_file_name("hooks.json")),
        Client::Opencode => Err(Failure::bad("opencode-managed MCP calls are not audited.")),
    }
}

fn command(client: Client) -> Result<String> {
    let path = relay_binary()?;
    // The shell sees an argument consisting of the whole path even when the
    // user's Application Support folder contains spaces or an apostrophe.
    let path = path
        .to_str()
        .ok_or_else(|| Failure::bad("Muya's hook path is not valid text."))?;
    let escaped = path.replace('\'', "'\\''");
    Ok(format!("'{escaped}' --hook {} {TAG}", client.label()))
}

fn tagged(handler: &Value, client: Client) -> bool {
    let Some(command) = handler["command"].as_str() else {
        return false;
    };
    let suffix = format!(" --hook {} {TAG}", client.label());
    let Some(path) = command
        .strip_suffix(&suffix)
        .and_then(|path| path.strip_prefix('\''))
        .and_then(|path| path.strip_suffix('\''))
    else {
        return false;
    };
    handler.as_object().is_some_and(|fields| fields.len() == 3)
        && handler["type"] == "command"
        && handler["timeout"] == 5
        && path.starts_with('/')
        && path.ends_with("/muya-ssh-mcp")
        && !path.replace("'\\''", "").contains('\'')
        && !path.chars().any(char::is_control)
}

fn parse(text: &str) -> Result<Value> {
    serde_json::from_str(text).map_err(|_| {
        Failure::bad("The client hook settings are invalid. Muya left them unchanged.")
    })
}

fn installed(value: &Value, client: Client) -> bool {
    value["hooks"]["PostToolUse"]
        .as_array()
        .is_some_and(|groups| {
            groups.iter().any(|group| {
                group["hooks"]
                    .as_array()
                    .is_some_and(|handlers| handlers.iter().any(|handler| tagged(handler, client)))
            })
        })
}

pub(in crate::gateway::downstream) fn status(home: &Path) -> Value {
    let rows: Vec<_> = [Client::Claude, Client::Codex]
        .into_iter()
        .map(|client| {
            let settings = read(home, client).unwrap_or(Value::Null);
            json!({"client":client,"enabled":installed(&settings, client),
            "disabledByClient":settings["disableAllHooks"] == true})
        })
        .collect();
    json!({"hooks":rows})
}

pub(in crate::gateway::downstream) fn with_consent(
    home: &Path,
    client: Client,
    record: impl FnOnce() -> bool,
) -> bool {
    let _guard = MIGRATION.lock().unwrap();
    read(home, client).is_some_and(|settings| {
        settings["disableAllHooks"] != true && installed(&settings, client) && record()
    })
}

fn read(home: &Path, client: Client) -> Option<Value> {
    let contents = safe_read(&hook_file(home, client).ok()?).ok().flatten()?;
    parse(&contents).ok()
}

fn proof(path: &Path, client: Client, source: &str, command: Option<&str>) -> String {
    let action = command.unwrap_or("disable");
    let digest = super::super::config::digest(source.as_bytes());
    super::super::config::digest(
        format!("{}\n{}\n{action}\n{digest}", client.label(), path.display()).as_bytes(),
    )
}

pub(in crate::gateway::downstream) fn preview(
    home: &Path,
    client: Client,
    enable: bool,
) -> Result<Value> {
    let file = hook_file(home, client)?;
    let source = safe_read(&file)?.unwrap_or_default();
    let command = enable.then(|| command(client)).transpose()?;
    let signature = proof(&file, client, &source, command.as_deref());
    Ok(json!({"client":client,"definitionHash":signature,"settings":file.file_name()}))
}

pub(in crate::gateway::downstream) fn configure(
    home: &Path,
    client: Client,
    enable: bool,
    consent: Option<&str>,
) -> Result<Value> {
    let _guard = MIGRATION.lock().unwrap();
    let path = hook_file(home, client)?;
    let prior = safe_read(&path)?;
    let existing = prior.as_ref().map(|text| text.as_str()).unwrap_or("");
    let source = prior.as_ref().map(|text| text.as_str()).unwrap_or("{}\n");
    let settings = parse(source)?;
    let command = enable.then(|| command(client)).transpose()?;
    if consent != Some(proof(&path, client, existing, command.as_deref()).as_str()) {
        return Err(Failure::new(
            "consent_required",
            "Review the change to the client audit hook before saving it.",
        ));
    }
    if installed(&settings, client) == enable {
        return Ok(status(home));
    }
    let output = if let Some(command) = command {
        let handler =
            json!({"matcher":MATCHER,"hooks":[{"type":"command","command":command,"timeout":5}]});
        client_json::push_element(source, PATH, &handler).map_err(Failure::bad)?
    } else {
        edit(source, client, None)?
    };
    write_edit(
        &path,
        prior.as_ref().map(|text| text.as_str()).unwrap_or(""),
        &output,
    )?;
    Ok(status(home))
}

fn edit(source: &str, client: Client, replacement: Option<&str>) -> Result<String> {
    use client_json::ElementEdit;
    client_json::edit_elements(source, PATH, |raw| {
        let group: Value = serde_json::from_str(raw).map_err(|_| "Invalid hook matcher group.")?;
        let Some(handlers) = group["hooks"].as_array() else {
            return Ok(ElementEdit::Keep);
        };
        let owned: Vec<_> = handlers
            .iter()
            .filter(|handler| tagged(handler, client))
            .collect();
        if owned.is_empty() {
            return Ok(ElementEdit::Keep);
        }
        if replacement.is_none()
            && owned.len() == handlers.len()
            && group["matcher"] == MATCHER
            && group.as_object().is_some_and(|fields| fields.len() == 2)
        {
            return Ok(ElementEdit::Remove);
        }
        let group = client_json::edit_elements(raw, &["hooks"], |handler| {
            let parsed: Value =
                serde_json::from_str(handler).map_err(|_| "Invalid hook handler.")?;
            if !tagged(&parsed, client) {
                return Ok(ElementEdit::Keep);
            }
            let Some(command) = replacement else {
                return Ok(ElementEdit::Remove);
            };
            if parsed["command"] == command {
                return Ok(ElementEdit::Keep);
            }
            let updated = client_json::edit(handler, &["command"], Some(&json!(command)))?;
            Ok(ElementEdit::Replace(updated))
        })?;
        Ok(ElementEdit::Replace(group))
    })
    .map_err(Failure::bad)
}

pub(in crate::gateway::downstream) fn repair(home: &Path) {
    let _guard = MIGRATION.lock().unwrap();
    for client in [Client::Claude, Client::Codex] {
        let Ok(file) = hook_file(home, client) else {
            continue;
        };
        let Ok(Some(prior)) = safe_read(&file) else {
            continue;
        };
        let Ok(settings) = parse(&prior) else {
            continue;
        };
        if !installed(&settings, client) {
            continue;
        }
        let Ok(command) = command(client) else {
            continue;
        };
        let Ok(output) = edit(&prior, client, Some(&command)) else {
            continue;
        };
        if output != prior.as_str() {
            let _ = write_edit(&file, &prior, &output);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognizes_only_a_single_generated_helper_command() {
        let valid = json!({"type":"command","timeout":5,
            "command":"'/some folder/O'\\''Brien/muya-ssh-mcp' --hook claude --muya-gateway-audit-v1"});
        assert!(tagged(&valid, Client::Claude));
        let mut wrapper = valid.clone();
        wrapper["command"] = json!(format!(
            "'/opt/wrapper' {}",
            valid["command"].as_str().unwrap()
        ));
        assert!(!tagged(&wrapper, Client::Claude));
        let mut custom = valid;
        custom["statusMessage"] = json!("User's hook");
        assert!(!tagged(&custom, Client::Claude));
    }
}
