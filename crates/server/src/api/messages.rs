//! Messages: history, send (with uploads), edit, delete, reactions, typing.

use std::collections::HashMap;

use axum::extract::{Multipart, Path, Query, State};
use axum::http::StatusCode;
use axum::Json;
use chrono::{DateTime, Utc};
use outhouse_common::gateway::ServerEvent;
use outhouse_common::models::{
    channel_kind, Attachment, Component, CreateMessageRequest, EditMessageRequest, Embed,
    EmbedField, ForwardInfo, Message, MessageInteraction, MessageRef, Poll, PollOption, Reaction,
    StickerRef, ThreadInfo, User, DM_GUILD,
};
use outhouse_common::permissions as p;
use serde::Deserialize;
use sqlx::types::Json as SqlJson;
use sqlx::PgPool;

use crate::auth::{self, AuthUser};
use crate::embeds;
use crate::error::{AppError, AppResult};
use crate::perms::{channel_access, ChannelAccess};
use crate::state::{AppState, Audience};

pub const MAX_FILES: usize = 10;
pub const MAX_FILE_BYTES: usize = 25 * 1024 * 1024;
pub(crate) const KEY_ALPHABET: &[u8] = b"abcdefghijkmnopqrstuvwxyzABCDEFGHJKLMNPQRSTUVWXYZ23456789";

// ---- Loading -----------------------------------------------------------

#[derive(sqlx::FromRow)]
pub(crate) struct MessageRow {
    id: i64,
    channel_id: i64,
    author_id: i64,
    author_username: String,
    author_display_name: String,
    author_avatar_url: Option<String>,
    author_bot: bool,
    content: String,
    created_at: DateTime<Utc>,
    edited_at: Option<DateTime<Utc>>,
    reply_to_id: Option<i64>,
    interaction: Option<SqlJson<MessageInteraction>>,
    pinned_at: Option<DateTime<Utc>>,
    thread_id: Option<i64>,
    components: Option<SqlJson<Vec<Component>>>,
    filtered: bool,
    sticker: Option<SqlJson<StickerRef>>,
    forward: Option<SqlJson<ForwardInfo>>,
    system: Option<SqlJson<crate::api::welcome::StoredSystem>>,
}

pub(crate) const MESSAGE_SELECT: &str = "
    SELECT m.id, m.channel_id, m.author_id,
           u.username AS author_username,
           COALESCE(m.override_name, gm.nickname, u.display_name) AS author_display_name,
           COALESCE(m.override_avatar,
               oh_file_url(u.avatar_key, 'avatar'))
               AS author_avatar_url,
           u.is_bot AS author_bot,
           m.content, m.created_at, m.edited_at, m.reply_to_id, m.interaction, m.pinned_at,
           m.thread_id, m.components, m.filtered, m.sticker, m.forward, m.system
    FROM messages m
    JOIN users u ON u.id = m.author_id
    JOIN channels ch ON ch.id = m.channel_id
    LEFT JOIN guild_members gm ON gm.guild_id = ch.guild_id AND gm.user_id = m.author_id";

#[derive(sqlx::FromRow)]
struct AttachmentRow {
    id: i64,
    message_id: i64,
    storage_key: String,
    filename: String,
    content_type: String,
    size: i64,
    voice: bool,
    duration_ms: Option<i32>,
    waveform: Option<String>,
}

#[derive(sqlx::FromRow)]
struct EmbedRow {
    message_id: i64,
    url: String,
    kind: String,
    title: Option<String>,
    description: Option<String>,
    site_name: Option<String>,
    image_url: Option<String>,
    color: Option<i32>,
    author_name: Option<String>,
    author_url: Option<String>,
    author_icon_url: Option<String>,
    footer: Option<String>,
    thumbnail_url: Option<String>,
    timestamp: Option<String>,
    fields: Option<SqlJson<Vec<EmbedField>>>,
}

#[derive(sqlx::FromRow)]
struct ReactionRow {
    message_id: i64,
    emoji: String,
    user_ids: Vec<i64>,
}

#[derive(sqlx::FromRow)]
struct PollRow {
    message_id: i64,
    question: String,
    options: Vec<String>,
    multi: bool,
    ends_at: Option<DateTime<Utc>>,
    closed: bool,
}

#[derive(sqlx::FromRow)]
struct VoteRow {
    message_id: i64,
    option_idx: i32,
    user_ids: Vec<i64>,
}

/// The columns a [`ThreadInfo`] is read from (also for `RETURNING`).
pub(crate) const THREAD_COLUMNS: &str = "id, channel_id, starter_message_id, name, creator_id,
        message_count, last_message_id, created_at,
        auto_archive_mins AS auto_archive_duration, (archived_at IS NOT NULL) AS archived, locked";

pub(crate) const THREAD_SELECT: &str =
    "SELECT id, channel_id, starter_message_id, name, creator_id,
        message_count, last_message_id, created_at,
        auto_archive_mins AS auto_archive_duration, (archived_at IS NOT NULL) AS archived, locked
        FROM threads";

#[derive(sqlx::FromRow)]
struct ReplyRow {
    id: i64,
    author_id: i64,
    author_display_name: String,
    content: String,
}

fn url_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

pub fn attachment_url(storage_key: &str, filename: &str) -> String {
    format!("/files/{storage_key}/{}", url_encode(filename))
}

