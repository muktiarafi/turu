//! Fail-closed outbound proxy support for game traffic (`socks5`, `socks5h`, and `http`).
//!
//! When a proxy is configured (`--proxy <URL>` or `TURU_PROXY`), both the SmartFoxServer TCP
//! socket and the `reqwest` HTTP clients route through it and never fall back to a direct
//! connection or ambient `HTTP_PROXY`/`HTTPS_PROXY` environment variables.

use crate::ProtocolError;
use std::fmt;
use std::io;
use std::net::{IpAddr, Ipv6Addr};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use url::{Host, Url};

/// Maximum size accepted for an HTTP `CONNECT` response header block.
const MAX_CONNECT_HEADER_BYTES: usize = 16 * 1024;
/// Maximum length of a SOCKS5 domain name or RFC 1929 username/password field.
const MAX_SOCKS_FIELD_LEN: usize = 255;
/// Maximum length of an HTTP `CONNECT` rejection status line echoed in errors/logs.
const MAX_ERROR_STATUS_LEN: usize = 120;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ProxyScheme {
    Socks5,
    Socks5h,
    Http,
}

impl ProxyScheme {
    fn as_str(self) -> &'static str {
        match self {
            Self::Socks5 => "socks5",
            Self::Socks5h => "socks5h",
            Self::Http => "http",
        }
    }
}

/// Validated outbound proxy configuration.
///
/// Its [`fmt::Debug`] implementation redacts credentials so proxy passwords never appear in logs.
#[derive(Clone)]
pub struct ProxyConfig {
    scheme: ProxyScheme,
    /// Unbracketed hostname or IP address for `TcpStream::connect`.
    host: String,
    host_is_ipv6: bool,
    port: u16,
    /// Percent-decoded `(username, password)` when userinfo was provided.
    auth: Option<(String, String)>,
    /// Normalized URL string for `reqwest::Proxy::all` (`socks5://` promoted to `socks5h://` so
    /// HTTP clients also resolve target hostnames on the proxy instead of leaking local DNS).
    reqwest_url: String,
}

impl fmt::Debug for ProxyConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ProxyConfig")
            .field("url", &self.redacted_url())
            .finish()
    }
}

