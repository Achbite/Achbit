//! An approved member read names one public HTTP resource. Pin the checked DNS
//! answers into the same connection that performs the read. Never follow a redirect.
use reqwest::{header, redirect, Client, Method, Url};
use serde_json::{json, Value};
use std::net::{IpAddr, SocketAddr, UdpSocket};
use std::time::Duration;

const SOURCE_LIMIT: usize = 128 * 1024;
const TEXT_LIMIT: usize = 32 * 1024;

// Exclude IANA special-purpose, multicast, translated and reserved space. Positive
// IPv6 allocation bounds omit link-local, ULA and IPv4 embeddings by construction.
fn public_ip(addr: IpAddr) -> bool {
    match addr {
        IpAddr::V4(ip) => {
            let [a, b, c, _] = ip.octets();
            !matches!(a, 0 | 10 | 127 | 224..=255)
                && ip.octets() != [168, 63, 129, 16] // Azure platform virtual address
                && !matches!(
                    (a, b),
                    (100, 64..=127) | (169, 254) | (172, 16..=31) | (192, 168) | (198, 18..=19)
                )
                && !matches!(
                    (a, b, c),
                    (192, 0, 0 | 2)
                        | (192, 31, 196)
                        | (192, 52, 193)
                        | (192, 88, 99)
                        | (192, 175, 48)
                        | (198, 51, 100)
                        | (203, 0, 113)
                )
        }
        IpAddr::V6(ip) => {
            let [a, b, c, ..] = ip.segments();
            (0x2000..=0x3fff).contains(&a)
                && !matches!(
                    (a, b),
                    (0x2001, 0..=0x1ff | 0xdb8) | (0x2002, _) | (0x3fff, 0..=0xfff)
                )
                && (a, b, c) != (0x2620, 0x4f, 0x8000)
        }
    }
}

fn check_destinations(addresses: &[SocketAddr]) -> Result<(), String> {
    if addresses.is_empty() || addresses.iter().any(|a| !public_ip(a.ip())) {
        return Err("public_read_nonpublic_address".into());
    }
    for addr in addresses {
        // A machine can have a globally routed interface. A local bind only checks
        // address ownership; no datagram is sent. Unknown errors fail closed.
        match UdpSocket::bind(SocketAddr::new(addr.ip(), 0)) {
            Err(error) if error.kind() == std::io::ErrorKind::AddrNotAvailable => {}
            Ok(_) => return Err("public_read_local_address".into()),
            Err(_) => return Err("public_read_local_address_check_failed".into()),
        }
    }
    Ok(())
}

fn inspect_url(raw: &str, method: &str) -> Result<Url, String> {
    if !matches!(method, "GET" | "HEAD") || raw.len() > 4096 || raw.contains(char::is_control) {
        return Err("public_read_invalid_request".into());
    }
    let url = Url::parse(raw).map_err(|_| "public_read_invalid_url")?;
    super::validate_http_url(url.as_str()).map_err(|_| "public_read_requires_public_http_url")?;
    let host = url
        .host_str()
        .ok_or("public_read_missing_host")?
        .trim_matches(['[', ']']);
    if url.fragment().is_some() || url.port() == Some(0) {
        return Err("public_read_invalid_url".into());
    }
    if let Ok(ip) = host.parse::<IpAddr>() {
        if !public_ip(ip) {
            return Err("public_read_nonpublic_address".into());
        }
    } else {
        let name = host.trim_end_matches('.');
        if !name.contains('.')
            || [".localhost", ".local", ".internal", ".home.arpa", ".onion"]
                .iter()
                .any(|suffix| name.ends_with(suffix))
        {
            return Err("public_read_requires_public_host".into());
        }
    }
    // A signed URL or API credential is not an anonymous public resource.
    if url.query_pairs().any(|(key, _)| {
        let k = key.to_ascii_lowercase();
        matches!(
            k.as_str(),
            "access_token"
                | "token"
                | "api_key"
                | "apikey"
                | "authorization"
                | "password"
                | "signature"
                | "sig"
                | "awsaccesskeyid"
                | "googleaccessid"
        ) || k.starts_with("x-amz-")
            || k.starts_with("x-goog-")
    }) {
        return Err("public_read_credentials_forbidden".into());
    }
    Ok(url)
}

/// Store and present this exact canonical URL and method before asking for a decision.
pub fn normalize(url: &str, method: &str) -> Result<(String, String), String> {
    Ok((inspect_url(url, method)?.to_string(), method.to_owned()))
}