/// Turns database rows into full messages (attachments, embeds, reactions,
/// reply previews), loading each kind in one query.
pub(crate) async fn hydrate(db: &PgPool, rows: Vec<MessageRow>) -> AppResult<Vec<Message>> {
    if rows.is_empty() {
        return Ok(Vec::new());
    }
    let ids: Vec<i64> = rows.iter().map(|r| r.id).collect();
    let reply_ids: Vec<i64> = rows.iter().filter_map(|r| r.reply_to_id).collect();

    let attachments = sqlx::query_as::<_, AttachmentRow>(
        "SELECT id, message_id, storage_key, filename, content_type, size,
                voice, duration_ms, waveform
         FROM attachments WHERE message_id = ANY($1) ORDER BY id",
    )
    .bind(&ids[..])
    .fetch_all(db)
    .await?;
    let embeds = sqlx::query_as::<_, EmbedRow>(
        "SELECT message_id, url, kind, title, description, site_name, image_url,
                color, author_name, author_url, author_icon_url, footer, thumbnail_url,
                timestamp, fields
         FROM message_embeds WHERE message_id = ANY($1) ORDER BY message_id, position",
    )
    .bind(&ids[..])
    .fetch_all(db)
    .await?;
    let reactions = sqlx::query_as::<_, ReactionRow>(
        "SELECT message_id, emoji, array_agg(user_id ORDER BY created_at) AS user_ids
         FROM reactions WHERE message_id = ANY($1)
         GROUP BY message_id, emoji
         ORDER BY min(created_at)",
    )
    .bind(&ids[..])
    .fetch_all(db)
    .await?;
    let replies = if reply_ids.is_empty() {
        Vec::new()
    } else {
        sqlx::query_as::<_, ReplyRow>(
            "SELECT m.id, m.author_id,
                    COALESCE(m.override_name, gm.nickname, u.display_name) AS author_display_name,
                    m.content
             FROM messages m
             JOIN users u ON u.id = m.author_id
             JOIN channels ch ON ch.id = m.channel_id
             LEFT JOIN guild_members gm ON gm.guild_id = ch.guild_id AND gm.user_id = m.author_id
             WHERE m.id = ANY($1) AND NOT m.safety_hidden",
        )
        .bind(&reply_ids[..])
        .fetch_all(db)
        .await?
    };

    // Pictures the image detector is holding back (no link unless blurred).
    let keys: Vec<String> = attachments.iter().map(|a| a.storage_key.clone()).collect();
    let holds = crate::api::detector::holds_for(db, &keys).await?;
    let mut att_map: HashMap<i64, Vec<Attachment>> = HashMap::new();
    for a in attachments {
        let hold = holds.get(&a.storage_key).cloned();
        let hidden = hold.as_ref().is_some_and(|h| h.state != "blur");
        att_map.entry(a.message_id).or_default().push(Attachment {
            id: a.id,
            url: if hidden {
                String::new()
            } else {
                attachment_url(&a.storage_key, &a.filename)
            },
            hold,
            filename: a.filename,
            content_type: a.content_type,
            size: a.size,
            voice: a.voice,
            duration_ms: a.duration_ms,
            waveform: a.waveform,
        });
    }
    let mut embed_map: HashMap<i64, Vec<Embed>> = HashMap::new();
    for e in embeds {
        embed_map.entry(e.message_id).or_default().push(Embed {
            url: e.url,
            kind: e.kind,
            title: e.title,
            description: e.description,
            site_name: e.site_name,
            image_url: e.image_url,
            color: e.color,
            author_name: e.author_name,
            author_url: e.author_url,
            author_icon_url: e.author_icon_url,
            footer: e.footer,
            thumbnail_url: e.thumbnail_url,
            timestamp: e.timestamp,
            fields: e.fields.map(|f| f.0).unwrap_or_default(),
        });
    }
    let mut event_map = crate::api::events::events_for_messages(db, &ids).await?;
    let mut lfg_map = crate::api::lfg::groups_for_messages(db, &ids).await?;
    let thread_sql = format!("{THREAD_SELECT} WHERE starter_message_id = ANY($1)");
    let mut thread_map: HashMap<i64, ThreadInfo> = sqlx::query_as::<_, ThreadInfo>(&thread_sql)
        .bind(&ids[..])
        .fetch_all(db)
        .await?
        .into_iter()
        .filter_map(|t| t.starter_message_id.map(|m| (m, t)))
        .collect();
    let polls = sqlx::query_as::<_, PollRow>(
        "SELECT message_id, question, options, multi, ends_at, closed
         FROM polls WHERE message_id = ANY($1)",
    )
    .bind(&ids[..])
    .fetch_all(db)
    .await?;
    let mut poll_map: HashMap<i64, Poll> = HashMap::new();
    if !polls.is_empty() {
        let poll_ids: Vec<i64> = polls.iter().map(|p| p.message_id).collect();
        let votes = sqlx::query_as::<_, VoteRow>(
            "SELECT message_id, option_idx, array_agg(user_id ORDER BY voted_at, user_id) AS user_ids
             FROM poll_votes WHERE message_id = ANY($1)
             GROUP BY message_id, option_idx",
        )
        .bind(&poll_ids[..])
        .fetch_all(db)
        .await?;
        for p in polls {
            let options = p
                .options
                .into_iter()
                .enumerate()
                .map(|(i, text)| PollOption {
                    text,
                    user_ids: votes
                        .iter()
                        .find(|v| v.message_id == p.message_id && v.option_idx == i as i32)
                        .map(|v| v.user_ids.clone())
                        .unwrap_or_default(),
                })
                .collect();
            poll_map.insert(
                p.message_id,
                Poll {
                    question: p.question,
                    options,
                    multi: p.multi,
                    ends_at: p.ends_at,
                    closed: p.closed,
                },
            );
        }
    }
    let mut reaction_map: HashMap<i64, Vec<Reaction>> = HashMap::new();
    for r in reactions {
        reaction_map
            .entry(r.message_id)
            .or_default()
            .push(Reaction {
                emoji: r.emoji,
                user_ids: r.user_ids,
            });
    }
    let reply_map: HashMap<i64, MessageRef> = replies
        .into_iter()
        .map(|r| {
            (
                r.id,
                MessageRef {
                    id: r.id,
                    author_id: r.author_id,
                    author_display_name: r.author_display_name,
                    content: r.content.chars().take(120).collect(),
                },
            )
        })
        .collect();

    let mut messages: Vec<Message> = rows
        .into_iter()
        .map(|r| Message {
            reply_to: r.reply_to_id.and_then(|id| reply_map.get(&id).cloned()),
            attachments: att_map.remove(&r.id).unwrap_or_default(),
            embeds: embed_map.remove(&r.id).unwrap_or_default(),
            reactions: reaction_map.remove(&r.id).unwrap_or_default(),
            id: r.id,
            channel_id: r.channel_id,
            author_id: r.author_id,
            author_username: r.author_username,
            author_display_name: r.author_display_name,
            author_avatar_url: r.author_avatar_url,
            author_bot: r.author_bot,
            content: r.content,
            created_at: r.created_at,
            edited_at: r.edited_at,
            interaction: r.interaction.map(|i| i.0),
            event: event_map.remove(&r.id),
            pinned_at: r.pinned_at,
            thread_id: r.thread_id,
            thread: thread_map.remove(&r.id),
            poll: poll_map.remove(&r.id),
            lfg: lfg_map.remove(&r.id),
            components: r.components.map(|c| c.0).unwrap_or_default(),
            ephemeral: false,
            filtered: r.filtered,
            sticker: r.sticker.map(|s| s.0),
            forward: r.forward.map(|f| f.0),
            system: r.system.map(|s| s.0.to_message()),
        })
        .collect();
    // Remote pictures (link previews, bot and webhook embeds, webhook avatars)
    // only ever reach clients through the media proxy.
    for m in &mut messages {
        crate::media_proxy::message_for_client(m);
    }
    Ok(messages)
}

pub async fn fetch_message(db: &PgPool, message_id: i64) -> AppResult<Message> {
    // Messages hidden pending a safety review are gone for everyone.
    let sql = format!("{MESSAGE_SELECT} WHERE m.id = $1 AND NOT m.safety_hidden");
    let row = sqlx::query_as::<_, MessageRow>(&sql)
        .bind(message_id)
        .fetch_optional(db)
        .await?
        .ok_or(AppError::NotFound)?;
    hydrate(db, vec![row])
        .await?
        .pop()
        .ok_or(AppError::NotFound)
}

/// Loads a thread and checks it belongs to the channel.
pub(crate) async fn thread_in_channel(
    db: &PgPool,
    channel_id: i64,
    thread_id: i64,
) -> AppResult<ThreadInfo> {
    let sql = format!("{THREAD_SELECT} WHERE id = $1");
    let thread = sqlx::query_as::<_, ThreadInfo>(&sql)
        .bind(thread_id)
        .fetch_optional(db)
        .await?
        .ok_or(AppError::NotFound)?;
    if thread.channel_id != channel_id {
        return Err(AppError::NotFound);
    }
    Ok(thread)
}

/// Loads a message and checks it belongs to the channel.
async fn message_in_channel(db: &PgPool, channel_id: i64, message_id: i64) -> AppResult<Message> {
    let msg = fetch_message(db, message_id).await?;
    if msg.channel_id != channel_id {
        return Err(AppError::NotFound);
    }
    Ok(msg)
}

/// Saves embeds for a message (replacing nothing: positions continue after
/// any existing ones).
pub async fn insert_embeds(db: &PgPool, message_id: i64, embeds: &[Embed]) -> AppResult<()> {
    let start: i32 = sqlx::query_scalar(
        "SELECT COALESCE(MAX(position) + 1, 0) FROM message_embeds WHERE message_id = $1",
    )
    .bind(message_id)
    .fetch_one(db)
    .await?;
    for (i, e) in embeds.iter().enumerate() {
        // Bots, webhooks and news feeds can send anything: only web links
        // (never javascript: and friends) and sensible sizes are kept.
        let mut e = crate::security::clean_embed(e);
        // Saved with the original picture addresses: clients get them through
        // the media proxy when the message is read (media_proxy.rs).
        crate::media_proxy::embed_for_storage(&mut e);
        let e = &e;
        sqlx::query(
            "INSERT INTO message_embeds
                 (message_id, position, url, kind, title, description, site_name, image_url,
                  color, author_name, author_url, author_icon_url, footer, thumbnail_url,
                  timestamp, fields)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16)",
        )
        .bind(message_id)
        .bind(start + i as i32)
        .bind(&e.url)
        .bind(&e.kind)
        .bind(&e.title)
        .bind(&e.description)
        .bind(&e.site_name)
        .bind(&e.image_url)
        .bind(e.color)
        .bind(&e.author_name)
        .bind(&e.author_url)
        .bind(&e.author_icon_url)
        .bind(&e.footer)
        .bind(&e.thumbnail_url)
        .bind(&e.timestamp)
        .bind(if e.fields.is_empty() {
            None
        } else {
            Some(SqlJson(e.fields.clone()))
        })
        .execute(db)
        .await?;
    }
    Ok(())
}