impl ProxyConfig {
    /// Parses and validates a proxy URL (`socks5://`, `socks5h://`, or `http://`).
    ///
    /// An explicit non-zero port is required. `https://` proxy URLs are rejected because the game
    /// TCP socket tunnel does not wrap `CONNECT` in TLS. Error messages never echo credentials or
    /// arbitrary parsed schemes.
    pub fn parse(raw: &str) -> Result<Self, ProtocolError> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Err(ProtocolError::Invalid("proxy URL must not be empty".into()));
        }
        // Require `://` before calling `Url::parse`: otherwise `user:pass@host:1080` parses with
        // `scheme() == "user"`, which would leak the username in an "unsupported scheme" error.
        let Some((raw_scheme, after_scheme)) = trimmed.split_once("://") else {
            return Err(ProtocolError::Invalid(
                "proxy URL must start with socks5://, socks5h://, or http://".into(),
            ));
        };
        let scheme = match raw_scheme.to_ascii_lowercase().as_str() {
            "socks5" => ProxyScheme::Socks5,
            "socks5h" => ProxyScheme::Socks5h,
            "http" => ProxyScheme::Http,
            "https" => {
                return Err(ProtocolError::Invalid(
                    "https proxy scheme is not supported for the game TCP socket; use socks5, socks5h, or http".into(),
                ));
            }
            _ => {
                return Err(ProtocolError::Invalid(
                    "unsupported proxy scheme (expected socks5, socks5h, or http)".into(),
                ));
            }
        };
        let explicit_port = extract_explicit_port(after_scheme)?;
        let url =
            Url::parse(trimmed).map_err(|_| ProtocolError::Invalid("invalid proxy URL".into()))?;
        let (host, host_is_ipv6) = match url.host() {
            Some(Host::Domain(d)) if !d.is_empty() => (d.to_owned(), false),
            Some(Host::Ipv4(ip)) => (ip.to_string(), false),
            Some(Host::Ipv6(ip)) => (ip.to_string(), true),
            _ => {
                return Err(ProtocolError::Invalid("proxy URL is missing a host".into()));
            }
        };
        let port = url.port().unwrap_or(explicit_port);
        if port == 0 {
            return Err(ProtocolError::Invalid(
                "proxy port must be 1..=65535".into(),
            ));
        }
        if !(url.path().is_empty() || url.path() == "/")
            || url.query().is_some()
            || url.fragment().is_some()
        {
            return Err(ProtocolError::Invalid(
                "proxy URL must not contain a path, query, or fragment".into(),
            ));
        }
        let auth = if !url.username().is_empty() || url.password().is_some() {
            let user = percent_decode(url.username())?;
            let pass = match url.password() {
                Some(p) => percent_decode(p)?,
                None => String::new(),
            };
            if matches!(scheme, ProxyScheme::Http) && user.contains(':') {
                return Err(ProtocolError::Invalid(
                    "HTTP proxy username must not contain ':'".into(),
                ));
            }
            if matches!(scheme, ProxyScheme::Socks5 | ProxyScheme::Socks5h)
                && (user.is_empty()
                    || user.len() > MAX_SOCKS_FIELD_LEN
                    || pass.len() > MAX_SOCKS_FIELD_LEN)
            {
                return Err(ProtocolError::Invalid(
                    "SOCKS5 proxy username must be 1..=255 bytes and password <= 255 bytes".into(),
                ));
            }
            Some((user, pass))
        } else {
            None
        };
        // Always promote `socks5://` to `socks5h://` for reqwest so target DNS resolution happens
        // on the proxy rather than leaking via the local host resolver.
        let canonical = url.to_string();
        let reqwest_url = if scheme == ProxyScheme::Socks5 {
            canonical
                .strip_prefix("socks5://")
                .map(|rest| format!("socks5h://{rest}"))
                .unwrap_or(canonical)
        } else {
            canonical
        };
        Ok(Self {
            scheme,
            host,
            host_is_ipv6,
            port,
            auth,
            reqwest_url,
        })
    }

    /// Returns a credential-redacted URL string safe for logs.
    #[must_use]
    pub fn redacted_url(&self) -> String {
        let host = if self.host_is_ipv6 {
            format!("[{}]", self.host)
        } else {
            self.host.clone()
        };
        let auth = if self.auth.is_some() {
            "<redacted>@"
        } else {
            ""
        };
        format!("{}://{auth}{host}:{}", self.scheme.as_str(), self.port)
    }

    /// Configures a `reqwest::ClientBuilder` to route exclusively through this proxy, ignoring
    /// ambient `HTTP_PROXY` / `HTTPS_PROXY` / `ALL_PROXY` environment variables.
    pub fn apply_reqwest(
        &self,
        builder: reqwest::ClientBuilder,
    ) -> Result<reqwest::ClientBuilder, ProtocolError> {
        let proxy = reqwest::Proxy::all(self.reqwest_url.as_str()).map_err(|e| {
            ProtocolError::Invalid(format!(
                "invalid proxy for HTTP client ({}): {}",
                self.redacted_url(),
                e.without_url()
            ))
        })?;
        Ok(builder.no_proxy().proxy(proxy))
    }
}

/// Requires an explicit `:port` (1..=65535) in the authority portion of a proxy URL.
/// Checked against the raw URL string because `url::Url::parse` drops `:80` for `http://`.
fn extract_explicit_port(after_scheme: &str) -> Result<u16, ProtocolError> {
    let authority = after_scheme
        .split(['/', '?', '#'])
        .next()
        .unwrap_or(after_scheme);
    let hostport = authority.rsplit_once('@').map_or(authority, |(_, hp)| hp);
    let port_str = if let Some(rest) = hostport.strip_prefix('[') {
        let Some((_, after_bracket)) = rest.split_once(']') else {
            return Err(ProtocolError::Invalid(
                "invalid IPv6 host in proxy URL".into(),
            ));
        };
        after_bracket.strip_prefix(':')
    } else {
        hostport.rsplit_once(':').map(|(_, p)| p)
    };
    let Some(port_str) = port_str.filter(|p| !p.is_empty()) else {
        return Err(ProtocolError::Invalid(
            "proxy URL must include an explicit port".into(),
        ));
    };
    let port = port_str
        .parse::<u16>()
        .map_err(|_| ProtocolError::Invalid("proxy port must be 1..=65535".into()))?;
    if port == 0 {
        return Err(ProtocolError::Invalid(
            "proxy port must be 1..=65535".into(),
        ));
    }
    Ok(port)
}

