use super::{NativePlugin, Release, STANDARD};
use base64::Engine;
use reqwest::{redirect::Policy, Client, Url};
use std::time::Duration;

const OFFICIAL_INDEX: &str =
    "https://raw.githubusercontent.com/Achbite/achbit-plugins/main/v2/plugins.json";

pub(super) struct Trust {
    pub(super) market: [u8; 32],
    pub(super) publisher: [u8; 32],
    pub(super) url: Url,
}

fn key(text: &str) -> Result<[u8; 32], String> {
    STANDARD
        .decode(text.trim())
        .map_err(|e| e.to_string())?
        .try_into()
        .map_err(|_| "Expected a 32-byte Ed25519 public key".into())
}

fn public(url: &Url) -> bool {
    url.username().is_empty()
        && url.password().is_none()
        && url.fragment().is_none()
        && url.query().is_none()
}

impl Trust {
    pub(super) fn load() -> Result<Self, String> {
        // Production never reads trust material or URL choices from a request,
        // the network, a workspace or the runtime environment.
        if let (Some(market), Some(publisher)) = (
            option_env!("ACHBIT_MARKET_PUBLIC_KEY"),
            option_env!("ACHBIT_NATIVE_PUBLIC_KEY").or(option_env!("ACHBIT_PDF_PUBLIC_KEY")),
        ) {
            let market = key(market)?;
            let publisher = key(publisher)?;
            if market == publisher {
                return Err("Marketplace and publisher must have separate keys".into());
            }
            return Ok(Self {
                market,
                publisher,
                url: Url::parse(OFFICIAL_INDEX).map_err(|e| e.to_string())?,
            });
        }
        #[cfg(debug_assertions)]
        if let Ok(index) = std::env::var("ACHBIT_PILOT_MARKET_URL") {
            if !std::env::var_os("ACHBIT_USER_ROOT")
                .is_some_and(|p| std::path::Path::new(&p).is_absolute())
            {
                return Err(
                    "The local plugin pilot needs an isolated absolute ACHBIT_USER_ROOT".into(),
                );
            }
            let url = Url::parse(&index).map_err(|e| e.to_string())?;
            if !public(&url)
                || url.host_str() != Some("127.0.0.1")
                || url.scheme() != "http"
                || url.path() != "/v2/plugins.json"
            {
                return Err("The local plugin pilot only accepts its loopback index".into());
            }
            let market = key(&std::env::var("ACHBIT_PILOT_PUBLIC_KEY")
                .map_err(|_| "Missing pilot market key")?)?;
            let publisher = match std::env::var("ACHBIT_PILOT_NATIVE_KEY")
                .or_else(|_| std::env::var("ACHBIT_PILOT_PDF_KEY"))
            {
                Ok(publisher) => key(&publisher)?,
                Err(_) => market,
            };
            return Ok(Self {
                url,
                market,
                publisher,
            });
        }
        Err("Signed native plugin installation is not configured for this Host".into())
    }

    pub(super) fn download_url(&self, plugin: NativePlugin, r: &Release) -> Result<Url, String> {
        let url = Url::parse(
            r.download_url
                .as_deref()
                .ok_or("Missing marketplace download URL")?,
        )
        .map_err(|e| e.to_string())?;
        let name = format!("{}-{}-{}.zip", plugin.id(), r.version, r.target);
        if public(&url) {
            if self.url.scheme() == "http"
                && self.url.origin() == url.origin()
                && url.path() == format!("/{name}")
            {
                return Ok(url);
            }
            if self.url.scheme() == "https"
                && url.scheme() == "https"
                && url.host_str() == Some("github.com")
                && url.port().is_none()
            {
                let parts: Vec<_> = url.path_segments().into_iter().flatten().collect();
                if let ["Achbite", "Achbit" | "achbit-plugins", "releases", "download", tag, asset] =
                    parts.as_slice()
                {
                    if !matches!(*tag, "" | "main" | "master" | "HEAD" | "latest")
                        && *asset == name
                        && tag
                            .bytes()
                            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'-' | b'_'))
                    {
                        return Ok(url);
                    }
                }
            }
        }
        Err("Unexpected native plugin download origin or asset name".into())
    }

    fn get(
        &self,
        url: Url,
        timeout: u64,
        limit: u64,
        mut output: impl std::io::Write,
        cancelled: &mut tokio::sync::watch::Receiver<()>,
    ) -> Result<(), String> {
        let local = self.url.scheme() == "http";
        let mut builder = Client::builder()
            .user_agent(concat!("Achbit/", env!("CARGO_PKG_VERSION")))
            .connect_timeout(Duration::from_secs(5))
            .timeout(Duration::from_secs(timeout))
            .referer(false)
            .redirect(Policy::custom(move |attempt| {
                let to = attempt.url();
                if !local
                    && attempt.previous().len() <= 2
                    && to.scheme() == "https"
                    && to.port().is_none()
                    && to.username().is_empty()
                    && to.password().is_none()
                    && matches!(
                        to.host_str(),
                        Some(
                            "release-assets.githubusercontent.com"
                                | "objects.githubusercontent.com"
                        )
                    )
                {
                    attempt.follow()
                } else {
                    attempt.stop()
                }
            }));
        if local {
            builder = builder.no_proxy();
        }
        let interrupt = cancelled.clone();
        let transfer = async {
            let client = builder.build().map_err(transport_error)?;
            let mut response = client.get(url).send().await.map_err(transport_error)?;
            if response.status() != reqwest::StatusCode::OK {
                return Err(format!("Plugin marketplace HTTP {}", response.status()));
            }
            let mut remaining = limit;
            while let Some(chunk) = response.chunk().await.map_err(transport_error)? {
                remaining = remaining
                    .checked_sub(chunk.len() as u64)
                    .ok_or("Oversized marketplace download")?;
                output.write_all(&chunk).map_err(|e| e.to_string())?;
                if interrupt.has_changed().unwrap_or(true) {
                    return Err("Operation cancelled".into());
                }
            }
            Ok(())
        };
        // This runs on the Host blocking worker. Dropping the network future
        // also interrupts waits for headers, not just the next write.
        let request = async {
            tokio::select! {
                biased;
                _=cancelled.changed()=>Err("Operation cancelled".into()),
                result=transfer=>result,
            }
        };
        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            runtime.block_on(request)
        } else {
            // Kernel executors also run on dedicated, synchronous tool workers.
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .map_err(|e| e.to_string())?
                .block_on(request)
        }
    }

    pub(super) fn index(
        &self,
        cancelled: &mut tokio::sync::watch::Receiver<()>,
    ) -> Result<Vec<u8>, String> {
        let mut bytes = Vec::new();
        self.get(
            self.url.clone(),
            10,
            super::MAX_INDEX,
            &mut bytes,
            cancelled,
        )?;
        Ok(bytes)
    }

    pub(super) fn download(
        &self,
        plugin: NativePlugin,
        release: &Release,
        cancelled: &mut tokio::sync::watch::Receiver<()>,
    ) -> Result<std::fs::File, String> {
        use std::io::Seek;
        let mut file = tempfile::tempfile().map_err(|e| e.to_string())?;
        self.get(
            self.download_url(plugin, release)?,
            120,
            release.size,
            &mut file,
            cancelled,
        )?;
        file.rewind().map_err(|e| e.to_string())?;
        Ok(file)
    }
}

fn transport_error(e: reqwest::Error) -> String {
    format!("Plugin marketplace request: {}", e.without_url())
}
