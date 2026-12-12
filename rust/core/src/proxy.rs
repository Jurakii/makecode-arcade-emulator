//! A local HTTPS proxy for the game web view: offline cache, local projects and script injection.
//!
//! 1.2 did this with Electron's request hooks. The system web view (WebView2) has nothing like
//! them for cross-origin frames, so 1.3 starts the web view with `--proxy-server` pointing here.
//! Requests to MakeCode hosts are decrypted with a certificate made at startup, and the web view
//! is told to accept that one key (`--ignore-certificate-errors-spki-list`). Every other host is
//! passed through as an opaque tunnel, so its TLS is untouched.
//!
//! For MakeCode hosts the proxy:
//! - serves and fills the disk cache (immutable CDN files cache-first, the rest network-first);
//! - keeps serving the saved copy when MakeCode answers 404 or an error, so a game that was
//!   deleted upstream still plays;
//! - answers `/api/local-…` from the copies of games added from files;
//! - adds a script to the run page and the simulator page (see `inject/`), which hides the
//!   console skin, forwards keys to the app, and takes button presses from it;
//! - receives `/__arcade-player/event` beacons from those scripts (e.g. "simulator ready").

use crate::cache::{Cached, RequestCache};
use crate::store::Store;
use base64::Engine;
use bytes::Bytes;
use http_body_util::{BodyExt, Full};
use hudsucker::certificate_authority::RcgenAuthority;
use hudsucker::hyper::{header, Method, Request, Response, StatusCode};
use hudsucker::rcgen::{self, CertificateParams, DistinguishedName, DnType, Issuer, KeyPair, KeyUsagePurpose, PublicKeyData};
use hudsucker::rustls::crypto::aws_lc_rs;
use hudsucker::{Body, HttpContext, HttpHandler, Proxy, RequestOrResponse};
use regex::Regex;
use sha2::{Digest, Sha256};
use std::net::SocketAddr;
use std::sync::{Arc, LazyLock};
use std::time::Duration;
use tokio::sync::broadcast;

const NETWORK_TIMEOUT: Duration = Duration::from_secs(8);
const SIM_JS: &str = include_str!("inject/sim.js");
const RUN_JS: &str = include_str!("inject/run.js");
pub const INJECT_PREFIX: &str = "/__arcade-player/";

static CACHED_HOST: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)(^|\.)(makecode\.com|userpxt\.io|pxt\.io)$").unwrap());
static IMMUTABLE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^https://cdn\.makecode\.com/(blob|commit)/").unwrap());
static LOCAL_API: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^https://([a-z0-9-]+\.)?makecode\.com/api/(local-[0-9a-f]{10})(-[0-9a-f]{10})?(?:/([a-z]+))?(?:[?#].*)?$").unwrap()
});

/// Headers not forwarded upstream. accept-encoding is dropped so bodies arrive uncompressed:
/// the cache stores plain bodies, as 1.2 did.
const SKIP_REQUEST_HEADERS: [&str; 10] =
    ["host", "accept-encoding", "connection", "proxy-connection", "proxy-authorization", "keep-alive", "te", "upgrade", "transfer-encoding", "content-length"];
const SKIP_RESPONSE_HEADERS: [&str; 5] = ["content-encoding", "content-length", "transfer-encoding", "connection", "keep-alive"];

