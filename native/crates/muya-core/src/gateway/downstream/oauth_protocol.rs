//! Discovery and token exchange for the gateway's native OAuth client.

use std::{net::IpAddr, time::Duration};

use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use gateway_http::{header, RequestBuilder, Response, Url};
use rand::RngCore;
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use zeroize::Zeroizing;

use super::{
    config::{ManualOAuthClient, OAuthOptions},
    remote, Failure, Result, VaultAccess,
};

const OAUTH_RESPONSE_LIMIT: usize = 64 * 1024;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(8);

#[derive(Deserialize)]
struct ResourceMetadata {
    resource: String,
    authorization_servers: Vec<String>,
    #[serde(default)]
    scopes_supported: Vec<String>,
}

#[derive(Deserialize)]
struct IssuerMetadata {
    issuer: String,
    authorization_endpoint: String,
    token_endpoint: String,
    registration_endpoint: Option<String>,
    #[serde(default)]
    authorization_response_iss_parameter_supported: bool,
    #[serde(default)]
    client_id_metadata_document_supported: bool,
    #[serde(default)]
    code_challenge_methods_supported: Vec<String>,
}

pub(super) struct Discovery {
    pub resource: Url,
    pub issuer: String,
    pub require_issuer: bool,
    pub authorization: Url,
    pub token: Url,
    registration: Option<Url>,
    metadata_document: bool,
    scopes: String,
}

#[derive(Deserialize, Serialize)]
pub(super) struct Registration {
    #[serde(default)]
    issuer: String,
    client_id: String,
    pub(super) client_secret: Option<Zeroizing<String>>,
    token_endpoint_auth_method: Option<String>,
}

impl Registration {
    fn validate(&self, issuer: &str) -> Result<()> {
        if self.issuer != issuer || issuer.is_empty() {
            return Err(policy_failure());
        }
        if self.client_id.trim().is_empty()
            || self.client_id.len() > 4096
            || self.client_id.chars().any(char::is_control)
        {
            return Err(auth_failure("The OAuth client registration is invalid."));
        }
        match (
            self.token_endpoint_auth_method.as_deref(),
            self.client_secret.as_ref(),
        ) {
            (None | Some("none"), None) => Ok(()),
            (None | Some("client_secret_post" | "client_secret_basic"), Some(secret))
                if !secret.is_empty() && secret.len() <= 8192 =>
            {
                Ok(())
            }
            _ => Err(auth_failure(
                "The OAuth client's token authentication method is unsupported.",
            )),
        }
    }
}

#[derive(Deserialize)]
pub(super) struct TokenResponse {
    pub access_token: Zeroizing<String>,
    pub refresh_token: Option<Zeroizing<String>>,
    token_type: String,
    pub expires_in: Option<u64>,
}

fn auth_failure(message: &str) -> Failure {
    Failure::new("auth_required", message)
}

fn policy_failure() -> Failure {
    Failure::new(
        "egress_blocked",
        "The OAuth endpoint violates the gateway's network policy.",
    )
}

pub(super) fn random() -> Zeroizing<String> {
    let mut bytes = Zeroizing::new([0u8; 32]);
    rand::rng().fill_bytes(&mut *bytes);
    Zeroizing::new(URL_SAFE_NO_PAD.encode(&*bytes))
}

fn well_known(url: &Url, name: &str) -> Url {
    let mut endpoint = url.clone();
    let path = url.path().trim_end_matches('/');
    endpoint.set_path(&format!("/.well-known/{name}{path}"));
    endpoint
}

fn public_origin(url: &Url) -> bool {
    url.host_str().is_some_and(|h| {
        !h.eq_ignore_ascii_case("localhost")
            && h.trim_matches(['[', ']'])
                .parse::<IpAddr>()
                .map_or(true, |ip| !remote::private_address(ip))
    })
}

async fn send(request: RequestBuilder) -> Result<Response> {
    request
        .timeout(REQUEST_TIMEOUT)
        .send()
        .await
        .map_err(|error| {
            if error.is_redirect() {
                policy_failure()
            } else {
                auth_failure("The OAuth server did not answer.")
            }
        })
}

async fn read<T: DeserializeOwned>(mut response: Response) -> Result<T> {
    if !response.status().is_success()
        || response
            .content_length()
            .is_some_and(|n| n > OAUTH_RESPONSE_LIMIT as u64)
    {
        return Err(auth_failure("The OAuth endpoint refused the request."));
    }
    let mut bytes = Zeroizing::new(Vec::new());
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| auth_failure("The OAuth response was interrupted."))?
    {
        if bytes.len() + chunk.len() > OAUTH_RESPONSE_LIMIT {
            return Err(auth_failure("The OAuth response exceeded its size limit."));
        }
        bytes.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&bytes)
        .map_err(|_| auth_failure("The OAuth endpoint returned invalid data."))
}

