//! Disk space: what's stored, how fast it grows, alerts for the site owner,
//! and a safety stop so a full disk never takes the whole server down.
//!
//! Outhouse keeps no per-outhouse quotas and never deletes anyone's files to
//! make room (like Discord). This is about seeing what's there in time:
//!
//! - **Numbers** (Server status → Storage, site owner only): the disk that
//!   holds UPLOAD_DIR (statvfs), the database, everything uploaded (summed
//!   from the database tables, not by walking the folder; worked out every
//!   10 minutes), the media proxy's cache, backups (from backup.sh's status
//!   file), growth in the last 7 / 30 days and when the disk fills at that
//!   rate. The biggest outhouses and people are a separate, logged look.
//! - **Alerts**: free space under `STORAGE_WARN_PCT` (20%) or
//!   `STORAGE_WARN_GB` (10 GB), then under `STORAGE_CRIT_PCT` (10%) or
//!   `STORAGE_CRIT_GB` (7 GB), whichever comes first, and when uploads pause:
//!   one alert per crossing (push, the deploy kit's ntfy / webhook and email
//!   to the site owner), logged, re-armed once it has recovered (with a
//!   little margin, so it doesn't flap).
//! - **Safety stop**: under `STORAGE_MIN_FREE_GB` (5 GB) free, new uploads
//!   get 507 with a friendly message; messages, voice and everything else
//!   carry on. Safety evidence, police hand-over packages and backups are
//!   never stopped. The media proxy stops adding to its cache and trims it.
//!   The check reads a cached statvfs (every 30 s, and after big writes).

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use axum::extract::State;
use axum::Json;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::auth::AuthUser;
use crate::error::{AppError, AppResult};
use crate::state::AppState;

const GB: u64 = 1024 * 1024 * 1024;
const DISK_EVERY: Duration = Duration::from_secs(30);
const USAGE_EVERY: Duration = Duration::from_secs(10 * 60);
/// A write this big refreshes the disk reading straight away.
const BIG_WRITE: u64 = 16 * 1024 * 1024;

pub const PAUSED_MESSAGE: &str =
    "The server is nearly out of space, so uploads are paused for now. Messages still work.";

// ---------- settings ----------

#[derive(Debug, Clone, Serialize)]
pub struct Settings {
    pub warn_pct: f64,
    pub crit_pct: f64,
    pub warn_gb: f64,
    pub crit_gb: f64,
    pub min_free_gb: f64,
}

fn env_f(name: &str, default: f64) -> f64 {
    std::env::var(name)
        .ok()
        .and_then(|v| v.trim().parse::<f64>().ok())
        .filter(|v| v.is_finite() && *v >= 0.0)
        .unwrap_or(default)
}

pub fn settings() -> &'static Settings {
    static S: OnceLock<Settings> = OnceLock::new();
    S.get_or_init(|| Settings {
        warn_pct: env_f("STORAGE_WARN_PCT", 20.0).min(100.0),
        crit_pct: env_f("STORAGE_CRIT_PCT", 10.0).min(100.0),
        warn_gb: env_f("STORAGE_WARN_GB", 10.0),
        crit_gb: env_f("STORAGE_CRIT_GB", 7.0),
        min_free_gb: env_f("STORAGE_MIN_FREE_GB", 5.0),
    })
}

fn test_hooks() -> bool {
    std::env::var("OUTHOUSE_TEST_HOOKS").ok().as_deref() == Some("1")
}

// ---------- the disk ----------

#[derive(Debug, Clone, Copy, Serialize, PartialEq)]
pub struct Disk {
    pub total_bytes: u64,
    /// Space this server can still use (statvfs f_bavail).
    pub free_bytes: u64,
    pub used_bytes: u64,
}

impl Disk {
    pub fn free_pct(&self) -> f64 {
        if self.total_bytes == 0 {
            return 100.0;
        }
        self.free_bytes as f64 * 100.0 / self.total_bytes as f64
    }
    fn free_gb(&self) -> f64 {
        self.free_bytes as f64 / GB as f64
    }
}