pub fn is_cached_host(host: &str) -> bool {
    CACHED_HOST.is_match(host)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProxyEvent {
    /// The simulator for this run id is running (sent by the injected script).
    SimReady { run_id: String },
}

#[derive(Clone, Debug)]
pub struct ProxyConfig {
    pub store: Store,
    pub cache: RequestCache,
    /// Never touch the network (the `--offline` switch).
    pub offline: bool,
    /// Testing only: send MakeCode requests to this origin (e.g. `http://127.0.0.1:9000`)
    /// instead, with the real host in `x-arcade-host`. From `ARCADE_PROXY_UPSTREAM`.
    pub upstream: Option<String>,
}

/// A running proxy.
pub struct ProxyHandle {
    pub port: u16,
    /// base64 SHA-256 of the proxy key's SubjectPublicKeyInfo, for
    /// `--ignore-certificate-errors-spki-list`.
    pub spki_sha256: String,
    pub events: broadcast::Sender<ProxyEvent>,
}

impl ProxyHandle {
    pub fn url(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }

    /// Chromium (WebView2) switches that route the web view through this proxy.
    pub fn browser_args(&self) -> String {
        format!(
            "--proxy-server={} --ignore-certificate-errors-spki-list={}",
            self.url(),
            self.spki_sha256
        )
    }
}

struct Inner {
    cfg: ProxyConfig,
    client: reqwest::Client,
    events: broadcast::Sender<ProxyEvent>,
}

#[derive(Clone)]
struct Handler(Arc<Inner>);

/// A fresh key for every run: nothing secret is stored on disk, and the key the web view
/// trusts is only good until the app closes.
fn make_authority() -> Result<(RcgenAuthority, String), rcgen::Error> {
    let key = KeyPair::generate()?;
    let spki = base64::engine::general_purpose::STANDARD.encode(Sha256::digest(key.subject_public_key_info()));
    let mut params = CertificateParams::default();
    let mut dn = DistinguishedName::new();
    dn.push(DnType::CommonName, "Arcade Player local proxy");
    params.distinguished_name = dn;
    params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
    params.key_usages = vec![KeyUsagePurpose::KeyCertSign, KeyUsagePurpose::DigitalSignature];
    let issuer = Issuer::new(params, key);
    Ok((RcgenAuthority::new(issuer, 1_000, aws_lc_rs::default_provider()), spki))
}

/// Starts the proxy on a free loopback port. Must be called inside a tokio runtime.
pub async fn start(cfg: ProxyConfig) -> Result<ProxyHandle, Box<dyn std::error::Error + Send + Sync>> {
    let (ca, spki) = make_authority()?;
    let listener = tokio::net::TcpListener::bind(SocketAddr::from(([127, 0, 0, 1], 0))).await?;
    let port = listener.local_addr()?.port();
    let (events, _) = broadcast::channel(64);
    let client = reqwest::Client::builder()
        .timeout(NETWORK_TIMEOUT)
        .redirect(reqwest::redirect::Policy::none())
        .build()?;
    let handler = Handler(Arc::new(Inner { cfg, client, events: events.clone() }));
    let proxy = Proxy::builder()
        .with_listener(listener)
        .with_ca(ca)
        .with_rustls_connector(aws_lc_rs::default_provider())
        .with_http_handler(handler)
        .build()?;
    tokio::spawn(async move {
        if let Err(e) = proxy.start().await {
            log::error!("proxy stopped: {e}");
        }
    });
    Ok(ProxyHandle { port, spki_sha256: spki, events })
}

fn host_of_authority(a: &str) -> &str {
    a.rsplit_once(':').map_or(a, |(h, _)| h)
}

impl HttpHandler for Handler {
    async fn should_intercept_connect(&mut self, _ctx: &HttpContext, req: &Request<Body>) -> bool {
        req.uri().authority().is_some_and(|a| is_cached_host(host_of_authority(a.as_str())))
    }

    async fn handle_request(&mut self, _ctx: &HttpContext, req: Request<Body>) -> RequestOrResponse {
        // CONNECT opens the tunnel; the requests inside it come back through here.
        if req.method() == Method::CONNECT {
            return req.into();
        }
        let Some(url) = full_url(&req) else { return req.into() };
        let host = url::Url::parse(&url).ok().and_then(|u| u.host_str().map(str::to_string)).unwrap_or_default();
        if !is_cached_host(&host) {
            // Plain http to anything else: let hudsucker forward it unchanged.
            return req.into();
        }
        self.0.serve(req, url).await.into()
    }
}

fn full_url(req: &Request<Body>) -> Option<String> {
    let uri = req.uri();
    if uri.scheme().is_some() && uri.authority().is_some() {
        return Some(uri.to_string());
    }
    let host = req.headers().get(header::HOST)?.to_str().ok()?;
    Some(format!("https://{host}{}", uri.path_and_query().map_or("/", |p| p.as_str())))
}

fn response(status: StatusCode, headers: &[(String, String)], body: impl Into<Bytes>) -> Response<Body> {
    let mut b = Response::builder().status(status);
    for (k, v) in headers {
        if !SKIP_RESPONSE_HEADERS.contains(&k.to_ascii_lowercase().as_str()) {
            b = b.header(k.as_str(), v.as_str());
        }
    }
    b.body(Body::from(Full::new(body.into()))).unwrap_or_else(|_| text(StatusCode::INTERNAL_SERVER_ERROR, "bad response"))
}

fn text(status: StatusCode, body: &'static str) -> Response<Body> {
    Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, "text/plain; charset=utf-8")
        .header(header::CACHE_CONTROL, "no-store")
        .body(Body::from(Full::new(Bytes::from_static(body.as_bytes()))))
        .unwrap()
}

