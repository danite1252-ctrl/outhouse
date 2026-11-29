//! The media proxy: remote pictures and videos come through this server, so
//! a visitor's browser never contacts another site (their IP address stays
//! here; see the GDPR rulings about third-party embeds like Google Fonts).
//!
//! - **Signed addresses.** The server rewrites every remote picture address it
//!   sends to clients (link previews, bot/webhook/feed embeds, webhook
//!   avatars, GIF results, Wowhead and Battle.net pictures) into
//!   `/api/media/{sig}?u={url}`. `sig` is an HMAC-SHA256 of the URL with a key
//!   made on first start and kept in the database (`media_proxy_key`), so
//!   this is not an open proxy: only addresses the server handed out work.
//!   Stored messages keep the original address (rewritten when read, never
//!   migrated), so the key can change without breaking anything.
//! - **SSRF rules.** https only, standard port (443) only, no user name or
//!   password in the address, the host's addresses resolved here and refused
//!   if any is private, loopback, link-local, CGNAT, multicast, documentation,
//!   IPv6 unique-local and so on ([`crate::embeds::is_public`]); the request is
//!   pinned to the checked addresses (so the address connected to is the one
//!   checked), at most 3 redirects, each checked the same way. Connect
//!   timeout 5 s, 20 s in all. No cookies, no Referer, a neutral User-Agent,
//!   nothing about the visitor sent upstream; upstream headers are dropped.
//! - **Types.** Only pictures (PNG, JPEG, GIF, WebP, AVIF, BMP, ICO) and
//!   MP4/WebM video, decided from the first bytes (the upstream's
//!   Content-Type is only used to refuse HTML/SVG/etc. early). SVG is always
//!   refused (it can carry scripts). 15 MB for pictures, 30 MB for GIF and
//!   video.
//! - **Cache.** Files on disk under `<UPLOAD_DIR>/.media-cache` (not in
//!   backups), keyed by the URL's SHA-256, at most `MEDIA_PROXY_CACHE_MB`
//!   (default 2048) and `MEDIA_PROXY_MAX_AGE_DAYS` (default 30) old; the least
//!   recently used go first. Responses are immutable for a year (the address
//!   is signed), with an ETag and byte ranges for videos.
//! - **Who.** `<img>` tags can't send the sign-in token, so the picture
//!   address itself is the permission (like `/files/...`): only signed-in
//!   people ever receive one. Rate limits per address: 1200 requests and 240
//!   fetches from the internet per 5 minutes.

use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::path::{Path as FsPath, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use axum::body::Body;
use axum::extract::{Path, Query};
use axum::http::header::{
    ACCEPT_RANGES, CACHE_CONTROL, CONTENT_DISPOSITION, CONTENT_LENGTH, CONTENT_RANGE,
    CONTENT_SECURITY_POLICY, CONTENT_TYPE, ETAG, IF_NONE_MATCH, LOCATION, RANGE, REFERRER_POLICY,
    X_CONTENT_TYPE_OPTIONS,
};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use base64::Engine;
use hmac::{Hmac, Mac};
use outhouse_common::models::{Embed, Message};
use reqwest::Url;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use sqlx::PgPool;

use crate::auth::AuthUser;
use crate::error::{AppError, AppResult};
use crate::security::ClientIp;
use crate::state::Config;

/// Where proxied addresses start.
pub const PREFIX: &str = "/api/media/";
const MAX_REDIRECTS: usize = 3;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const TOTAL_TIMEOUT: Duration = Duration::from_secs(20);
pub const MAX_IMAGE_BYTES: usize = 15 * 1024 * 1024;
pub const MAX_ANIMATED_BYTES: usize = 30 * 1024 * 1024;
const MAX_URL_LEN: usize = 2048;
const USER_AGENT: &str = "Mozilla/5.0 (compatible; OuthouseMediaProxy/1.0)";
/// Requests (cache hits included) from one address per window.
const REQUESTS_PER_IP: u32 = 1200;
/// Fetches from the internet (cache misses) from one address per window.
const FETCHES_PER_IP: u32 = 240;
const RATE_WINDOW: Duration = Duration::from_secs(5 * 60);
/// Sign requests (POST /api/media/sign, up to 50 addresses each) per person per window.
const SIGN_REQUESTS_PER_USER: u32 = 120;
/// Upstream fetches at once (whole server).
const PARALLEL_FETCHES: usize = 12;
/// How long a failed fetch is remembered (not retried).
const NEGATIVE_TTL: Duration = Duration::from_secs(10 * 60);

// ---------- settings and key ----------

struct Settings {
    cache_dir: PathBuf,
    cache_limit: u64,
    max_age: Duration,
    /// Origins the owner set up (`WOWHEAD_ICON_URL`, `MEDIA_PROXY_ALLOW_ORIGINS`):
    /// http and any address allowed (still every other rule). For mirrors on
    /// the owner's own network and the CI stand-ins.
    trusted: Vec<String>,
    /// This server's own origin (`PUBLIC_URL`): its addresses become paths.
    own_origin: Option<String>,
}

static SETTINGS: OnceLock<Settings> = OnceLock::new();
static KEY: OnceLock<[u8; 32]> = OnceLock::new();

fn settings() -> &'static Settings {
    SETTINGS.get_or_init(|| Settings {
        cache_dir: std::env::temp_dir().join("outhouse-media-cache"),
        cache_limit: 256 * 1024 * 1024,
        max_age: Duration::from_secs(30 * 86400),
        trusted: Vec::new(),
        own_origin: None,
    })
}

fn key() -> &'static [u8; 32] {
    // Unit tests and server-side commands: a key for this process only.
    KEY.get_or_init(|| {
        let mut k = [0u8; 32];
        ring::rand::SecureRandom::fill(&ring::rand::SystemRandom::new(), &mut k)
            .expect("random bytes");
        k
    })
}

fn origin_of(url: &Url) -> Option<String> {
    let host = url.host_str()?;
    Some(match url.port() {
        Some(p) => format!("{}://{host}:{p}", url.scheme()),
        None => format!("{}://{host}", url.scheme()),
    })
    .map(|o| o.to_ascii_lowercase())
}

fn env_num(name: &str) -> Option<u64> {
    std::env::var(name).ok().and_then(|v| v.trim().parse().ok())
}

