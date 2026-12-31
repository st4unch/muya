//! Gateway OAuth authorization and deadline-driven token maintenance.

use std::{
    net::TcpListener,
    sync::{Arc, Weak},
    time::Duration,
};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::runtime::Handle;
use zeroize::Zeroizing;

use super::OAuthVault;
use super::{
    config::{digest, Auth, Transport},
    oauth_protocol as wire, CancellationToken, Failure, Gateway, Record, Result, Secret, State,
};

pub(super) fn redactions_from(entries: impl IntoIterator<Item = Zeroizing<String>>) -> Vec<Secret> {
    let mut values = Vec::new();
    for entry in entries {
        if let Ok(saved) = serde_json::from_str::<Saved>(&entry) {
            values.push(("oauth-access".into(), saved.access));
            if let Some(refresh) = saved.refresh {
                values.push(("oauth-refresh".into(), refresh));
            }
            if let Some(secret) = saved.registration.client_secret {
                values.push(("oauth-client".into(), secret));
            }
        }
    }
    values
}

const CALLBACK_TIMEOUT: Duration = Duration::from_secs(180);
const EXCHANGE_TIMEOUT: Duration = Duration::from_secs(10);
const DAY: i64 = 86_400;
const WEEK: i64 = 7 * DAY;

#[derive(Clone)]
struct Task {
    id: u64,
    cancel: CancellationToken,
}

#[derive(Default)]
pub(super) struct Status {
    expiry: Option<i64>,
    expired: bool,
    connected: bool,
    warning: Option<&'static str>,
    login_notice: bool,
    renewing: bool,
    /// The vault refused the newest tokens. The ones it still has are no longer trusted: the operator signs in again.
    unsaved: bool,
    login: Option<Task>,
    timer: Option<Task>,
}

impl Status {
    pub(super) fn expires_at(&self) -> Option<String> {
        chrono::DateTime::from_timestamp(self.expiry?, 0).map(|t| t.to_rfc3339())
    }

    pub(super) fn needs_login(&self) -> bool {
        !self.connected || self.expired || self.unsaved
    }
}

impl Drop for Status {
    fn drop(&mut self) {
        if let Some(task) = &self.login {
            task.cancel.cancel();
        }
        if let Some(task) = &self.timer {
            task.cancel.cancel();
        }
    }
}

#[derive(Serialize, Deserialize)]
struct Saved {
    definition: String,
    consent_at: String,
    resource: String,
    issuer: String,
    token_url: String,
    registration: wire::Registration,
    access: Zeroizing<String>,
    refresh: Option<Zeroizing<String>>,
    expires_at: Option<i64>,
    refresh_at: Option<i64>,
    #[serde(default)]
    expired: bool,
}

impl Saved {
    fn apply(&mut self, tokens: wire::TokenResponse, now: i64) {
        let ttl = tokens
            .expires_in
            .map(|ttl| ttl.min(366 * DAY as u64) as i64);
        self.expires_at = ttl.map(|ttl| now + ttl);
        self.access = tokens.access_token;
        if let Some(new) = tokens.refresh_token {
            self.refresh = Some(new);
        }
        self.refresh_at = ttl.filter(|_| self.refresh.is_some()).map(|ttl| {
            let advance = if ttl > 300 { 300 } else { (ttl / 5).max(1) };
            now + ttl - advance
        });
        self.expired = false;
    }
}

fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

fn expiry_stage(expires: i64, now: i64) -> Option<&'static str> {
    match expires.saturating_sub(now) {
        i64::MIN..=0 => Some("expired"),
        1..=DAY => Some("one_day"),
        86_401..=WEEK => Some("seven_days"),
        _ => None,
    }
}

fn next_warning(expires: i64, now: i64) -> i64 {
    [expires - WEEK, expires - DAY, expires]
        .into_iter()
        .find(|at| *at > now)
        .unwrap_or(now)
}

fn expired() -> Failure {
    Failure::new(
        "auth_expired",
        "The OAuth authorization expired. Sign in from Muya.",
    )
}

