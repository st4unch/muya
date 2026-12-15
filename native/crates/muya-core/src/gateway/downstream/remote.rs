use std::{
    net::{IpAddr, Ipv4Addr, SocketAddr},
    sync::Arc,
    time::Duration,
};

use base64::{engine::general_purpose::STANDARD, Engine};
use gateway_http::{
    header::{HeaderMap, HeaderName, HeaderValue, AUTHORIZATION},
    Client, Url,
};
use rmcp::{
    model::ProtocolVersion,
    service::{
        serve_client_with_lifecycle_and_ct, ClientInitializeError, ClientLifecycleMode,
        RunningService,
    },
    transport::streamable_http_client::{
        StreamableHttpClientTransport, StreamableHttpClientTransportConfig, StreamableHttpError,
    },
    transport::DynamicTransportError,
    RoleClient, ServiceError,
};
use zeroize::Zeroizing;

use super::{
    config::Auth,
    process::{ListChanges, FRAME_LIMIT},
    CancellationToken, Failure, Result, Secret, VaultAccess,
};

fn blocked() -> Failure {
    Failure::new(
        "egress_blocked",
        "The remote address violates the gateway's network policy.",
    )
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum Scope {
    Deny,
    Local,
    Public,
}

fn ipv4_scope(ip: Ipv4Addr) -> Scope {
    let [a, b, c, _] = ip.octets();
    if a == 0
        || a >= 224
        || ip.is_link_local()
        || (a, b, c) == (100, 100, 100) // Cloud instance metadata.
        || (a, b) == (192, 0)
        || (a, b) == (198, 18)
        || (a, b) == (198, 19)
    {
        Scope::Deny
    } else if ip.is_private() || ip.is_loopback() || (a == 100 && (64..=127).contains(&b)) {
        Scope::Local
    } else {
        Scope::Public
    }
}

fn scope(ip: IpAddr) -> Scope {
    match ip {
        IpAddr::V4(ip) => ipv4_scope(ip),
        IpAddr::V6(ip) => {
            if let Some(v4) = ip.to_ipv4_mapped() {
                return ipv4_scope(v4);
            }
            if ip.segments() == [0xfd00, 0x0ec2, 0, 0, 0, 0, 0, 0x0254] {
                Scope::Deny // Cloud instance metadata.
            } else if ip.is_loopback() || ip.is_unique_local() {
                Scope::Local
            } else if ip.segments()[0] & 0xe000 == 0x2000 {
                Scope::Public
            } else {
                // Includes link-local, multicast, unspecified and IPv4 translation scopes.
                Scope::Deny
            }
        }
    }
}

pub(super) fn private_address(ip: IpAddr) -> bool {
    scope(ip) != Scope::Public
}

fn ip_literal(url: &Url) -> Option<IpAddr> {
    url.host_str()?.trim_matches(['[', ']']).parse().ok()
}

pub(super) fn endpoint(raw: &str) -> Result<Url> {
    let url = Url::parse(raw).map_err(|_| Failure::bad("Enter a valid remote endpoint URL."))?;
    let Some(host) = url.host_str() else {
        return Err(blocked());
    };
    if !url.username().is_empty()
        || url.password().is_some()
        || url.fragment().is_some()
        || url.query().is_some()
        || raw.len() > 4096
        || ip_literal(&url).is_some_and(|ip| scope(ip) == Scope::Deny)
    {
        return Err(blocked());
    }
    let loopback = host.eq_ignore_ascii_case("localhost")
        || ip_literal(&url).is_some_and(|ip| ip.is_loopback());
    if url.scheme() != "https" && !(loopback && url.scheme() == "http") {
        return Err(blocked());
    }
    Ok(url)
}

pub(super) fn same_origin_metadata(resource: &Url, supplied: &str) -> Result<Url> {
    let url = endpoint(supplied)?;
    if url.origin() != resource.origin() {
        return Err(blocked());
    }
    Ok(url)
}

pub(super) fn metadata_hint(challenge: &str) -> Option<&str> {
    if challenge.len() > 8192 {
        return None;
    }
    let (scheme, params) = challenge.split_once(' ')?;
    if !scheme.eq_ignore_ascii_case("bearer") {
        return None;
    }
    params.split(',').find_map(|item| {
        let (key, value) = item.split_once('=')?;
        if key.trim().eq_ignore_ascii_case("resource_metadata") {
            let value = value.trim();
            return value.strip_prefix('"')?.strip_suffix('"');
        }
        None
    })
}

pub(super) fn custom_header(name: &str) -> Result<HeaderName> {
    let parsed = HeaderName::from_bytes(name.as_bytes())
        .map_err(|_| Failure::bad("Enter a valid HTTP header name."))?;
    let name = parsed.as_str();
    if name.starts_with("mcp-")
        || name.starts_with("proxy-")
        || matches!(
            name,
            "accept"
                | "authorization"
                | "connection"
                | "content-encoding"
                | "content-length"
                | "content-type"
                | "expect"
                | "host"
                | "keep-alive"
                | "last-event-id"
                | "origin"
                | "referer"
                | "te"
                | "trailer"
                | "transfer-encoding"
                | "upgrade"
        )
    {
        return Err(Failure::bad("This header is managed by the gateway."));
    }
    Ok(parsed)
}

pub(super) async fn client(url: &Url, headers: HeaderMap) -> Result<Client> {
    let host = url.host_str().ok_or_else(blocked)?;
    let port = url.port_or_known_default().ok_or_else(blocked)?;
    let _ = rustls::crypto::ring::default_provider().install_default();
    let mut builder = Client::builder()
        .no_proxy()
        .redirect(gateway_http::redirect::Policy::custom(|a| {
            a.error("Remote redirects are blocked")
        }))
        .retry(gateway_http::retry::never())
        .connect_timeout(Duration::from_secs(5))
        .default_headers(headers);
    if ip_literal(url).is_none() {
        let addresses: Vec<SocketAddr> = tokio::net::lookup_host((host, port))
            .await
            .map_err(|_| Failure::unavailable("The remote address did not resolve."))?
            .collect();
        let localhost = host.eq_ignore_ascii_case("localhost");
        if addresses.is_empty()
            || addresses.iter().any(|address| {
                if localhost {
                    !address.ip().is_loopback()
                } else {
                    scope(address.ip()) != Scope::Public
                }
            })
        {
            return Err(blocked());
        }
        // Fix the checked addresses for the lifetime of this connection.
        builder = builder.resolve_to_addrs(host, &addresses);
    }
    builder
        .build()
        .map_err(|_| Failure::unavailable("Could not configure the remote connection."))
}

fn sensitive(value: &str) -> Result<HeaderValue> {
    let mut header = HeaderValue::from_str(value)
        .map_err(|_| Failure::bad("The configured vault value is not a valid HTTP credential."))?;
    header.set_sensitive(true);
    Ok(header)
}

fn credentials(
    auth: &Auth,
    access: &(impl VaultAccess + ?Sized),
    oauth_secrets: Vec<Secret>,
) -> Result<(HeaderMap, Arc<Vec<Secret>>)> {
    let mut headers = HeaderMap::new();
    let mut secrets = oauth_secrets;
    if matches!(auth, Auth::OAuth { .. }) {
        let access_token = secrets
            .iter()
            .find(|(kind, _)| kind == "oauth-access")
            .ok_or_else(|| Failure::new("auth_required", "Connect this OAuth server from Muya."))?;
        let value = Zeroizing::new(format!("Bearer {}", access_token.1.as_str()));
        headers.insert(AUTHORIZATION, sensitive(&value)?);
        return Ok((headers, Arc::new(secrets)));
    }
    let mut resolve = |reference: &str| -> Result<Zeroizing<String>> {
        let value = access.secret(reference)?;
        secrets.push((reference.into(), value.clone()));
        Ok(value)
    };
    match auth {
        Auth::None | Auth::OAuth { .. } => {}
        Auth::Bearer { vault_ref } => {
            let value = Zeroizing::new(format!("Bearer {}", resolve(vault_ref)?.as_str()));
            headers.insert(AUTHORIZATION, sensitive(&value)?);
        }
        Auth::Headers { headers: fields } => {
            for field in fields {
                headers.insert(
                    custom_header(&field.name)?,
                    sensitive(&resolve(&field.vault_ref)?)?,
                );
            }
        }
        Auth::Basic {
            username_ref,
            password_ref,
        } => {
            let name = resolve(username_ref)?;
            let password = resolve(password_ref)?;
            if name.contains(':') {
                return Err(Failure::bad(
                    "A Basic authentication username cannot contain a colon.",
                ));
            }
            let combined = Zeroizing::new(format!("{}:{}", name.as_str(), password.as_str()));
            let encoded = Zeroizing::new(STANDARD.encode(combined.as_bytes()));
            let value = Zeroizing::new(format!("Basic {}", encoded.as_str()));
            headers.insert(AUTHORIZATION, sensitive(&value)?);
            secrets.push(("basic".into(), combined));
            secrets.push(("basic".into(), encoded));
        }
    }
    Ok((headers, Arc::new(secrets)))
}

fn transport_error(
    error: &DynamicTransportError,
) -> Option<&StreamableHttpError<gateway_http::Error>> {
    error
        .error
        .downcast_ref::<StreamableHttpError<gateway_http::Error>>()
}

fn redirected(error: &DynamicTransportError) -> bool {
    matches!(transport_error(error), Some(StreamableHttpError::Client(error)) if error.is_redirect())
}

fn redirect_error(error: &ClientInitializeError) -> bool {
    match error {
        ClientInitializeError::TransportError { error, .. } => redirected(error),
        ClientInitializeError::LegacyFallbackFailed { discover, fallback } => {
            redirect_error(discover) || redirect_error(fallback)
        }
        _ => false,
    }
}

fn unauthorized(error: &DynamicTransportError) -> bool {
    // rmcp 3.13 surfaces an unchallenged 401 as UnexpectedServerResponse.
    // The diagnostic body is disabled, so only the SDK's status prefix is inspected.
    matches!(transport_error(error), Some(StreamableHttpError::UnexpectedServerResponse(detail))
        if detail.starts_with("HTTP 401 "))
}

fn startup_unauthorized(error: &ClientInitializeError) -> bool {
    match error {
        ClientInitializeError::TransportError { error, .. } => unauthorized(error),
        ClientInitializeError::LegacyFallbackFailed { discover, fallback } => {
            startup_unauthorized(discover) || startup_unauthorized(fallback)
        }
        _ => false,
    }
}

pub(super) fn session_expired(error: &ServiceError) -> bool {
    matches!(error, ServiceError::TransportSend(error)
        if matches!(transport_error(error), Some(StreamableHttpError::SessionExpired)))
}

fn protocol_failure(
    url: &Url,
    redirect: bool,
    challenge: Option<&str>,
    auth_required: bool,
    default: &str,
) -> Failure {
    if redirect {
        return blocked();
    }
    if let Some(hint) = challenge.and_then(metadata_hint) {
        if let Err(refusal) = same_origin_metadata(url, hint) {
            return refusal;
        }
    }
    if auth_required {
        return Failure::new(
            "auth_required",
            "The remote server requires valid authentication.",
        );
    }
    Failure::unavailable(default)
}

pub(super) fn request_failure(
    record: &super::Record,
    error: ServiceError,
    default: &str,
) -> Failure {
    let super::config::Transport::Remote { url, .. } = &record.definition.transport else {
        return Failure::unavailable(default);
    };
    let url = match endpoint(url) {
        Ok(url) => url,
        Err(failure) => return failure,
    };
    protocol_failure(
        &url,
        matches!(&error, ServiceError::TransportSend(error) if redirected(error)),
        error.auth_challenge(),
        error.is_authorization_required()
            || matches!(&error, ServiceError::TransportSend(error) if unauthorized(error)),
        default,
    )
}

pub(super) fn credentials_current(
    record: &super::Record,
    access: &(impl VaultAccess + ?Sized),
    secrets: &[Secret],
) -> bool {
    let super::config::Transport::Remote { auth, .. } = &record.definition.transport else {
        return true;
    };
    let unchanged = |reference: &str| {
        secrets
            .iter()
            .find(|(name, _)| name == reference)
            .is_some_and(|(_, old)| {
                access
                    .secret(reference)
                    .is_ok_and(|current| current.as_str() == old.as_str())
            })
    };
    match auth {
        Auth::None | Auth::OAuth { .. } => true,
        Auth::Bearer { vault_ref } => unchanged(vault_ref),
        Auth::Basic {
            username_ref,
            password_ref,
        } => unchanged(username_ref) && unchanged(password_ref),
        Auth::Headers { headers } => headers.iter().all(|field| unchanged(&field.vault_ref)),
    }
}

pub(super) async fn connect(
    raw: &str,
    auth: &Auth,
    access: &(impl VaultAccess + ?Sized),
    handler: ListChanges,
    cancel: CancellationToken,
    oauth_secrets: Vec<Secret>,
) -> Result<(RunningService<RoleClient, ListChanges>, Arc<Vec<Secret>>)> {
    let url = endpoint(raw)?;
    let (headers, secrets) = credentials(auth, access, oauth_secrets)?;
    let client = client(&url, headers).await?;
    let mut config = StreamableHttpClientTransportConfig::default();
    config.uri = Arc::from(url.as_str());
    config.max_sse_event_size = FRAME_LIMIT;
    config.max_json_response_size = FRAME_LIMIT;
    config.max_error_response_size = 0;
    config.reinit_on_expired_session = false;
    let transport = StreamableHttpClientTransport::with_client(client, config);
    let startup = serve_client_with_lifecycle_and_ct(
        handler,
        transport,
        ClientLifecycleMode::Auto {
            preferred_versions: vec![ProtocolVersion::V_2026_07_28],
            legacy_version: Some(ProtocolVersion::V_2025_11_25),
        },
        cancel,
    )
    .await;
    startup.map(|service| (service, secrets)).map_err(|error| {
        protocol_failure(
            &url,
            redirect_error(&error),
            error.auth_challenge(),
            error.is_authorization_required() || startup_unauthorized(&error),
            "Could not initialize the remote MCP server.",
        )
    })
}