/// statvfs for the filesystem holding `dir`.
pub fn statvfs(dir: &Path) -> Option<Disk> {
    use std::os::unix::ffi::OsStrExt;
    let path = std::ffi::CString::new(dir.as_os_str().as_bytes()).ok()?;
    let mut s: libc::statvfs = unsafe { std::mem::zeroed() };
    // SAFETY: a NUL-terminated path and a zeroed struct for the kernel to fill.
    let rc = unsafe { libc::statvfs(path.as_ptr(), &mut s) };
    if rc != 0 {
        return None;
    }
    let frsize = if s.f_frsize > 0 {
        s.f_frsize
    } else {
        s.f_bsize
    } as u64;
    let total = s.f_blocks as u64 * frsize;
    let free_all = s.f_bfree as u64 * frsize;
    let avail = s.f_bavail as u64 * frsize;
    Some(Disk {
        total_bytes: total,
        free_bytes: avail,
        used_bytes: total.saturating_sub(free_all),
    })
}

struct DiskState {
    dir: PathBuf,
    reading: Option<Disk>,
    at: Option<Instant>,
    /// Test hook: (total, free) instead of the real disk.
    fake: Option<(u64, u64)>,
}

fn disk_state() -> &'static Mutex<DiskState> {
    static D: OnceLock<Mutex<DiskState>> = OnceLock::new();
    D.get_or_init(|| {
        Mutex::new(DiskState {
            dir: PathBuf::from("uploads"),
            reading: None,
            at: None,
            fake: None,
        })
    })
}

static PAUSED: AtomicBool = AtomicBool::new(false);
static WRITTEN_SINCE: AtomicU64 = AtomicU64::new(0);

fn with_fake(real: Option<Disk>, fake: Option<(u64, u64)>) -> Option<Disk> {
    match fake {
        Some((total, free)) => Some(Disk {
            total_bytes: total,
            free_bytes: free.min(total),
            used_bytes: total.saturating_sub(free),
        }),
        None => real,
    }
}

/// Reads the disk now (a blocking syscall: call from a blocking task) and
/// updates the cached reading and the upload pause.
fn refresh_disk_blocking() -> Option<Disk> {
    let (dir, fake) = {
        let d = disk_state().lock().expect("disk lock");
        (d.dir.clone(), d.fake)
    };
    let real = if fake.is_some() { None } else { statvfs(&dir) };
    let reading = with_fake(real, fake);
    let mut d = disk_state().lock().expect("disk lock");
    if reading.is_some() || d.at.is_none() {
        d.reading = reading;
    }
    d.at = Some(Instant::now());
    let r = d.reading;
    drop(d);
    WRITTEN_SINCE.store(0, Ordering::Relaxed);
    PAUSED.store(
        r.is_some_and(|r| r.free_gb() < settings().min_free_gb),
        Ordering::Relaxed,
    );
    r
}

pub async fn refresh_disk() -> Option<Disk> {
    tokio::task::spawn_blocking(refresh_disk_blocking)
        .await
        .ok()
        .flatten()
}

/// The latest disk reading (at most ~30 s old).
pub fn disk() -> Option<Disk> {
    disk_state().lock().expect("disk lock").reading
}

/// Are uploads paused (free space under STORAGE_MIN_FREE_GB)?
pub fn uploads_paused() -> bool {
    PAUSED.load(Ordering::Relaxed)
}

/// Refuses a new upload while the disk is nearly full (507). Messages,
/// voice and everything else don't call this.
pub fn check_upload_space() -> AppResult<()> {
    if uploads_paused() {
        return Err(AppError::InsufficientStorage(PAUSED_MESSAGE.into()));
    }
    Ok(())
}

/// After saving a file: big writes (or many small ones) refresh the
/// reading at once instead of waiting for the next 30 s tick.
pub fn note_written(bytes: u64) {
    let total = WRITTEN_SINCE.fetch_add(bytes, Ordering::Relaxed) + bytes;
    if total >= BIG_WRITE {
        WRITTEN_SINCE.store(0, Ordering::Relaxed);
        tokio::spawn(async {
            refresh_disk().await;
        });
    }
}