/// Call only after claiming the single-use permit. Dropping the future cancels DNS/transfer.
pub async fn fetch(
    url: &str,
    method: &str,
    before_send: impl std::future::Future<Output = Result<(), String>>,
) -> Result<Value, String> {
    let url = inspect_url(url, method)?;
    let method = if method == "HEAD" {
        Method::HEAD
    } else {
        Method::GET
    };
    tokio::time::timeout(Duration::from_secs(15), read(url, method, before_send))
        .await
        .map_err(|_| "public_read_timeout".to_owned())?
}

async fn read(
    url: Url,
    method: Method,
    before_send: impl std::future::Future<Output = Result<(), String>>,
) -> Result<Value, String> {
    let host = url
        .host_str()
        .ok_or("public_read_missing_host")?
        .trim_matches(['[', ']']);
    let port = url
        .port_or_known_default()
        .ok_or("public_read_missing_port")?;
    let addresses: Vec<SocketAddr> = if let Ok(ip) = host.parse::<IpAddr>() {
        vec![SocketAddr::new(ip, port)]
    } else {
        // A fully qualified DNS lookup avoids resolver search-domain expansion.
        let absolute = format!("{}.", host.trim_end_matches('.'));
        tokio::net::lookup_host((absolute, port))
            .await
            .map_err(|_| "public_read_dns_failed")?
            .collect()
    };
    check_destinations(&addresses)?;
    before_send.await?;
    transfer(&url, &method, host, &addresses).await
}