fn validate_target_host(host: &str) -> io::Result<&str> {
    let trimmed = if let Some(inner) = host.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
        inner
    } else {
        host
    };
    if trimmed.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid target host for TCP connect",
        ));
    }
    if trimmed.parse::<IpAddr>().is_ok() {
        return Ok(trimmed);
    }
    if !trimmed.is_ascii()
        || trimmed.bytes().any(|b| {
            b <= 0x20 || b == 0x7F || matches!(b, b'/' | b'?' | b'#' | b'@' | b':' | b'[' | b']')
        })
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid target host for TCP connect",
        ));
    }
    Ok(trimmed)
}

/// Opens a TCP connection to `host:port`, routing through `proxy` when provided.
///
/// Never falls back to a direct connection if `proxy` is `Some` and fails.
pub async fn connect_tcp(
    host: &str,
    port: u16,
    proxy: Option<&ProxyConfig>,
) -> io::Result<TcpStream> {
    let target_host = validate_target_host(host)?;
    let Some(proxy) = proxy else {
        return TcpStream::connect((target_host, port)).await;
    };
    let mut stream = TcpStream::connect((proxy.host.as_str(), proxy.port))
        .await
        .map_err(|e| {
            io::Error::new(
                e.kind(),
                format!("proxy connect {} failed: {e}", proxy.redacted_url()),
            )
        })?;
    match proxy.scheme {
        ProxyScheme::Socks5 | ProxyScheme::Socks5h => {
            socks5_handshake(&mut stream, target_host, port, proxy.auth.as_ref()).await?;
        }
        ProxyScheme::Http => {
            http_connect_handshake(&mut stream, target_host, port, proxy.auth.as_ref()).await?;
        }
    }
    Ok(stream)
}