/// 404 rather than a network error: the runner already treats a missing precompiled /js as
/// "compile from source", which is the path wanted offline.
fn not_cached() -> Response<Body> {
    text(StatusCode::NOT_FOUND, "Not available offline")
}

impl Inner {
    async fn serve(&self, req: Request<Body>, url: String) -> Response<Body> {
        let path = url::Url::parse(&url).map(|u| u.path().to_string()).unwrap_or_default();
        if let Some(rest) = path.strip_prefix(INJECT_PREFIX) {
            if rest == "thumb" && req.method() == Method::POST {
                let body = req.into_body().collect().await.map(|b| b.to_bytes()).unwrap_or_default();
                return self.save_thumbnail(&url, &body);
            }
            return self.serve_own(rest, &url);
        }
        if let Some(res) = self.local_api(&url) {
            return res;
        }
        if req.method() != Method::GET {
            return self.forward(req, &url).await.unwrap_or_else(|_| text(StatusCode::BAD_GATEWAY, "Offline"));
        }

        let cache = &self.cfg.cache;
        if self.cfg.offline || IMMUTABLE.is_match(&url) {
            if let Some(hit) = cache.read(&url) {
                return self.finish(&url, StatusCode::OK, hit.headers, hit.body);
            }
            if self.cfg.offline {
                return not_cached();
            }
        }
        match self.fetch(req, &url).await {
            Ok((status, headers, body)) if status == StatusCode::OK => {
                cache.write(&url, &headers, &body);
                self.finish(&url, status, headers, body)
            }
            // Deleted or unshared upstream, or a server error: the saved copy wins, so a game
            // MakeCode no longer has keeps playing.
            Ok((status, headers, body)) => match cache.read(&url) {
                Some(Cached { headers, body }) if status.as_u16() >= 400 => self.finish(&url, StatusCode::OK, headers, body),
                _ => response(status, &headers, body),
            },
            Err(_) => match cache.read(&url) {
                Some(hit) => self.finish(&url, StatusCode::OK, hit.headers, hit.body),
                None => not_cached(),
            },
        }
    }

    async fn fetch(&self, req: Request<Body>, url: &str) -> Result<(StatusCode, Vec<(String, String)>, Vec<u8>), reqwest::Error> {
        let target = match &self.cfg.upstream {
            Some(origin) => match url::Url::parse(url) {
                Ok(u) => format!("{origin}{}{}", u.path(), u.query().map(|q| format!("?{q}")).unwrap_or_default()),
                Err(_) => url.to_string(),
            },
            None => url.to_string(),
        };
        let method = reqwest::Method::from_bytes(req.method().as_str().as_bytes()).unwrap_or(reqwest::Method::GET);
        let mut out = self.client.request(method, &target);
        if self.cfg.upstream.is_some() {
            let host = url::Url::parse(url).ok().and_then(|u| u.host_str().map(str::to_string)).unwrap_or_default();
            out = out.header("x-arcade-host", host);
        }
        for (k, v) in req.headers() {
            if !SKIP_REQUEST_HEADERS.contains(&k.as_str()) {
                out = out.header(k.as_str(), v.as_bytes());
            }
        }
        if req.method() != Method::GET && req.method() != Method::HEAD {
            let body = req.into_body().collect().await.map(|b| b.to_bytes()).unwrap_or_default();
            out = out.body(body);
        }
        let res = out.send().await?;
        let status = StatusCode::from_u16(res.status().as_u16()).unwrap_or(StatusCode::BAD_GATEWAY);
        let headers = res
            .headers()
            .iter()
            .filter_map(|(k, v)| v.to_str().ok().map(|v| (k.as_str().to_string(), v.to_string())))
            .collect();
        let body = res.bytes().await?.to_vec();
        Ok((status, headers, body))
    }