async fn transfer(
    url: &Url,
    method: &Method,
    host: &str,
    addresses: &[SocketAddr],
) -> Result<Value, String> {
    let client = Client::builder()
        .no_proxy()
        .redirect(redirect::Policy::none())
        .retry(reqwest::retry::never())
        .resolve_to_addrs(host, addresses)
        .no_gzip()
        .no_brotli()
        .no_deflate()
        .no_zstd()
        .connect_timeout(Duration::from_secs(5))
        .build()
        .map_err(|_| "public_read_client_failed")?;
    let mut response = client
        .request(method.clone(), url.clone())
        .header(header::ACCEPT_ENCODING, "identity")
        .header(
            header::ACCEPT,
            "text/*, application/json, application/xml, application/xhtml+xml",
        )
        .send()
        .await
        .map_err(|error| format!("public_read_transport_failed: {}", error.without_url()))?;
    if !response
        .remote_addr()
        .is_some_and(|peer| addresses.contains(&peer))
    {
        return Err("public_read_peer_mismatch".into());
    }
    let status = response.status();
    let content_type = response
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|h| h.to_str().ok())
        .filter(|value| value.len() <= 256)
        .map(str::to_owned);
    let mut receipt = json!({"url":url.as_str(),"method":method.as_str(),"statusCode":status.as_u16(),"readSucceeded":status.is_success(),
        "contentType":content_type,"retrievedAtMs":super::unix_millis(),"untrustedEvidence":true});
    if status.is_redirection() {
        receipt["redirectFollowed"] = json!(false);
        if let Some(next) = response
            .headers()
            .get(header::LOCATION)
            .and_then(|value| value.to_str().ok())
            .filter(|value| value.len() <= 4096)
            .and_then(|value| url.join(value).ok())
            .and_then(|next| inspect_url(next.as_str(), method.as_str()).ok())
        {
            receipt["location"] = json!(next.as_str());
        }
        return Ok(receipt);
    }
    if method == Method::HEAD {
        return Ok(receipt);
    }
    if response
        .headers()
        .get(header::CONTENT_ENCODING)
        .is_some_and(|v| !v.as_bytes().eq_ignore_ascii_case(b"identity"))
    {
        return Err(format!(
            "public_read_unsupported_encoding: HTTP {}",
            status.as_u16()
        ));
    }
    let mut bytes = Vec::new();
    let mut truncated = false;
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| "public_read_body_failed")?
    {
        let remaining = SOURCE_LIMIT - bytes.len();
        bytes.extend_from_slice(&chunk[..chunk.len().min(remaining)]);
        if chunk.len() > remaining {
            truncated = true;
            break;
        }
    }
    let page = super::page::extract(&bytes, content_type.as_deref(), TEXT_LIMIT, truncated)
        .map_err(|error| format!("public_read_body_failed: HTTP {}: {error}", status.as_u16()))?;
    receipt["content"] = json!(page.content);
    receipt["contentFormat"] = json!(page.format);
    receipt["truncated"] = json!(truncated || page.truncated);
    Ok(receipt)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    #[test]
    fn exact_anonymous_web_address_and_method() {
        assert_eq!(
            normalize("https://example.com:443/read?a=1", "GET").unwrap(),
            (
                "https://example.com/read?a=1".to_string(),
                "GET".to_string()
            )
        );
        for url in [
            "http://168.63.129.16/",
            "file:///etc/hosts",
            "https://user@example.com/",
            "https://foo:pass@example.com/",
            "http://[::ffff:127.0.0.1]/",
            "http://2130706433/",
            "http://169.254.169.254/",
            "http://[64:ff9b::c0a8:1]/",
            "http://[2002:7f00:1::]/",
            "http://[2001:db8::1]/",
            "http://[3fff::1]/",
            "http://127.0.0.1.nip.local/",
            "http://x.LOCALHOST./",
            "http://printer/",
            "https://example.com/api?access_token=secret",
            "https://example.com/page#fragment",
        ] {
            assert!(normalize(url, "GET").is_err(), "{url}");
        }
        assert!(normalize("https://example.com/", "POST").is_err());
        assert!(normalize("https://example.com/", "HEAD").is_ok());
        assert!(public_ip("2606:4700:4700::1111".parse().unwrap()));
        assert!(check_destinations(&[
            "1.1.1.1:443".parse().unwrap(),
            "192.168.0.1:443".parse().unwrap()
        ])
        .is_err());
    }

    // Use an isolated local origin only to inspect the bytes sent by the exact same
    // pinned connector. Its address is separately rejected by the production entrypoint.
    async fn fixture(method: Method, response: String) -> (Value, String) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let url = Url::parse(&format!(
            "http://evidence.invalid:{}/page?id=12",
            addr.port()
        ))
        .unwrap();
        assert!(fetch(&format!("http://{addr}/"), "GET", async { Ok(()) })
            .await
            .is_err());
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut data = vec![0; 4096];
            let size = socket.read(&mut data).await.unwrap();
            let request = String::from_utf8(data[..size].to_vec()).unwrap();
            socket.write_all(response.as_bytes()).await.unwrap();
            request
        });
        let value = transfer(&url, &method, "evidence.invalid", &[addr])
            .await
            .unwrap();
        (value, server.await.unwrap())
    }

    #[tokio::test]
    async fn pinned_peer_receives_exact_anonymous_get_and_serves_untrusted_text() {
        let (page, request) = fixture(
            Method::GET,
            "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nConnection: close\r\n\r\n<h1>Hello</h1>"
                .into(),
        )
        .await;
        assert!(request.starts_with("GET /page?id=12 HTTP/1.1\r\n"));
        assert!(request
            .to_ascii_lowercase()
            .contains("host: evidence.invalid:"));
        for name in ["authorization:", "proxy-authorization:", "cookie:"] {
            assert!(!request.to_ascii_lowercase().contains(name));
        }
        assert_eq!(page["readSucceeded"], true);
        assert_eq!(page["untrustedEvidence"], true);
        assert_eq!(page["content"], "# Hello");
        assert_eq!(page["contentFormat"], "markdown");
    }

    #[tokio::test]
    async fn redirects_need_a_separate_decision_and_private_targets_are_not_offered() {
        for (location, offered) in [
            ("http://127.0.0.1/private", None),
            ("https://example.org/next", Some("https://example.org/next")),
        ] {
            let (page, _) = fixture(
                Method::GET,
                format!("HTTP/1.1 302 Found\r\nLocation: {location}\r\nConnection: close\r\n\r\n"),
            )
            .await;
            assert_eq!(page["statusCode"], 302);
            assert_eq!(page["readSucceeded"], false);
            assert_eq!(page["redirectFollowed"], false);
            assert_eq!(page["location"].as_str(), offered);
            assert!(page.get("content").is_none());
        }
    }

    #[tokio::test]
    async fn head_preserves_unsuccessful_http_status_and_get_limits_the_returned_content() {
        let (page, request) = fixture(
            Method::HEAD,
            "HTTP/1.1 403 Forbidden\r\nContent-Length: 4000\r\nConnection: close\r\n\r\n".into(),
        )
        .await;
        assert!(request.starts_with("HEAD "));
        assert_eq!(page["statusCode"], 403);
        assert_eq!(page["readSucceeded"], false);
        assert!(page.get("content").is_none());
        let (page, _) = fixture(
            Method::GET,
            format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nConnection: close\r\n\r\n{}",
                "a".repeat(SOURCE_LIMIT + 1)
            ),
        )
        .await;
        assert_eq!(page["truncated"], true);
        assert!(page["content"].as_str().unwrap().len() <= TEXT_LIMIT);
    }
}