// ---------- alert levels ----------

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Level {
    Ok,
    Warn,
    Crit,
    /// Uploads paused.
    Stop,
}

impl Level {
    pub fn as_str(self) -> &'static str {
        match self {
            Level::Ok => "ok",
            Level::Warn => "warn",
            Level::Crit => "crit",
            Level::Stop => "stop",
        }
    }
    fn parse(s: &str) -> Level {
        match s {
            "warn" => Level::Warn,
            "crit" => Level::Crit,
            "stop" => Level::Stop,
            _ => Level::Ok,
        }
    }
}

/// The level for a reading; `margin` raises every threshold (used to
/// decide whether things have recovered, so a level doesn't flap).
pub fn level_for(d: &Disk, s: &Settings, margin: bool) -> Level {
    let (pct_m, gb_m) = if margin { (2.0, 1.0) } else { (0.0, 0.0) };
    let pct = d.free_pct();
    let gb = d.free_gb();
    if gb < s.min_free_gb + gb_m {
        Level::Stop
    } else if pct < s.crit_pct + pct_m || gb < s.crit_gb + gb_m {
        Level::Crit
    } else if pct < s.warn_pct + pct_m || gb < s.warn_gb + gb_m {
        Level::Warn
    } else {
        Level::Ok
    }
}

/// The next stored level: worse straight away; better only once the
/// reading clears the thresholds with the margin.
pub fn next_level(old: Level, d: &Disk, s: &Settings) -> Level {
    let now = level_for(d, s, false);
    if now >= old {
        return now;
    }
    level_for(d, s, true).min(old).max(now)
}

fn level_text(level: Level, d: &Disk) -> (String, String) {
    let free = fmt_bytes(d.free_bytes);
    let pct = format!("{:.0}%", d.free_pct());
    let s = settings();
    match level {
        Level::Ok => (
            "Disk space is fine again".into(),
            format!("The server has {free} free ({pct}) again."),
        ),
        Level::Warn => (
            "Disk space is getting low".into(),
            format!("The server has {free} free ({pct}). Nothing is affected yet; have a look at Server status → Storage."),
        ),
        Level::Crit => (
            "Disk space is very low".into(),
            format!(
                "The server has only {free} free ({pct}). Below {} GB, new uploads pause (messages keep working). Free up space or add a bigger disk soon.",
                s.min_free_gb
            ),
        ),
        Level::Stop => (
            "Uploads are paused: the disk is nearly full".into(),
            format!(
                "The server has only {free} free ({pct}), under {} GB, so new uploads are paused. Messages, voice and everything else still work. Free up space or add a bigger disk; uploads start again on their own.",
                s.min_free_gb
            ),
        ),
    }
}

pub fn fmt_bytes(b: u64) -> String {
    let b = b as f64;
    if b >= GB as f64 {
        format!("{:.1} GB", b / GB as f64)
    } else if b >= 1024.0 * 1024.0 {
        format!("{:.0} MB", b / 1024.0 / 1024.0)
    } else if b >= 1024.0 {
        format!("{:.0} KB", b / 1024.0)
    } else {
        format!("{b:.0} B")
    }
}

/// The current stored level (for banners).
static LEVEL: Mutex<Level> = Mutex::new(Level::Ok);

pub fn current_level() -> Level {
    *LEVEL.lock().expect("level lock")
}

/// For the SITE OWNER banner: None when all is well.
pub fn banner_json() -> Option<Value> {
    let level = current_level();
    let d = disk()?;
    if level == Level::Ok {
        return None;
    }
    let (title, body) = level_text(level, &d);
    Some(
        json!({ "level": level.as_str(), "title": title, "message": body, "uploads_paused": uploads_paused() }),
    )
}