    async fn forward(&self, req: Request<Body>, url: &str) -> Result<Response<Body>, reqwest::Error> {
        if self.cfg.offline {
            return Ok(text(StatusCode::SERVICE_UNAVAILABLE, "Offline mode"));
        }
        let (status, headers, body) = self.fetch(req, url).await?;
        Ok(response(status, &headers, body))
    }

    /// Adds the injected script to the run and simulator pages, and drops their CSP header so
    /// it may load (it's served from the page's own origin either way).
    fn finish(&self, url: &str, status: StatusCode, mut headers: Vec<(String, String)>, body: Vec<u8>) -> Response<Body> {
        let is_html = headers.iter().any(|(k, v)| k.eq_ignore_ascii_case("content-type") && v.contains("text/html"));
        let script = if url.contains("---simulator") {
            Some("sim.js")
        } else if url.contains("---run") {
            Some("run.js")
        } else {
            None
        };
        match (is_html, script) {
            (true, Some(name)) => {
                headers.retain(|(k, _)| !k.to_ascii_lowercase().starts_with("content-security-policy"));
                let body = inject_script(&String::from_utf8_lossy(&body), &format!("{INJECT_PREFIX}{name}"));
                response(status, &headers, body)
            }
            _ => response(status, &headers, body),
        }
    }