/// Loads (or makes) the signing key and reads the settings. Call once at
/// start-up, before serving.
pub async fn init(db: &PgPool, config: &Config) -> anyhow::Result<()> {
    let mut trusted: Vec<String> = Vec::new();
    for raw in std::iter::once(config.wowhead_icon_url.clone()).chain(
        std::env::var("MEDIA_PROXY_ALLOW_ORIGINS")
            .unwrap_or_default()
            .split(',')
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty()),
    ) {
        if let Some(o) = Url::parse(&raw).ok().as_ref().and_then(origin_of) {
            if !trusted.contains(&o) {
                trusted.push(o);
            }
        }
    }
    let cache_dir = std::env::var("MEDIA_PROXY_CACHE_DIR")
        .ok()
        .filter(|v| !v.trim().is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| config.upload_dir.join(".media-cache"));
    let s = Settings {
        cache_dir,
        cache_limit: env_num("MEDIA_PROXY_CACHE_MB").unwrap_or(2048).max(16) * 1024 * 1024,
        max_age: Duration::from_secs(
            env_num("MEDIA_PROXY_MAX_AGE_DAYS")
                .unwrap_or(30)
                .clamp(1, 3650)
                * 86400,
        ),
        trusted,
        own_origin: config
            .public_url
            .as_deref()
            .and_then(|u| Url::parse(u).ok())
            .as_ref()
            .and_then(origin_of),
    };
    tokio::fs::create_dir_all(&s.cache_dir).await?;
    tracing::info!(
        dir = %s.cache_dir.display(),
        limit_mb = s.cache_limit / 1024 / 1024,
        trusted = ?s.trusted,
        "media proxy"
    );
    let _ = SETTINGS.set(s);

    let existing: Option<Vec<u8>> =
        sqlx::query_scalar("SELECT key FROM media_proxy_key WHERE id = 1")
            .fetch_optional(db)
            .await?;
    let bytes = match existing {
        Some(k) => k,
        None => {
            let mut k = [0u8; 32];
            ring::rand::SecureRandom::fill(&ring::rand::SystemRandom::new(), &mut k)
                .map_err(|_| anyhow::anyhow!("no random bytes"))?;
            sqlx::query(
                "INSERT INTO media_proxy_key (id, key) VALUES (1, $1) ON CONFLICT (id) DO NOTHING",
            )
            .bind(&k[..])
            .execute(db)
            .await?;
            tracing::info!("made a new media proxy signing key");
            sqlx::query_scalar("SELECT key FROM media_proxy_key WHERE id = 1")
                .fetch_one(db)
                .await?
        }
    };
    let mut k = [0u8; 32];
    if bytes.len() != 32 {
        anyhow::bail!("media_proxy_key has the wrong length");
    }
    k.copy_from_slice(&bytes);
    if KEY.set(k).is_err() {
        tracing::warn!("the media proxy key was used before it was loaded");
    }
    cache().scan().await;
    Ok(())
}

// ---------- signing ----------

/// The signature for one URL (24 base64url characters, 144 bits).
pub fn sign(url: &str) -> String {
    let mut mac = Hmac::<Sha256>::new_from_slice(key()).expect("HMAC takes any key length");
    mac.update(b"outhouse-media-v1:");
    mac.update(url.as_bytes());
    let out = mac.finalize().into_bytes();
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(&out[..18])
}

/// Is `sig` the signature for `url`? (Constant time.)
pub fn verify(url: &str, sig: &str) -> bool {
    let good = sign(url);
    good.len() == sig.len()
        && good
            .bytes()
            .zip(sig.bytes())
            .fold(0u8, |acc, (a, b)| acc | (a ^ b))
            == 0
}

fn encode_component(s: &str) -> String {
    let mut out = String::with_capacity(s.len() * 3 / 2);
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn decode_component(s: &str) -> Option<String> {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'%' => {
                let hex = s.get(i + 1..i + 3)?;
                out.push(u8::from_str_radix(hex, 16).ok()?);
                i += 3;
            }
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8(out).ok()
}

/// The address a browser should load for `url`:
/// - a path on this site stays as it is;
/// - an address on this site (PUBLIC_URL) becomes its path;
/// - any other http(s) address becomes a signed `/api/media/...` address;
/// - anything else (`javascript:`, `data:`, `//host`) is dropped.
pub fn proxied(url: &str) -> Option<String> {
    let u = url.trim();
    if u.is_empty() || u.len() > MAX_URL_LEN || u.chars().any(|c| c.is_control()) {
        return None;
    }
    if u.starts_with('/') {
        return (!u.starts_with("//") && !u.starts_with("/\\")).then(|| u.to_string());
    }
    let parsed = Url::parse(u).ok()?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return None;
    }
    if let (Some(own), Some(o)) = (settings().own_origin.as_deref(), origin_of(&parsed)) {
        if own == o {
            let mut path = parsed.path().to_string();
            if let Some(q) = parsed.query() {
                path.push('?');
                path.push_str(q);
            }
            return Some(path);
        }
    }
    Some(format!("{PREFIX}{}?u={}", sign(u), encode_component(u)))
}

/// The original address behind one of our `/api/media/...` addresses (with a
/// good signature); anything else as it is. For saving: stored messages keep
/// the original, so they never depend on the signing key.
pub fn original(url: &str) -> String {
    let Some(rest) = url.strip_prefix(PREFIX) else {
        return url.to_string();
    };
    let Some((sig, query)) = rest.split_once("?u=") else {
        return url.to_string();
    };
    match decode_component(query) {
        Some(raw) if verify(&raw, sig) => raw,
        _ => url.to_string(),
    }
}

fn proxied_opt(v: &mut Option<String>) {
    if let Some(u) = v.take() {
        *v = proxied(&u);
    }
}

fn original_opt(v: &mut Option<String>) {
    if let Some(u) = v.as_mut() {
        *u = original(u);
    }
}

/// An embed as clients get it: every picture through the proxy (links stay
/// as they are: opening one is the person's own choice).
pub fn embed_for_client(e: &mut Embed) {
    // A GIPHY .gif saved before GIFs played as video: its MP4 now.
    if e.kind == "image" || e.kind == "link" {
        if let Some(g) = crate::api::gifs::gifv_embed(&e.url) {
            e.kind = g.kind;
            e.image_url = g.image_url;
            e.thumbnail_url = g.thumbnail_url;
            e.site_name = g.site_name;
        }
    }
    if e.image_url.is_none() && e.kind == "link" {
        if let Some(id) = youtube_id(&e.url) {
            e.image_url = Some(format!("https://i.ytimg.com/vi/{id}/hqdefault.jpg"));
        }
    }
    proxied_opt(&mut e.image_url);
    proxied_opt(&mut e.thumbnail_url);
    proxied_opt(&mut e.author_icon_url);
}

/// An embed as it's saved: the original picture addresses.
pub fn embed_for_storage(e: &mut Embed) {
    original_opt(&mut e.image_url);
    original_opt(&mut e.thumbnail_url);
    original_opt(&mut e.author_icon_url);
}

/// A message as clients get it (embeds, a forwarded copy's embeds, a webhook's
/// picture).
pub fn message_for_client(m: &mut Message) {
    for e in &mut m.embeds {
        embed_for_client(e);
    }
    if let Some(f) = m.forward.as_mut() {
        for e in &mut f.embeds {
            embed_for_client(e);
        }
    }
    proxied_opt(&mut m.author_avatar_url);
}