/// Posts a message as a bot user (webhooks and news feeds).
#[allow(clippy::too_many_arguments)]
pub async fn post_bot_message(
    st: &AppState,
    guild_id: i64,
    channel_id: i64,
    author_id: i64,
    override_name: Option<String>,
    override_avatar: Option<String>,
    content: String,
    embeds: Vec<Embed>,
) -> AppResult<Message> {
    post_bot_message_full(
        st,
        guild_id,
        channel_id,
        author_id,
        override_name,
        override_avatar,
        content,
        embeds,
        None,
    )
    .await
}

/// Like [`post_bot_message`], optionally marked as a reply to a slash command.
#[allow(clippy::too_many_arguments)]
pub async fn post_bot_message_full(
    st: &AppState,
    guild_id: i64,
    channel_id: i64,
    author_id: i64,
    override_name: Option<String>,
    override_avatar: Option<String>,
    content: String,
    embeds: Vec<Embed>,
    interaction: Option<MessageInteraction>,
) -> AppResult<Message> {
    post_bot_message_with(
        st,
        BotPost {
            guild_id,
            channel_id,
            author_id,
            override_name,
            override_avatar,
            content,
            embeds,
            interaction,
            ..BotPost::default()
        },
    )
    .await
}

/// Everything a bot's message can have (see [`post_bot_message_with`]).
#[derive(Default)]
pub struct BotPost {
    pub guild_id: i64,
    pub channel_id: i64,
    pub author_id: i64,
    pub override_name: Option<String>,
    pub override_avatar: Option<String>,
    pub content: String,
    pub embeds: Vec<Embed>,
    pub interaction: Option<MessageInteraction>,
    /// Already checked with `components::clean`.
    pub components: Vec<Component>,
    /// Post inside this thread of the channel.
    pub thread_id: Option<i64>,
    /// Shown as a reply to this message (e.g. the one with the button).
    pub reply_to_id: Option<i64>,
    /// Automod hides it behind a "Filtered" reveal.
    pub filtered: bool,
}

/// Posts a message as a bot user (bots, webhooks, news feeds), with
/// buttons, in a thread or as a reply if asked.
pub async fn post_bot_message_with(st: &AppState, post: BotPost) -> AppResult<Message> {
    let BotPost {
        guild_id,
        channel_id,
        author_id,
        override_name,
        override_avatar,
        content,
        embeds,
        interaction,
        components,
        thread_id,
        reply_to_id,
        filtered,
    } = post;
    // Webhooks, feeds and bots can't post in a shut-down outhouse either.
    if guild_id != DM_GUILD {
        crate::perms::refuse_if_shut_down(&st.db, guild_id).await?;
    }
    let id = st.ids.next_id();
    sqlx::query(
        "INSERT INTO messages
             (id, channel_id, author_id, content, override_name, override_avatar, interaction,
              components, thread_id, reply_to_id, filtered)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11)",
    )
    .bind(id)
    .bind(channel_id)
    .bind(author_id)
    .bind(&content)
    .bind(&override_name)
    .bind(&override_avatar)
    .bind(interaction.map(SqlJson))
    .bind(if components.is_empty() {
        None
    } else {
        Some(SqlJson(&components))
    })
    .bind(thread_id)
    .bind(reply_to_id)
    .bind(filtered)
    .execute(&st.db)
    .await?;
    insert_embeds(&st.db, id, &embeds).await?;
    if let Some(thread_id) = thread_id {
        sqlx::query(
            "UPDATE threads SET message_count = message_count + 1, last_message_id = $2,
                    active_at = now(), archived_at = NULL
             WHERE id = $1",
        )
        .bind(thread_id)
        .bind(id)
        .execute(&st.db)
        .await?;
    } else {
        sqlx::query("UPDATE channels SET last_message_id = $2 WHERE id = $1")
            .bind(channel_id)
            .bind(id)
            .execute(&st.db)
            .await?;
    }
    let message = fetch_message(&st.db, id).await?;
    st.dispatch(
        Audience::Channel {
            guild_id,
            channel_id,
        },
        ServerEvent::MessageCreate(message.clone()),
    );
    crate::push::spawn_message_push(st, guild_id, &message);
    crate::api::mentions::spawn_record(st, guild_id, &message, false);
    if let Some(thread_id) = thread_id {
        announce_thread(st, guild_id, channel_id, thread_id).await?;
    }
    if embeds.is_empty() {
        embeds::spawn_previews(st.clone(), guild_id, channel_id, id, content);
    }
    Ok(message)
}

// ---- History -----------------------------------------------------------

#[derive(Deserialize)]
pub struct HistoryQuery {
    /// Only messages older than this ID (for scrolling back).
    before: Option<String>,
    /// Messages around this ID (half older, half newer), for jumping to an
    /// old message from search or pins.
    around: Option<String>,
    /// Messages in this thread of the channel (otherwise: the channel itself).
    thread: Option<String>,
    limit: Option<i64>,
}

fn parse_id(raw: Option<&str>, what: &str) -> AppResult<Option<i64>> {
    raw.map(|s| {
        s.trim()
            .parse::<i64>()
            .map_err(|_| AppError::BadRequest(format!("`{what}` must be a message ID.")))
    })
    .transpose()
}

pub async fn list(
    State(st): State<AppState>,
    AuthUser(user): AuthUser,
    Path(channel_id): Path<i64>,
    Query(q): Query<HistoryQuery>,
) -> AppResult<Json<Vec<Message>>> {
    let access = channel_access(&st.db, channel_id, user.id).await?;
    access.require(p::READ_HISTORY)?;
    let before = parse_id(q.before.as_deref(), "before")?;
    let around = parse_id(q.around.as_deref(), "around")?;
    let thread = parse_id(q.thread.as_deref(), "thread")?;
    if let Some(thread_id) = thread {
        thread_in_channel(&st.db, channel_id, thread_id).await?;
    }
    let limit = q.limit.unwrap_or(50).clamp(1, 100);
    if let Some(around) = around {
        // The message itself and older ones, then newer ones.
        let older_sql = format!(
            "{MESSAGE_SELECT}
             WHERE m.channel_id = $1 AND m.id <= $2 AND m.thread_id IS NOT DISTINCT FROM $4::BIGINT
               AND NOT m.safety_hidden
             ORDER BY m.id DESC LIMIT $3"
        );
        let newer_sql = format!(
            "{MESSAGE_SELECT}
             WHERE m.channel_id = $1 AND m.id > $2 AND m.thread_id IS NOT DISTINCT FROM $4::BIGINT
               AND NOT m.safety_hidden
             ORDER BY m.id ASC LIMIT $3"
        );
        let newer_count = limit / 2;
        let mut rows = sqlx::query_as::<_, MessageRow>(&older_sql)
            .bind(channel_id)
            .bind(around)
            .bind(limit - newer_count)
            .bind(thread)
            .fetch_all(&st.db)
            .await?;
        rows.reverse();
        let newer = sqlx::query_as::<_, MessageRow>(&newer_sql)
            .bind(channel_id)
            .bind(around)
            .bind(newer_count.max(1))
            .bind(thread)
            .fetch_all(&st.db)
            .await?;
        rows.extend(newer);
        return Ok(Json(hydrate(&st.db, rows).await?));
    }
    let sql = format!(
        "{MESSAGE_SELECT}
         WHERE m.channel_id = $1 AND ($2::BIGINT IS NULL OR m.id < $2)
           AND m.thread_id IS NOT DISTINCT FROM $4::BIGINT AND NOT m.safety_hidden
         ORDER BY m.id DESC LIMIT $3"
    );
    let mut rows = sqlx::query_as::<_, MessageRow>(&sql)
        .bind(channel_id)
        .bind(before)
        .bind(limit)
        .bind(thread)
        .fetch_all(&st.db)
        .await?;
    rows.reverse(); // oldest first, ready to display
    Ok(Json(hydrate(&st.db, rows).await?))
}