/// Works out the level from the latest reading and, when it changed,
/// stores it, logs it and tells the owner (worse levels and recovery).
async fn check_level(st: &AppState) {
    let Some(d) = disk() else {
        return;
    };
    let stored: String =
        sqlx::query_scalar("SELECT storage_alert_level FROM site_settings WHERE id = 1")
            .fetch_optional(&st.db)
            .await
            .ok()
            .flatten()
            .unwrap_or_else(|| "ok".into());
    let old = Level::parse(&stored);
    let new = next_level(old, &d, settings());
    *LEVEL.lock().expect("level lock") = new;
    if new == old {
        return;
    }
    // Only one server makes the change (and sends the alert).
    let changed = sqlx::query(
        "UPDATE site_settings SET storage_alert_level = $1 WHERE id = 1 AND storage_alert_level = $2",
    )
    .bind(new.as_str())
    .bind(old.as_str())
    .execute(&st.db)
    .await
    .map(|r| r.rows_affected() == 1)
    .unwrap_or(false);
    if !changed {
        return;
    }
    let (title, body) = level_text(new, &d);
    let action = match new {
        Level::Ok => "storage_recovered",
        Level::Warn if old > Level::Warn => "storage_recovered",
        Level::Warn => "storage_warning",
        Level::Crit if old > Level::Crit => "storage_recovered",
        Level::Crit => "storage_critical",
        Level::Stop => "storage_uploads_paused",
    };
    tracing::warn!(
        from = old.as_str(),
        to = new.as_str(),
        free = d.free_bytes,
        "disk space level changed"
    );
    crate::api::safety::log_action(
        st,
        None,
        action,
        None,
        None,
        format!(
            "{title}: {} free of {} ({:.1}%)",
            fmt_bytes(d.free_bytes),
            fmt_bytes(d.total_bytes),
            d.free_pct()
        ),
    )
    .await;
    // Alerts: getting worse, or all clear. (Easing from very low to low
    // re-arms the alert quietly.)
    if new > old || new == Level::Ok {
        alert_owner(st, &title, &body).await;
    }
    if old == Level::Stop {
        tracing::info!("uploads resumed: there's enough disk space again");
    }
}

/// Push, the deploy kit's ntfy / webhook (like healthcheck.sh) and email to
/// every site owner.
async fn alert_owner(st: &AppState, title: &str, body: &str) {
    let payload = json!({
        "title": title,
        "body": body,
        "kind": "safety",
        "guild_id": "0",
        "channel_id": "storage",
        "tag": "storage-alert",
        "url": "/app?site=status",
    });
    let owners = crate::api::safety::site_owner_ids(&st.db)
        .await
        .unwrap_or_default();
    for &owner in &owners {
        if let Err(e) = crate::push::send_to_user(st, owner, &payload).await {
            tracing::warn!(error = %e, "storage alert push failed");
        }
    }
    crate::api::safety::external_alert(st, &format!("Outhouse: {title}"), body).await;
    let emails: Vec<String> = sqlx::query_scalar(
        "SELECT email FROM users WHERE id = ANY($1) AND email IS NOT NULL AND email <> ''",
    )
    .bind(&owners)
    .fetch_all(&st.db)
    .await
    .unwrap_or_default();
    let link = crate::mail::link("/app?site=status");
    for to in emails {
        crate::mail::queue(crate::mail::compose(
            &to,
            &format!("Outhouse: {title}"),
            &[
                body.to_string(),
                "Server status → Storage shows what's using the space. Outhouse never deletes people's files to make room.".into(),
            ],
            link.as_deref().map(|l| ("Open Server status", l)),
            crate::mail::FOOTER,
        ));
    }
}

// ---------- what's stored ----------

#[derive(Debug, Clone, Default, Serialize)]
pub struct Usage {
    pub uploads_bytes: i64,
    pub uploads_files: i64,
    /// By kind: message, draft, profile, emoji, sticker, sound, personal_sound, evidence.
    pub by_kind: Vec<(String, i64)>,
    pub dm_bytes: i64,
    pub added_7d: i64,
    pub added_30d: i64,
    pub db_bytes: Option<i64>,
    pub computed_at: Option<chrono::DateTime<chrono::Utc>>,
}