    fn serve_own(&self, rest: &str, url: &str) -> Response<Body> {
        let js = |body: &'static str| {
            Response::builder()
                .header(header::CONTENT_TYPE, "text/javascript; charset=utf-8")
                .header(header::CACHE_CONTROL, "no-store")
                .body(Body::from(Full::new(Bytes::from_static(body.as_bytes()))))
                .unwrap()
        };
        match rest.split('?').next().unwrap_or("") {
            "sim.js" => js(SIM_JS),
            "run.js" => js(RUN_JS),
            "event" => {
                let query: Vec<(String, String)> = url::Url::parse(url)
                    .map(|u| u.query_pairs().map(|(k, v)| (k.into_owned(), v.into_owned())).collect())
                    .unwrap_or_default();
                let get = |name: &str| query.iter().find(|(k, _)| k == name).map(|(_, v)| v.clone());
                if get("type").as_deref() == Some("ready") {
                    if let Some(run_id) = get("id") {
                        let _ = self.events.send(ProxyEvent::SimReady { run_id });
                    }
                }
                text(StatusCode::NO_CONTENT, "")
            }
            _ => text(StatusCode::NOT_FOUND, "Not found"),
        }
    }

    /// The injected run script's picture of a local game's opening screen. Kept only when the
    /// game has no picture yet (a `.png` save brings its own).
    fn save_thumbnail(&self, url: &str, body: &[u8]) -> Response<Body> {
        static RUN_ID: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^(local-[0-9a-f]{10})(-[0-9a-f]{10})?$").unwrap());
        let id = url::Url::parse(url)
            .ok()
            .and_then(|u| u.query_pairs().find(|(k, _)| k == "id").map(|(_, v)| v.into_owned()))
            .unwrap_or_default();
        let Some(m) = RUN_ID.captures(&id) else { return text(StatusCode::BAD_REQUEST, "Not a local game") };
        if !body.starts_with(b"\x89PNG") || body.len() > 2 * 1024 * 1024 {
            return text(StatusCode::BAD_REQUEST, "Not a PNG");
        }
        let file = self.cfg.store.local_snapshot(&m[1], ".png");
        // Only for games in the library, whose folder exists.
        if !self.cfg.store.local_snapshot(&m[1], ".json").exists() {
            return text(StatusCode::NOT_FOUND, "No such game");
        }
        if !file.exists() {
            if let Err(e) = std::fs::write(&file, body) {
                log::warn!("couldn't save the thumbnail for {id}: {e}");
            }
        }
        text(StatusCode::NO_CONTENT, "")
    }

    /// Games added from files have made-up ids ("local-…"); the runner asks MakeCode's API for
    /// them, and the copy saved in the data folder answers.
    fn local_api(&self, url: &str) -> Option<Response<Body>> {
        let m = LOCAL_API.captures(url)?;
        let id = m.get(2)?.as_str();
        let what = m.get(4).map(|w| w.as_str());
        let store = &self.cfg.store;
        let reply = |body: Vec<u8>, ctype: &str| {
            response(
                StatusCode::OK,
                &[("content-type".into(), ctype.into()), ("cache-control".into(), "no-store".into())],
                body,
            )
        };
        Some(match what {
            Some("text") => match std::fs::read(store.local_snapshot(id, ".json")) {
                Ok(body) => reply(body, "application/json; charset=utf-8"),
                Err(_) => text(StatusCode::NOT_FOUND, "Not found"),
            },
            Some("thumb") => match std::fs::read(store.local_snapshot(id, ".png")) {
                Ok(body) => reply(body, "image/png"),
                Err(_) => text(StatusCode::NOT_FOUND, "Not found"),
            },
            None => {
                let full = m.get(0)?.as_str();
                let run_id = full.split("/api/").nth(1).unwrap_or(id).split(['?', '#']).next().unwrap_or(id);
                let meta = serde_json::json!({ "kind": "script", "id": run_id, "target": "arcade", "name": run_id, "meta": {} });
                reply(meta.to_string().into_bytes(), "application/json; charset=utf-8")
            }
            Some(_) => text(StatusCode::NOT_FOUND, "Not found"),
        })
    }
}

/// Puts `<script src>` first in `<head>` (or first in the document), so it runs before the
/// page's own scripts.
pub fn inject_script(html: &str, src: &str) -> String {
    let tag = format!(r#"<script src="{src}"></script>"#);
    let lower = html.to_ascii_lowercase();
    if let Some(start) = lower.find("<head") {
        if let Some(end) = lower[start..].find('>') {
            let at = start + end + 1;
            return format!("{}{}{}", &html[..at], tag, &html[at..]);
        }
    }
    format!("{tag}{html}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn injects_into_head() {
        assert_eq!(inject_script("<html><HEAD lang=x><title>", "/a.js"), r#"<html><HEAD lang=x><script src="/a.js"></script><title>"#);
        assert_eq!(inject_script("<p>hi", "/a.js"), r#"<script src="/a.js"></script><p>hi"#);
    }

    #[test]
    fn host_rules() {
        for h in ["arcade.makecode.com", "makecode.com", "cdn.makecode.com", "trg-arcade.userpxt.io", "pxt.io"] {
            assert!(is_cached_host(h), "{h}");
        }
        for h in ["example.com", "makecode.com.evil.io", "notmakecode.com", "github.com"] {
            assert!(!is_cached_host(h), "{h}");
        }
        assert_eq!(host_of_authority("arcade.makecode.com:443"), "arcade.makecode.com");
    }

    #[test]
    fn local_api_urls() {
        let m = LOCAL_API.captures("https://arcade.makecode.com/api/local-0123456789-abcdefabcd/text").unwrap();
        assert_eq!((&m[2], m.get(4).map(|x| x.as_str())), ("local-0123456789", Some("text")));
        assert!(LOCAL_API.captures("https://arcade.makecode.com/api/_abcdefgh/text").is_none());
    }
}
