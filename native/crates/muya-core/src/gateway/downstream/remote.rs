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

/// Not a public internet address. Only the OAuth discovery uses this, so a public MCP server cannot name an issuer
/// or client document on an internal address literal; connections use `denied`.
pub(super) fn private_address(ip: IpAddr) -> bool {
    scope(ip) != Scope::Public
}

/// Never reachable for any gateway server: cloud metadata, link-local, multicast, unspecified and reserved ranges.
/// Loopback, private, unique-local and CGNAT (`Scope::Local`) are allowed, like public addresses.
pub(super) fn denied(ip: IpAddr) -> bool {
    scope(ip) == Scope::Deny
}

/// The addresses of this Mac's own network interfaces (loopback included).
fn own_addresses() -> Vec<IpAddr> {
    let mut out = vec![];
    let mut list: *mut libc::ifaddrs = std::ptr::null_mut();
    // SAFETY: getifaddrs fills `list` with a linked list that freeifaddrs releases; every pointer is read only
    // while the list is alive and each address is checked for its family before the cast.
    unsafe {
        if libc::getifaddrs(&mut list) != 0 {
            return out;
        }
        let mut at = list;
        while !at.is_null() {
            let addr = (*at).ifa_addr;
            if !addr.is_null() {
                match i32::from((*addr).sa_family) {
                    libc::AF_INET => {
                        let a = &*(addr as *const libc::sockaddr_in);
                        out.push(IpAddr::V4(Ipv4Addr::from(u32::from_be(a.sin_addr.s_addr))));
                    }
                    libc::AF_INET6 => {
                        let a = &*(addr as *const libc::sockaddr_in6);
                        out.push(IpAddr::V6(std::net::Ipv6Addr::from(a.sin6_addr.s6_addr)));
                    }
                    _ => {}
                }
            }
            at = (*at).ifa_next;
        }
        libc::freeifaddrs(list);
    }
    out
}

/// Where a host is, from the addresses it resolved to, for what the operator is asked to approve: "this Mac"
/// (loopback or an address of one of this Mac's interfaces: an agent could be listening there), "internal network"
/// (private, unique-local, CGNAT) or "internet". The most sensitive answer wins when a name has several addresses.
pub(super) fn network_of(addresses: &[IpAddr], own: &[IpAddr]) -> &'static str {
    let this_mac = |ip: &IpAddr| {
        let ip = match ip {
            IpAddr::V6(v6) => v6.to_ipv4_mapped().map_or(*ip, IpAddr::V4),
            v4 => *v4,
        };
        ip.is_loopback() || own.contains(&ip)
    };
    if addresses.iter().any(this_mac) {
        "this Mac"
    } else if addresses.iter().any(|ip| scope(*ip) == Scope::Local) {
        "internal network"
    } else {
        "internet"
    }
}

/// `network_of` against this Mac's real interfaces.
pub(super) fn network_here(addresses: &[IpAddr]) -> &'static str {
    network_of(addresses, &own_addresses())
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

/// Query parameter names that carry a credential in hosted MCP URLs
/// (matched case-insensitively). A URL holding one of these is never stored:
/// the value goes to the vault and `Auth::Query` adds it back per request.
pub(super) const QUERY_CREDENTIALS: [&str; 7] = [
    "tavilyApiKey",
    "apiKey",
    "api_key",
    "key",
    "token",
    "access_token",
    "accessKey",
];

pub(super) fn credential_param(name: &str) -> bool {
    QUERY_CREDENTIALS
        .iter()
        .any(|known| known.eq_ignore_ascii_case(name))
}

/// Endpoint of a remote MCP server. Unlike `endpoint`, other query
/// parameters are allowed; a credential parameter is refused.
pub(super) fn remote_endpoint(raw: &str) -> Result<Url> {
    let mut bare = Url::parse(raw).map_err(|_| Failure::bad("Enter a valid remote endpoint URL."))?;
    if bare.query_pairs().any(|(name, _)| credential_param(&name)) {
        return Err(Failure::bad(
            "Keep credentials out of the URL: use a query-parameter credential in the vault.",
        ));
    }
    bare.set_query(None);
    endpoint(bare.as_str())?;
    Url::parse(raw).map_err(|_| blocked())
}