fn unable() -> Failure {
    Failure::new("auth_required", "Connect this OAuth server from Muya.")
}

fn config_matches(active: &Record, saved: &Saved) -> bool {
    saved.definition == active.consent.definition_hash && saved.consent_at == active.consent.at
}

fn read(vault: &dyn OAuthVault, record: &Record) -> Result<Option<Saved>> {
    Ok(read_raw(vault, record)?.map(|(_, saved)| saved))
}

/// The entry with its text, which tells later whether it is still the same one.
fn read_raw(vault: &dyn OAuthVault, record: &Record) -> Result<Option<(Zeroizing<String>, Saved)>> {
    let contents = vault
        .oauth_get(&record.definition.name)
        .map_err(|_| Failure::new("vault_locked", "The Password Store is locked: the user has to unlock it in Muya."))?;
    let saved = contents.and_then(|raw| serde_json::from_str::<Saved>(&raw).ok().map(|saved| (raw, saved)));
    Ok(saved.filter(|(_, saved)| config_matches(record, saved)))
}

fn body(saved: &Saved) -> Result<Zeroizing<String>> {
    let text = serde_json::to_string(saved);
    Ok(Zeroizing::new(text.map_err(|_| Failure::unavailable("Could not prepare the OAuth vault entry."))?))
}

fn write(vault: &dyn OAuthVault, record: &Record, saved: &Saved) -> Result<()> {
    vault
        .oauth_set(&record.definition.name, Some(body(saved)?))
        .map_err(|_| Failure::unavailable("Could not seal the OAuth vault entry."))
}

pub(super) fn is_oauth(record: &Record) -> bool {
    matches!(
        record.definition.transport,
        Transport::Remote {
            auth: Auth::OAuth { .. },
            ..
        }
    )
}

fn consented(state: &State, record: &Record) -> bool {
    state.config.servers.iter().any(|entry| {
        entry.enabled
            && entry.definition.name == record.definition.name
            && entry.consent.definition_hash == record.consent.definition_hash
            && entry.consent.at == record.consent.at
    })
}

fn new_task(state: &mut State) -> Task {
    state.next_oauth = state.next_oauth.wrapping_add(1);
    Task {
        id: state.next_oauth,
        cancel: CancellationToken::new(),
    }
}

impl Gateway {
    pub fn attach_oauth(&self, handle: Handle, vault: Arc<dyn OAuthVault>) {
        let _ = self.oauth_vault.set(vault);
        let _ = self.executor.set(handle);
    }

    fn oauth_vault(&self) -> Result<Arc<dyn OAuthVault>> {
        self.oauth_vault
            .get()
            .filter(|vault| vault.unlocked())
            .cloned()
            .ok_or_else(|| Failure::new("vault_locked", "The Password Store is locked: the user has to unlock it in Muya."))
    }

    pub(super) fn oauth_redactions(&self) -> Vec<Secret> {
        let Ok(vault) = self.oauth_vault() else {
            return vec![];
        };
        redactions_from(vault.oauth_entries().into_iter().map(|(_, entry)| entry))
    }

    pub(super) fn oauth_secrets(&self, record: &Record) -> Result<Vec<Secret>> {
        if !is_oauth(record) {
            return Ok(vec![]);
        }
        let vault = self.oauth_vault()?;
        if let Some(status) = self.state.lock().unwrap().oauth.get(&record.definition.name) {
            if status.unsaved {
                return Err(unable());
            }
            if status.expired {
                return Err(expired());
            }
        }
        let Some(saved) = read(vault.as_ref(), record)? else {
            let name = &record.definition.name;
            let notify = {
                let mut state = self.state.lock().unwrap();
                if consented(&state, record) {
                    let slot = state.oauth.entry(name.clone()).or_default();
                    !std::mem::replace(&mut slot.login_notice, true)
                } else {
                    false
                }
            };
            if notify {
                (self.emit)("muya://gateway-login-needed", json!({"server":name}));
            }
            return Err(unable());
        };
        if saved.expired || saved.expires_at.is_some_and(|at| at <= now()) {
            return Err(expired());
        }
        let mut secrets = vec![("oauth-access".into(), saved.access)];
        if let Some(refresh) = saved.refresh {
            secrets.push(("oauth-refresh".into(), refresh));
        }
        Ok(secrets)
    }

