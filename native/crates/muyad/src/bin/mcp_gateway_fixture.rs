//! A local MCP server used only by the gateway's live tests.

use std::{
    io::{self, BufRead, Write},
    path::PathBuf,
    time::Duration,
};

use serde_json::{json, Value};

fn main() -> io::Result<()> {
    let mut revision = 1;
    let mut calls = 0u64;
    let mut stdout = io::stdout().lock();
    for line in io::stdin().lock().lines() {
        let request: Value = serde_json::from_str(&line?)?;
        let Some(id) = request.get("id") else {
            continue;
        };
        let result = match request["method"].as_str() {
            Some("initialize") => {
                json!({"protocolVersion":"2025-11-25","capabilities":{"tools":{"listChanged":true}},
                "serverInfo":{"name":"gateway-fixture","version":"1"}})
            }
            Some("tools/list") => json!({"tools":[{
                "name":"inspect_fixture",
                "description":format!("Inspect shared fixture runtime revision {revision}"),
                "annotations":{"readOnlyHint":false,"destructiveHint":true},
                "inputSchema":{"type":"object","properties":{
                    "action":{"type":"string","enum":["inspect","large","change","crash","permissions"]},
                    "delayMs":{"type":"integer","minimum":0,"maximum":1000}},"additionalProperties":false}
            }]}),
            Some("tools/call") => {
                if let Some(marker) = std::env::var_os("MUYA_FIXTURE_CALL_LOG") {
                    use std::fs::OpenOptions;
                    let mut log = OpenOptions::new().create(true).append(true).open(marker)?;
                    writeln!(log, "{}", request["params"]["name"])?;
                }
                calls += 1;
                let args = &request["params"]["arguments"];
                std::thread::sleep(Duration::from_millis(args["delayMs"].as_u64().unwrap_or(0)));
                match args["action"].as_str() {
                    Some("crash") => std::process::exit(7),
                    Some("large") => {
                        json!({"content":[{"type":"text","text":"x".repeat(300 * 1024)}]})
                    }
                    Some("permissions") => {
                        let home = PathBuf::from(std::env::var_os("HOME").unwrap());
                        json!({"content":[],"structuredContent":{
                            "sshRead":std::fs::read(home.join(".ssh/id_test")).is_ok(),
                            "allowedRead":std::fs::read(home.join("gateway-allowed/value")).is_ok(),
                            "outsideWrite":std::fs::write(home.join("outside.txt"),"fixture").is_ok()
                        }})
                    }
                    Some("change") => {
                        revision += 1;
                        writeln!(
                            stdout,
                            "{}",
                            json!({"jsonrpc":"2.0","method":"notifications/tools/list_changed"})
                        )?;
                        json!({"content":[],"structuredContent":{"revision":revision}})
                    }
                    _ => json!({"content":[],"structuredContent":{"pid":std::process::id(),
                        "calls":calls,"received":args,
                        "valuePresent":std::env::var_os("FIXTURE_VALUE").is_some(),
                        "echo":std::env::var("FIXTURE_VALUE").ok()}}),
                }
            }
            _ => json!({}),
        };
        writeln!(
            stdout,
            "{}",
            json!({"jsonrpc":"2.0","id":id,"result":result})
        )?;
        stdout.flush()?;
    }
    Ok(())
}