/// Split a credential query parameter out of a client URL. Returns the URL
/// without it and the parameter name and value. More than one credential
/// parameter is not supported.
pub(super) fn split_query_credential(
    raw: &str,
) -> Result<(String, Option<(String, Zeroizing<String>)>)> {
    let mut url =
        Url::parse(raw).map_err(|_| Failure::bad("Enter a valid remote endpoint URL."))?;
    let pairs: Vec<(String, Zeroizing<String>)> = url
        .query_pairs()
        .map(|(k, v)| (k.into_owned(), Zeroizing::new(v.into_owned())))
        .collect();
    let mut found = pairs.iter().filter(|(k, _)| credential_param(k));
    let Some((name, value)) = found.next() else {
        return Ok((raw.into(), None));
    };
    if found.next().is_some() {
        return Err(Failure::bad(
            "This client server has more than one credential in its URL.",
        ));
    }
    let (name, value) = (name.clone(), value.clone());
    let rest: Vec<_> = pairs.iter().filter(|(k, _)| !credential_param(k)).collect();
    if rest.is_empty() {
        url.set_query(None);
    } else {
        url.query_pairs_mut()
            .clear()
            .extend_pairs(rest.iter().map(|(k, v)| (k.as_str(), v.as_str())));
    }
    Ok((url.into(), Some((name, value))))
}

/// Percent-encode everything except RFC 3986 unreserved characters.
fn percent_encode_strict(value: &str, upper: bool) -> Zeroizing<String> {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            out.push(byte as char);
        } else if upper {
            out.push_str(&format!("%{byte:02X}"));
        } else {
            out.push_str(&format!("%{byte:02x}"));
        }
    }
    Zeroizing::new(out)
}

