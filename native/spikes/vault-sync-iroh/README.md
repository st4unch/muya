# vault-sync-iroh (P0 spike, throwaway)

Answers Q1-Q7 of `docs/prd-vault-sync.plan.md` (P0, Task 1). Not part of the product workspace: own `[workspace]`
table, own `Cargo.lock` (seeded from `native/Cargo.lock`), so the product lock is untouched.

```bash
export PATH=/opt/homebrew/opt/rustup/bin:$PATH
cd native/spikes/vault-sync-iroh && cargo build --release
B=target/release/vault-sync-iroh-spike
$B q1; $B q2 rustls-first; $B q2 iroh-first; $B q3; $B q4; $B q5   # each prints PASS/FAIL, non-zero exit on FAIL
```

| Command | Question |
|---|---|
| `q1` | muya-core (path dependency) and iroh link in one binary (the build itself is the proof) |
| `q2 <order>` | rustls ring provider (bridge_remote.rs shape) and an iroh endpoint in one process, both start orders |
| `q3` | iroh `SecretKey::from_bytes(seed of BridgeIdentity.key_der)` == Ed25519 key in the certificate SPKI |
| `q4` | `EndpointHooks::after_handshake` allow-list; also runs the negative control (no hook) |
| `q5` | lists the process's inet sockets with `lsof -nP -a -p PID -i` and fails on any non-loopback address |

Q6 (weight) and Q7 (licences, advisories) are measured with `cargo tree`, `cargo build --release`,
`native/scripts/licences.py` logic against this crate's `cargo metadata`, and OSV; commands are in
`docs/prd-vault-sync.progress.md`.
