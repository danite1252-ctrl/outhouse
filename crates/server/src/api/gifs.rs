//! GIF search, proxied through the server so the API key stays secret.
//!
//! Uses Giphy (set GIPHY_API_KEY in .env; free keys at developers.giphy.com;
//! GIPHY_API_URL points somewhere else, e.g. a test stand-in). The browser
//! never talks to GIPHY: searches go through here and the pictures through
//! the media proxy (media_proxy.rs).
//! Google shut down the Tenor API in June 2026. Klipy is another option
//! that can be added behind the same endpoints.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use axum::extract::{Query, State};
use axum::Json;
use outhouse_common::models::Gif;
use serde::Deserialize;
use serde_json::Value;

use crate::auth::AuthUser;
use crate::error::{AppError, AppResult};
use crate::state::AppState;

#[derive(Deserialize)]
pub struct GifQuery {
    q: Option<String>,
}

/// How long a search (or trending) result is reused. Giphy's free keys allow
/// 100 calls an hour, so repeats come from memory instead.
const CACHE_TTL: Duration = Duration::from_secs(10 * 60);
/// Most different searches kept at once.
const CACHE_MAX_ENTRIES: usize = 500;

/// Recent Giphy results by normalised query ("" = trending).
#[derive(Default)]
struct GifCache {
    entries: HashMap<String, (Instant, Vec<Gif>)>,
}

impl GifCache {
    fn get(&mut self, key: &str, now: Instant) -> Option<Vec<Gif>> {
        match self.entries.get(key) {
            Some((at, gifs)) if now.duration_since(*at) < CACHE_TTL => Some(gifs.clone()),
            Some(_) => {
                self.entries.remove(key);
                None
            }
            None => None,
        }
    }

    fn put(&mut self, key: String, gifs: Vec<Gif>, now: Instant) {
        if self.entries.len() >= CACHE_MAX_ENTRIES && !self.entries.contains_key(&key) {
            self.entries
                .retain(|_, (at, _)| now.duration_since(*at) < CACHE_TTL);
            while self.entries.len() >= CACHE_MAX_ENTRIES {
                let oldest = self
                    .entries
                    .iter()
                    .min_by_key(|(_, (at, _))| *at)
                    .map(|(k, _)| k.clone());
                match oldest {
                    Some(k) => {
                        self.entries.remove(&k);
                    }
                    None => break,
                }
            }
        }
        self.entries.insert(key, (now, gifs));
    }
}

fn cache() -> &'static Mutex<GifCache> {
    static CACHE: OnceLock<Mutex<GifCache>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(GifCache::default()))
}

/// "  Leeroy   JENKINS " and "leeroy jenkins" are the same search.
fn normalise_query(q: &str) -> String {
    q.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
        .chars()
        .take(100)
        .collect()
}