/// The video ID in a YouTube address (`watch?v=`, `youtu.be/`, `shorts/`).
pub fn youtube_id(url: &str) -> Option<String> {
    let u = Url::parse(url).ok()?;
    let host = u.host_str()?.to_ascii_lowercase();
    let host = host
        .strip_prefix("www.")
        .or_else(|| host.strip_prefix("m."))
        .or_else(|| host.strip_prefix("music."))
        .unwrap_or(&host);
    let id = match host {
        "youtu.be" => u.path().trim_start_matches('/').to_string(),
        "youtube.com" | "youtube-nocookie.com" => {
            if u.path() == "/watch" {
                u.query_pairs()
                    .find(|(k, _)| k == "v")
                    .map(|(_, v)| v.to_string())?
            } else {
                let mut parts = u.path().trim_start_matches('/').split('/');
                match (parts.next(), parts.next()) {
                    (Some("shorts" | "embed" | "live"), Some(id)) => id.to_string(),
                    _ => return None,
                }
            }
        }
        _ => return None,
    };
    (id.len() == 11
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_'))
    .then_some(id)
}

// ---------- address checks ----------

/// Why a fetch was refused (also the HTTP status sent back).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    /// Not https, a strange port, a user name in it, a private address...
    Destination(String),
    /// Not a picture or video we serve (HTML, SVG, text...).
    Type(String),
    TooBig,
    /// The other site failed, timed out or said no.
    Upstream(String),
}

impl Refusal {
    fn status(&self) -> StatusCode {
        match self {
            Refusal::Destination(_) => StatusCode::FORBIDDEN,
            Refusal::Type(_) => StatusCode::UNSUPPORTED_MEDIA_TYPE,
            Refusal::TooBig => StatusCode::PAYLOAD_TOO_LARGE,
            Refusal::Upstream(_) => StatusCode::BAD_GATEWAY,
        }
    }
    fn message(&self) -> String {
        match self {
            Refusal::Destination(m) => format!("Not allowed: {m}"),
            Refusal::Type(m) => format!("Not a picture or video: {m}"),
            Refusal::TooBig => "Too big".into(),
            Refusal::Upstream(m) => format!("Couldn't fetch it: {m}"),
        }
    }
}

fn is_trusted(url: &Url, trusted: &[String]) -> bool {
    origin_of(url).is_some_and(|o| trusted.contains(&o))
}

/// The checks that don't need DNS: scheme, port, user info, host.
pub fn check_url(url: &Url, trusted: bool) -> Result<(), Refusal> {
    let bad = |m: &str| Err(Refusal::Destination(m.into()));
    if !url.username().is_empty() || url.password().is_some() {
        return bad("user names and passwords aren't allowed in the address");
    }
    if url.host_str().map_or(true, str::is_empty) {
        return bad("no host");
    }
    if trusted {
        if !matches!(url.scheme(), "http" | "https") {
            return bad("only http(s)");
        }
        return Ok(());
    }
    if url.scheme() != "https" {
        return bad("only https addresses");
    }
    if url.port().is_some_and(|p| p != 443) {
        return bad("only the standard port (443)");
    }
    Ok(())
}

/// Every address must be public (no private, loopback, link-local, CGNAT,
/// multicast, ULA... see embeds::is_public).
pub fn check_addrs(addrs: &[SocketAddr]) -> Result<(), Refusal> {
    if addrs.is_empty() {
        return Err(Refusal::Destination("the host has no address".into()));
    }
    if let Some(a) = addrs.iter().find(|a| !crate::embeds::is_public(a.ip())) {
        return Err(Refusal::Destination(format!(
            "{} is not a public address",
            a.ip()
        )));
    }
    Ok(())
}

/// One allowed hop: the URL is fine and its host resolves to public addresses
/// (or it's a trusted origin). Returns the addresses to pin the request to.
async fn resolve(url: &Url, trusted: &[String]) -> Result<(String, Vec<SocketAddr>), Refusal> {
    let trusted = is_trusted(url, trusted);
    check_url(url, trusted)?;
    let host = url.host_str().unwrap_or_default().to_string();
    let port = url
        .port_or_known_default()
        .ok_or_else(|| Refusal::Destination("no port".into()))?;
    let bare = host
        .trim_start_matches('[')
        .trim_end_matches(']')
        .to_string();
    let addrs: Vec<SocketAddr> = match bare.parse::<IpAddr>() {
        Ok(ip) => vec![SocketAddr::new(ip, port)],
        Err(_) => tokio::time::timeout(
            CONNECT_TIMEOUT,
            tokio::net::lookup_host((bare.as_str(), port)),
        )
        .await
        .map_err(|_| Refusal::Upstream("DNS timed out".into()))?
        .map_err(|_| Refusal::Upstream("the host wasn't found".into()))?
        .collect(),
    };
    if !trusted {
        check_addrs(&addrs)?;
    } else if addrs.is_empty() {
        return Err(Refusal::Upstream("the host has no address".into()));
    }
    Ok((bare, addrs))
}

// ---------- types ----------

/// What the first bytes say the file is (only the types we serve).
pub fn sniff(b: &[u8]) -> Option<&'static str> {
    if b.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]) {
        Some("image/png")
    } else if b.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some("image/jpeg")
    } else if b.starts_with(b"GIF87a") || b.starts_with(b"GIF89a") {
        Some("image/gif")
    } else if b.len() >= 12 && &b[..4] == b"RIFF" && &b[8..12] == b"WEBP" {
        Some("image/webp")
    } else if b.len() >= 12 && &b[4..8] == b"ftyp" {
        match &b[8..12] {
            b"avif" | b"avis" => Some("image/avif"),
            b"heic" | b"heix" | b"mif1" | b"msf1" => None,
            _ => Some("video/mp4"),
        }
    } else if b.starts_with(&[0x1A, 0x45, 0xDF, 0xA3]) {
        Some("video/webm")
    } else if b.starts_with(b"BM") && b.len() > 14 {
        Some("image/bmp")
    } else if b.starts_with(&[0, 0, 1, 0]) && b.len() > 6 {
        Some("image/x-icon")
    } else {
        None
    }
}

/// The most bytes for a type.
pub fn cap_for(content_type: &str) -> usize {
    match content_type {
        "image/gif" | "video/mp4" | "video/webm" => MAX_ANIMATED_BYTES,
        _ => MAX_IMAGE_BYTES,
    }
}