// ---- Sending -----------------------------------------------------------

pub(crate) struct PendingFile {
    pub storage_key: String,
    pub filename: String,
    pub content_type: String,
    pub data: axum::body::Bytes,
    pub voice: Option<VoiceMeta>,
}

/// A recorded voice message's length and waveform.
#[derive(Debug, Clone, Default)]
pub(crate) struct VoiceMeta {
    pub duration_ms: i32,
    pub waveform: Option<String>,
}

/// A file already on disk that a new message points at too (forwarding).
pub(crate) struct ReusedFile {
    pub storage_key: String,
    pub filename: String,
    pub content_type: String,
    pub size: i64,
    pub voice: bool,
    pub duration_ms: Option<i32>,
    pub waveform: Option<String>,
}

/// The less common things a new message can carry.
#[derive(Default)]
pub(crate) struct MessageExtras {
    /// Buttons and select menus (bots only).
    pub components: Vec<Component>,
    pub sticker: Option<StickerRef>,
    pub forward: Option<ForwardInfo>,
    pub reused_files: Vec<ReusedFile>,
    /// Files uploaded from the message box before sending (api::drafts),
    /// already checked by the image detector (or being checked).
    pub drafts: Vec<crate::api::drafts::DraftFile>,
    /// Scheduled messages: slowmode doesn't hold them back.
    pub skip_slowmode: bool,
}

/// Bots, webhooks and feeds keep the long limit they always had.
const BOT_MESSAGE_CHARS: usize = 4000;

/// The longest message this account may send (premium.rs: 2000, or 4000
/// with Golden Throne, unless the owner changed them).
pub(crate) async fn max_chars(db: &PgPool, user: &User) -> AppResult<usize> {
    let limit = crate::api::premium::message_chars(db, user.id).await?;
    Ok(if user.bot {
        limit.max(BOT_MESSAGE_CHARS)
    } else {
        limit
    })
}

fn check_content(content: &str, allow_empty: bool, max: usize) -> AppResult<()> {
    if content.is_empty() && !allow_empty {
        return Err(AppError::BadRequest("Messages can't be empty.".into()));
    }
    let n = content.chars().count();
    if n > max {
        let s = crate::api::premium::switches();
        let more = if max < s.premium_chars {
            format!(" Golden Throne members can send up to {}.", s.premium_chars)
        } else {
            String::new()
        };
        return Err(AppError::BadRequest(format!(
            "Messages can be up to {max} characters (this one is {n}).{more}"
        )));
    }
    Ok(())
}

/// Refuses a message in a one-to-one DM when either person has blocked
/// the other.
pub(crate) async fn check_dm_blocks(
    st: &AppState,
    access: &ChannelAccess,
    user_id: i64,
) -> AppResult<()> {
    if access.channel.guild_id != DM_GUILD || access.channel.kind != channel_kind::DM {
        return Ok(());
    }
    // The other person (still them while your message request waits).
    let Some(other) =
        crate::api::requests::other_person(&st.db, access.channel.id, user_id).await?
    else {
        return Ok(());
    };
    if crate::api::friends::blocked_either(&st.db, user_id, other).await? {
        return Err(AppError::Refused(
            "You can't message this person right now.".into(),
        ));
    }
    // Teen protections apply to existing DMs too (e.g. after the site
    // owner sets someone's age group).
    crate::api::safety::check_teen_dm(&st.db, user_id, other).await?;
    Ok(())
}