fn usage_cache() -> &'static Mutex<Option<(Instant, Usage)>> {
    static U: OnceLock<Mutex<Option<(Instant, Usage)>>> = OnceLock::new();
    U.get_or_init(|| Mutex::new(None))
}

/// Every stored file once (forwarded messages share files), with what it's
/// for, when it came and whose outhouse / person it counts towards.
const FILES_SQL: &str = "
    SELECT a.storage_key AS key, a.size AS size, m.created_at AS created_at, 'message' AS kind,
           c.guild_id AS guild_id, m.author_id AS user_id
      FROM attachments a JOIN messages m ON m.id = a.message_id JOIN channels c ON c.id = m.channel_id
    UNION ALL SELECT storage_key, size, created_at, 'draft', NULL, user_id FROM message_drafts
    UNION ALL SELECT p.storage_key, COALESCE(p.size, 0), p.created_at, 'profile', g.id, p.user_id
      FROM profile_files p LEFT JOIN guilds g ON g.icon_key = p.storage_key OR g.banner_key = p.storage_key
    UNION ALL SELECT storage_key, COALESCE(size, 0), created_at, 'emoji', guild_id, creator_id FROM emojis
    UNION ALL SELECT storage_key, COALESCE(size, 0), created_at, 'sticker', guild_id, creator_id FROM stickers
    UNION ALL SELECT storage_key, size, created_at, 'sound', guild_id, creator_id FROM sounds
    UNION ALL SELECT storage_key, size, created_at, 'personal_sound', NULL, user_id FROM user_sounds
    UNION ALL SELECT storage_key, size, NULL, 'evidence', NULL, NULL FROM report_files";

async fn compute_usage(st: &AppState) -> anyhow::Result<Usage> {
    backfill_sizes(st).await;
    let sql = format!(
        "WITH files AS ({FILES_SQL}),
              uniq AS (SELECT key, max(size) AS size, min(created_at) AS created_at FROM files GROUP BY key)
         SELECT COALESCE(sum(size), 0)::bigint, count(*),
                COALESCE(sum(size) FILTER (WHERE created_at > now() - interval '7 days'), 0)::bigint,
                COALESCE(sum(size) FILTER (WHERE created_at > now() - interval '30 days'), 0)::bigint
           FROM uniq"
    );
    let (total, files, d7, d30): (i64, i64, i64, i64) =
        sqlx::query_as(&sql).fetch_one(&st.db).await?;
    let by_kind: Vec<(String, i64)> = sqlx::query_as(&format!(
        "WITH files AS ({FILES_SQL}),
              one AS (SELECT DISTINCT ON (key) key, kind, size FROM files
                      ORDER BY key, CASE kind WHEN 'evidence' THEN 1 ELSE 0 END, kind)
         SELECT kind, COALESCE(sum(size), 0)::bigint FROM one GROUP BY kind ORDER BY 2 DESC"
    ))
    .fetch_all(&st.db)
    .await?;
    let dm: i64 = sqlx::query_scalar(&format!(
        "WITH files AS ({FILES_SQL})
         SELECT COALESCE(sum(size), 0)::bigint FROM (SELECT DISTINCT key, size FROM files WHERE guild_id = 0) x"
    ))
    .fetch_one(&st.db)
    .await?;
    let db_bytes: Option<i64> = sqlx::query_scalar("SELECT pg_database_size(current_database())")
        .fetch_one(&st.db)
        .await
        .ok();
    Ok(Usage {
        uploads_bytes: total,
        uploads_files: files,
        by_kind,
        dm_bytes: dm,
        added_7d: d7,
        added_30d: d30,
        db_bytes,
        computed_at: Some(chrono::Utc::now()),
    })
}