/// Upstream Content-Types refused before reading anything.
fn upstream_type_ok(ct: &str) -> bool {
    let ct = ct.split(';').next().unwrap_or("").trim();
    if ct.contains("svg") || ct.contains("xml") || ct.contains("html") {
        return false;
    }
    ct.is_empty()
        || ct.starts_with("image/")
        || ct == "video/mp4"
        || ct == "video/webm"
        || ct == "video/quicktime"
        || ct == "application/octet-stream"
        || ct == "binary/octet-stream"
}

// ---------- fetching ----------

struct Fetched {
    content_type: &'static str,
    body: Vec<u8>,
}

async fn fetch(raw: &str) -> Result<Fetched, Refusal> {
    match tokio::time::timeout(TOTAL_TIMEOUT, fetch_inner(raw, &settings().trusted)).await {
        Ok(r) => r,
        Err(_) => Err(Refusal::Upstream("timed out".into())),
    }
}

async fn fetch_inner(raw: &str, trusted: &[String]) -> Result<Fetched, Refusal> {
    let mut url = Url::parse(raw).map_err(|_| Refusal::Destination("not an address".into()))?;
    for _ in 0..=MAX_REDIRECTS {
        let (host, addrs) = resolve(&url, trusted).await?;
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            // A proxy from the environment would do its own DNS and skip the checks.
            .no_proxy()
            .connect_timeout(CONNECT_TIMEOUT)
            .timeout(TOTAL_TIMEOUT)
            .user_agent(USER_AGENT)
            .resolve_to_addrs(&host, &addrs)
            .build()
            .map_err(|e| Refusal::Upstream(e.to_string()))?;
        let mut resp = client
            .get(url.clone())
            .header(
                reqwest::header::ACCEPT,
                "image/avif,image/webp,image/png,image/jpeg,image/gif,image/*;q=0.8,video/mp4,video/webm;q=0.7",
            )
            .send()
            .await
            .map_err(|e| {
                Refusal::Upstream(if e.is_timeout() {
                    "timed out".into()
                } else {
                    "couldn't connect".into()
                })
            })?;
        if resp.status().is_redirection() {
            let location = resp
                .headers()
                .get(LOCATION)
                .and_then(|v| v.to_str().ok())
                .ok_or_else(|| Refusal::Upstream("a redirect without a location".into()))?;
            url = url
                .join(location)
                .map_err(|_| Refusal::Upstream("a bad redirect".into()))?;
            continue;
        }
        if !resp.status().is_success() {
            return Err(Refusal::Upstream(format!(
                "HTTP {}",
                resp.status().as_u16()
            )));
        }
        let ct = resp
            .headers()
            .get(CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_ascii_lowercase();
        if !upstream_type_ok(&ct) {
            return Err(Refusal::Type(ct));
        }
        if resp
            .content_length()
            .is_some_and(|n| n as usize > MAX_ANIMATED_BYTES)
        {
            return Err(Refusal::TooBig);
        }
        let mut body = Vec::new();
        let mut kind: Option<&'static str> = None;
        while let Some(chunk) = resp
            .chunk()
            .await
            .map_err(|_| Refusal::Upstream("the download broke off".into()))?
        {
            body.extend_from_slice(&chunk);
            if kind.is_none() && body.len() >= 16 {
                kind = Some(sniff(&body).ok_or_else(|| Refusal::Type("unknown file".into()))?);
            }
            let cap = kind.map(cap_for).unwrap_or(MAX_ANIMATED_BYTES);
            if body.len() > cap {
                return Err(Refusal::TooBig);
            }
        }
        let content_type = match kind {
            Some(k) => k,
            None => sniff(&body).ok_or_else(|| Refusal::Type("unknown file".into()))?,
        };
        if body.len() > cap_for(content_type) {
            return Err(Refusal::TooBig);
        }
        return Ok(Fetched { content_type, body });
    }
    Err(Refusal::Upstream("too many redirects".into()))
}

// ---------- the cache ----------

#[derive(Serialize, Deserialize, Clone)]
struct Meta {
    content_type: String,
    size: u64,
    etag: String,
    /// Unix seconds.
    fetched: i64,
    used: i64,
}

#[derive(Default)]
struct Cache {
    /// URL hash -> (size, last used, fetched), mirrored from the meta files.
    entries: HashMap<String, (u64, i64, i64)>,
    total: u64,
}

struct CacheHandle(tokio::sync::RwLock<Cache>);

fn cache() -> &'static CacheHandle {
    static C: OnceLock<CacheHandle> = OnceLock::new();
    C.get_or_init(|| CacheHandle(tokio::sync::RwLock::new(Cache::default())))
}

impl CacheHandle {
    /// Reads the cache folder (at start-up) and tidies it.
    async fn scan(&self) {
        let dir = &settings().cache_dir;
        let mut found = HashMap::new();
        if let Ok(mut subs) = tokio::fs::read_dir(dir).await {
            while let Ok(Some(sub)) = subs.next_entry().await {
                let Ok(mut files) = tokio::fs::read_dir(sub.path()).await else {
                    continue;
                };
                while let Ok(Some(f)) = files.next_entry().await {
                    let name = f.file_name().to_string_lossy().to_string();
                    if let Some(hash) = name.strip_suffix(".json") {
                        if let Some(meta) = read_meta(&f.path()).await {
                            found.insert(hash.to_string(), (meta.size, meta.used, meta.fetched));
                        }
                    } else if name.ends_with(".tmp") {
                        let _ = tokio::fs::remove_file(f.path()).await;
                    }
                }
            }
        }
        let mut c = self.0.write().await;
        c.total = found.values().map(|v| v.0).sum();
        c.entries = found;
        drop(c);
        self.evict().await;
    }

    /// Removes files older than the maximum age, then the least recently
    /// used until the cache is under 90% of its limit.
    async fn evict(&self) {
        let s = settings();
        let now = chrono::Utc::now().timestamp();
        let max_age = s.max_age.as_secs() as i64;
        let mut gone = Vec::new();
        {
            let mut c = self.0.write().await;
            let mut old: Vec<String> = c
                .entries
                .iter()
                .filter(|(_, (_, _, fetched))| now - fetched > max_age)
                .map(|(k, _)| k.clone())
                .collect();
            let mut total: u64 = c.total;
            for k in &old {
                total -= c.entries.get(k).map(|e| e.0).unwrap_or(0);
            }
            if total > s.cache_limit {
                let target = s.cache_limit / 10 * 9;
                let mut by_use: Vec<(&String, &(u64, i64, i64))> =
                    c.entries.iter().filter(|(k, _)| !old.contains(k)).collect();
                by_use.sort_by_key(|(_, (_, used, _))| *used);
                for (k, (size, _, _)) in by_use {
                    if total <= target {
                        break;
                    }
                    total -= size;
                    old.push(k.clone());
                }
            }
            for k in old {
                if let Some((size, _, _)) = c.entries.remove(&k) {
                    c.total -= size;
                    gone.push(k);
                }
            }
        }
        for k in gone {
            let (data, meta) = paths(&k);
            let _ = tokio::fs::remove_file(meta).await;
            let _ = tokio::fs::remove_file(data).await;
            STATS.evicted.fetch_add(1, Ordering::Relaxed);
        }
    }
}