/// Posts a message with stickers, forwards or reused files too.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn create_message_ex(
    st: &AppState,
    access: &ChannelAccess,
    user: &User,
    content: String,
    reply_to_id: Option<i64>,
    thread_id: Option<i64>,
    files: Vec<PendingFile>,
    extras: MessageExtras,
) -> AppResult<Message> {
    let channel_id = access.channel.id;
    let guild_id = access.channel.guild_id;
    let content = content.trim().to_string();
    let max = max_chars(&st.db, user).await?;
    check_content(
        &content,
        !files.is_empty()
            || !extras.drafts.is_empty()
            || !extras.components.is_empty()
            || !extras.reused_files.is_empty()
            || extras.sticker.is_some()
            || extras.forward.is_some(),
        max,
    )?;
    let components = if extras.components.is_empty() {
        Vec::new()
    } else if !user.bot {
        return Err(AppError::BadRequest(
            "Only bots can add buttons and menus to messages.".into(),
        ));
    } else {
        crate::api::components::clean(&extras.components)?
    };
    if files.len() + extras.drafts.len() > MAX_FILES {
        return Err(AppError::BadRequest(format!(
            "Up to {MAX_FILES} files per message."
        )));
    }
    check_dm_blocks(st, access, user.id).await?;
    let content = crate::api::emojis::expand(&st.db, guild_id, user.id, &content).await?;
    if let Some(thread_id) = thread_id {
        let thread = thread_in_channel(&st.db, channel_id, thread_id)
            .await
            .map_err(|_| AppError::BadRequest("That thread is gone.".into()))?;
        // Posting in an archived thread brings it back, unless it's locked
        // (then only moderators can).
        if thread.locked && access.perms & p::MANAGE_MESSAGES == 0 {
            return Err(AppError::BadRequest(
                "This thread is locked. Only moderators can post in it.".into(),
            ));
        }
    }

    if let Some(reply_id) = reply_to_id {
        let reply_channel: Option<i64> =
            sqlx::query_scalar("SELECT channel_id FROM messages WHERE id = $1")
                .bind(reply_id)
                .fetch_optional(&st.db)
                .await?;
        if reply_channel != Some(channel_id) {
            return Err(AppError::BadRequest(
                "The message you're replying to is gone.".into(),
            ));
        }
    }

    if !extras.skip_slowmode {
        check_slowmode(st, access, user).await?;
    }
    let filtered = crate::automod::check(
        st,
        access,
        user,
        &content,
        files.len() + extras.drafts.len(),
        crate::automod::Check::Send,
    )
    .await?;

    // A one-to-one DM to someone you're not connected to is held as a
    // message request (counted here; see api::requests).
    let request = if guild_id == DM_GUILD && access.channel.kind == channel_kind::DM {
        crate::api::requests::before_send(st, channel_id, user).await?
    } else {
        None
    };

    // Files go to disk first, so a failed write never leaves a broken message.
    if !files.is_empty() {
        tokio::fs::create_dir_all(&st.config.upload_dir)
            .await
            .map_err(|e| anyhow::anyhow!("creating upload folder: {e}"))?;
        for f in &files {
            tokio::fs::write(st.config.upload_dir.join(&f.storage_key), &f.data)
                .await
                .map_err(|e| anyhow::anyhow!("saving upload: {e}"))?;
            crate::storage::note_written(f.data.len() as u64);
        }
    }

    // Drafts' pictures: who's involved here decides their holds (worked out
    // before the transaction; the holds are set inside it).
    let draft_ctx = if extras
        .drafts
        .iter()
        .any(|d| crate::api::detector::scannable(&d.content_type))
    {
        Some(crate::api::detector::post_context(st, &access.channel, user).await)
    } else {
        None
    };

    let id = st.ids.next_id();
    let mut tx = st.db.begin().await?;
    sqlx::query(
        "INSERT INTO messages
             (id, channel_id, author_id, content, reply_to_id, thread_id, components, filtered,
              sticker, forward)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)",
    )
    .bind(id)
    .bind(channel_id)
    .bind(user.id)
    .bind(&content)
    .bind(reply_to_id)
    .bind(thread_id)
    .bind(if components.is_empty() {
        None
    } else {
        Some(SqlJson(&components))
    })
    .bind(filtered)
    .bind(extras.sticker.clone().map(SqlJson))
    .bind(extras.forward.clone().map(SqlJson))
    .execute(&mut *tx)
    .await?;
    for f in &extras.reused_files {
        sqlx::query(
            "INSERT INTO attachments
                 (id, message_id, storage_key, filename, content_type, size,
                  voice, duration_ms, waveform)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)",
        )
        .bind(st.ids.next_id())
        .bind(id)
        .bind(&f.storage_key)
        .bind(&f.filename)
        .bind(&f.content_type)
        .bind(f.size)
        .bind(f.voice)
        .bind(f.duration_ms)
        .bind(&f.waveform)
        .execute(&mut *tx)
        .await?;
    }
    // Drafts become this message's files, with the detector's result (if
    // it's in) applied before anyone is told about the message: a flagged
    // picture is held from the very first moment.
    crate::api::drafts::take(&mut tx, user.id, &extras.drafts).await?;
    let mut draft_reports = Vec::new();
    for d in &extras.drafts {
        sqlx::query(
            "INSERT INTO attachments (id, message_id, storage_key, filename, content_type, size)
             VALUES ($1, $2, $3, $4, $5, $6)",
        )
        .bind(st.ids.next_id())
        .bind(id)
        .bind(&d.storage_key)
        .bind(&d.filename)
        .bind(&d.content_type)
        .bind(d.size)
        .execute(&mut *tx)
        .await?;
        if let Some(ctx) = &draft_ctx {
            if let Some(scan_id) =
                crate::api::detector::adopt_draft_scan(&mut tx, ctx, &d.storage_key, channel_id, id)
                    .await?
            {
                draft_reports.push(scan_id);
            }
        }
    }
    for f in &files {
        sqlx::query(
            "INSERT INTO attachments
                 (id, message_id, storage_key, filename, content_type, size,
                  voice, duration_ms, waveform)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)",
        )
        .bind(st.ids.next_id())
        .bind(id)
        .bind(&f.storage_key)
        .bind(&f.filename)
        .bind(&f.content_type)
        .bind(f.data.len() as i64)
        .bind(f.voice.is_some())
        .bind(f.voice.as_ref().map(|v| v.duration_ms))
        .bind(f.voice.as_ref().and_then(|v| v.waveform.clone()))
        .execute(&mut *tx)
        .await?;
    }
    if let Some(thread_id) = thread_id {
        // Thread replies don't make the channel itself unread.
        sqlx::query(
            "UPDATE threads SET message_count = message_count + 1, last_message_id = $2,
                    active_at = now(), archived_at = NULL
             WHERE id = $1",
        )
        .bind(thread_id)
        .bind(id)
        .execute(&mut *tx)
        .await?;
        // Your own replies count as read.
        sqlx::query(
            "INSERT INTO thread_reads (user_id, thread_id, last_read_id) VALUES ($1, $2, $3)
             ON CONFLICT (user_id, thread_id) DO UPDATE SET last_read_id = EXCLUDED.last_read_id",
        )
        .bind(user.id)
        .bind(thread_id)
        .bind(id)
        .execute(&mut *tx)
        .await?;
    } else {
        sqlx::query("UPDATE channels SET last_message_id = $2 WHERE id = $1")
            .bind(channel_id)
            .bind(id)
            .execute(&mut *tx)
            .await?;
        // Your own messages count as read.
        sqlx::query(
            "INSERT INTO read_states (user_id, channel_id, last_read_id) VALUES ($1, $2, $3)
             ON CONFLICT (user_id, channel_id) DO UPDATE SET last_read_id = EXCLUDED.last_read_id",
        )
        .bind(user.id)
        .bind(channel_id)
        .bind(id)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    // New pictures go in the image detector's queue (scanned in the
    // background; pictures to or from teens are held until then).
    if !files.is_empty() {
        let new_files: Vec<(String, String)> = files
            .iter()
            .map(|f| (f.storage_key.clone(), f.content_type.clone()))
            .collect();
        crate::api::detector::track_message_files(st, &access.channel, user, id, &new_files).await;
    }

    let message = fetch_message(&st.db, id).await?;
    st.dispatch(
        Audience::Channel {
            guild_id,
            channel_id,
        },
        ServerEvent::MessageCreate(message.clone()),
    );
    // Already flagged when it was sent: the detector report it would have had.
    for scan_id in draft_reports {
        crate::api::detector::report_sent_draft(st, scan_id).await;
    }
    crate::push::spawn_message_push(st, guild_id, &message);
    crate::api::mentions::spawn_record(st, guild_id, &message, false);
    if let Some(request_id) = request {
        crate::api::requests::after_send(st, request_id).await;
    }
    if let Some(thread_id) = thread_id {
        announce_thread(st, guild_id, channel_id, thread_id).await?;
    }
    if access.perms & p::EMBED_LINKS != 0 {
        embeds::spawn_previews(st.clone(), guild_id, channel_id, id, content);
    }
    Ok(message)
}

/// Slowmode: one message per member every `slowmode_secs` (Manage
/// Messages, Manage Channels and bots skip it). Claims the slot atomically,
/// so two messages sent at once can't both get through.
async fn check_slowmode(st: &AppState, access: &ChannelAccess, user: &User) -> AppResult<()> {
    let secs = access.channel.slowmode_secs;
    if secs <= 0 || user.bot || access.perms & (p::MANAGE_MESSAGES | p::MANAGE_CHANNELS) != 0 {
        return Ok(());
    }
    let claimed: Option<i32> = sqlx::query_scalar(
        "INSERT INTO slowmode_posts (channel_id, user_id, posted_at) VALUES ($1, $2, now())
         ON CONFLICT (channel_id, user_id) DO UPDATE SET posted_at = now()
         WHERE slowmode_posts.posted_at <= now() - ($3::INT * INTERVAL '1 second')
         RETURNING 1",
    )
    .bind(access.channel.id)
    .bind(user.id)
    .bind(secs)
    .fetch_optional(&st.db)
    .await?;
    if claimed.is_some() {
        return Ok(());
    }
    let left: Option<i32> = sqlx::query_scalar(
        "SELECT GREATEST(1, CEIL(EXTRACT(EPOCH FROM
                    (posted_at + ($3::INT * INTERVAL '1 second') - now())))::INT)
         FROM slowmode_posts WHERE channel_id = $1 AND user_id = $2",
    )
    .bind(access.channel.id)
    .bind(user.id)
    .bind(secs)
    .fetch_optional(&st.db)
    .await?;
    Err(AppError::BadRequest(format!(
        "Slowmode is on. You can post again in {}s.",
        left.unwrap_or(secs)
    )))
}

pub async fn send(
    State(st): State<AppState>,
    AuthUser(user): AuthUser,
    Path(channel_id): Path<i64>,
    Json(req): Json<CreateMessageRequest>,
) -> AppResult<Json<Message>> {
    let access = channel_access(&st.db, channel_id, user.id).await?;
    access.require(p::SEND_MESSAGES)?;
    let drafts = if req.draft_ids.is_empty() {
        Vec::new()
    } else {
        access.require(p::ATTACH_FILES)?;
        crate::api::drafts::for_message(&st, user.id, channel_id, req.thread_id, &req.draft_ids)
            .await?
    };
    let msg = create_message_ex(
        &st,
        &access,
        &user,
        req.content,
        req.reply_to_id,
        req.thread_id,
        Vec::new(),
        MessageExtras {
            components: req.components,
            drafts,
            ..Default::default()
        },
    )
    .await?;
    Ok(Json(msg))
}

/// Keeps a safe, readable version of an uploaded file's name.
pub(crate) fn clean_filename(raw: &str) -> String {
    let base = raw.rsplit(['/', '\\']).next().unwrap_or("");
    let cleaned: String = base
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || matches!(c, '.' | '-' | '_' | ' ') {
                c
            } else {
                '_'
            }
        })
        .take(100)
        .collect();
    let cleaned = cleaned.trim().trim_start_matches('.').to_string();
    if cleaned.is_empty() {
        "file".into()
    } else {
        cleaned
    }
}