/// Rows from before sizes were saved for avatars, emoji and stickers
/// (migration 0054): sizes from the files on disk, a batch at a time.
async fn backfill_sizes(st: &AppState) {
    for table in ["profile_files", "emojis", "stickers"] {
        let keys: Vec<String> = sqlx::query_scalar(&format!(
            "SELECT storage_key FROM {table} WHERE size IS NULL LIMIT 2000"
        ))
        .fetch_all(&st.db)
        .await
        .unwrap_or_default();
        for key in keys {
            if !key.bytes().all(|b| b.is_ascii_alphanumeric()) {
                continue;
            }
            let size = tokio::fs::metadata(st.config.upload_dir.join(&key))
                .await
                .map(|m| m.len() as i64)
                .unwrap_or(0);
            let _ = sqlx::query(&format!(
                "UPDATE {table} SET size = $2 WHERE storage_key = $1"
            ))
            .bind(&key)
            .bind(size)
            .execute(&st.db)
            .await;
        }
    }
}

async fn usage(st: &AppState, fresh: bool) -> Option<Usage> {
    {
        let c = usage_cache().lock().expect("usage lock");
        if let Some((at, u)) = c.as_ref() {
            if !fresh && at.elapsed() < USAGE_EVERY {
                return Some(u.clone());
            }
        }
    }
    match compute_usage(st).await {
        Ok(u) => {
            *usage_cache().lock().expect("usage lock") = Some((Instant::now(), u.clone()));
            Some(u)
        }
        Err(e) => {
            tracing::warn!(error = %e, "couldn't add up stored files");
            usage_cache()
                .lock()
                .expect("usage lock")
                .as_ref()
                .map(|(_, u)| u.clone())
        }
    }
}

/// Bytes a day (the faster of the last 7 and 30 days' averages).
pub fn daily_rate(added_7d: i64, added_30d: i64) -> f64 {
    (added_7d.max(0) as f64 / 7.0).max(added_30d.max(0) as f64 / 30.0)
}

/// Months until `free` is used up at `per_day` (None: not growing).
pub fn months_left(free: u64, per_day: f64) -> Option<f64> {
    (per_day >= 1.0).then(|| free as f64 / per_day / 30.44)
}

// ---------- background ----------

/// Reads the disk every 30 s (levels, alerts, the upload pause, the media
/// cache) and adds up what's stored every 10 minutes.
pub fn spawn_monitor(st: AppState) {
    {
        let mut d = disk_state().lock().expect("disk lock");
        d.dir = st.config.upload_dir.clone();
        if test_hooks() {
            let total = env_f("STORAGE_FAKE_TOTAL_GB", 0.0);
            let free = std::env::var("STORAGE_FAKE_FREE_GB")
                .ok()
                .and_then(|v| v.trim().parse::<f64>().ok());
            if let Some(free) = free {
                let total = if total > 0.0 { total } else { 100.0 };
                d.fake = Some(((total * GB as f64) as u64, (free * GB as f64) as u64));
            }
        }
    }
    refresh_disk_blocking();
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(DISK_EVERY);
        let mut last_usage: Option<Instant> = None;
        loop {
            tick.tick().await;
            tick_once(&st).await;
            if last_usage.is_none_or(|t| t.elapsed() >= USAGE_EVERY) {
                last_usage = Some(Instant::now());
                usage(&st, true).await;
            }
        }
    });
}

async fn tick_once(st: &AppState) {
    refresh_disk().await;
    check_level(st).await;
    crate::media_proxy::set_low_space(current_level() >= Level::Crit).await;
}

// ---------- HTTP ----------

/// `GET /api/safety/storage` (site owner): disk, database, uploads, caches,
/// backups, growth and the alert level. No names.
pub async fn status(
    State(st): State<AppState>,
    AuthUser(user): AuthUser,
) -> AppResult<Json<Value>> {
    crate::api::safety::require_owner(&st, &user).await?;
    Ok(Json(status_json(&st).await))
}