impl CacheHandle {
    /// Removes the least recently used files until the cache holds at most
    /// `target` bytes.
    async fn trim_to(&self, target: u64) {
        let mut gone = Vec::new();
        {
            let mut c = self.0.write().await;
            if c.total <= target {
                return;
            }
            let mut by_use: Vec<(String, u64, i64)> = c
                .entries
                .iter()
                .map(|(k, (size, used, _))| (k.clone(), *size, *used))
                .collect();
            by_use.sort_by_key(|(_, _, used)| *used);
            for (k, size, _) in by_use {
                if c.total <= target {
                    break;
                }
                c.entries.remove(&k);
                c.total -= size;
                gone.push(k);
            }
        }
        for k in gone {
            let (data, meta) = paths(&k);
            let _ = tokio::fs::remove_file(meta).await;
            let _ = tokio::fs::remove_file(data).await;
            STATS.evicted.fetch_add(1, Ordering::Relaxed);
        }
    }
}

fn url_hash(url: &str) -> String {
    let d = Sha256::digest(url.as_bytes());
    d.iter().map(|b| format!("{b:02x}")).collect()
}

fn paths(hash: &str) -> (PathBuf, PathBuf) {
    let dir = settings().cache_dir.join(&hash[..2]);
    (
        dir.join(format!("{hash}.bin")),
        dir.join(format!("{hash}.json")),
    )
}

async fn read_meta(path: &FsPath) -> Option<Meta> {
    let text = tokio::fs::read(path).await.ok()?;
    serde_json::from_slice(&text).ok()
}

async fn lookup(hash: &str) -> Option<Meta> {
    let (data, meta_path) = paths(hash);
    let mut meta = read_meta(&meta_path).await?;
    let now = chrono::Utc::now().timestamp();
    if now - meta.fetched > settings().max_age.as_secs() as i64 {
        return None;
    }
    if tokio::fs::metadata(&data).await.ok()?.len() != meta.size {
        return None;
    }
    // Remember the use (at most once an hour per file).
    if now - meta.used > 3600 {
        meta.used = now;
        if let Ok(text) = serde_json::to_vec(&meta) {
            let _ = tokio::fs::write(&meta_path, text).await;
        }
        let mut c = cache().0.write().await;
        if let Some(e) = c.entries.get_mut(hash) {
            e.1 = now;
        }
    }
    Some(meta)
}

fn meta_for(f: &Fetched) -> Meta {
    let now = chrono::Utc::now().timestamp();
    let digest = Sha256::digest(&f.body);
    Meta {
        content_type: f.content_type.into(),
        size: f.body.len() as u64,
        etag: format!(
            "\"{}\"",
            digest[..12]
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect::<String>()
        ),
        fetched: now,
        used: now,
    }
}

async fn store(hash: &str, f: &Fetched) -> std::io::Result<Meta> {
    let (data, meta_path) = paths(hash);
    if let Some(dir) = data.parent() {
        tokio::fs::create_dir_all(dir).await?;
    }
    let now = chrono::Utc::now().timestamp();
    let meta = meta_for(f);
    let tmp = data.with_extension("tmp");
    tokio::fs::write(&tmp, &f.body).await?;
    tokio::fs::rename(&tmp, &data).await?;
    tokio::fs::write(&meta_path, serde_json::to_vec(&meta).unwrap_or_default()).await?;
    let over = {
        let mut c = cache().0.write().await;
        if let Some((old, _, _)) = c.entries.insert(hash.to_string(), (meta.size, now, now)) {
            c.total -= old;
        }
        c.total += meta.size;
        c.total > settings().cache_limit
    };
    if over {
        tokio::spawn(async { cache().evict().await });
    }
    Ok(meta)
}

/// Failed fetches remembered for a while (URL hash -> when, why).
fn negative() -> &'static Mutex<HashMap<String, (Instant, Refusal)>> {
    static N: OnceLock<Mutex<HashMap<String, (Instant, Refusal)>>> = OnceLock::new();
    N.get_or_init(|| Mutex::new(HashMap::new()))
}

/// One fetch per URL at a time (others wait for it and use the cache).
fn in_flight(hash: &str) -> Arc<tokio::sync::Mutex<()>> {
    static M: OnceLock<Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>> = OnceLock::new();
    let mut map = M
        .get_or_init(|| Mutex::new(HashMap::new()))
        .lock()
        .expect("in-flight lock");
    map.retain(|_, m| Arc::strong_count(m) > 1);
    map.entry(hash.to_string()).or_default().clone()
}

fn fetch_slots() -> &'static tokio::sync::Semaphore {
    static S: OnceLock<tokio::sync::Semaphore> = OnceLock::new();
    S.get_or_init(|| tokio::sync::Semaphore::new(PARALLEL_FETCHES))
}

// ---------- numbers for Server status ----------

#[derive(Default)]
struct Stats {
    requests: AtomicU64,
    hits: AtomicU64,
    fetched: AtomicU64,
    fetched_bytes: AtomicU64,
    refused: AtomicU64,
    failed: AtomicU64,
    bad_signature: AtomicU64,
    limited: AtomicU64,
    evicted: AtomicU64,
    passed_through: AtomicU64,
}

static STATS: Stats = Stats {
    requests: AtomicU64::new(0),
    hits: AtomicU64::new(0),
    fetched: AtomicU64::new(0),
    fetched_bytes: AtomicU64::new(0),
    refused: AtomicU64::new(0),
    failed: AtomicU64::new(0),
    bad_signature: AtomicU64::new(0),
    limited: AtomicU64::new(0),
    evicted: AtomicU64::new(0),
    passed_through: AtomicU64::new(0),
};

/// For Server status (site owner only): since the server started.
pub async fn status_json() -> serde_json::Value {
    let (files, bytes) = {
        let c = cache().0.read().await;
        (c.entries.len(), c.total)
    };
    let n = |a: &AtomicU64| a.load(Ordering::Relaxed);
    serde_json::json!({
        "cache_files": files,
        "cache_bytes": bytes,
        "cache_limit_bytes": settings().cache_limit,
        "max_age_days": settings().max_age.as_secs() / 86400,
        "requests": n(&STATS.requests),
        "hits": n(&STATS.hits),
        "fetched": n(&STATS.fetched),
        "fetched_bytes": n(&STATS.fetched_bytes),
        "refused": n(&STATS.refused),
        "failed": n(&STATS.failed),
        "bad_signature": n(&STATS.bad_signature),
        "rate_limited": n(&STATS.limited),
        "evicted": n(&STATS.evicted),
        "passed_through": n(&STATS.passed_through),
        "low_space": low_space(),
    })
}