pub(crate) fn guess_content_type(filename: &str) -> &'static str {
    let ext = filename
        .rsplit('.')
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    match ext.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "mp4" => "video/mp4",
        "webm" => "video/webm",
        "mp3" => "audio/mpeg",
        "ogg" | "oga" | "opus" => "audio/ogg",
        "wav" => "audio/wav",
        "weba" => "audio/webm",
        "m4a" => "audio/mp4",
        "txt" | "log" => "text/plain",
        "pdf" => "application/pdf",
        _ => "application/octet-stream",
    }
}

fn upload_error(e: impl std::fmt::Display) -> AppError {
    AppError::BadRequest(format!("Upload failed: {e}"))
}

/// Multipart form: `content` (text), optional `reply_to_id`, and up to
/// ten `files`.
pub async fn upload(
    State(st): State<AppState>,
    AuthUser(user): AuthUser,
    Path(channel_id): Path<i64>,
    headers: axum::http::HeaderMap,
    mut form: Multipart,
) -> AppResult<Json<Message>> {
    let access = channel_access(&st.db, channel_id, user.id).await?;
    access.require(p::SEND_MESSAGES | p::ATTACH_FILES)?;
    // 25 MB a file, or more in a Golden Outhouse / a Golden Throne member's DMs.
    let dm = access.channel.guild_id == DM_GUILD;
    let file_limit =
        crate::api::premium::upload_limit(&st.db, access.channel.guild_id, user.id).await?;
    crate::api::premium::check_content_length(&headers, MAX_FILES * file_limit + 1024 * 1024, dm)?;

    let mut content = String::new();
    let mut reply_to_id = None;
    let mut thread_id = None;
    let mut files = Vec::new();
    let mut voice: Option<VoiceUpload> = None;
    let mut draft_ids: Vec<i64> = Vec::new();
    while let Some(field) = form.next_field().await.map_err(upload_error)? {
        let name = field.name().unwrap_or_default().to_string();
        match name.as_str() {
            // Postgres can't store NUL characters (JSON bodies are checked
            // in security::reject_nul; this is a form).
            "content" => content = field.text().await.map_err(upload_error)?.replace('\0', ""),
            "reply_to_id" => {
                let text = field.text().await.map_err(upload_error)?;
                let text = text.trim();
                if !text.is_empty() {
                    reply_to_id = Some(
                        text.parse::<i64>()
                            .map_err(|_| AppError::BadRequest("Bad reply_to_id.".into()))?,
                    );
                }
            }
            "thread_id" => {
                let text = field.text().await.map_err(upload_error)?;
                let text = text.trim();
                if !text.is_empty() {
                    thread_id = Some(
                        text.parse::<i64>()
                            .map_err(|_| AppError::BadRequest("Bad thread_id.".into()))?,
                    );
                }
            }
            "files" => {
                if files.len() >= MAX_FILES {
                    return Err(AppError::BadRequest(format!(
                        "Up to {MAX_FILES} files per message."
                    )));
                }
                // The disk is nearly full: no new files (text still sends).
                crate::storage::check_upload_space()?;
                let filename = clean_filename(field.file_name().unwrap_or("file"));
                let content_type = guess_content_type(&filename).to_string();
                let data =
                    crate::api::premium::read_field_limited(field, &filename, file_limit, dm)
                        .await?;
                // Photos lose their EXIF (GPS) and are turned upright (photos.rs).
                let data = crate::photos::prepare(data).await;
                files.push(PendingFile {
                    storage_key: auth::random_code(24, KEY_ALPHABET),
                    filename,
                    content_type,
                    data,
                    voice: None,
                });
            }
            // Files already uploaded from the message box (one ID, or several
            // separated by commas, per field).
            "draft_ids" => {
                let text = field.text().await.map_err(upload_error)?;
                for part in text.split(',').map(str::trim).filter(|t| !t.is_empty()) {
                    draft_ids.push(
                        part.parse::<i64>()
                            .map_err(|_| AppError::BadRequest("Bad draft_ids.".into()))?,
                    );
                }
            }
            // A recorded voice message: `{"duration_ms", "waveform"}`.
            "voice" => {
                let text = field.text().await.map_err(upload_error)?;
                voice = Some(
                    serde_json::from_str(&text)
                        .map_err(|_| AppError::BadRequest("Bad voice message details.".into()))?,
                );
            }
            _ => {}
        }
    }
    if files.is_empty() && draft_ids.is_empty() && content.trim().is_empty() {
        return Err(AppError::BadRequest("Nothing to send.".into()));
    }
    if let Some(v) = voice {
        if !draft_ids.is_empty() {
            return Err(AppError::BadRequest(
                "A voice message is one recording.".into(),
            ));
        }
        check_voice_message(&mut files, v)?;
    }
    let drafts =
        crate::api::drafts::for_message(&st, user.id, channel_id, thread_id, &draft_ids).await?;
    let msg = create_message_ex(
        &st,
        &access,
        &user,
        content,
        reply_to_id,
        thread_id,
        files,
        MessageExtras {
            drafts,
            ..Default::default()
        },
    )
    .await?;
    Ok(Json(msg))
}

// ---- Voice messages ----------------------------------------------------------

/// Longest voice message.
pub const MAX_VOICE_MS: u32 = 5 * 60 * 1000;
/// Biggest voice message file.
pub const MAX_VOICE_BYTES: usize = 10 * 1024 * 1024;
/// Most waveform samples kept.
const MAX_WAVEFORM: usize = 64;

#[derive(Deserialize)]
struct VoiceUpload {
    #[serde(default)]
    duration_ms: Option<f64>,
    #[serde(default)]
    waveform: Option<String>,
}

/// The audio type of a voice recording's file name (what browsers'
/// MediaRecorder makes: Opus in WebM or Ogg, AAC in MP4 on Safari).
fn voice_type(filename: &str) -> Option<&'static str> {
    let ext = filename.rsplit('.').next()?.to_ascii_lowercase();
    match ext.as_str() {
        "webm" | "weba" => Some("audio/webm"),
        "ogg" | "oga" | "opus" => Some("audio/ogg"),
        "m4a" | "mp4" => Some("audio/mp4"),
        "mp3" => Some("audio/mpeg"),
        "wav" => Some("audio/wav"),
        _ => None,
    }
}

/// Checks a voice message upload (one audio file, at most 10 MB and five
/// minutes) and keeps its length and waveform. The length is read from the
/// file where we can (Ogg, WebM, MP3, WAV); otherwise the browser's figure is used.
fn check_voice_message(files: &mut [PendingFile], meta: VoiceUpload) -> AppResult<()> {
    let [file] = files else {
        return Err(AppError::BadRequest(
            "A voice message is one recording.".into(),
        ));
    };
    let content_type = voice_type(&file.filename)
        .ok_or_else(|| AppError::BadRequest("That isn't a voice recording.".into()))?;
    if file.data.len() > MAX_VOICE_BYTES {
        return Err(AppError::BadRequest(
            "Voice messages can be up to 10 MB.".into(),
        ));
    }
    let measured = match content_type {
        "audio/webm" => crate::audio::webm_duration_ms(&file.data),
        "audio/mp4" => None,
        other => crate::audio::duration_ms(&file.data, other),
    };
    if matches!(content_type, "audio/ogg" | "audio/mpeg" | "audio/wav") && measured.is_none() {
        return Err(AppError::BadRequest(
            "That recording couldn't be read.".into(),
        ));
    }
    let claimed = meta
        .duration_ms
        .filter(|d| d.is_finite() && *d >= 0.0)
        .map(|d| d.min(u32::MAX as f64) as u32);
    let duration = measured.or(claimed).ok_or_else(|| {
        AppError::BadRequest("How long is that recording? It couldn't be read.".into())
    })?;
    // A little slack: recorders stop a moment after the five-minute mark.
    if duration > MAX_VOICE_MS + 2000 {
        return Err(AppError::BadRequest(
            "Voice messages can be up to 5 minutes long.".into(),
        ));
    }
    let waveform = meta.waveform.and_then(|w| clean_waveform(&w));
    file.content_type = content_type.to_string();
    file.voice = Some(VoiceMeta {
        duration_ms: duration as i32,
        waveform,
    });
    Ok(())
}