pub async fn status_json(st: &AppState) -> Value {
    let d = disk();
    let u = usage(st, false).await.unwrap_or_default();
    let media = crate::media_proxy::status_json().await;
    let backup = crate::api::audit::read_backup_status().await;
    let per_day = daily_rate(u.added_7d, u.added_30d);
    let s = settings();
    let level = current_level();
    json!({
        "disk": d.map(|d| json!({
            "total_bytes": d.total_bytes,
            "used_bytes": d.used_bytes,
            "free_bytes": d.free_bytes,
            "free_pct": (d.free_pct() * 10.0).round() / 10.0,
        })),
        "level": level.as_str(),
        "banner": banner_json(),
        "uploads_paused": uploads_paused(),
        "thresholds": s,
        "database_bytes": u.db_bytes,
        "uploads": {
            "bytes": u.uploads_bytes,
            "files": u.uploads_files,
            "by_kind": u.by_kind.iter().map(|(k, b)| json!({ "kind": k, "bytes": b })).collect::<Vec<_>>(),
            "dm_bytes": u.dm_bytes,
            "computed_at": u.computed_at,
        },
        "media_cache": {
            "bytes": media["cache_bytes"],
            "limit_bytes": media["cache_limit_bytes"],
            "files": media["cache_files"],
            "max_age_days": media["max_age_days"],
            "paused": crate::media_proxy::low_space(),
        },
        "backups": backup.as_ref().map(|b| json!({
            "last_size": b.size,
            "last_time": b.time,
            "dir_bytes": b.dir_bytes,
            "kept": b.kept,
        })),
        "growth": {
            "added_7d": u.added_7d,
            "added_30d": u.added_30d,
            "per_day": per_day.round() as i64,
            "months_until_full": d.and_then(|d| months_left(d.free_bytes, per_day)).map(|m| (m * 10.0).round() / 10.0),
            "months_until_paused": d.and_then(|d| months_left(d.free_bytes.saturating_sub((s.min_free_gb * GB as f64) as u64), per_day)).map(|m| (m * 10.0).round() / 10.0),
        },
        "photos": crate::photos::stats_json(),
    })
}

#[derive(sqlx::FromRow, Serialize)]
struct TopRow {
    #[serde(with = "outhouse_common::id::as_string")]
    id: i64,
    name: String,
    bytes: i64,
    files: i64,
}

/// `GET /api/safety/storage/top` (site owner): the 10 outhouses and 10
/// people with the most stored. Logged, like other looks at people.
pub async fn top(State(st): State<AppState>, AuthUser(user): AuthUser) -> AppResult<Json<Value>> {
    crate::api::safety::require_owner(&st, &user).await?;
    let outhouses: Vec<TopRow> = sqlx::query_as(&format!(
        "WITH files AS ({FILES_SQL}),
              per AS (SELECT DISTINCT key, guild_id, size FROM files WHERE guild_id IS NOT NULL AND guild_id <> 0)
         SELECT g.id, g.name, COALESCE(sum(per.size), 0)::bigint AS bytes, count(*) AS files
           FROM per JOIN guilds g ON g.id = per.guild_id
          GROUP BY g.id, g.name ORDER BY bytes DESC, g.id LIMIT 10"
    ))
    .fetch_all(&st.db)
    .await?;
    let people: Vec<TopRow> = sqlx::query_as(&format!(
        "WITH files AS ({FILES_SQL}),
              per AS (SELECT DISTINCT key, user_id, size FROM files WHERE user_id IS NOT NULL)
         SELECT u.id, u.username AS name, COALESCE(sum(per.size), 0)::bigint AS bytes, count(*) AS files
           FROM per JOIN users u ON u.id = per.user_id
          GROUP BY u.id, u.username ORDER BY bytes DESC, u.id LIMIT 10"
    ))
    .fetch_all(&st.db)
    .await?;
    crate::api::safety::log_action(
        &st,
        Some(user.id),
        "storage_top_view",
        None,
        None,
        "Looked at the biggest users of space (Server status → Storage)",
    )
    .await;
    Ok(Json(json!({ "outhouses": outhouses, "people": people })))
}