/// Tidies the cache every hour (age limit; harder while the disk is low).
pub fn spawn_sweeper() {
    tokio::spawn(async {
        let mut tick = tokio::time::interval(Duration::from_secs(3600));
        tick.tick().await;
        loop {
            tick.tick().await;
            cache().evict().await;
            if low_space() {
                cache().trim_to(settings().cache_limit / 4).await;
            }
        }
    });
}

/// The disk is nearly full (storage.rs): nothing new goes in the cache
/// (pictures are passed straight through) and it's trimmed to a quarter of
/// its limit, least recently used first.
static LOW_SPACE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn low_space() -> bool {
    LOW_SPACE.load(Ordering::Relaxed)
}

pub async fn set_low_space(low: bool) {
    let was = LOW_SPACE.swap(low, Ordering::Relaxed);
    if low && !was {
        tracing::warn!("media proxy: the disk is low, so the cache stops growing and is trimmed");
        cache().trim_to(settings().cache_limit / 4).await;
    } else if !low && was {
        tracing::info!("media proxy: enough disk space again, caching as usual");
    }
}

// ---------- HTTP ----------

#[derive(Deserialize)]
pub struct ProxyQuery {
    u: Option<String>,
}

fn plain(status: StatusCode, msg: &str) -> Response {
    let mut res = (status, msg.to_string()).into_response();
    let h = res.headers_mut();
    h.insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    h.insert(X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    h.insert(
        CONTENT_SECURITY_POLICY,
        HeaderValue::from_static("default-src 'none'; sandbox"),
    );
    res
}

/// A byte range from a `Range: bytes=a-b` header (one range only).
pub fn parse_range(header: &str, size: u64) -> Option<Result<(u64, u64), ()>> {
    let spec = header.trim().strip_prefix("bytes=")?;
    if spec.contains(',') {
        return None; // several ranges: send the whole file
    }
    let (a, b) = spec.split_once('-')?;
    let (a, b) = (a.trim(), b.trim());
    if size == 0 {
        return Some(Err(()));
    }
    let range = if a.is_empty() {
        let n: u64 = b.parse().ok()?;
        if n == 0 {
            return Some(Err(()));
        }
        (size.saturating_sub(n), size - 1)
    } else {
        let start: u64 = a.parse().ok()?;
        let end: u64 = if b.is_empty() {
            size - 1
        } else {
            b.parse::<u64>().ok()?.min(size - 1)
        };
        if start > end || start >= size {
            return Some(Err(()));
        }
        (start, end)
    };
    Some(Ok(range))
}

async fn send_cached(hash: &str, meta: &Meta, headers: &HeaderMap) -> Response {
    send_from(Source::File(paths(hash).0), meta, headers).await
}

enum Source {
    File(PathBuf),
    /// Passed straight through (not cached: the disk is low).
    Memory(Vec<u8>),
}

async fn send_from(source: Source, meta: &Meta, headers: &HeaderMap) -> Response {
    let base = |b: axum::http::response::Builder| {
        b.header(CONTENT_TYPE, meta.content_type.as_str())
            .header(X_CONTENT_TYPE_OPTIONS, "nosniff")
            .header(CONTENT_SECURITY_POLICY, "default-src 'none'; sandbox")
            .header(CONTENT_DISPOSITION, "inline")
            .header(CACHE_CONTROL, "public, max-age=31536000, immutable")
            .header(ETAG, meta.etag.as_str())
            .header(ACCEPT_RANGES, "bytes")
            .header(REFERRER_POLICY, "no-referrer")
            .header("cross-origin-resource-policy", "same-origin")
    };
    if headers
        .get(IF_NONE_MATCH)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.split(',').any(|t| t.trim() == meta.etag))
    {
        return base(Response::builder().status(StatusCode::NOT_MODIFIED))
            .body(Body::empty())
            .unwrap_or_else(|_| plain(StatusCode::INTERNAL_SERVER_ERROR, "error"));
    }
    let range = headers
        .get(RANGE)
        .and_then(|v| v.to_str().ok())
        .and_then(|r| parse_range(r, meta.size));
    match range {
        Some(Err(())) => Response::builder()
            .status(StatusCode::RANGE_NOT_SATISFIABLE)
            .header(CONTENT_RANGE, format!("bytes */{}", meta.size))
            .body(Body::empty())
            .unwrap_or_else(|_| plain(StatusCode::INTERNAL_SERVER_ERROR, "error")),
        Some(Ok((start, end))) => {
            use tokio::io::{AsyncReadExt, AsyncSeekExt};
            let len = end - start + 1;
            let read = async {
                match &source {
                    Source::Memory(body) => Ok(body[start as usize..=end as usize].to_vec()),
                    Source::File(data_path) => {
                        let mut f = tokio::fs::File::open(data_path).await?;
                        f.seek(std::io::SeekFrom::Start(start)).await?;
                        let mut buf = vec![0u8; len as usize];
                        f.read_exact(&mut buf).await?;
                        std::io::Result::Ok(buf)
                    }
                }
            };
            match read.await {
                Ok(buf) => base(Response::builder().status(StatusCode::PARTIAL_CONTENT))
                    .header(CONTENT_RANGE, format!("bytes {start}-{end}/{}", meta.size))
                    .header(CONTENT_LENGTH, len)
                    .body(Body::from(buf))
                    .unwrap_or_else(|_| plain(StatusCode::INTERNAL_SERVER_ERROR, "error")),
                Err(_) => plain(StatusCode::NOT_FOUND, "Not found"),
            }
        }
        None => match match source {
            Source::Memory(body) => Ok(body),
            Source::File(data_path) => tokio::fs::read(&data_path).await,
        } {
            Ok(buf) => base(Response::builder())
                .header(CONTENT_LENGTH, buf.len())
                .body(Body::from(buf))
                .unwrap_or_else(|_| plain(StatusCode::INTERNAL_SERVER_ERROR, "error")),
            Err(_) => plain(StatusCode::NOT_FOUND, "Not found"),
        },
    }
}

