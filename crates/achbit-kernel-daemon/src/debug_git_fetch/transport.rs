//! A protocol-v0 smart HTTP reader for the registered anonymous loopback fixture.
//! No Git remote helpers, URL configuration, DNS, proxy discovery, redirect or retry.
use super::*;
use base64::Engine;
use reqwest::header::{ACCEPT, CONTENT_ENCODING, CONTENT_TYPE};
use reqwest::{Client, Response};
use std::io::Write;
use std::net::{Ipv4Addr, SocketAddr};
const REJECT: &str = "git_fetch_transport_rejected";
const HTTP: &str = "git_fetch_https_failed";
const ADV: &str = "application/x-git-upload-pack-advertisement";
const RESULT: &str = "application/x-git-upload-pack-result";

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Endpoint {
    pub port: u16,
    pub cert: String,
}
impl Endpoint {
    pub fn registered() -> Res<Self> {
        let port = std::env::var("ACHBIT_DEBUG_GIT_FIXTURE_PORT")
            .ok()
            .and_then(|s| s.parse::<u16>().ok())
            .filter(|n| *n >= 1024)
            .ok_or("git_fetch_fixture_not_registered")?;
        let cert = std::env::var("ACHBIT_DEBUG_GIT_FIXTURE_CERT")
            .map_err(|_| "git_fetch_fixture_not_registered")?;
        if cert.is_empty() || cert.len() > 8192 {
            return Err("git_fetch_fixture_not_registered");
        }
        Ok(Self { port, cert })
    }
    pub fn url(&self) -> String {
        format!("https://127.0.0.1:{}/fixture.git", self.port)
    }
}
async fn body(mut response: Response, target: SocketAddr, kind: &str, max: usize) -> Res<Vec<u8>> {
    if response.status() != 200
        || response.remote_addr() != Some(target)
        || response
            .headers()
            .get(CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            != Some(kind)
        || response.headers().contains_key(CONTENT_ENCODING)
    {
        return Err(REJECT);
    }
    if response.content_length().is_some_and(|n| n > max as u64) {
        return Err("git_fetch_transfer_limit");
    }
    let mut b = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| HTTP)? {
        if chunk.len() > max - b.len() {
            return Err("git_fetch_transfer_limit");
        }
        b.extend_from_slice(&chunk);
    }
    Ok(b)
}
fn packet<'a>(input: &mut &'a [u8]) -> Res<Option<&'a [u8]>> {
    let h = input.get(..4).ok_or(REJECT)?;
    if !h.iter().all(|b| b.is_ascii_hexdigit()) {
        return Err(REJECT);
    }
    let n = usize::from_str_radix(std::str::from_utf8(h).map_err(|_| REJECT)?, 16)
        .map_err(|_| REJECT)?;
    if n == 0 {
        *input = &input[4..];
        return Ok(None);
    }
    if !(5..=65520).contains(&n) || n > input.len() {
        return Err(REJECT);
    }
    let data = &input[4..n];
    *input = &input[n..];
    Ok(Some(data))
}
fn advertised(mut b: &[u8], branch: &str) -> Res<String> {
    if packet(&mut b)? != Some(&b"# service=git-upload-pack\n"[..]) || packet(&mut b)?.is_some() {
        return Err(REJECT);
    }
    let name = format!("refs/heads/{branch}");
    let mut target = None;
    let mut first = true;
    while let Some(line) = packet(&mut b)? {
        let line = line.strip_suffix(b"\n").unwrap_or(line);
        let mut parts = line.splitn(2, |n| *n == 0);
        let pair = parts.next().ok_or(REJECT)?;
        if let Some(caps) = parts.next() {
            if !first {
                return Err(REJECT);
            }
            let caps = std::str::from_utf8(caps).map_err(|_| REJECT)?;
            if caps.split_ascii_whitespace().any(|c| {
                c.starts_with("object-format=") && c != "object-format=sha1"
                    || c.starts_with(&format!("symref:{name}:"))
            }) {
                return Err(REJECT);
            }
        }
        first = false;
        let mut pieces = pair.splitn(2, |c| *c == b' ');
        let raw = pieces.next().ok_or(REJECT)?;
        if pieces.next().ok_or(REJECT)? == name.as_bytes() {
            let s = std::str::from_utf8(raw).map_err(|_| REJECT)?;
            if !oid(s) || target.replace(s.to_owned()).is_some() {
                return Err(REJECT);
            }
        }
    }
    if !b.is_empty() {
        return Err(REJECT);
    }
    target.ok_or("git_fetch_source_branch_missing")
}
pub(super) async fn download(e: Endpoint, branch: &str, mut out: impl Write) -> Res<()> {
    if !simple(branch) || e.port < 1024 || e.cert.len() > 8192 {
        return Err(REJECT);
    }
    let der = base64::engine::general_purpose::STANDARD
        .decode(e.cert.as_bytes())
        .map_err(|_| HTTP)?;
    let client = Client::builder()
        .use_rustls_tls()
        .tls_built_in_root_certs(false)
        .add_root_certificate(reqwest::Certificate::from_der(&der).map_err(|_| HTTP)?)
        .http1_only()
        .https_only(true)
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
        .no_gzip()
        .no_brotli()
        .no_deflate()
        .no_zstd()
        .connect_timeout(Duration::from_secs(3))
        .timeout(Duration::from_secs(15))
        .build()
        .map_err(|_| HTTP)?;
    let peer = SocketAddr::from((Ipv4Addr::LOCALHOST, e.port));
    let url = e.url();
    let adv = client
        .get(format!("{url}/info/refs?service=git-upload-pack"))
        .header(ACCEPT, ADV)
        .send()
        .await
        .map_err(|_| HTTP)?;
    let tip = advertised(&body(adv, peer, ADV, 256 * 1024).await?, branch)?;
    // No haves, thin packs, sidebands, packfile-uris or alternate object sources.
    let want = format!("want {tip}\n");
    let request = format!("{:04x}{want}00000009done\n", want.len() + 4);
    let reply = client
        .post(format!("{url}/git-upload-pack"))
        .header(ACCEPT, RESULT)
        .header(CONTENT_TYPE, "application/x-git-upload-pack-request")
        .body(request)
        .send()
        .await
        .map_err(|_| HTTP)?;
    let bytes = body(reply, peer, RESULT, MAX_PACK + 8).await?;
    let pack = bytes.strip_prefix(b"0008NAK\n").ok_or(REJECT)?;
    out.write_all(tip.as_bytes())
        .and_then(|_| out.write_all(pack))
        .map_err(|_| HTTP)
}

#[cfg(unix)]
pub(super) fn transfer(e: Endpoint, branch: &str) -> Res<()> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|_| HTTP)?
        .block_on(download(e, branch, std::io::stdout().lock()))
}
#[cfg(test)]
mod tests {
    use super::*;
    fn pkt(x: &str) -> String {
        format!("{:04x}{x}", x.len() + 4)
    }
    #[test]
    fn selects_exactly_one_branch_from_the_read_service() {
        let id = "1".repeat(40);
        let line = pkt(&format!("{id} refs/heads/main\0multi_ack\n"));
        let prefix = "001e# service=git-upload-pack\n0000";
        assert_eq!(
            advertised(format!("{prefix}{line}0000").as_bytes(), "main"),
            Ok(id)
        );
        for bad in [
            format!("{prefix}{line}{line}0000"),
            format!("{prefix}{line}0000trailing"),
            "0000".into(),
        ] {
            assert!(advertised(bad.as_bytes(), "main").is_err())
        }
    }
}