    pub(super) fn delete_oauth(&self, name: &str) {
        if let Ok(vault) = self.oauth_vault() {
            let _ = vault.oauth_set(name, None);
        }
    }

    pub fn vault_unlocked(self: &Arc<Self>) {
        self.settle_approvals();
        let Ok(vault) = self.oauth_vault() else {
            return;
        };
        let records = {
            // The persisted definitions contain the binding needed to retry cleanup even
            // when an entry was removed or edited while the vault was locked.
            let state = self.state.lock().unwrap();
            for (name, value) in vault.oauth_entries() {
                let saved = serde_json::from_str::<Saved>(&value).ok();
                if !state.config.servers.iter().any(|record| {
                    is_oauth(record)
                        && record.definition.name == name
                        && saved
                            .as_ref()
                            .is_some_and(|saved| config_matches(record, saved))
                }) {
                    let _ = vault.oauth_replace(&name, Some(&value), None);
                }
            }
            state
                .config
                .servers
                .iter()
                .filter(|entry| entry.enabled && is_oauth(entry))
                .cloned()
                .collect::<Vec<_>>()
        };
        for record in records {
            self.oauth_schedule(record, false);
        }
    }

    pub async fn oauth_start(self: &Arc<Self>, name: &str) -> Result<Value> {
        let record = self.record(name)?;
        let Transport::Remote {
            url,
            auth: Auth::OAuth { options },
        } = &record.definition.transport
        else {
            return Err(Failure::bad(
                "OAuth applies to remote servers configured to use it.",
            ));
        };
        let vault = self.oauth_vault()?;
        let executor = self
            .executor
            .get()
            .ok_or_else(|| Failure::unavailable("The gateway runtime is unavailable."))?;
        let hash = digest(name.as_bytes());
        let default_port = 40_000 + u16::from_str_radix(&hash[..4], 16).unwrap_or(0) % 18_000;
        let port = options.callback_port.unwrap_or(default_port);
        {
            let mut state = self.state.lock().unwrap();
            if let Some(slot) = state.oauth.get_mut(name) {
                if let Some(previous) = slot.login.take() {
                    previous.cancel.cancel();
                }
            }
        }
        let listener = tokio::time::timeout(Duration::from_millis(250), async {
            loop {
                if let Ok(listener) = TcpListener::bind(("127.0.0.1", port)) {
                    return listener;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .map_err(|_| {
            Failure::unavailable("The OAuth callback port is busy. Set a different loopback port.")
        })?;
        listener
            .set_nonblocking(true)
            .map_err(|_| Failure::unavailable("Could not start the OAuth callback."))?;
        let redirect = format!("http://127.0.0.1:{port}/callback");
        let discovery = wire::discover(url).await?;
        let registration = wire::register(&discovery, options, vault.as_ref(), &redirect).await?;
        let verifier = wire::random();
        let csrf = wire::random();
        let authorization =
            wire::authorization_url(&discovery, &registration, &redirect, &verifier, &csrf);
        let task = {
            let mut state = self.state.lock().unwrap();
            if !consented(&state, &record) || self.oauth_vault().is_err() {
                return Err(Failure::unavailable(
                    "The OAuth server changed or the vault locked.",
                ));
            }
            let task = new_task(&mut state);
            let slot = state.oauth.entry(name.into()).or_default();
            if let Some(previous) = slot.login.replace(task.clone()) {
                previous.cancel.cancel();
            }
            task
        };
        let gateway = Arc::downgrade(self);
        executor.spawn(async move {
            let Ok(listener) = tokio::net::TcpListener::from_std(listener) else {
                return;
            };
            let Some(gateway) = gateway.upgrade() else {
                return;
            };
            let login = gateway.complete_login(
                &record,
                &task,
                listener,
                discovery,
                registration,
                redirect,
                verifier,
                csrf,
            );
            let failure = tokio::select! {
                biased;
                _ = task.cancel.cancelled() => false,
                result = tokio::time::timeout(CALLBACK_TIMEOUT, login) => !matches!(result, Ok(Ok(()))),
            };
            if failure {
                (gateway.emit)("muya://gateway-login-needed", json!({"server":record.definition.name}));
            }
            let mut state = gateway.state.lock().unwrap();
            if let Some(slot) = state.oauth.get_mut(&record.definition.name) {
                if slot
                    .login
                    .as_ref()
                    .is_some_and(|active| active.id == task.id)
                {
                    slot.login = None;
                }
            }
        });
        Ok(json!({"authorizationUrl": authorization.as_str()}))
    }

    async fn complete_login(
        self: &Arc<Self>,
        record: &Record,
        task: &Task,
        listener: tokio::net::TcpListener,
        discovery: wire::Discovery,
        registration: wire::Registration,
        redirect: String,
        verifier: Zeroizing<String>,
        csrf: Zeroizing<String>,
    ) -> Result<()> {
        let (mut stream, callback) =
            wire::callback(listener, &csrf, &discovery.issuer, discovery.require_issuer).await?;
        let wire::Callback::Code(code) = callback else {
            wire::reply(&mut stream, false).await;
            return Err(unable());
        };
        let response = wire::token(
            &discovery.token,
            discovery.resource.as_str(),
            &discovery.issuer,
            &registration,
            wire::Grant::Code {
                code: &code,
                verifier: &verifier,
                redirect: &redirect,
            },
        )
        .await;
        let result = response.and_then(|tokens| {
            let mut saved = Saved {
                definition: record.consent.definition_hash.clone(),
                consent_at: record.consent.at.clone(),
                resource: discovery.resource.to_string(),
                issuer: discovery.issuer,
                token_url: discovery.token.to_string(),
                registration,
                access: Zeroizing::new(String::new()),
                refresh: None,
                expires_at: None,
                refresh_at: None,
                expired: false,
            };
            saved.apply(tokens, now());
            let mut state = self.state.lock().unwrap();
            let name = &record.definition.name;
            if !consented(&state, record) || task.cancel.is_cancelled() {
                return Err(Failure::unavailable(
                    "The OAuth server changed during login.",
                ));
            }
            if let Err(error) = write(self.oauth_vault()?.as_ref(), record, &saved) {
                state.oauth.entry(name.clone()).or_default().unsaved = true;
                return Err(error);
            }
            Self::drain(&mut state, name);
            let status = state.oauth.entry(name.clone()).or_default();
            if let Some(timer) = status.timer.take() {
                timer.cancel.cancel();
            }
            status.expiry = saved.expires_at;
            status.connected = true;
            status.expired = false;
            status.unsaved = false;
            status.warning = None;
            status.login_notice = false;
            status.renewing = false;
            Ok(())
        });
        wire::reply(&mut stream, result.is_ok()).await;
        result?;
        self.oauth_schedule(record.clone(), false);
        (self.emit)(
            "muya://gateway-authenticated",
            json!({"server":record.definition.name}),
        );
        if let Ok(vault) = self.oauth_vault() {
            let _ = self.discover(&record.definition.name, vault.as_ref()).await;
        }
        Ok(())
    }

    pub(super) fn oauth_schedule(self: &Arc<Self>, record: Record, force: bool) {
        let Some(executor) = self.executor.get() else {
            return;
        };
        let Ok(vault) = self.oauth_vault() else {
            return;
        };
        let name = &record.definition.name;
        let (task, expiry, refresh) = {
            let mut state = self.state.lock().unwrap();
            if !consented(&state, &record)
                // A renewal without new tokens in the vault would only spend the refresh token again.
                || state.oauth.get(name).is_some_and(|slot| slot.renewing || (force && slot.unsaved))
            {
                return;
            }
            let Ok(Some(saved)) = read(vault.as_ref(), &record) else {
                return;
            };
            let expiry = saved.expires_at;
            let refresh = saved.refresh_at;
            let task = new_task(&mut state);
            let slot = state.oauth.entry(name.clone()).or_default();
            if let Some(previous) = slot.timer.take() {
                previous.cancel.cancel();
            }
            slot.expiry = expiry;
            slot.expired = saved.expired;
            slot.unsaved = false;
            slot.connected = true;
            if saved.expired || (expiry.is_none() && !force) {
                return;
            }
            slot.renewing = force;
            slot.timer = Some(task.clone());
            (task, expiry, refresh)
        };
        let weak = Arc::downgrade(self);
        executor.spawn(async move {
            let wake = Self::oauth_deadlines(&weak, &record, &task, expiry, refresh, force);
            tokio::select! {
                biased;
                _ = task.cancel.cancelled() => {}
                _ = wake => {}
            }
        });
    }

    async fn oauth_deadlines(
        gateway: &Weak<Self>,
        record: &Record,
        task: &Task,
        expiry: Option<i64>,
        refresh: Option<i64>,
        force: bool,
    ) {
        loop {
            let time = now();
            if force || refresh.is_some_and(|at| at <= time) || expiry.is_some_and(|at| at <= time)
            {
                if let Some(gateway) = gateway.upgrade() {
                    gateway.oauth_renew(record, task).await;
                }
                return;
            }
            let Some(expiry) = expiry else {
                return;
            };
            let name = &record.definition.name;
            let stage = expiry_stage(expiry, time);
            if let Some(gateway) = gateway.upgrade() {
                let notify = {
                    let mut state = gateway.state.lock().unwrap();
                    state.oauth.get_mut(name).is_some_and(|status| {
                        if task.cancel.is_cancelled() || status.warning == stage {
                            return false;
                        }
                        status.warning = stage;
                        stage.is_some()
                    })
                };
                if notify {
                    (gateway.emit)(
                        "muya://gateway-auth-expiry",
                        json!({"server":name,"level":stage,"expiresAt":expiry}),
                    );
                }
            }
            let next = next_warning(expiry, time).min(refresh.unwrap_or(expiry));
            tokio::time::sleep(Duration::from_secs((next - time).max(1) as u64)).await;
        }
    }

    async fn oauth_renew(self: &Arc<Self>, record: &Record, task: &Task) {
        let Ok(vault) = self.oauth_vault() else {
            return;
        };
        // Another copy of Muya may have renewed: some servers end the whole sign-in when a spent refresh token comes again.
        vault.oauth_refresh();
        let Ok(Some((seen, mut saved))) = read_raw(vault.as_ref(), record) else {
            return;
        };
        {
            let mut state = self.state.lock().unwrap();
            let Some(status) = state.oauth.get_mut(&record.definition.name) else {
                return;
            };
            if task.cancel.is_cancelled() || status.timer.as_ref().is_none_or(|t| t.id != task.id) {
                return;
            }
            status.renewing = true;
        }
        let response = match (
            saved.refresh.as_ref(),
            super::remote::endpoint(&saved.token_url),
        ) {
            (Some(token), Ok(url)) => tokio::time::timeout(
                EXCHANGE_TIMEOUT,
                wire::token(
                    &url,
                    &saved.resource,
                    &saved.issuer,
                    &saved.registration,
                    wire::Grant::Refresh(token),
                ),
            )
            .await
            .ok()
            .and_then(std::result::Result::ok),
            _ => None,
        };
        let mut has_tokens = response.is_some();
        if let Some(tokens) = response {
            saved.apply(tokens, now());
        } else {
            saved.expired = true;
        }
        let name = &record.definition.name;
        let success = {
            let mut state = self.state.lock().unwrap();
            if !consented(&state, record)
                || task.cancel.is_cancelled()
                || !state
                    .oauth
                    .get(name)
                    .and_then(|s| s.timer.as_ref())
                    .is_some_and(|t| t.id == task.id)
            {
                return;
            }
            let written = if has_tokens {
                // Not over an entry that was removed during the exchange: the sign-in would come back.
                let stored = body(&saved).ok().and_then(|body| vault.oauth_replace(name, None, Some(body)).ok());
                has_tokens = stored != Some(false);
                stored.is_some()
            } else {
                // Another copy of Muya may have renewed first and spent the refresh token: then its tokens stay.
                let expired = body(&saved).ok().and_then(|body| vault.oauth_replace(name, Some(&seen), Some(body)).ok());
                if let (Some(false), Ok(Some(theirs))) = (expired, read(vault.as_ref(), record)) {
                    has_tokens = !theirs.expired;
                    saved = theirs;
                }
                expired.is_some()
            };
            let success = written && has_tokens;
            Self::drain(&mut state, name);
            let status = state.oauth.entry(name.clone()).or_default();
            status.expiry = saved.expires_at;
            status.expired = !has_tokens;
            status.unsaved = has_tokens && !written;
            status.connected = true;
            status.renewing = false;
            success
        };
        if success {
            self.oauth_schedule(record.clone(), false);
        } else {
            (self.emit)("muya://gateway-auth-expired", json!({"server":name}));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{expiry_stage, next_warning, Arc, DAY, WEEK};

    #[test]
    fn expiry_boundaries_use_the_injected_clock() {
        let expiry = 2_000_000;
        assert_eq!(expiry_stage(expiry, expiry - WEEK - 1), None);
        assert_eq!(expiry_stage(expiry, expiry - WEEK), Some("seven_days"));
        assert_eq!(expiry_stage(expiry, expiry - DAY), Some("one_day"));
        assert_eq!(expiry_stage(expiry, expiry), Some("expired"));
        assert_eq!(next_warning(expiry, expiry - 2 * WEEK), expiry - WEEK);
        assert_eq!(next_warning(expiry, expiry - WEEK), expiry - DAY);
        assert_eq!(next_warning(expiry, expiry - DAY), expiry);
    }

    // docs/prd-vault-change-password.md AC11
    #[test]
    fn a_refused_oauth_save_asks_for_sign_in_again() {
        use super::*;
        use crate::credstore;
        let dir = tempfile::tempdir().unwrap();
        let vault = Arc::new(credstore::test_store(dir.path()));
        let gateway = Gateway::open(dir.path(), dir.path()).unwrap();
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        runtime.block_on(async {
            let server = wiremock::MockServer::start().await;
            let fresh = json!({"access_token": "fresh", "token_type": "Bearer", "expires_in": 3600, "refresh_token": "next"});
            let answer = wiremock::ResponseTemplate::new(200).set_body_json(fresh);
            wiremock::Mock::given(wiremock::matchers::method("POST")).respond_with(answer).expect(2).mount(&server).await;
            let definition: crate::gateway::downstream::Definition = serde_json::from_value(
                json!({"name": "mail", "kind": "remote", "url": format!("{}/mcp", server.uri()), "auth": {"method": "oauth"}}),
            )
            .unwrap();
            let consent = definition.fingerprint().unwrap();
            gateway.put(definition, Some(&consent)).unwrap();
            gateway.attach_oauth(Handle::current(), vault.clone());
            let record = gateway.record("mail").unwrap();
            let saved: Saved = serde_json::from_value(json!({
                "definition": record.consent.definition_hash, "consent_at": record.consent.at, "resource": format!("{}/mcp", server.uri()),
                "issuer": server.uri(), "token_url": format!("{}/token", server.uri()),
                "registration": {"client_id": "id", "issuer": server.uri()},
                "access": "first", "refresh": "first-refresh", "expires_at": now() + 3600, "refresh_at": now() + 3000,
            }))
            .unwrap();
            write(vault.as_ref(), &record, &saved).unwrap();
            let renew = || async {
                let task = {
                    let mut state = gateway.state.lock().unwrap();
                    let task = new_task(&mut state);
                    state.oauth.entry("mail".into()).or_default().timer = Some(task.clone());
                    task
                };
                gateway.oauth_renew(&record, &task).await;
            };
            let access = || gateway.oauth_secrets(&record).map(|s| s[0].1.to_string());

            // The vault has another password generation now, as after a change by another copy of Muya.
            let file = std::fs::read(dir.path().join("vault.enc")).unwrap();
            let mut other: Value = serde_json::from_slice(&file).unwrap();
            other["kdf"]["salt"][0] = json!(other["kdf"]["salt"][0].as_u64().unwrap() ^ 1);
            std::fs::write(dir.path().join("vault.enc"), other.to_string()).unwrap();
            renew().await;
            let refused = access().unwrap_err();
            assert_eq!((refused.kind, refused.message.as_str()), ("auth_required", "Connect this OAuth server from Muya."));
            assert_eq!(gateway.list()["servers"][0]["status"], "needs_login");
            // A call that is refused asks for a renewal; that must not spend the refresh token again.
            gateway.oauth_schedule(record.clone(), true);
            tokio::task::yield_now().await;
            assert_eq!(server.received_requests().await.unwrap().len(), 1);

            // Once the save works again, so does the server.
            std::fs::write(dir.path().join("vault.enc"), &file).unwrap();
            renew().await;
            assert_eq!(access().unwrap(), "fresh");
        });
    }

    /// A signed-in server "mail" whose token endpoint runs `meanwhile` with the vault folder and then gives `answer`.
    struct Renewal {
        dir: tempfile::TempDir,
        vault: Arc<crate::credstore::CredStore>,
        gateway: Arc<super::Gateway>,
        record: super::Record,
        server: wiremock::MockServer,
    }

    impl Renewal {
        async fn new(status: u16, answer: super::Value, meanwhile: impl Fn(&Renewed) + Send + Sync + 'static) -> Self {
            use super::*;
            let dir = tempfile::tempdir().unwrap();
            let vault = Arc::new(crate::credstore::test_store(dir.path()));
            let gateway = Gateway::open(dir.path(), dir.path()).unwrap();
            let server = wiremock::MockServer::start().await;
            let definition: crate::gateway::downstream::Definition = serde_json::from_value(
                json!({"name": "mail", "kind": "remote", "url": format!("{}/mcp", server.uri()), "auth": {"method": "oauth"}}),
            )
            .unwrap();
            let consent = definition.fingerprint().unwrap();
            gateway.put(definition, Some(&consent)).unwrap();
            gateway.attach_oauth(Handle::current(), vault.clone());
            let record = gateway.record("mail").unwrap();
            let seen = Renewed { folder: dir.path().to_owned(), gateway: gateway.clone(), record: record.clone(), uri: server.uri() };
            let respond = move |_: &wiremock::Request| {
                crate::credstore::test_use_folder(&seen.folder);
                meanwhile(&seen);
                wiremock::ResponseTemplate::new(status).set_body_json(answer.clone())
            };
            wiremock::Mock::given(wiremock::matchers::method("POST")).respond_with(respond).mount(&server).await;
            Self { dir, vault, gateway, record, server }
        }

        fn saved(&self, tokens: &str) -> super::Saved {
            saved(&self.record, &self.server.uri(), tokens)
        }

        async fn run(&self) {
            let task = {
                let mut state = self.gateway.state.lock().unwrap();
                let task = super::new_task(&mut state);
                state.oauth.entry("mail".into()).or_default().timer = Some(task.clone());
                task
            };
            self.gateway.oauth_renew(&self.record, &task).await;
        }

        /// The entry in the file.
        fn on_disk(&self) -> Option<super::Saved> {
            super::read(&crate::credstore::test_second_holder(self.dir.path()), &self.record).unwrap()
        }
    }

    /// What the token endpoint may touch while the renewal waits for it.
    struct Renewed {
        folder: std::path::PathBuf,
        gateway: Arc<super::Gateway>,
        record: super::Record,
        uri: String,
    }

    fn saved(record: &super::Record, uri: &str, tokens: &str) -> super::Saved {
        serde_json::from_value(serde_json::json!({
            "definition": record.consent.definition_hash, "consent_at": record.consent.at, "resource": format!("{uri}/mcp"),
            "issuer": uri, "token_url": format!("{uri}/token"), "registration": {"client_id": "id", "issuer": uri},
            "access": tokens, "refresh": format!("{tokens}-refresh"), "expires_at": super::now() + 3600, "refresh_at": super::now() + 3000,
        }))
        .unwrap()
    }

    fn block(f: impl std::future::Future<Output = ()>) {
        tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap().block_on(f)
    }

    #[test]
    fn a_failed_renewal_keeps_the_tokens_that_another_copy_has_saved() {
        use super::*;
        use crate::credstore::test_second_holder;
        block(async {
            // The refresh token is spent by the other copy at that moment, so the server refuses it.
            let once = std::sync::Once::new();
            let r = Renewal::new(400, json!({"error": "invalid_grant"}), move |during| {
                once.call_once(|| write(&test_second_holder(&during.folder), &during.record, &saved(&during.record, &during.uri, "theirs")).unwrap());
            })
            .await;
            write(r.vault.as_ref(), &r.record, &r.saved("first")).unwrap();
            r.run().await;
            for kept in [r.on_disk().unwrap(), read(r.vault.as_ref(), &r.record).unwrap().unwrap()] {
                assert_eq!((kept.access.as_str(), kept.expired), ("theirs", false));
            }
            assert_eq!(r.gateway.oauth_secrets(&r.record).unwrap()[0].1.as_str(), "theirs");
            // Nobody has saved since: now the server needs a sign-in.
            r.run().await;
            assert!(r.on_disk().unwrap().expired);
        });
    }

    fn fresh() -> super::Value {
        serde_json::json!({"access_token": "fresh", "token_type": "Bearer", "expires_in": 3600, "refresh_token": "next"})
    }

    #[test]
    fn a_renewal_sends_the_refresh_token_that_another_copy_has_saved() {
        use super::*;
        block(async {
            let r = Renewal::new(200, fresh(), |_| {}).await;
            write(r.vault.as_ref(), &r.record, &r.saved("first")).unwrap();
            write(&crate::credstore::test_second_holder(r.dir.path()), &r.record, &r.saved("rotated")).unwrap();
            r.run().await;
            let sent = r.server.received_requests().await.unwrap();
            let body = String::from_utf8(sent[0].body.clone()).unwrap();
            assert!(sent.len() == 1 && body.contains("refresh_token=rotated-refresh"), "{body}");
            assert_eq!(r.on_disk().unwrap().access.as_str(), "fresh");
        });
    }

    #[test]
    fn a_sign_in_removed_during_its_renewal_does_not_come_back() {
        use super::*;
        block(async {
            let removers: [fn(&Renewed); 2] = [
                |during| crate::credstore::test_second_holder(&during.folder).oauth_set("mail", None).unwrap(),
                |during| during.gateway.delete_oauth("mail"),
            ];
            for (n, remove) in removers.into_iter().enumerate() {
                let r = Renewal::new(200, fresh(), remove).await;
                write(r.vault.as_ref(), &r.record, &r.saved("first")).unwrap();
                r.run().await;
                assert!(r.on_disk().is_none(), "remover {n}");
                assert_eq!(r.gateway.oauth_secrets(&r.record).unwrap_err().kind, "auth_expired", "remover {n}");
                assert_eq!(r.gateway.list()["servers"][0]["status"], "needs_login", "remover {n}");
            }
        });
    }
}