/// `GET /api/media/{sig}?u=<url>`: a remote picture or video, through the
/// cache. No sign-in (it's for `<img>` and `<video>`); the signature is the
/// permission.
pub async fn serve(
    ClientIp(ip): ClientIp,
    Path(sig): Path<String>,
    Query(q): Query<ProxyQuery>,
    headers: HeaderMap,
) -> Response {
    STATS.requests.fetch_add(1, Ordering::Relaxed);
    let Some(url) = q.u.filter(|u| u.len() <= MAX_URL_LEN) else {
        STATS.bad_signature.fetch_add(1, Ordering::Relaxed);
        return plain(StatusCode::FORBIDDEN, "Bad address");
    };
    if !verify(&url, &sig) {
        STATS.bad_signature.fetch_add(1, Ordering::Relaxed);
        return plain(StatusCode::FORBIDDEN, "Bad signature");
    }
    let limits = crate::security::get().rate_limits;
    if limits
        && !crate::security::limiter().allow(&format!("media:{ip}"), REQUESTS_PER_IP, RATE_WINDOW)
    {
        STATS.limited.fetch_add(1, Ordering::Relaxed);
        return plain(StatusCode::TOO_MANY_REQUESTS, "Slow down");
    }
    let hash = url_hash(&url);
    if let Some(meta) = lookup(&hash).await {
        STATS.hits.fetch_add(1, Ordering::Relaxed);
        return send_cached(&hash, &meta, &headers).await;
    }
    let refused = |r: &Refusal| {
        if matches!(r, Refusal::Upstream(_)) {
            STATS.failed.fetch_add(1, Ordering::Relaxed);
        } else {
            STATS.refused.fetch_add(1, Ordering::Relaxed);
        }
        plain(r.status(), &r.message())
    };
    let remembered = {
        let mut n = negative().lock().expect("negative cache lock");
        n.retain(|_, (at, _)| at.elapsed() < NEGATIVE_TTL);
        n.get(&hash).map(|(_, r)| r.clone())
    };
    if let Some(r) = remembered {
        return refused(&r);
    }
    let lock = in_flight(&hash);
    let _guard = lock.lock().await;
    // Someone else may have fetched it while we waited.
    if let Some(meta) = lookup(&hash).await {
        STATS.hits.fetch_add(1, Ordering::Relaxed);
        return send_cached(&hash, &meta, &headers).await;
    }
    if limits
        && !crate::security::limiter().allow(
            &format!("media-fetch:{ip}"),
            FETCHES_PER_IP,
            RATE_WINDOW,
        )
    {
        STATS.limited.fetch_add(1, Ordering::Relaxed);
        return plain(StatusCode::TOO_MANY_REQUESTS, "Slow down");
    }
    let result = {
        let _slot = fetch_slots().acquire().await;
        fetch(&url).await
    };
    match result {
        Ok(f) => {
            STATS.fetched.fetch_add(1, Ordering::Relaxed);
            STATS
                .fetched_bytes
                .fetch_add(f.body.len() as u64, Ordering::Relaxed);
            if low_space() {
                STATS.passed_through.fetch_add(1, Ordering::Relaxed);
                let meta = meta_for(&f);
                return send_from(Source::Memory(f.body), &meta, &headers).await;
            }
            match store(&hash, &f).await {
                Ok(meta) => send_cached(&hash, &meta, &headers).await,
                Err(e) => {
                    tracing::warn!(error = %e, "media proxy: couldn't write to the cache");
                    plain(StatusCode::INTERNAL_SERVER_ERROR, "Cache error")
                }
            }
        }
        Err(r) => {
            tracing::debug!(%url, refusal = ?r, "media proxy refused");
            let mut n = negative().lock().expect("negative cache lock");
            if n.len() < 10_000 {
                n.insert(hash, (Instant::now(), r.clone()));
            }
            drop(n);
            refused(&r)
        }
    }
}

#[derive(Deserialize)]
pub struct SignRequest {
    urls: Vec<String>,
}

#[derive(Serialize)]
pub struct SignResponse {
    /// Same order as asked; null for addresses that can't be shown.
    urls: Vec<Option<String>>,
}