/// Keeps a waveform only if it's base64 of 1–64 bytes.
fn clean_waveform(raw: &str) -> Option<String> {
    use base64::Engine;
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(raw.trim())
        .ok()?;
    if bytes.is_empty() || bytes.len() > MAX_WAVEFORM {
        return None;
    }
    Some(base64::engine::general_purpose::STANDARD.encode(bytes))
}

/// Deletes stored files that no message, sticker or emoji uses any more
/// (a forwarded message shares its original's files).
pub(crate) async fn remove_unused_files(st: &AppState, keys: Vec<String>) {
    for key in keys {
        // Evidence for a safety report stays until the report is closed.
        if crate::api::safety::file_retained(&st.db, &key).await {
            continue;
        }
        // Still a message's file, someone's avatar or banner, an emoji, a
        // sticker or a sound (closing a report about one mustn't delete it).
        let used: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM attachments WHERE storage_key = $1)
                 OR EXISTS(SELECT 1 FROM profile_files WHERE storage_key = $1)
                 OR EXISTS(SELECT 1 FROM emojis WHERE storage_key = $1)
                 OR EXISTS(SELECT 1 FROM stickers WHERE storage_key = $1)
                 OR EXISTS(SELECT 1 FROM sounds WHERE storage_key = $1)
                 OR EXISTS(SELECT 1 FROM message_drafts WHERE storage_key = $1)",
        )
        .bind(&key)
        .fetch_one(&st.db)
        .await
        .unwrap_or(true);
        if !used {
            let _ = tokio::fs::remove_file(st.config.upload_dir.join(key)).await;
        }
    }
}

// ---- Editing and deleting ------------------------------------------------

pub async fn edit(
    State(st): State<AppState>,
    AuthUser(user): AuthUser,
    Path((channel_id, message_id)): Path<(i64, i64)>,
    Json(req): Json<EditMessageRequest>,
) -> AppResult<Json<Message>> {
    let access = channel_access(&st.db, channel_id, user.id).await?;
    let original = message_in_channel(&st.db, channel_id, message_id).await?;
    if original.author_id != user.id {
        return Err(AppError::Forbidden);
    }
    if original.system.is_some() {
        return Err(AppError::BadRequest(
            "Join and leave messages can't be edited.".into(),
        ));
    }
    let components = match req.components {
        None => None,
        Some(_) if !user.bot => {
            return Err(AppError::BadRequest(
                "Only bots can add buttons and menus to messages.".into(),
            ))
        }
        Some(c) => Some(crate::api::components::clean(&c)?),
    };
    let text_changed = req.content.is_some();
    let content = req
        .content
        .map(|c| c.trim().to_string())
        .unwrap_or_else(|| original.content.clone());
    let has_components = components
        .as_ref()
        .map_or(!original.components.is_empty(), |c| !c.is_empty());
    check_content(
        &content,
        !original.attachments.is_empty()
            || has_components
            || !original.embeds.is_empty()
            || original.sticker.is_some()
            || original.forward.is_some(),
        max_chars(&st.db, &user).await?,
    )?;
    let content =
        crate::api::emojis::expand(&st.db, access.channel.guild_id, user.id, &content).await?;
    let filtered = if text_changed {
        crate::automod::check(
            &st,
            &access,
            &user,
            &content,
            0,
            crate::automod::Check::Edit,
        )
        .await?
    } else {
        original.filtered
    };

    sqlx::query(
        "UPDATE messages SET content = $2, filtered = $3,
                edited_at = CASE WHEN $5 THEN now() ELSE edited_at END,
                components = CASE WHEN $4 THEN $6 ELSE components END
         WHERE id = $1",
    )
    .bind(message_id)
    .bind(&content)
    .bind(filtered)
    .bind(components.is_some())
    .bind(text_changed)
    .bind(components.filter(|c| !c.is_empty()).map(SqlJson))
    .execute(&st.db)
    .await?;
    if text_changed {
        if original.content != content {
            crate::api::safety::note_edit(&st, message_id, &original.content, &content).await;
        }
        sqlx::query("DELETE FROM message_embeds WHERE message_id = $1")
            .bind(message_id)
            .execute(&st.db)
            .await?;
    }

    let message = fetch_message(&st.db, message_id).await?;
    let guild_id = access.channel.guild_id;
    st.dispatch(
        Audience::Channel {
            guild_id,
            channel_id,
        },
        ServerEvent::MessageUpdate(message.clone()),
    );
    if text_changed {
        crate::api::mentions::spawn_record(&st, guild_id, &message, true);
    }
    if text_changed && access.perms & p::EMBED_LINKS != 0 {
        embeds::spawn_previews(st.clone(), guild_id, channel_id, message_id, content);
    }
    Ok(Json(message))
}

pub async fn delete(
    State(st): State<AppState>,
    AuthUser(user): AuthUser,
    Path((channel_id, message_id)): Path<(i64, i64)>,
) -> AppResult<StatusCode> {
    let access = channel_access(&st.db, channel_id, user.id).await?;
    let msg = message_in_channel(&st.db, channel_id, message_id).await?;
    // Join and leave lines are the outhouse's, not the member's: moderators only.
    if msg.author_id != user.id || msg.system.is_some() {
        access.require(p::MANAGE_MESSAGES)?;
    }
    let keys: Vec<String> =
        sqlx::query_scalar("SELECT storage_key FROM attachments WHERE message_id = $1")
            .bind(message_id)
            .fetch_all(&st.db)
            .await?;
    sqlx::query("DELETE FROM messages WHERE id = $1")
        .bind(message_id)
        .execute(&st.db)
        .await?;
    crate::api::safety::note_deleted(&st, message_id, user.id).await;
    remove_unused_files(&st, keys).await;
    if msg.author_id != user.id {
        crate::audit::Entry::new(access.channel.guild_id, user.id, "message_delete")
            .target("member", msg.author_id, msg.author_display_name.clone())
            .details(format!(
                "In #{}: {}",
                access.channel.name,
                snippet(&msg.content, msg.attachments.len())
            ))
            .save(&st)
            .await;
    }
    if let Some(thread_id) = msg.thread_id {
        sqlx::query(
            "UPDATE threads SET message_count = GREATEST(message_count - 1, 0),
                    last_message_id = (SELECT max(id) FROM messages WHERE thread_id = $1)
             WHERE id = $1",
        )
        .bind(thread_id)
        .execute(&st.db)
        .await?;
        announce_thread(&st, access.channel.guild_id, channel_id, thread_id).await?;
    }
    st.dispatch(
        Audience::Channel {
            guild_id: access.channel.guild_id,
            channel_id,
        },
        ServerEvent::MessageDelete {
            id: message_id,
            channel_id,
        },
    );
    Ok(StatusCode::NO_CONTENT)
}

// ---- Reactions and typing ----------------------------------------------

fn check_emoji(emoji: &str) -> AppResult<()> {
    if emoji.is_empty() || emoji.len() > 64 || emoji.chars().any(char::is_whitespace) {
        return Err(AppError::BadRequest("That's not an emoji.".into()));
    }
    Ok(())
}

/// Custom emoji reactions (`<:name:id>`) must be real ones.
async fn check_custom_reaction(db: &PgPool, emoji: &str) -> AppResult<()> {
    if !emoji.starts_with('<') {
        if emoji.len() > 32 {
            return Err(AppError::BadRequest("That's not an emoji.".into()));
        }
        return Ok(());
    }
    let (name, id) = crate::api::emojis::parse_token(emoji)
        .ok_or_else(|| AppError::BadRequest("That's not an emoji.".into()))?;
    let exists: bool =
        sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM emojis WHERE id = $1 AND name = $2)")
            .bind(id)
            .bind(name)
            .fetch_one(db)
            .await?;
    if exists {
        Ok(())
    } else {
        Err(AppError::BadRequest("That emoji has been deleted.".into()))
    }
}

/// Tells everyone who can see the channel about a thread's new reply count.
pub(crate) async fn announce_thread(
    st: &AppState,
    guild_id: i64,
    channel_id: i64,
    thread_id: i64,
) -> AppResult<()> {
    if let Ok(thread) = thread_in_channel(&st.db, channel_id, thread_id).await {
        st.dispatch(
            Audience::Channel {
                guild_id,
                channel_id,
            },
            ServerEvent::ThreadUpdate(thread),
        );
    }
    Ok(())
}

