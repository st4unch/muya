//! Does one of the operator's standing rules cover this definition? (docs/prd-agent-reach.md 5.5). Pure: the caller
//! reads the rules and resolves the entry names.

use super::config::{Auth, Definition, Sandbox, Transport};
use super::remote;
use crate::credstore::McpRule;

/// The host and port a rule would have to name. `None`: no rule can ever cover this definition.
pub(super) fn target(definition: &Definition) -> Option<(String, u16)> {
    let Transport::Remote { url, auth } = &definition.transport else { return None };
    if matches!(auth, Auth::OAuth { .. }) {
        return None;
    }
    // Nothing that differs from the default beyond the credential.
    let Sandbox { enabled, paths } = &definition.sandbox;
    if !definition.env_refs.is_empty() || !enabled || !paths.is_empty() || definition.imported_from.is_some() {
        return None;
    }
    // Compared as parsed: lower case, IPv6 in its normal form. `remote_endpoint` refuses user info.
    let url = remote::remote_endpoint(url).ok()?;
    let host = url.host_str().filter(|h| !h.ends_with('.'))?;
    (url.scheme() == "https").then(|| (host.to_string(), url.port_or_known_default().unwrap_or(443)))
}

/// The first rule that covers `definition`. `id_of` answers which entry a vault name leads to.
pub(super) fn matching<'a>(definition: &Definition, id_of: &dyn Fn(&str) -> Option<String>, rules: &'a [McpRule]) -> Option<&'a McpRule> {
    let (host, port) = target(definition)?;
    let ids = definition.refs().into_iter().map(id_of).collect::<Option<Vec<_>>>()?;
    rules.iter().find(|r| r.host == host && r.port == port && ids.iter().all(|id| r.entries.contains(id)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};

    fn definition(url: &str, auth: Value) -> Definition {
        serde_json::from_value(json!({"name": "s", "kind": "remote", "url": url, "auth": auth})).unwrap()
    }

    fn bearer(name: &str) -> Value {
        json!({"method": "bearer", "vaultRef": name})
    }

    fn rule(host: &str, port: u16, entries: &[&str]) -> McpRule {
        McpRule { id: "r1".into(), host: host.into(), port, entries: entries.iter().map(|e| e.to_string()).collect(), ..Default::default() }
    }

    /// The store: two entries.
    fn id_of(name: &str) -> Option<String> {
        match name {
            "token" => Some("id-token".into()),
            "other" => Some("id-other".into()),
            _ => None,
        }
    }

    fn covers(definition: &Definition, rules: &[McpRule]) -> bool {
        matching(definition, &id_of, rules).is_some()
    }

    #[test]
    fn only_the_exact_https_host_port_and_entries_match() {
        let rules = [rule("mcp.acme.example", 443, &["id-token"])];
        let token = || bearer("token");
        for (what, url, auth, want) in [
            ("the same", "https://mcp.acme.example/mcp", token(), true),
            ("another path", "https://mcp.acme.example/v2", token(), true),
            ("the port written out", "https://mcp.acme.example:443/mcp", token(), true),
            ("upper case letters", "HTTPS://MCP.Acme.Example/mcp", token(), true),
            ("no credential, sends nothing", "https://mcp.acme.example/mcp", json!({"method": "none"}), true),
            ("another host", "https://mcp.other.example/mcp", token(), false),
            ("another port", "https://mcp.acme.example:8443/mcp", token(), false),
            ("plain http", "http://mcp.acme.example/mcp", token(), false),
            ("plain http on the same port", "http://mcp.acme.example:443/mcp", token(), false),
            ("a suffix host", "https://evil-mcp.acme.example/mcp", token(), false),
            ("a longer host", "https://mcp.acme.example.evil.example/mcp", token(), false),
            ("a parent host", "https://acme.example/mcp", token(), false),
            ("a trailing dot", "https://mcp.acme.example./mcp", token(), false),
            ("user info", "https://user@mcp.acme.example/mcp", token(), false),
            ("user info that looks like the host", "https://mcp.acme.example@evil.example/mcp", token(), false),
            ("another entry", "https://mcp.acme.example/mcp", bearer("other"), false),
            ("an entry that is not there", "https://mcp.acme.example/mcp", bearer("gone"), false),
            ("a further entry", "https://mcp.acme.example/mcp", json!({"method": "basic", "usernameRef": "token", "passwordRef": "other"}), false),
            ("a further header", "https://mcp.acme.example/mcp", json!({"method": "headers", "headers": [{"name": "X-A", "vaultRef": "token"}, {"name": "X-B", "vaultRef": "other"}]}), false),
            ("headers of the listed entry", "https://mcp.acme.example/mcp", json!({"method": "headers", "headers": [{"name": "X-A", "vaultRef": "token"}]}), true),
            ("query of the listed entry", "https://mcp.acme.example/mcp", json!({"method": "query", "param": "apiKey", "vaultRef": "token"}), true),
            ("OAuth", "https://mcp.acme.example/mcp", json!({"method": "oauth"}), false),
        ] {
            assert_eq!(covers(&definition(url, auth), &rules), want, "{what}");
        }
        assert!(!covers(&definition("https://mcp.acme.example/mcp", token()), &[]), "no rule");
    }

    #[test]
    fn a_rule_without_an_entry_allows_no_entry() {
        let rules = [rule("mcp.acme.example", 443, &[])];
        assert!(covers(&definition("https://mcp.acme.example/mcp", json!({"method": "none"})), &rules));
        assert!(!covers(&definition("https://mcp.acme.example/mcp", bearer("token")), &rules));
        assert!(!covers(&definition("https://mcp.acme.example/mcp", json!({"method": "oauth"})), &rules));
    }

    #[test]
    fn ipv6_hosts_are_compared_in_their_normal_form() {
        let rules = [rule("[fd12::1]", 443, &[])];
        for url in ["https://[fd12::1]/mcp", "https://[FD12:0:0:0:0:0:0:1]/mcp", "https://[fd12:0000::0001]:443/mcp"] {
            assert!(covers(&definition(url, json!({"method": "none"})), &rules), "{url}");
        }
        for url in ["https://[fd12::2]/mcp", "https://[fd12::1]:8443/mcp"] {
            assert!(!covers(&definition(url, json!({"method": "none"})), &rules), "{url}");
        }
        // A mapped IPv4 address is another host than the IPv4 address itself.
        assert!(!covers(&definition("https://[::ffff:10.0.0.7]/mcp", json!({"method": "none"})), &[rule("10.0.0.7", 443, &[])]));
    }

    #[test]
    fn anything_beyond_the_listed_entries_is_never_covered() {
        let rules = [rule("mcp.acme.example", 443, &["id-token"])];
        let base = definition("https://mcp.acme.example/mcp", bearer("token"));
        assert!(covers(&base, &rules));
        let with = |change: &dyn Fn(&mut Value)| {
            let mut value = serde_json::to_value(&base).unwrap();
            change(&mut value);
            serde_json::from_value::<Definition>(value).unwrap()
        };
        for (what, changed) in [
            ("a variable", with(&|v| v["envRefs"] = json!([{"name": "A", "vaultRef": "token"}]))),
            ("a sandbox path", with(&|v| v["sandbox"] = json!({"enabled": true, "paths": ["/tmp"]}))),
            ("no sandbox", with(&|v| v["sandbox"] = json!({"enabled": false, "paths": []}))),
            ("imported from a client", with(&|v| v["importedFrom"] = json!({"client": "claude", "name": "s"}))),
        ] {
            assert!(!covers(&changed, &rules), "{what}");
        }
        let local = serde_json::from_value::<Definition>(json!({"name": "s", "kind": "stdio", "command": "/bin/cat"})).unwrap();
        assert!(!covers(&local, &[rule("", 443, &[]), rules[0].clone()]), "a local program");
    }
}