/// `POST /api/media/sign {"urls": [...]}`: proxied addresses for remote
/// pictures the client found itself (signed-in people only; up to 50).
pub async fn sign_urls(
    AuthUser(user): AuthUser,
    Json(req): Json<SignRequest>,
) -> AppResult<Json<SignResponse>> {
    if req.urls.len() > 50 {
        return Err(AppError::BadRequest("Up to 50 addresses at once.".into()));
    }
    if crate::security::get().rate_limits
        && !crate::security::limiter().allow(
            &format!("media-sign:{}", user.id),
            SIGN_REQUESTS_PER_USER,
            RATE_WINDOW,
        )
    {
        return Err(AppError::TooManyRequests("Slow down.".into()));
    }
    Ok(Json(SignResponse {
        urls: req.urls.iter().map(|u| proxied(u)).collect(),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn addr(s: &str) -> SocketAddr {
        SocketAddr::new(s.parse().unwrap(), 443)
    }

    #[test]
    fn signatures() {
        let u = "https://media.giphy.com/media/abc/giphy.gif";
        let s = sign(u);
        assert_eq!(s.len(), 24);
        assert!(verify(u, &s));
        assert!(!verify("https://media.giphy.com/media/abd/giphy.gif", &s));
        assert!(!verify(u, &s[..23]));
        assert!(!verify(u, ""));
        let mut wrong = s.clone().into_bytes();
        wrong[0] = if wrong[0] == b'A' { b'B' } else { b'A' };
        assert!(!verify(u, std::str::from_utf8(&wrong).unwrap()));
    }

    #[test]
    fn proxied_addresses_round_trip() {
        let u = "https://img.example/a b.png?x=1&y=ä#frag";
        let p = proxied(u).unwrap();
        assert!(p.starts_with(PREFIX), "{p}");
        assert!(!p.contains("https://"), "{p}");
        assert_eq!(original(&p), u);
        // Local paths stay; protocol-relative and scripts go.
        assert_eq!(
            proxied("/files/abc/x.png").as_deref(),
            Some("/files/abc/x.png")
        );
        assert_eq!(proxied("//evil.example/x.png"), None);
        assert_eq!(proxied("javascript:alert(1)"), None);
        assert_eq!(proxied("data:image/png;base64,AAAA"), None);
        assert_eq!(proxied(" "), None);
        // A forged signature isn't undone.
        let forged = format!("{PREFIX}AAAAAAAAAAAAAAAAAAAAAAAA?u=https%3A%2F%2Fx.example%2F");
        assert_eq!(original(&forged), forged);
        assert_eq!(
            original("https://x.example/a.png"),
            "https://x.example/a.png"
        );
    }

    #[test]
    fn embeds_only_carry_local_pictures() {
        let mut e = Embed {
            url: "https://www.youtube.com/watch?v=dQw4w9WgXcQ".into(),
            kind: "link".into(),
            author_icon_url: Some("https://cdn.example/icon.png".into()),
            thumbnail_url: Some("javascript:x".into()),
            ..Default::default()
        };
        embed_for_client(&mut e);
        assert_eq!(e.url, "https://www.youtube.com/watch?v=dQw4w9WgXcQ");
        let img = e.image_url.clone().unwrap();
        assert!(
            img.starts_with(PREFIX) && img.contains("i.ytimg.com"),
            "{img}"
        );
        assert!(e.author_icon_url.as_deref().unwrap().starts_with(PREFIX));
        assert_eq!(e.thumbnail_url, None);
        embed_for_storage(&mut e);
        assert_eq!(
            e.author_icon_url.as_deref(),
            Some("https://cdn.example/icon.png")
        );
    }

    #[test]
    fn youtube_ids() {
        for u in [
            "https://www.youtube.com/watch?v=dQw4w9WgXcQ",
            "https://youtu.be/dQw4w9WgXcQ?t=3",
            "https://m.youtube.com/shorts/dQw4w9WgXcQ",
            "https://www.youtube-nocookie.com/embed/dQw4w9WgXcQ",
        ] {
            assert_eq!(youtube_id(u).as_deref(), Some("dQw4w9WgXcQ"), "{u}");
        }
        for u in [
            "https://www.youtube.com/watch?v=short",
            "https://evil.example/watch?v=dQw4w9WgXcQ",
            "https://youtube.com.evil.example/watch?v=dQw4w9WgXcQ",
            "https://www.youtube.com/channel/dQw4w9WgXcQ",
        ] {
            assert_eq!(youtube_id(u), None, "{u}");
        }
    }

    #[test]
    fn address_rules() {
        let ok = |s: &str| check_url(&Url::parse(s).unwrap(), false);
        assert!(ok("https://img.example/a.png").is_ok());
        assert!(ok("https://img.example:443/a.png").is_ok());
        assert!(ok("http://img.example/a.png").is_err());
        assert!(ok("ftp://img.example/a.png").is_err());
        assert!(ok("https://img.example:8443/a.png").is_err());
        assert!(ok("https://img.example:22/a.png").is_err());
        assert!(ok("https://user@img.example/a.png").is_err());
        assert!(ok("https://user:pw@img.example/a.png").is_err());
        assert!(ok("file:///etc/passwd").is_err());
        // Trusted origins (owner-configured) may use http and another port.
        assert!(check_url(
            &Url::parse("http://127.0.0.1:8099/icons/a.jpg").unwrap(),
            true
        )
        .is_ok());
        assert!(check_url(&Url::parse("http://u:p@127.0.0.1:8099/").unwrap(), true).is_err());
        let trusted = vec!["http://127.0.0.1:8099".to_string()];
        assert!(is_trusted(
            &Url::parse("http://127.0.0.1:8099/x").unwrap(),
            &trusted
        ));
        assert!(!is_trusted(
            &Url::parse("http://127.0.0.1:8098/x").unwrap(),
            &trusted
        ));
        assert!(!is_trusted(
            &Url::parse("https://127.0.0.1:8099/x").unwrap(),
            &trusted
        ));
    }

    #[test]
    fn private_addresses_are_refused() {
        for a in [
            "127.0.0.1",
            "10.1.2.3",
            "172.16.0.1",
            "192.168.1.1",
            "169.254.169.254", // cloud metadata
            "100.64.0.1",      // CGNAT
            "0.0.0.0",
            "224.0.0.1",
            "255.255.255.255",
            "192.0.2.1",
            "198.18.0.1",
            "::1",
            "::",
            "fc00::1",
            "fd12:3456::1",
            "fe80::1",
            "ff02::1",
            "::ffff:10.0.0.1",
            "::ffff:127.0.0.1",
            "64:ff9b::7f00:1",
            "2002:7f00:1::",
            "2001:db8::1",
        ] {
            assert!(check_addrs(&[addr(a)]).is_err(), "{a} should be refused");
        }
        assert!(check_addrs(&[addr("93.184.216.34")]).is_ok());
        assert!(check_addrs(&[addr("2606:4700::1111")]).is_ok());
        // One bad address among good ones is enough to refuse.
        assert!(check_addrs(&[addr("93.184.216.34"), addr("10.0.0.1")]).is_err());
        assert!(check_addrs(&[]).is_err());
    }

    #[tokio::test]
    async fn literal_private_hosts_and_redirect_hops_are_refused() {
        // Each hop goes through resolve(): a redirect to any of these fails the same way.
        for u in [
            "https://127.0.0.1/a.png",
            "https://[::1]/a.png",
            "https://10.0.0.1/a.png",
            "https://169.254.169.254/latest/meta-data",
            "https://[fd00::1]/a.png",
            "https://localhost/a.png",
        ] {
            let r = resolve(&Url::parse(u).unwrap(), &[]).await;
            assert!(
                matches!(r, Err(Refusal::Destination(_))),
                "{u}: {:?}",
                r.map(|x| x.1)
            );
        }
    }

    #[test]
    fn types_from_first_bytes() {
        assert_eq!(sniff(b"\x89PNG\r\n\x1a\n0000000000"), Some("image/png"));
        assert_eq!(sniff(b"\xff\xd8\xff\xe0000000000000"), Some("image/jpeg"));
        assert_eq!(sniff(b"GIF89a0000000000"), Some("image/gif"));
        assert_eq!(sniff(b"RIFF0000WEBPVP8 "), Some("image/webp"));
        assert_eq!(sniff(b"\0\0\0\x20ftypisom0000"), Some("video/mp4"));
        assert_eq!(sniff(b"\0\0\0\x20ftypavif0000"), Some("image/avif"));
        assert_eq!(sniff(b"\x1a\x45\xdf\xa30000000000"), Some("video/webm"));
        assert_eq!(sniff(b"<svg xmlns=\"http://www.w3.org/2000/svg\">"), None);
        assert_eq!(sniff(b"<!doctype html><html>"), None);
        assert_eq!(sniff(b"<?xml version=\"1.0\"?>"), None);
        assert!(!upstream_type_ok("image/svg+xml"));
        assert!(!upstream_type_ok("text/html; charset=utf-8"));
        assert!(upstream_type_ok("image/png"));
        assert!(upstream_type_ok("video/mp4"));
        assert!(upstream_type_ok(""));
        assert_eq!(cap_for("image/png"), MAX_IMAGE_BYTES);
        assert_eq!(cap_for("image/gif"), MAX_ANIMATED_BYTES);
    }

    #[test]
    fn ranges() {
        assert_eq!(parse_range("bytes=0-99", 1000), Some(Ok((0, 99))));
        assert_eq!(parse_range("bytes=900-", 1000), Some(Ok((900, 999))));
        assert_eq!(parse_range("bytes=-100", 1000), Some(Ok((900, 999))));
        assert_eq!(parse_range("bytes=0-5000", 1000), Some(Ok((0, 999))));
        assert_eq!(parse_range("bytes=1000-", 1000), Some(Err(())));
        assert_eq!(parse_range("bytes=5-1", 1000), Some(Err(())));
        assert_eq!(parse_range("bytes=0-1,5-6", 1000), None);
        assert_eq!(parse_range("items=0-1", 1000), None);
    }
}