async fn socks5_handshake(
    stream: &mut TcpStream,
    host: &str,
    port: u16,
    auth: Option<&(String, String)>,
) -> io::Result<()> {
    // Method negotiation (RFC 1928 §3). When credentials are configured, offer ONLY user/pass
    // (0x02) so the proxy cannot silently pick no-auth (0x00) and assign a different egress IP
    // than reqwest/tokio-socks.
    if auth.is_some() {
        stream.write_all(&[0x05, 0x01, 0x02]).await?;
    } else {
        stream.write_all(&[0x05, 0x01, 0x00]).await?;
    }
    let mut method_reply = [0u8; 2];
    stream.read_exact(&mut method_reply).await?;
    if method_reply[0] != 0x05 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "SOCKS5 proxy returned unexpected version 0x{:02x}",
                method_reply[0]
            ),
        ));
    }
    match method_reply[1] {
        0x00 if auth.is_none() => {}
        0x02 => {
            let Some((user, pass)) = auth else {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "SOCKS5 proxy requires authentication but no credentials were provided",
                ));
            };
            let user_bytes = user.as_bytes();
            let pass_bytes = pass.as_bytes();
            if user_bytes.is_empty()
                || user_bytes.len() > MAX_SOCKS_FIELD_LEN
                || pass_bytes.len() > MAX_SOCKS_FIELD_LEN
            {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "SOCKS5 username must be 1..=255 bytes and password <= 255 bytes",
                ));
            }
            let mut buf = Vec::with_capacity(3 + user_bytes.len() + pass_bytes.len());
            buf.push(0x01);
            buf.push(user_bytes.len() as u8);
            buf.extend_from_slice(user_bytes);
            buf.push(pass_bytes.len() as u8);
            buf.extend_from_slice(pass_bytes);
            stream.write_all(&buf).await?;

            let mut auth_reply = [0u8; 2];
            stream.read_exact(&mut auth_reply).await?;
            if auth_reply[0] != 0x01 {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!(
                        "SOCKS5 auth reply had unexpected version 0x{:02x}",
                        auth_reply[0]
                    ),
                ));
            }
            if auth_reply[1] != 0x00 {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    format!(
                        "SOCKS5 authentication rejected (status 0x{:02x})",
                        auth_reply[1]
                    ),
                ));
            }
        }
        0xFF => {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "SOCKS5 proxy rejected all offered authentication methods",
            ));
        }
        other => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("SOCKS5 proxy selected unexpected auth method 0x{other:02x}"),
            ));
        }
    }

    // CONNECT request (RFC 1928 §4). Hostnames are sent as ATYP 0x03 so DNS stays on the proxy.
    let mut req = Vec::with_capacity(4 + host.len() + 3);
    req.extend_from_slice(&[0x05, 0x01, 0x00]);
    match host.parse::<IpAddr>() {
        Ok(IpAddr::V4(ip)) => {
            req.push(0x01);
            req.extend_from_slice(&ip.octets());
        }
        Ok(IpAddr::V6(ip)) => {
            req.push(0x04);
            req.extend_from_slice(&ip.octets());
        }
        Err(_) => {
            let domain = host.as_bytes();
            if domain.is_empty() || domain.len() > MAX_SOCKS_FIELD_LEN {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "SOCKS5 target hostname length must be 1..=255 bytes",
                ));
            }
            req.push(0x03);
            req.push(domain.len() as u8);
            req.extend_from_slice(domain);
        }
    }
    req.extend_from_slice(&port.to_be_bytes());
    stream.write_all(&req).await?;

    // CONNECT reply (RFC 1928 §6).
    let mut hdr = [0u8; 4];
    stream.read_exact(&mut hdr).await?;
    if hdr[0] != 0x05 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "SOCKS5 CONNECT reply had unexpected version 0x{:02x}",
                hdr[0]
            ),
        ));
    }
    if hdr[1] != 0x00 {
        return Err(io::Error::new(
            io::ErrorKind::ConnectionRefused,
            format!("SOCKS5 CONNECT failed: {}", socks5_reply_reason(hdr[1])),
        ));
    }
    match hdr[3] {
        0x01 => {
            let mut rest = [0u8; 4 + 2];
            stream.read_exact(&mut rest).await?;
        }
        0x04 => {
            let mut rest = [0u8; 16 + 2];
            stream.read_exact(&mut rest).await?;
        }
        0x03 => {
            let mut len = [0u8; 1];
            stream.read_exact(&mut len).await?;
            let mut rest = vec![0u8; usize::from(len[0]) + 2];
            stream.read_exact(&mut rest).await?;
        }
        other => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("SOCKS5 CONNECT reply had unknown address type 0x{other:02x}"),
            ));
        }
    }
    Ok(())
}

fn socks5_reply_reason(code: u8) -> &'static str {
    match code {
        0x01 => "general SOCKS server failure",
        0x02 => "connection not allowed by ruleset",
        0x03 => "network unreachable",
        0x04 => "host unreachable",
        0x05 => "connection refused",
        0x06 => "TTL expired",
        0x07 => "command not supported",
        0x08 => "address type not supported",
        _ => "unknown error",
    }
}