fn parse_giphy(body: &Value) -> Vec<Gif> {
    let num = |v: &Value| -> u32 {
        v.as_str()
            .and_then(|s| s.parse().ok())
            .or_else(|| v.as_u64().map(|n| n as u32))
            .unwrap_or(0)
    };
    let text = |v: &Value| v.as_str().filter(|s| !s.is_empty()).map(str::to_string);
    body["data"]
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(|item| {
                    let images = &item["images"];
                    let preview = &images["fixed_width"];
                    let full = if images["downsized_medium"]["url"].is_string() {
                        &images["downsized_medium"]
                    } else {
                        &images["original"]
                    };
                    Some(Gif {
                        id: item["id"].as_str()?.to_string(),
                        title: item["title"].as_str().unwrap_or("").to_string(),
                        preview_url: preview["url"].as_str()?.to_string(),
                        url: full["url"].as_str()?.to_string(),
                        width: num(&preview["width"]),
                        height: num(&preview["height"]),
                        // Like Discord: the picker plays MP4 (or WebP), never
                        // the much bigger .gif when there's a choice.
                        preview_mp4: text(&preview["mp4"]),
                        preview_webp: text(&preview["webp"]),
                        still_url: text(&images["fixed_width_still"]["url"]),
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

/// `GET /api/gifs?q=...` (no `q` = trending).
pub async fn search(
    State(st): State<AppState>,
    AuthUser(_user): AuthUser,
    Query(query): Query<GifQuery>,
) -> AppResult<Json<Vec<Gif>>> {
    let key = st.config.giphy_api_key.as_deref().ok_or_else(|| {
        AppError::BadRequest("GIFs aren't set up yet: add GIPHY_API_KEY to .env.".into())
    })?;
    let q = normalise_query(query.q.as_deref().unwrap_or(""));
    let cached = cache()
        .lock()
        .expect("gif cache lock")
        .get(&q, Instant::now());
    if let Some(hit) = cached {
        return Ok(Json(for_client(hit)));
    }
    let request = if q.is_empty() {
        st.http
            .get(format!("{}/v1/gifs/trending", st.config.giphy_api_url))
            .query(&[("api_key", key), ("limit", "24"), ("rating", "pg-13")])
    } else {
        st.http
            .get(format!("{}/v1/gifs/search", st.config.giphy_api_url))
            .query(&[
                ("api_key", key),
                ("q", q.as_str()),
                ("limit", "24"),
                ("rating", "pg-13"),
            ])
    };
    let response = request
        .send()
        .await
        .map_err(|e| anyhow::anyhow!("GIF search failed: {e}"))?;
    if !response.status().is_success() {
        return Err(AppError::BadRequest(format!(
            "GIF search failed ({}). Check GIPHY_API_KEY.",
            response.status()
        )));
    }
    let body: Value = response
        .json()
        .await
        .map_err(|e| anyhow::anyhow!("reading GIF results: {e}"))?;
    let gifs = parse_giphy(&body);
    cache()
        .lock()
        .expect("gif cache lock")
        .put(q, gifs.clone(), Instant::now());
    Ok(Json(for_client(gifs)))
}

/// The picker's previews through the media proxy, so the browser never
/// contacts GIPHY (`url`, the GIF that gets posted, stays GIPHY's address: it
/// becomes the message's link, whose preview is proxied too).
fn for_client(gifs: Vec<Gif>) -> Vec<Gif> {
    let proxied = |v: Option<String>| v.and_then(|u| crate::media_proxy::proxied(&u));
    gifs.into_iter()
        .filter_map(|mut g| {
            g.preview_url = crate::media_proxy::proxied(&g.preview_url)?;
            g.preview_mp4 = proxied(g.preview_mp4.take());
            g.preview_webp = proxied(g.preview_webp.take());
            g.still_url = proxied(g.still_url.take());
            Some(g)
        })
        .collect()
}

// ---------- GIPHY links in messages: looping MP4 instead of .gif ----------

/// Where GIPHY's pictures can come from besides *.giphy.com: the origin of
/// `GIPHY_API_URL` when it's a stand-in (CI's ci/media_mock.py serves both).
fn extra_media_origin() -> Option<&'static str> {
    static O: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
    O.get_or_init(|| {
        let raw = std::env::var("GIPHY_API_URL").ok()?;
        let u = reqwest::Url::parse(raw.trim()).ok()?;
        let host = u.host_str()?.to_ascii_lowercase();
        if host == "giphy.com" || host.ends_with(".giphy.com") {
            return None;
        }
        Some(match u.port() {
            Some(p) => format!("{}://{host}:{p}", u.scheme()),
            None => format!("{}://{host}", u.scheme()),
        })
    })
    .as_deref()
}

fn giphy_id_ok(id: &str) -> bool {
    (5..=40).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_alphanumeric())
}

/// A GIPHY GIF's ID and where its renditions live, from a link to it:
/// `media*.giphy.com/media/[v1.…/]ID/<file>`, `i.giphy.com/ID.gif` or
/// `giphy.com/gifs/some-title-ID`.
pub fn giphy_gif(url: &str) -> Option<(String, String)> {
    let u = reqwest::Url::parse(url.trim()).ok()?;
    let host = u.host_str()?.to_ascii_lowercase();
    let origin = match u.port() {
        Some(p) => format!("{}://{host}:{p}", u.scheme()),
        None => format!("{}://{host}", u.scheme()),
    };
    let giphy = host == "giphy.com" || host.ends_with(".giphy.com");
    let stand_in = extra_media_origin() == Some(origin.as_str());
    if !giphy && !stand_in {
        return None;
    }
    let base = if giphy {
        "https://media.giphy.com".to_string()
    } else {
        origin
    };
    let segs: Vec<&str> = u.path_segments()?.filter(|s| !s.is_empty()).collect();
    let id = if let Some(i) = segs.iter().position(|s| *s == "media") {
        // media/ID/file or media/v1.xxx/ID/file
        let rest = &segs[i + 1..];
        match rest {
            [v, id, _file] if v.starts_with("v1.") => (*id).to_string(),
            [id, _file] => (*id).to_string(),
            _ => return None,
        }
    } else if let (true, [gifs, slug]) = (giphy, segs.as_slice()) {
        if *gifs != "gifs" && *gifs != "stickers" {
            return None;
        }
        slug.rsplit('-').next()?.to_string()
    } else if let (true, [file]) = (host == "i.giphy.com", segs.as_slice()) {
        file.split('.').next()?.to_string()
    } else {
        return None;
    };
    giphy_id_ok(&id).then_some((id, base))
}

/// A looping-video card for a GIPHY link (Discord's "gifv"): the MP4
/// (a fraction of the .gif's size) with the first frame as its poster. The
/// message keeps the GIPHY link; old messages are upgraded when read.
pub fn gifv_embed(url: &str) -> Option<outhouse_common::models::Embed> {
    let (id, base) = giphy_gif(url)?;
    Some(outhouse_common::models::Embed {
        url: url.to_string(),
        kind: "gifv".into(),
        site_name: Some("GIPHY".into()),
        image_url: Some(format!("{base}/media/{id}/giphy.mp4")),
        thumbnail_url: Some(format!("{base}/media/{id}/giphy_s.gif")),
        ..Default::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gif(id: &str) -> Gif {
        Gif {
            id: id.into(),
            title: String::new(),
            preview_url: String::new(),
            url: String::new(),
            width: 1,
            height: 1,
            preview_mp4: None,
            preview_webp: None,
            still_url: None,
        }
    }

    #[test]
    fn queries_are_normalised() {
        assert_eq!(normalise_query("  Leeroy   JENKINS "), "leeroy jenkins");
        assert_eq!(normalise_query(""), "");
    }

    #[test]
    fn cache_expires_and_stays_bounded() {
        let start = Instant::now();
        let mut c = GifCache::default();
        c.put("murloc".into(), vec![gif("a")], start);
        assert_eq!(
            c.get("murloc", start + Duration::from_secs(60)).unwrap()[0].id,
            "a"
        );
        assert!(c
            .get("murloc", start + CACHE_TTL + Duration::from_secs(1))
            .is_none());
        for i in 0..CACHE_MAX_ENTRIES + 20 {
            c.put(
                format!("q{i}"),
                vec![gif("x")],
                start + Duration::from_millis(i as u64),
            );
        }
        assert!(c.entries.len() <= CACHE_MAX_ENTRIES);
        // The oldest searches went first.
        assert!(c.get("q0", start + Duration::from_secs(1)).is_none());
        assert!(c
            .get(
                &format!("q{}", CACHE_MAX_ENTRIES + 19),
                start + Duration::from_secs(1)
            )
            .is_some());
    }

    #[test]
    fn parses_giphy_results() {
        let body = serde_json::json!({
            "data": [{
                "id": "abc",
                "title": "Leeroy",
                "images": {
                    "fixed_width": {"url": "https://media.giphy.com/a/200w.gif", "width": "200", "height": "150"},
                    "original": {"url": "https://media.giphy.com/a/giphy.gif"}
                }
            }]
        });
        let gifs = parse_giphy(&body);
        assert_eq!(gifs.len(), 1);
        assert_eq!(gifs[0].url, "https://media.giphy.com/a/giphy.gif");
        assert_eq!(gifs[0].width, 200);
        assert_eq!(gifs[0].preview_mp4, None);
        let body = serde_json::json!({
            "data": [{
                "id": "abc",
                "images": {
                    "fixed_width": {"url": "https://media.giphy.com/media/abc/200w.gif", "mp4": "https://media.giphy.com/media/abc/200w.mp4",
                                    "webp": "https://media.giphy.com/media/abc/200w.webp", "width": "200", "height": "150"},
                    "fixed_width_still": {"url": "https://media.giphy.com/media/abc/200w_s.gif"},
                    "downsized_medium": {"url": "https://media.giphy.com/media/abc/giphy-downsized-medium.gif"}
                }
            }]
        });
        let g = &parse_giphy(&body)[0];
        assert_eq!(
            g.preview_mp4.as_deref(),
            Some("https://media.giphy.com/media/abc/200w.mp4")
        );
        assert_eq!(
            g.preview_webp.as_deref(),
            Some("https://media.giphy.com/media/abc/200w.webp")
        );
        assert_eq!(
            g.still_url.as_deref(),
            Some("https://media.giphy.com/media/abc/200w_s.gif")
        );
        let out = for_client(vec![g.clone()]);
        assert!(out[0]
            .preview_mp4
            .as_deref()
            .unwrap()
            .starts_with("/api/media/"));
        assert!(out[0]
            .still_url
            .as_deref()
            .unwrap()
            .starts_with("/api/media/"));
    }

    #[test]
    fn giphy_links_become_looping_videos() {
        for (link, id) in [
            ("https://media.giphy.com/media/l0MYt5jPR6QX5pnqM/giphy.gif", "l0MYt5jPR6QX5pnqM"),
            ("https://media2.giphy.com/media/v1.Y2lkPTc5MGI3NjEx/l0MYt5jPR6QX5pnqM/giphy-downsized-medium.gif?cid=1&rid=giphy.gif", "l0MYt5jPR6QX5pnqM"),
            ("https://i.giphy.com/3o7aD2saalBwwftBIY.gif", "3o7aD2saalBwwftBIY"),
            ("https://giphy.com/gifs/cat-funny-xT9IgG50Fb7Mi0prBC", "xT9IgG50Fb7Mi0prBC"),
        ] {
            let e = gifv_embed(link).unwrap_or_else(|| panic!("{link}"));
            assert_eq!(e.kind, "gifv");
            assert_eq!(e.url, link);
            assert_eq!(e.image_url.unwrap(), format!("https://media.giphy.com/media/{id}/giphy.mp4"));
            assert_eq!(e.thumbnail_url.unwrap(), format!("https://media.giphy.com/media/{id}/giphy_s.gif"));
        }
        for other in [
            "https://example.com/media/abcdef/giphy.gif",
            "https://giphy.com/",
            "https://media.giphy.com/media/../x.gif",
            "not a link",
        ] {
            assert!(gifv_embed(other).is_none(), "{other}");
        }
    }
}