/// The URL with the credential parameter added back.
pub(super) fn with_query_credential(url: &Url, name: &str, value: &str) -> Url {
    let mut full = url.clone();
    full.query_pairs_mut().append_pair(name, value);
    full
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

/// What a name resolved to this time, for a connection: no answer may be in a denied range (`localhost` may only
/// be loopback). Run at every connect, never cached; the connection is then pinned to exactly these addresses.
/// Metadata, link-local, multicast, unspecified and reserved ranges, v4-mapped v6 included, fail; internal
/// (loopback, private, unique-local, CGNAT) and public answers pass.
pub(super) fn vet_addresses(host: &str, addresses: &[SocketAddr]) -> Result<()> {
    let localhost = host.eq_ignore_ascii_case("localhost");
    if addresses.is_empty()
        || addresses.iter().any(|address| {
            if localhost {
                !address.ip().is_loopback()
            } else {
                denied(address.ip())
            }
        })
    {
        return Err(blocked());
    }
    Ok(())
}

async fn lookup(host: &str, port: u16) -> std::io::Result<Vec<SocketAddr>> {
    #[cfg(test)]
    if let Some(found) = test_dns::answer(host, port) {
        return Ok(found);
    }
    Ok(tokio::net::lookup_host((host, port)).await?.collect())
}

/// Unit tests answer chosen names with chosen addresses, so the connect-time check runs on the real path without
/// touching DNS. Each test uses its own name; any other name resolves normally.
#[cfg(test)]
pub(super) mod test_dns {
    use std::{
        collections::HashMap,
        net::{IpAddr, SocketAddr},
        sync::Mutex,
    };

    static ANSWERS: Mutex<Option<HashMap<String, Vec<IpAddr>>>> = Mutex::new(None);

    pub(in super::super) fn set(host: &str, addresses: &[&str]) {
        let parsed = addresses.iter().map(|a| a.parse().unwrap()).collect();
        ANSWERS.lock().unwrap().get_or_insert_with(HashMap::new).insert(host.to_ascii_lowercase(), parsed);
    }

    pub(super) fn answer(host: &str, port: u16) -> Option<Vec<SocketAddr>> {
        let answers = ANSWERS.lock().unwrap();
        let found = answers.as_ref()?.get(&host.to_ascii_lowercase())?;
        Some(found.iter().map(|ip| SocketAddr::new(*ip, port)).collect())
    }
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
        let addresses = lookup(host, port)
            .await
            .map_err(|_| Failure::unavailable("The remote address did not resolve."))?;
        vet_addresses(host, &addresses)?;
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
        Auth::Query { vault_ref, .. } => {
            // Added to the URL by `connect`; resolved here so it is redacted.
            let value = resolve(vault_ref)?;
            let encoded = Zeroizing::new(
                gateway_http::Url::parse_with_params("https://x.invalid/", [("k", value.as_str())])
                    .ok()
                    .and_then(|u| u.query().map(|q| q[2..].to_owned()))
                    .unwrap_or_default(),
            );
            secrets.push(("query".into(), encoded));
            // Servers and proxies echo URLs with strict percent-encoding too.
            let strict = percent_encode_strict(value.as_str(), true);
            let lower = percent_encode_strict(value.as_str(), false);
            for (kind, form) in [("query-pct", strict), ("query-pct-lower", lower)] {
                if form.as_str() != value.as_str() {
                    secrets.push((kind.into(), form));
                }
            }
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
    let url = match remote_endpoint(url) {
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
        Auth::Bearer { vault_ref } | Auth::Query { vault_ref, .. } => unchanged(vault_ref),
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
    let url = remote_endpoint(raw)?;
    let (headers, secrets) = credentials(auth, access, oauth_secrets)?;
    let client = client(&url, headers).await?;
    let target = match auth {
        Auth::Query { param, vault_ref } => Zeroizing::new(
            with_query_credential(&url, param, access.secret(vault_ref)?.as_str()).into(),
        ),
        _ => Zeroizing::new(String::from(url.as_str())),
    };
    let mut config = StreamableHttpClientTransportConfig::default();
    config.uri = Arc::from(target.as_str());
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

#[cfg(test)]
mod query_credential_tests {
    use super::*;

    const SENTINEL: &str = "sentinel-query-key-7f3a91";

    #[test]
    fn credential_parameter_is_split_out_by_name_case_insensitively() {
        for name in ["tavilyApiKey", "TAVILYAPIKEY", "apikey", "api_key", "KEY", "Token", "access_token", "accessKey"] {
            let raw = format!("https://mcp.example.com/mcp/?{name}={SENTINEL}");
            let (clean, found) = split_query_credential(&raw).unwrap();
            assert_eq!(clean, "https://mcp.example.com/mcp/", "{name}");
            let (param, value) = found.unwrap();
            assert_eq!((param.as_str(), value.as_str()), (name, SENTINEL));
        }
    }

    #[test]
    fn other_parameters_are_kept_and_the_round_trip_restores_the_url() {
        let raw = format!("https://mcp.example.com/mcp?a=1&tavilyApiKey={SENTINEL}&b=two%20words");
        let (clean, found) = split_query_credential(&raw).unwrap();
        assert!(!clean.contains(SENTINEL));
        let url = remote_endpoint(&clean).unwrap();
        assert_eq!(url.query_pairs().count(), 2);
        let (param, value) = found.unwrap();
        let full = with_query_credential(&url, &param, &value);
        let pairs: Vec<_> = full.query_pairs().map(|(k, v)| (k.into_owned(), v.into_owned())).collect();
        assert!(pairs.contains(&("a".into(), "1".into())));
        assert!(pairs.contains(&("b".into(), "two words".into())));
        assert!(pairs.contains(&("tavilyApiKey".into(), SENTINEL.into())));
    }

    #[test]
    fn urls_without_a_credential_are_untouched_and_two_credentials_are_refused() {
        let (clean, found) = split_query_credential("https://mcp.example.com/mcp?a=1").unwrap();
        assert_eq!(clean, "https://mcp.example.com/mcp?a=1");
        assert!(found.is_none());
        let error = split_query_credential(&format!(
            "https://mcp.example.com/mcp?key={SENTINEL}&token={SENTINEL}"
        ))
        .unwrap_err();
        assert!(!format!("{error:?}").contains(SENTINEL));
    }

    #[test]
    fn a_stored_url_may_not_carry_a_credential_but_may_carry_other_parameters() {
        assert!(remote_endpoint("https://mcp.example.com/mcp?a=1").is_ok());
        let error = remote_endpoint(&format!("https://mcp.example.com/mcp?apiKey={SENTINEL}")).unwrap_err();
        assert!(!format!("{error:?}").contains(SENTINEL));
        // Metadata and issuer endpoints keep the strict no-query rule.
        assert!(endpoint("https://mcp.example.com/mcp?a=1").is_err());
        // Network policy is unchanged.
        assert!(remote_endpoint("http://example.com/mcp?a=1").is_err());
        assert!(remote_endpoint("https://169.254.169.254/mcp?a=1").is_err());
    }

    struct Vault;
    impl VaultAccess for Vault {
        fn unlocked(&self) -> bool { true }
        fn secret(&self, _: &str) -> Result<Zeroizing<String>> { Ok(Zeroizing::new(SENTINEL.into())) }
        fn redactions(&self) -> Vec<Secret> { vec![] }
    }

    #[test]
    fn query_auth_adds_no_header_and_registers_the_value_for_redaction() {
        let auth = Auth::Query { param: "tavilyApiKey".into(), vault_ref: "ref".into() };
        let (headers, secrets) = credentials(&auth, &Vault, vec![]).unwrap();
        assert!(headers.is_empty());
        assert!(secrets.iter().any(|(_, v)| v.as_str() == SENTINEL));
    }

    struct OddVault;
    impl VaultAccess for OddVault {
        fn unlocked(&self) -> bool { true }
        fn secret(&self, _: &str) -> Result<Zeroizing<String>> { Ok(Zeroizing::new("a b+/=&~*".into())) }
        fn redactions(&self) -> Vec<Secret> { vec![] }
    }

    #[test]
    fn an_odd_key_is_redacted_raw_form_encoded_and_percent_encoded() {
        let auth = Auth::Query { param: "k".into(), vault_ref: "ref".into() };
        let (_, secrets) = credentials(&auth, &OddVault, vec![]).unwrap();
        let echoed = "raw a b+/=&~* form a+b%2B%2F%3D%26%7E* pct a%20b%2B%2F%3D%26~%2A low a%20b%2b%2f%3d%26~%2a";
        let result = super::super::bounded_result(
            serde_json::json!({"content":[{"type":"text","text":echoed}]}),
            &secrets,
        )
        .unwrap()
        .to_string();
        for leaked in ["a b+/=&~*", "a+b%2B%2F%3D%26%7E*", "a%20b%2B%2F%3D%26~%2A", "a%20b%2b%2f%3d%26~%2a"] {
            assert!(!result.contains(leaked), "{leaked} leaked: {result}");
        }
    }
}

#[cfg(test)]
mod vet_tests {
    use super::*;

    fn at(ip: &str) -> SocketAddr {
        SocketAddr::new(ip.parse().unwrap(), 443)
    }

    #[test]
    fn a_name_that_resolves_into_a_denied_range_is_refused_at_every_connect() {
        for allowed in [
            "93.184.216.34", "2606:2800:220:1::1", "127.0.0.1", "10.0.0.7", "172.16.0.1", "192.168.1.1", "100.64.0.1",
            "::1", "fd00::1", "::ffff:127.0.0.1", "::ffff:10.0.0.7", "::ffff:100.64.0.1",
        ] {
            assert!(vet_addresses("mcp.internal.test", &[at(allowed)]).is_ok(), "{allowed}");
        }
        // The rebinding step: the same name, answered differently later.
        for flipped in [
            "169.254.169.254", "169.254.0.1", "100.100.100.200", "0.0.0.0", "224.0.0.1", "255.255.255.255",
            "192.0.0.1", "198.18.0.1", "::", "fe80::1", "ff02::1", "fd00:ec2::254", "::ffff:169.254.169.254",
            "::ffff:100.100.100.200", "64:ff9b::a9fe:a9fe",
        ] {
            assert!(vet_addresses("mcp.internal.test", &[at(flipped)]).is_err(), "{flipped}");
            assert!(vet_addresses("mcp.internal.test", &[at("10.0.0.7"), at(flipped)]).is_err(), "mixed {flipped}");
        }
        assert!(vet_addresses("mcp.internal.test", &[]).is_err());
        assert!(vet_addresses("localhost", &[at("127.0.0.1")]).is_ok());
        assert!(vet_addresses("localhost", &[at("10.0.0.7")]).is_err());
    }
}