async fn http_connect_handshake(
    stream: &mut TcpStream,
    host: &str,
    port: u16,
    auth: Option<&(String, String)>,
) -> io::Result<()> {
    let target = if host.parse::<Ipv6Addr>().is_ok() {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    };
    let mut req = format!("CONNECT {target} HTTP/1.1\r\nHost: {target}\r\n");
    if let Some((user, pass)) = auth {
        let encoded = base64_encode(format!("{user}:{pass}").as_bytes());
        req.push_str("Proxy-Authorization: Basic ");
        req.push_str(&encoded);
        req.push_str("\r\n");
    }
    req.push_str("\r\n");
    stream.write_all(req.as_bytes()).await?;

    // Read one byte at a time so we never consume tunnel payload bytes past `\r\n\r\n`.
    let mut header = Vec::with_capacity(128);
    let mut b = [0u8; 1];
    loop {
        stream.read_exact(&mut b).await?;
        header.push(b[0]);
        if header.ends_with(b"\r\n\r\n") {
            break;
        }
        if header.len() >= MAX_CONNECT_HEADER_BYTES {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "HTTP CONNECT response header exceeded 16 KiB",
            ));
        }
    }
    // Only inspect the status line bytes (subsequent header lines may legally contain obs-text).
    let line_end = header
        .windows(2)
        .position(|w| w == b"\r\n")
        .unwrap_or(header.len());
    let status_bytes = &header[..line_end];
    let mut parts = status_bytes.split(|&c| c == b' ');
    let version = parts.next().unwrap_or(&[]);
    let code_bytes = parts.next().unwrap_or(&[]);
    let valid_version = version == b"HTTP/1.0" || version == b"HTTP/1.1";
    let valid_code = code_bytes.len() == 3 && code_bytes.iter().all(u8::is_ascii_digit);
    let code = if valid_code {
        std::str::from_utf8(code_bytes)
            .ok()
            .and_then(|s| s.parse::<u16>().ok())
            .unwrap_or(0)
    } else {
        0
    };
    if !valid_version || !(200..300).contains(&code) {
        let sanitized: String = String::from_utf8_lossy(status_bytes)
            .chars()
            .filter(|c| !c.is_control())
            .take(MAX_ERROR_STATUS_LEN)
            .collect();
        return Err(io::Error::new(
            io::ErrorKind::ConnectionRefused,
            format!("HTTP CONNECT rejected: {sanitized}"),
        ));
    }
    Ok(())
}

fn percent_decode(input: &str) -> Result<String, ProtocolError> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            if i + 2 >= bytes.len() {
                return Err(ProtocolError::Invalid(
                    "truncated percent-escape in proxy credentials".into(),
                ));
            }
            let hi = from_hex(bytes[i + 1]).ok_or_else(|| {
                ProtocolError::Invalid("invalid percent-escape in proxy credentials".into())
            })?;
            let lo = from_hex(bytes[i + 2]).ok_or_else(|| {
                ProtocolError::Invalid("invalid percent-escape in proxy credentials".into())
            })?;
            out.push((hi << 4) | lo);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out)
        .map_err(|_| ProtocolError::Invalid("proxy credentials are not valid UTF-8".into()))
}

