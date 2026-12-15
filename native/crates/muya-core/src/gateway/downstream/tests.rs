use super::*;
use std::os::unix::fs::PermissionsExt;

fn definition() -> Definition {
    serde_json::from_value(json!({
        "name": "fixture", "kind": "stdio", "command": "/bin/cat", "args": [],
        "envRefs": [{ "name": "FIXTURE_VALUE", "vaultRef": "fixture-vault-reference" }],
        "sandbox": { "enabled": true, "paths": [] }
    }))
    .unwrap()
}

#[test]
fn save_requires_consent_bound_to_the_definition() {
    let temp = tempfile::tempdir().unwrap();
    let gateway = Gateway::open(temp.path(), temp.path()).unwrap();
    let definition = definition();
    let consent = definition.fingerprint().unwrap();
    assert_eq!(
        gateway.put(definition.clone(), None).unwrap_err().kind,
        "consent_required"
    );
    gateway.put(definition.clone(), Some(&consent)).unwrap();
    assert_eq!(
        gateway.put(definition.clone(), None).unwrap_err().kind,
        "consent_required"
    );
    let mut edited = definition;
    edited.env_refs[0].vault_ref = "different-reference".into();
    assert_eq!(
        gateway
            .put(edited.clone(), Some(&consent))
            .unwrap_err()
            .kind,
        "consent_required"
    );
    gateway
        .put(edited.clone(), Some(&edited.fingerprint().unwrap()))
        .unwrap();
    gateway.enable("fixture", false).unwrap();
    let reopened = Gateway::open(temp.path(), temp.path()).unwrap();
    assert!(!reopened.list()["servers"][0]["enabled"].as_bool().unwrap());
    assert!(fs::read_to_string(temp.path().join("gateway-servers.json"))
        .unwrap()
        .contains("different-reference"));
    assert_eq!(
        fs::metadata(temp.path().join("gateway-servers.json"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o600
    );
    gateway.remove("fixture").unwrap();
    assert_eq!(gateway.list()["servers"], json!([]));
}

#[test]
fn no_sandbox_requires_a_distinct_consent_and_names_cannot_contain_a_dot() {
    let mut configured = definition();
    let first = configured.fingerprint().unwrap();
    configured.sandbox.enabled = false;
    assert_ne!(configured.fingerprint().unwrap(), first);
    configured.name = "invalid.name".into();
    assert!(configured.fingerprint().is_err());
}

#[test]
fn result_limits_and_redacts_keys_and_values() {
    let secrets = vec![(
        "fixture".into(),
        Zeroizing::new("fixture-sensitive-text".into()),
    )];
    let result = bounded_result(
        json!({"structuredContent":{"fixture-sensitive-text":"fixture-sensitive-text"}}),
        &secrets,
    )
    .unwrap();
    assert_eq!(result["structuredContent"]["[redacted]"], "[redacted]");
    let numeric = vec![("number".into(), Zeroizing::new("654321".into()))];
    let scrubbed =
        bounded_result(json!({"structuredContent":{"answer":654321}}), &numeric).unwrap();
    assert_eq!(scrubbed["structuredContent"]["answer"], "[redacted]");
    let error = bounded_result(
        json!({"content":[{"type":"text","text":"x".repeat(300 * 1024)}]}),
        &secrets,
    )
    .unwrap_err();
    assert_eq!(error.kind, "output_truncated");
    assert!(error.extra["size"].as_u64().unwrap() > 256 * 1024);
    assert_eq!(error.extra["handle"].as_str().unwrap().len(), 64);
}