fn challenge_scope(challenge: &str) -> Option<String> {
    let (_, parameters) = challenge.split_once(' ')?;
    parameters.split(',').find_map(|entry| {
        let (key, value) = entry.split_once('=')?;
        if !key.trim().eq_ignore_ascii_case("scope") {
            return None;
        }
        Some(value.trim().trim_matches('"').to_owned())
    })
}

async fn issuer_metadata(issuer: &Url) -> Result<IssuerMetadata> {
    let client = remote::client(issuer, header::HeaderMap::new()).await?;
    let oauth = well_known(issuer, "oauth-authorization-server");
    let response = send(client.get(oauth)).await?;
    if response.status().is_success() {
        return read(response).await;
    }
    if !matches!(response.status().as_u16(), 404 | 405) {
        return Err(auth_failure("Could not discover the OAuth issuer."));
    }
    let prefixed = well_known(issuer, "openid-configuration");
    let response = send(client.get(prefixed.clone())).await?;
    if response.status().is_success() {
        return read(response).await;
    }
    if !matches!(response.status().as_u16(), 404 | 405) {
        return Err(auth_failure("Could not discover the OAuth issuer."));
    }
    let mut oidc = issuer.clone();
    oidc.set_path(&format!(
        "{}/.well-known/openid-configuration",
        issuer.path().trim_end_matches('/')
    ));
    read(send(client.get(oidc)).await?).await
}

pub(super) async fn discover(raw: &str) -> Result<Discovery> {
    let resource = remote::endpoint(raw)?;
    let client = remote::client(&resource, header::HeaderMap::new()).await?;
    let response = send(
        client
            .post(resource.clone())
            .header(header::ACCEPT, "application/json, text/event-stream")
            .json(
                &json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{
                    "protocolVersion":"2025-11-25","capabilities":{},
                    "clientInfo":{"name":"Muya","version":"1"}
                }}),
            ),
    )
    .await?;
    if response.status().as_u16() != 401 {
        return Err(auth_failure(
            "The MCP endpoint did not announce OAuth authentication.",
        ));
    }
    let challenge = response
        .headers()
        .get_all(header::WWW_AUTHENTICATE)
        .iter()
        .filter_map(|h| h.to_str().ok())
        .find(|s| {
            s.len() <= 8192
                && s.split_whitespace()
                    .next()
                    .is_some_and(|scheme| scheme.eq_ignore_ascii_case("bearer"))
        })
        .unwrap_or("");
    let scope = challenge_scope(challenge);
    let metadata = remote::metadata_hint(challenge)
        .map(|s| remote::same_origin_metadata(&resource, s))
        .transpose()?;
    drop(response);
    let metadata: ResourceMetadata = match metadata {
        Some(url) => read(send(client.get(url)).await?).await?,
        None => {
            let mut url = well_known(&resource, "oauth-protected-resource");
            let response = send(client.get(url.clone())).await?;
            if matches!(response.status().as_u16(), 404 | 405) {
                url.set_path("/.well-known/oauth-protected-resource");
                read(send(client.get(url)).await?).await?
            } else {
                read(response).await?
            }
        }
    };
    if remote::endpoint(&metadata.resource)? != resource {
        return Err(policy_failure());
    }
    let issuer_raw = metadata
        .authorization_servers
        .first()
        .ok_or_else(|| auth_failure("The MCP server did not advertise an OAuth issuer."))?;
    let issuer = remote::endpoint(issuer_raw)?;
    if public_origin(&resource) && !public_origin(&issuer) {
        return Err(policy_failure());
    }
    let authority = issuer_metadata(&issuer).await?;
    if authority.issuer != *issuer_raw
        || !authority
            .code_challenge_methods_supported
            .iter()
            .any(|s| s == "S256")
    {
        return Err(auth_failure(
            "The OAuth issuer identity or its PKCE capability could not be verified.",
        ));
    }
    let authorization = remote::same_origin_metadata(&issuer, &authority.authorization_endpoint)?;
    let token = remote::same_origin_metadata(&issuer, &authority.token_endpoint)?;
    let registration = authority
        .registration_endpoint
        .as_deref()
        .map(|url| remote::same_origin_metadata(&issuer, url))
        .transpose()?;
    let scopes = scope.unwrap_or_else(|| metadata.scopes_supported.join(" "));
    if scopes.len() > 2048 || scopes.chars().any(char::is_control) {
        return Err(auth_failure("The OAuth server advertised invalid scopes."));
    }
    Ok(Discovery {
        resource,
        issuer: authority.issuer,
        require_issuer: authority.authorization_response_iss_parameter_supported,
        authorization,
        token,
        registration,
        metadata_document: authority.client_id_metadata_document_supported,
        scopes,
    })
}