#[derive(Deserialize)]
pub struct FakeDisk {
    total_gb: Option<f64>,
    /// None: back to the real disk.
    free_gb: Option<f64>,
}

/// `POST /api/safety/storage/test-disk {"total_gb", "free_gb"}`: pretend
/// the disk looks like this, then check the levels at once. Only exists
/// with `OUTHOUSE_TEST_HOOKS=1` (the smoke test); a 404 otherwise.
pub async fn test_disk(
    State(st): State<AppState>,
    AuthUser(user): AuthUser,
    Json(req): Json<FakeDisk>,
) -> AppResult<Json<Value>> {
    if !test_hooks() {
        return Err(AppError::NotFound);
    }
    crate::api::safety::require_owner(&st, &user).await?;
    {
        let mut d = disk_state().lock().expect("disk lock");
        d.fake = req.free_gb.map(|free| {
            let total = req.total_gb.unwrap_or(100.0).max(free);
            ((total * GB as f64) as u64, (free * GB as f64) as u64)
        });
    }
    tick_once(&st).await;
    Ok(Json(status_json(&st).await))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn disk(total_gb: f64, free_gb: f64) -> Disk {
        Disk {
            total_bytes: (total_gb * GB as f64) as u64,
            free_bytes: (free_gb * GB as f64) as u64,
            used_bytes: ((total_gb - free_gb) * GB as f64) as u64,
        }
    }

    fn s() -> Settings {
        Settings {
            warn_pct: 20.0,
            crit_pct: 10.0,
            warn_gb: 10.0,
            crit_gb: 7.0,
            min_free_gb: 5.0,
        }
    }

    #[test]
    fn levels_use_whichever_threshold_comes_first() {
        assert_eq!(level_for(&disk(200.0, 100.0), &s(), false), Level::Ok);
        // 15% of a big disk (30 GB): warn by percentage.
        assert_eq!(level_for(&disk(200.0, 30.0), &s(), false), Level::Warn);
        // 9 GB of a small disk is still 22%: warn by size.
        assert_eq!(level_for(&disk(40.0, 9.0), &s(), false), Level::Warn);
        assert_eq!(level_for(&disk(200.0, 16.0), &s(), false), Level::Crit);
        assert_eq!(level_for(&disk(40.0, 6.5), &s(), false), Level::Crit);
        assert_eq!(level_for(&disk(200.0, 4.0), &s(), false), Level::Stop);
    }

    #[test]
    fn worse_at_once_better_with_a_margin() {
        let st = s();
        assert_eq!(next_level(Level::Ok, &disk(100.0, 15.0), &st), Level::Warn);
        assert_eq!(next_level(Level::Ok, &disk(100.0, 3.0), &st), Level::Stop);
        // Just over the line: stays where it was (no flapping).
        assert_eq!(
            next_level(Level::Warn, &disk(100.0, 20.5), &st),
            Level::Warn
        );
        assert_eq!(next_level(Level::Stop, &disk(100.0, 5.5), &st), Level::Stop);
        // Clearly better: recovers.
        assert_eq!(next_level(Level::Warn, &disk(100.0, 30.0), &st), Level::Ok);
        assert_eq!(
            next_level(Level::Stop, &disk(100.0, 12.0), &st),
            Level::Warn
        );
        assert_eq!(next_level(Level::Stop, &disk(100.0, 50.0), &st), Level::Ok);
    }

    #[test]
    fn growth_estimate() {
        let r = daily_rate(7 * GB as i64, 10 * GB as i64);
        assert!((r - GB as f64).abs() < 1.0);
        let m = months_left(61 * GB, r).unwrap();
        assert!((m - 2.0).abs() < 0.01, "{m}");
        assert_eq!(months_left(10 * GB, 0.0), None);
    }

    #[test]
    fn the_real_disk_reads() {
        let d = statvfs(Path::new("/")).unwrap();
        assert!(d.total_bytes > 0 && d.free_bytes <= d.total_bytes);
    }
}