fn from_hex(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn base64_encode(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = u32::from(chunk[0]);
        let b1 = if chunk.len() > 1 {
            u32::from(chunk[1])
        } else {
            0
        };
        let b2 = if chunk.len() > 2 {
            u32::from(chunk[2])
        } else {
            0
        };
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((triple >> 18) & 0x3F) as usize] as char);
        out.push(TABLE[((triple >> 12) & 0x3F) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((triple >> 6) & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(triple & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::net::TcpListener;

    async fn start_echo() -> (String, u16) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            loop {
                let Ok((mut conn, _)) = listener.accept().await else {
                    break;
                };
                tokio::spawn(async move {
                    let (mut r, mut w) = conn.split();
                    let _ = tokio::io::copy(&mut r, &mut w).await;
                });
            }
        });
        (addr.ip().to_string(), addr.port())
    }

    #[test]
    fn parse_validates_and_redacts() {
        let cfg = ProxyConfig::parse("socks5h://alice:s%3Acr3t%2B1@127.0.0.1:1080").unwrap();
        assert_eq!(
            cfg.auth.as_ref().unwrap(),
            &("alice".into(), "s:cr3t+1".into())
        );
        assert_eq!(cfg.redacted_url(), "socks5h://<redacted>@127.0.0.1:1080");
        assert!(!format!("{cfg:?}").contains("cr3t"));

        // socks5:// promotes to socks5h:// for reqwest so DNS does not leak locally.
        let s5 = ProxyConfig::parse("socks5://127.0.0.1:1080").unwrap();
        assert!(s5.reqwest_url.starts_with("socks5h://"));
        assert!(s5.apply_reqwest(reqwest::Client::builder()).is_ok());

        // Explicit default port :80 is accepted for http://; port 0 and portless URLs are rejected.
        let http80 = ProxyConfig::parse("http://127.0.0.1:80").unwrap();
        assert_eq!(http80.port, 80);
        assert!(ProxyConfig::parse("http://[::1]:8080").is_ok());
        assert!(ProxyConfig::parse("http://127.0.0.1").is_err());
        assert!(ProxyConfig::parse("socks5://127.0.0.1:0").is_err());
        assert!(ProxyConfig::parse("http://127.0.0.1:8080/path").is_err());
        assert!(ProxyConfig::parse("http://127.0.0.1:8080?x=1").is_err());
        assert!(ProxyConfig::parse("http://127.0.0.1:8080#frag").is_err());
        assert!(ProxyConfig::parse("http://a%3Ab:pass@127.0.0.1:8080").is_err());
        assert!(ProxyConfig::parse("").is_err());
        assert!(ProxyConfig::parse("socks5://127.0.0.1").is_err());
        assert!(ProxyConfig::parse("https://127.0.0.1:8443").is_err());
        assert!(ProxyConfig::parse("ftp://127.0.0.1:21").is_err());

        // Missing scheme must never leak the username.
        let err = ProxyConfig::parse("secretuser:secretpass@1.2.3.4:1080")
            .unwrap_err()
            .to_string();
        assert!(!err.contains("secretuser"));
        assert!(!err.contains("secretpass"));
    }

    #[tokio::test]
    async fn socks5_auth_and_domain_tunnels_bidirectionally() {
        let (echo_host, echo_port) = start_echo().await;
        let proxy = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let proxy_addr = proxy.local_addr().unwrap();

        let server = tokio::spawn(async move {
            let (mut conn, _) = proxy.accept().await.unwrap();
            // Must offer ONLY user/pass (0x02) when credentials are configured.
            let mut g = [0u8; 3];
            conn.read_exact(&mut g).await.unwrap();
            assert_eq!(g, [0x05, 0x01, 0x02]);
            conn.write_all(&[0x05, 0x02]).await.unwrap();

            let mut ah = [0u8; 2];
            conn.read_exact(&mut ah).await.unwrap();
            assert_eq!(ah[0], 0x01);
            let mut u = vec![0u8; ah[1] as usize];
            conn.read_exact(&mut u).await.unwrap();
            let mut pl = [0u8; 1];
            conn.read_exact(&mut pl).await.unwrap();
            let mut p = vec![0u8; pl[0] as usize];
            conn.read_exact(&mut p).await.unwrap();
            assert_eq!(
                (u.as_slice(), p.as_slice()),
                (b"alice".as_slice(), b"pass".as_slice())
            );
            conn.write_all(&[0x01, 0x00]).await.unwrap();

            // Expect ATYP 0x03 (domain name) so DNS happens on the proxy.
            let mut req = [0u8; 4];
            conn.read_exact(&mut req).await.unwrap();
            assert_eq!((req[0], req[1], req[3]), (0x05, 0x01, 0x03));
            let mut dl = [0u8; 1];
            conn.read_exact(&mut dl).await.unwrap();
            let mut dom = vec![0u8; dl[0] as usize];
            conn.read_exact(&mut dom).await.unwrap();
            assert_eq!(dom, b"localhost");
            let mut pb = [0u8; 2];
            conn.read_exact(&mut pb).await.unwrap();
            let dst = format!("{echo_host}:{}", u16::from_be_bytes(pb));
            let mut upstream = TcpStream::connect(dst).await.unwrap();
            conn.write_all(&[0x05, 0x00, 0x00, 0x03, 4, b't', b'e', b's', b't', 0, 0])
                .await
                .unwrap();
            let _ = tokio::io::copy_bidirectional(&mut conn, &mut upstream).await;
        });

        let cfg = ProxyConfig::parse(&format!("socks5://alice:pass@{proxy_addr}")).unwrap();
        let mut s = connect_tcp("localhost", echo_port, Some(&cfg))
            .await
            .unwrap();
        s.write_all(b"hello-socks5").await.unwrap();
        let mut out = [0u8; 12];
        s.read_exact(&mut out).await.unwrap();
        assert_eq!(&out, b"hello-socks5");
        drop(s);
        server.await.unwrap();
    }

    #[tokio::test]
    async fn http_connect_auth_obs_text_and_piggybacked_bytes() {
        let (echo_host, echo_port) = start_echo().await;
        let proxy = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let proxy_addr = proxy.local_addr().unwrap();
        let want_auth = format!("Basic {}", base64_encode(b"bob:pw"));

        let server = tokio::spawn(async move {
            let (mut conn, _) = proxy.accept().await.unwrap();
            let mut hdr = Vec::new();
            let mut b = [0u8; 1];
            loop {
                conn.read_exact(&mut b).await.unwrap();
                hdr.push(b[0]);
                if hdr.ends_with(b"\r\n\r\n") {
                    break;
                }
            }
            let text = String::from_utf8(hdr).unwrap();
            assert!(text.contains(&format!("Proxy-Authorization: {want_auth}\r\n")));
            let target = text
                .lines()
                .next()
                .unwrap()
                .split_whitespace()
                .nth(1)
                .unwrap()
                .to_owned();
            let mut upstream = TcpStream::connect(target).await.unwrap();
            // Include non-UTF-8 obs-text in a response header AND piggyback tunnel bytes.
            conn.write_all(b"HTTP/1.1 200 Connection Established\r\nX-Note: \x80\xff\r\n\r\nEARLY")
                .await
                .unwrap();
            let _ = tokio::io::copy_bidirectional(&mut conn, &mut upstream).await;
        });

        let cfg = ProxyConfig::parse(&format!("http://bob:pw@{proxy_addr}")).unwrap();
        let mut s = connect_tcp(&echo_host, echo_port, Some(&cfg))
            .await
            .unwrap();
        let mut early = [0u8; 5];
        s.read_exact(&mut early).await.unwrap();
        assert_eq!(&early, b"EARLY");
        s.write_all(b"hello-connect").await.unwrap();
        let mut out = [0u8; 13];
        s.read_exact(&mut out).await.unwrap();
        assert_eq!(&out, b"hello-connect");
        drop(s);
        server.await.unwrap();
    }

    #[tokio::test]
    async fn http_connect_rejects_crlf_host_and_bad_status() {
        let cfg = ProxyConfig::parse("http://127.0.0.1:8080").unwrap();
        let err = connect_tcp("game.aq.com\r\nX-Evil: 1", 5588, Some(&cfg))
            .await
            .expect_err("CRLF in host must be rejected");
        assert_eq!(err.kind(), io::ErrorKind::InvalidInput);
        for bad in ["evil.com:443", "evil.com/path", "user@evil.com", "[[::1]]"] {
            let err = connect_tcp(bad, 5588, Some(&cfg))
                .await
                .expect_err("authority delimiter in host must be rejected");
            assert_eq!(err.kind(), io::ErrorKind::InvalidInput, "host={bad}");
        }

        let proxy = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let proxy_addr = proxy.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut conn, _) = proxy.accept().await.unwrap();
            let mut buf = [0u8; 256];
            let _ = conn.read(&mut buf).await;
            conn.write_all(b"HTTP/1.1 407 Proxy Auth Required\r\n\r\n")
                .await
                .unwrap();
        });
        let cfg = ProxyConfig::parse(&format!("http://{proxy_addr}")).unwrap();
        let err = connect_tcp("127.0.0.1", 5588, Some(&cfg))
            .await
            .expect_err("407 must fail");
        assert!(err.to_string().contains("407"));
        server.await.unwrap();
    }

    #[tokio::test]
    async fn unreachable_proxy_fails_closed() {
        let (echo_host, echo_port) = start_echo().await;
        let dead = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let dead_addr = dead.local_addr().unwrap();
        drop(dead);

        let cfg = ProxyConfig::parse(&format!("socks5://{dead_addr}")).unwrap();
        let err = connect_tcp(&echo_host, echo_port, Some(&cfg))
            .await
            .expect_err("must not fall back to direct connect");
        assert!(err.to_string().contains("proxy connect"));
    }

    #[test]
    fn base64_matches_rfc4648() {
        assert_eq!(base64_encode(b""), "");
        assert_eq!(base64_encode(b"f"), "Zg==");
        assert_eq!(base64_encode(b"fo"), "Zm8=");
        assert_eq!(base64_encode(b"foo"), "Zm9v");
        assert_eq!(base64_encode(b"user:pass"), "dXNlcjpwYXNz");
    }
}