#[derive(Debug, PartialEq, Eq)]
enum ClientSource<'a> {
    Registered(&'a str),
    Metadata(&'a str),
    Dynamic(&'a Url),
    Manual(&'a str),
    ManualFields(&'a ManualOAuthClient),
}

fn client_source<'a>(
    discovery: &'a Discovery,
    options: &'a OAuthOptions,
) -> Result<ClientSource<'a>> {
    if let Some(reference) = options.pre_registered_ref.as_deref() {
        return Ok(ClientSource::Registered(reference));
    }
    if discovery.metadata_document {
        if let Some(url) = options.metadata_document.as_deref() {
            return Ok(ClientSource::Metadata(url));
        }
    }
    if let Some(url) = discovery.registration.as_ref() {
        return Ok(ClientSource::Dynamic(url));
    }
    if let Some(manual) = options.manual.as_ref() {
        return Ok(ClientSource::ManualFields(manual));
    }
    if let Some(reference) = options.manual_client_ref.as_deref() {
        return Ok(ClientSource::Manual(reference));
    }
    Err(Failure::new(
        "oauth_client_required",
        "Enter an OAuth client ID and optional secret in the vault.",
    ))
}

pub(super) async fn register(
    discovery: &Discovery,
    options: &OAuthOptions,
    access: &(impl VaultAccess + ?Sized),
    redirect: &str,
) -> Result<Registration> {
    let lookup = |reference: &str| -> Result<Registration> {
        let encoded = access.secret(reference)?;
        serde_json::from_str(&encoded)
            .map_err(|_| auth_failure("A vault OAuth client must contain an issuer, client_id and optional client_secret."))
    };
    let from_fields = |fields: &ManualOAuthClient| -> Result<Registration> {
        if fields.issuer != discovery.issuer {
            return Err(policy_failure());
        }
        let secret = fields
            .client_secret_ref
            .as_deref()
            .map(|reference| access.secret(reference))
            .transpose()?;
        Ok(Registration {
            issuer: fields.issuer.clone(),
            client_id: fields.client_id.clone(),
            token_endpoint_auth_method: secret.as_ref().map(|_| "client_secret_basic".into()),
            client_secret: secret,
        })
    };
    let registration = match client_source(discovery, options)? {
        ClientSource::ManualFields(fields) => from_fields(fields)?,
        ClientSource::Registered(reference) | ClientSource::Manual(reference) => lookup(reference)?,
        ClientSource::Metadata(url) => {
            let metadata = remote::endpoint(url)?;
            if metadata.scheme() != "https" || !public_origin(&metadata) || metadata.path() == "/" {
                return Err(policy_failure());
            }
            Registration {
                issuer: discovery.issuer.clone(),
                client_id: url.to_owned(),
                client_secret: None,
                token_endpoint_auth_method: None,
            }
        }
        ClientSource::Dynamic(url) => {
            let client = remote::client(url, header::HeaderMap::new()).await?;
            let response = send(client.post(url.clone()).json(&json!({
                "client_name": "Muya", "redirect_uris": [redirect],
                "grant_types": ["authorization_code", "refresh_token"],
                "response_types": ["code"], "token_endpoint_auth_method": "none"
            })))
            .await?;
            let result: Result<Registration> = read(response).await;
            match result {
                Ok(mut created) => {
                    created.issuer = discovery.issuer.clone();
                    created
                }
                Err(_) => {
                    if let Some(fields) = options.manual.as_ref() {
                        return from_fields(fields);
                    }
                    let reference = options.manual_client_ref.as_deref().ok_or_else(|| {
                        Failure::new(
                            "oauth_client_required",
                            "Dynamic registration failed. Use a registered client from the vault.",
                        )
                    })?;
                    lookup(reference)?
                }
            }
        }
    };
    registration.validate(&discovery.issuer)?;
    Ok(registration)
}

pub(super) fn authorization_url(
    discovery: &Discovery,
    registration: &Registration,
    redirect: &str,
    verifier: &str,
    state: &str,
) -> Url {
    let mut url = discovery.authorization.clone();
    let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
    let mut query = url.query_pairs_mut();
    query
        .append_pair("response_type", "code")
        .append_pair("client_id", &registration.client_id)
        .append_pair("redirect_uri", redirect)
        .append_pair("resource", discovery.resource.as_str())
        .append_pair("code_challenge_method", "S256")
        .append_pair("code_challenge", &challenge)
        .append_pair("state", state);
    if !discovery.scopes.is_empty() {
        query.append_pair("scope", &discovery.scopes);
    }
    drop(query);
    url
}

pub(super) enum Grant<'a> {
    Code {
        code: &'a str,
        verifier: &'a str,
        redirect: &'a str,
    },
    Refresh(&'a str),
}

pub(super) async fn token(
    endpoint: &Url,
    resource: &str,
    issuer: &str,
    registration: &Registration,
    grant: Grant<'_>,
) -> Result<TokenResponse> {
    registration.validate(issuer)?;
    remote::same_origin_metadata(&remote::endpoint(issuer)?, endpoint.as_str())?;
    let client = remote::client(endpoint, header::HeaderMap::new()).await?;
    let mut request = client.post(endpoint.clone());
    let mut fields = vec![("resource", resource)];
    match grant {
        Grant::Code {
            code,
            verifier,
            redirect,
        } => fields.extend([
            ("grant_type", "authorization_code"),
            ("code", code),
            ("code_verifier", verifier),
            ("redirect_uri", redirect),
        ]),
        Grant::Refresh(token) => {
            fields.extend([("grant_type", "refresh_token"), ("refresh_token", token)])
        }
    }
    match registration.client_secret.as_ref() {
        Some(secret)
            if registration.token_endpoint_auth_method.as_deref()
                == Some("client_secret_basic") =>
        {
            request = request.basic_auth(&registration.client_id, Some(secret.as_str()));
        }
        secret => {
            fields.push(("client_id", &registration.client_id));
            if let Some(secret) = secret {
                fields.push(("client_secret", secret.as_str()));
            }
        }
    }
    let tokens: TokenResponse = read(send(request.form(&fields)).await?).await?;
    if !tokens.token_type.eq_ignore_ascii_case("bearer")
        || tokens.access_token.is_empty()
        || tokens.access_token.len() > 16384
        || tokens
            .refresh_token
            .as_ref()
            .is_some_and(|token| token.len() > 16384)
        || tokens.expires_in.is_some_and(|ttl| ttl < 2)
    {
        return Err(auth_failure("The OAuth token response was invalid."));
    }
    Ok(tokens)
}

pub(super) enum Callback {
    Code(Zeroizing<String>),
    Denied,
}

pub(super) async fn callback(
    listener: tokio::net::TcpListener,
    state: &str,
    issuer: &str,
    require_issuer: bool,
) -> Result<(tokio::net::TcpStream, Callback)> {
    for _ in 0..16 {
        let (mut stream, _) = listener
            .accept()
            .await
            .map_err(|_| auth_failure("The OAuth callback closed."))?;
        if let Ok(Ok(request)) =
            tokio::time::timeout(Duration::from_secs(2), read_callback(&mut stream)).await
        {
            if let Some(code) = validate_callback(&request, state, issuer, require_issuer) {
                return Ok((stream, code));
            }
        }
        reply(&mut stream, false).await;
    }
    Err(auth_failure(
        "The OAuth callback received too many invalid requests.",
    ))
}

async fn read_callback(stream: &mut tokio::net::TcpStream) -> std::io::Result<Zeroizing<String>> {
    let mut bytes = Zeroizing::new(Vec::new());
    let mut block = [0; 1024];
    while bytes.len() < 8192 {
        let count = stream.read(&mut block).await?;
        if count == 0 {
            break;
        }
        bytes.extend_from_slice(&block[..count]);
        if bytes.windows(4).any(|part| part == b"\r\n\r\n") {
            return Ok(Zeroizing::new(
                std::str::from_utf8(&bytes).unwrap_or_default().to_owned(),
            ));
        }
    }
    Ok(Zeroizing::new(String::new()))
}

fn validate_callback(
    request: &str,
    state: &str,
    issuer: &str,
    require_issuer: bool,
) -> Option<Callback> {
    let path = request
        .lines()
        .next()?
        .strip_prefix("GET ")?
        .split_once(' ')?
        .0;
    if !path.starts_with("/callback?") {
        return None;
    }
    let parsed = Url::parse(&format!("http://127.0.0.1{path}")).ok()?;
    let mut params = std::collections::HashMap::new();
    for (k, v) in parsed.query_pairs() {
        if params.insert(k, v).is_some() {
            return None;
        }
    }
    if params.get("state")?.as_ref() != state {
        return None;
    }
    if params
        .get("iss")
        .map_or(require_issuer, |v| v.as_ref() != issuer)
    {
        return None;
    }
    if params.contains_key("error") {
        return Some(Callback::Denied);
    }
    params
        .get("code")
        .filter(|code| !code.is_empty())
        .map(|code| Callback::Code(Zeroizing::new(code.to_string())))
}

pub(super) async fn reply(stream: &mut tokio::net::TcpStream, success: bool) {
    let (status, body) = if success {
        (
            "200 OK",
            "Connected. You can close this tab and return to Muya.",
        )
    } else {
        (
            "400 Bad Request",
            "Muya could not verify this authorization response.",
        )
    };
    let result = format!("HTTP/1.1 {status}\r\nContent-Type: text/plain; charset=utf-8\r\nCache-Control: no-store\r\nReferrer-Policy: no-referrer\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}", body.len());
    let _ = tokio::time::timeout(Duration::from_secs(1), stream.write_all(result.as_bytes())).await;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn discovery() -> Discovery {
        let url = Url::parse("https://example.test/mcp").unwrap();
        Discovery {
            resource: url.clone(),
            issuer: "https://example.test".into(),
            require_issuer: true,
            authorization: url.clone(),
            token: url.clone(),
            registration: Some(url),
            metadata_document: true,
            scopes: String::new(),
        }
    }

    #[test]
    fn pre_registered_client_takes_precedence() {
        let discovery = discovery();
        let options = OAuthOptions {
            pre_registered_ref: Some("pre-registered".into()),
            metadata_document: Some("https://example.test/client.json".into()),
            manual_client_ref: Some("manual".into()),
            ..Default::default()
        };
        assert_eq!(
            client_source(&discovery, &options).unwrap(),
            ClientSource::Registered("pre-registered")
        );
    }

    #[test]
    fn supported_configured_metadata_precedes_dynamic_registration() {
        let discovery = discovery();
        let options = OAuthOptions {
            metadata_document: Some("https://example.test/client.json".into()),
            ..Default::default()
        };
        assert_eq!(
            client_source(&discovery, &options).unwrap(),
            ClientSource::Metadata("https://example.test/client.json")
        );
    }

    #[test]
    fn dynamic_registration_precedes_manual_fields() {
        let discovery = discovery();
        let options = OAuthOptions {
            manual_client_ref: Some("manual".into()),
            ..Default::default()
        };
        assert_eq!(
            client_source(&discovery, &options).unwrap(),
            ClientSource::Dynamic(discovery.registration.as_ref().unwrap())
        );
    }

    #[test]
    fn no_advertised_registration_uses_manual_fields() {
        let mut discovery = discovery();
        discovery.registration = None;
        discovery.metadata_document = false;
        let options = OAuthOptions {
            metadata_document: Some("https://example.test/client.json".into()),
            manual_client_ref: Some("manual".into()),
            ..Default::default()
        };
        assert_eq!(
            client_source(&discovery, &options).unwrap(),
            ClientSource::Manual("manual")
        );
        assert_eq!(
            client_source(&discovery, &OAuthOptions::default())
                .unwrap_err()
                .kind,
            "oauth_client_required"
        );
    }

    #[test]
    fn a_private_client_is_bound_to_its_registered_issuer() {
        let registration = Registration {
            issuer: "https://example.test".into(),
            client_id: "fixture".into(),
            client_secret: Some(Zeroizing::new("fixture-secret".into())),
            token_endpoint_auth_method: Some("client_secret_basic".into()),
        };
        assert!(registration.validate("https://example.test").is_ok());
        assert_eq!(
            registration
                .validate("https://different.test")
                .unwrap_err()
                .kind,
            "egress_blocked"
        );
    }

    #[test]
    fn issuer_and_state_are_validated_before_the_code_is_used() {
        let issuer = "https://example.test";
        let valid = "GET /callback?code=one&state=two&iss=https%3A%2F%2Fexample.test HTTP/1.1";
        let absent = "GET /callback?code=one&state=two HTTP/1.1";
        let repeated = "GET /callback?code=one&state=two&state=two HTTP/1.1";
        assert!(validate_callback(valid, "two", issuer, true).is_some());
        assert!(validate_callback(valid, "two", "https://EXAMPLE.test", true).is_none());
        assert!(validate_callback(absent, "two", issuer, false).is_some());
        assert!(validate_callback(absent, "two", issuer, true).is_none());
        assert!(validate_callback(repeated, "two", issuer, false).is_none());
        let denied = "GET /callback?error=access_denied&state=two HTTP/1.1";
        assert!(matches!(
            validate_callback(denied, "two", issuer, false),
            Some(Callback::Denied)
        ));
    }
}