pub async fn add_reaction(
    State(st): State<AppState>,
    AuthUser(user): AuthUser,
    Path((channel_id, message_id, emoji)): Path<(i64, i64, String)>,
) -> AppResult<StatusCode> {
    check_emoji(&emoji)?;
    let access = channel_access(&st.db, channel_id, user.id).await?;
    access.require(p::ADD_REACTIONS)?;
    check_custom_reaction(&st.db, &emoji).await?;
    message_in_channel(&st.db, channel_id, message_id).await?;
    if let Some((_, emoji_id)) = crate::api::emojis::parse_token(&emoji) {
        if !crate::api::emojis::may_react(
            &st.db,
            access.channel.guild_id,
            user.id,
            emoji_id,
            message_id,
            &emoji,
        )
        .await?
        {
            return Err(AppError::Refused(
                "Reacting with other outhouses' emoji comes with Golden Throne.".into(),
            ));
        }
    }
    let added = sqlx::query(
        "INSERT INTO reactions (message_id, user_id, emoji) VALUES ($1, $2, $3)
         ON CONFLICT DO NOTHING",
    )
    .bind(message_id)
    .bind(user.id)
    .bind(&emoji)
    .execute(&st.db)
    .await?
    .rows_affected()
        == 1;
    if added {
        st.dispatch(
            Audience::Channel {
                guild_id: access.channel.guild_id,
                channel_id,
            },
            ServerEvent::ReactionAdd {
                channel_id,
                message_id,
                user_id: user.id,
                emoji,
            },
        );
    }
    Ok(StatusCode::NO_CONTENT)
}

pub async fn remove_reaction(
    State(st): State<AppState>,
    AuthUser(user): AuthUser,
    Path((channel_id, message_id, emoji)): Path<(i64, i64, String)>,
) -> AppResult<StatusCode> {
    let access = channel_access(&st.db, channel_id, user.id).await?;
    let removed =
        sqlx::query("DELETE FROM reactions WHERE message_id = $1 AND user_id = $2 AND emoji = $3")
            .bind(message_id)
            .bind(user.id)
            .bind(&emoji)
            .execute(&st.db)
            .await?
            .rows_affected()
            == 1;
    if removed {
        st.dispatch(
            Audience::Channel {
                guild_id: access.channel.guild_id,
                channel_id,
            },
            ServerEvent::ReactionRemove {
                channel_id,
                message_id,
                user_id: user.id,
                emoji,
            },
        );
    }
    Ok(StatusCode::NO_CONTENT)
}

pub async fn typing(
    State(st): State<AppState>,
    AuthUser(user): AuthUser,
    Path(channel_id): Path<i64>,
) -> AppResult<StatusCode> {
    let access = channel_access(&st.db, channel_id, user.id).await?;
    access.require(p::SEND_MESSAGES)?;
    st.dispatch(
        Audience::Channel {
            guild_id: access.channel.guild_id,
            channel_id,
        },
        ServerEvent::TypingStart {
            channel_id,
            user_id: user.id,
            display_name: user.display_name,
        },
    );
    Ok(StatusCode::NO_CONTENT)
}

// ---- Pins ------------------------------------------------------------------

/// Most pins a channel can have.
pub const MAX_PINS: i64 = 50;

/// `GET /api/channels/{id}/pins`: pinned messages, most recently pinned first.
pub async fn list_pins(
    State(st): State<AppState>,
    AuthUser(user): AuthUser,
    Path(channel_id): Path<i64>,
) -> AppResult<Json<Vec<Message>>> {
    let access = channel_access(&st.db, channel_id, user.id).await?;
    access.require(p::READ_HISTORY)?;
    let sql = format!(
        "{MESSAGE_SELECT}
         WHERE m.channel_id = $1 AND m.pinned_at IS NOT NULL AND NOT m.safety_hidden
         ORDER BY m.pinned_at DESC, m.id DESC LIMIT 100"
    );
    let rows = sqlx::query_as::<_, MessageRow>(&sql)
        .bind(channel_id)
        .fetch_all(&st.db)
        .await?;
    Ok(Json(hydrate(&st.db, rows).await?))
}

async fn set_pinned(
    st: &AppState,
    user: &User,
    channel_id: i64,
    message_id: i64,
    pinned: bool,
) -> AppResult<Message> {
    let access = channel_access(&st.db, channel_id, user.id).await?;
    access.require(p::MANAGE_MESSAGES)?;
    let msg = message_in_channel(&st.db, channel_id, message_id).await?;
    if msg.pinned_at.is_some() == pinned {
        return Ok(msg);
    }
    if pinned {
        let count: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM messages WHERE channel_id = $1 AND pinned_at IS NOT NULL",
        )
        .bind(channel_id)
        .fetch_one(&st.db)
        .await?;
        if count >= MAX_PINS {
            return Err(AppError::BadRequest(format!(
                "This channel already has {MAX_PINS} pins. Unpin one first."
            )));
        }
        sqlx::query("UPDATE messages SET pinned_at = now(), pinned_by = $2 WHERE id = $1")
            .bind(message_id)
            .bind(user.id)
            .execute(&st.db)
            .await?;
    } else {
        sqlx::query("UPDATE messages SET pinned_at = NULL, pinned_by = NULL WHERE id = $1")
            .bind(message_id)
            .execute(&st.db)
            .await?;
    }
    let message = fetch_message(&st.db, message_id).await?;
    st.dispatch(
        Audience::Channel {
            guild_id: access.channel.guild_id,
            channel_id,
        },
        ServerEvent::MessageUpdate(message.clone()),
    );
    crate::audit::Entry::new(
        access.channel.guild_id,
        user.id,
        if pinned {
            "message_pin"
        } else {
            "message_unpin"
        },
    )
    .target("message", message_id, format!("#{}", access.channel.name))
    .details(format!(
        "{}: {}",
        message.author_display_name,
        snippet(&message.content, message.attachments.len())
    ))
    .save(st)
    .await;
    Ok(message)
}

/// A short quote of a message for the audit log.
fn snippet(content: &str, attachments: usize) -> String {
    let text: String = content.chars().take(120).collect();
    let text = if content.chars().count() > 120 {
        format!("“{text}…”")
    } else if text.is_empty() {
        String::new()
    } else {
        format!("“{text}”")
    };
    match (text.is_empty(), attachments) {
        (true, 0) => "(empty)".into(),
        (true, n) => format!("{n} attachment(s)"),
        (false, 0) => text,
        (false, n) => format!("{text} + {n} attachment(s)"),
    }
}

/// `PUT /api/channels/{id}/pins/{message}` (needs Manage Messages).
pub async fn pin(
    State(st): State<AppState>,
    AuthUser(user): AuthUser,
    Path((channel_id, message_id)): Path<(i64, i64)>,
) -> AppResult<Json<Message>> {
    Ok(Json(
        set_pinned(&st, &user, channel_id, message_id, true).await?,
    ))
}

/// `DELETE /api/channels/{id}/pins/{message}` (needs Manage Messages).
pub async fn unpin(
    State(st): State<AppState>,
    AuthUser(user): AuthUser,
    Path((channel_id, message_id)): Path<(i64, i64)>,
) -> AppResult<Json<Message>> {
    Ok(Json(
        set_pinned(&st, &user, channel_id, message_id, false).await?,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filenames_are_cleaned() {
        assert_eq!(clean_filename("../../etc/passwd"), "passwd");
        assert_eq!(
            clean_filename("C:\\Users\\dan\\raid plan.png"),
            "raid plan.png"
        );
        assert_eq!(clean_filename("<script>.html"), "_script_.html");
        assert_eq!(clean_filename(".."), "file");
    }

    #[test]
    fn urls_are_encoded() {
        assert_eq!(
            attachment_url("abc", "raid plan.png"),
            "/files/abc/raid%20plan.png"
        );
    }
}
