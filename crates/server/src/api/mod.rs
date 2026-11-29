//! REST API routes.

pub(crate) mod account;
mod attendance;
pub(crate) mod audit;
mod badges;
mod bnet;
mod bots;
mod channels;
pub mod components;
pub mod detector;
mod dms;
pub mod drafts;
pub mod emojis;
pub mod events;
mod feeds;
mod folders;
mod forward;
pub mod friends;
pub(crate) mod gifs;
pub mod guild_info;
pub mod guilds;
pub mod invites;
mod ipblocks;
pub mod lfg;
mod loot;
mod loot_import;
pub mod members;
pub mod mentions;
pub mod messages;
mod mrt;
mod myraids;
pub mod names;
mod notifications;
pub mod outhouses;
pub mod police;
pub mod polls;
pub mod premium;
mod profiles;
pub mod raid_settings;
pub mod recovery;
pub mod requests;
mod roles;
pub mod safety;
pub mod scheduled;
mod search;
mod softres;
pub mod sounds;
pub mod staff;
mod stickers;
pub mod threads;
pub mod transfers;
pub mod twofactor;
pub mod voice;
mod webhooks;
pub mod welcome;
mod widgets;
pub mod wow;

use axum::extract::DefaultBodyLimit;
use axum::routing::{delete, get, patch, post, put};
use axum::{Json, Router};
use outhouse_common::permissions::{all_permissions, PermissionInfo};

use crate::state::AppState;
use crate::{files, gateway};

async fn permission_list() -> Json<Vec<PermissionInfo>> {
    Json(all_permissions())
}

pub fn router(state: AppState) -> Router {
    // Premium outhouses (and premium people's DMs) take bigger files: the
    // layers allow the premium size and each handler applies the limit for
    // that channel (413 before reading when Content-Length is already over).
    let file_limit = premium::max_upload_bytes();
    let upload_limit = messages::MAX_FILES * file_limit + 1024 * 1024;
    Router::new()
        .route("/api/health", get(audit::health))
        .route("/api/permissions", get(permission_list))
        // Accounts
        .route("/api/auth/register", post(account::register))
        .route("/api/auth/registration", get(account::registration_mode))
        .route("/api/auth/login", post(account::login))
        .route("/api/auth/logout", post(account::logout))
        // Two-factor sign-in, email confirmation, password resets.
        .route("/api/auth/login/2fa", post(twofactor::login_code))
        .route("/api/auth/forgot", post(recovery::forgot))
        .route("/api/auth/reset/check", post(recovery::reset_check))
        .route("/api/auth/reset", post(recovery::reset))
        .route("/api/auth/verify-email", post(recovery::verify_email))
        .route("/api/auth/2fa", get(twofactor::status))
        .route("/api/auth/2fa/setup", post(twofactor::setup))
        .route("/api/auth/2fa/confirm", post(twofactor::confirm))
        .route(
            "/api/auth/2fa/recovery-codes",
            post(twofactor::new_recovery_codes),
        )
        .route("/api/auth/2fa/disable", post(twofactor::disable))
        .route(
            "/api/auth/2fa/devices",
            delete(twofactor::forget_all_devices),
        )
        .route(
            "/api/auth/2fa/devices/{id}",
            delete(twofactor::forget_device),
        )
        .route("/api/users/@me/email", put(recovery::change_email))
        .route("/api/users/@me/email/resend", post(recovery::resend))
        .route(
            "/api/safety/users/{id}/reset-link",
            post(recovery::owner_reset_link),
        )
        .route(
            "/api/safety/users/{id}/remove-2fa",
            post(twofactor::owner_remove),
        )
        .route("/api/safety/email-test", post(recovery::email_test))
        .route("/api/users/@me", get(account::me).patch(account::update_me))
        // Usernames: only a new pick after a staff-forced change (names.rs).
        .route("/api/users/@me/username", post(names::choose))
        .route("/api/users/@me/username/check", get(names::check))
        .route("/api/users/@me/unread", get(search::unread))
        .route("/api/users/@me/raids", get(myraids::list))
        .route(
            "/api/users/@me/widgets",
            get(widgets::get).put(widgets::set),
        )
        .route("/api/users/@me/mentions", get(mentions::list))
        .route("/api/users/@me/mentions/count", get(mentions::count))
        .route("/api/users/@me/mentions/read", post(mentions::mark_read))
        .route(
            "/api/users/@me/mentions/cleanup",
            post(mentions::cleanup_now),
        )
        // Outhouses
        .route("/api/guilds", get(guilds::list).post(guilds::create))
        .route(
            "/api/guilds/{id}",
            delete(guilds::delete).patch(guild_info::update),
        )
        .route("/api/guilds/{id}/leave", post(guilds::leave))
        .route("/api/guilds/{id}/permissions", get(guilds::my_permissions))
        .route(
            "/api/guilds/{id}/preview-permissions",
            get(guilds::preview_permissions),
        )
        .route("/api/guilds/{id}/info", get(guild_info::get))
        .route(
            "/api/guilds/{id}/icon",
            post(guild_info::upload_icon)
                .delete(guild_info::delete_icon)
                .layer(DefaultBodyLimit::max(
                    profiles::MAX_AVATAR_BYTES + 64 * 1024,
                )),
        )
        .route(
            "/api/guilds/{id}/banner",
            post(guild_info::upload_banner)
                .delete(guild_info::delete_banner)
                .layer(DefaultBodyLimit::max(
                    profiles::MAX_BANNER_BYTES + 64 * 1024,
                )),
        )
        .route(
            "/api/users/@me/guild-layout",
            get(folders::get).put(folders::put),
        )
        .route(
            "/api/guilds/{id}/invites",
            get(invites::list).post(invites::create),
        )
        .route(
            "/api/invites/{code}",
            get(invites::preview)
                .post(invites::join)
                .delete(invites::revoke),
        )
        .route("/invite/{code}", get(invites::page))
        .route("/.well-known/assetlinks.json", get(invites::asset_links))
        // Channels
        .route(
            "/api/guilds/{id}/channels",
            get(channels::list).post(channels::create),
        )
        .route(
            "/api/guilds/{id}/channels/positions",
            patch(channels::reorder),
        )
        .route(
            "/api/channels/{id}/sync-permissions",
            post(channels::sync_permissions),
        )
        .route("/api/channels/{id}/collapse", put(channels::collapse))
        .route(
            "/api/channels/{id}",
            patch(channels::update).delete(channels::delete),
        )
        .route(
            "/api/channels/{id}/age-gate",
            put(channels::accept_age_gate).delete(channels::reset_age_gate),
        )
        .route("/api/channels/{id}/ack", post(channels::ack))
        .route(
            "/api/channels/{id}/permissions",
            get(channels::list_overwrites),
        )
        .route(
            "/api/channels/{id}/permissions/{target}",
            put(channels::set_overwrite).delete(channels::delete_overwrite),
        )
        // Roles
        .route(
            "/api/guilds/{id}/roles",
            get(roles::list).post(roles::create),
        )
        .route(
            "/api/guilds/{id}/roles/{role}",
            patch(roles::update).delete(roles::delete),
        )
        // Members and moderation
        .route("/api/guilds/{id}/members", get(members::list))
        .route("/api/guilds/{id}/nickname", put(members::set_nickname))
        .route(
            "/api/guilds/{id}/members/{user}/nickname",
            put(members::set_member_nickname),
        )
        .route("/api/guilds/{id}/members/{user}", delete(members::kick))
        .route(
            "/api/guilds/{id}/members/{user}/timeout",
            post(members::timeout),
        )
        .route(
            "/api/guilds/{id}/members/{user}/roles/{role}",
            put(members::add_role).delete(members::remove_role),
        )
        .route("/api/guilds/{id}/bans", get(members::list_bans))
        .route(
            "/api/guilds/{id}/bans/{user}",
            put(members::ban).delete(members::unban),
        )
        // Messages
        .route(
            "/api/channels/{id}/messages",
            get(messages::list).post(messages::send),
        )
        .route(
            "/api/channels/{id}/messages/upload",
            post(messages::upload).layer(DefaultBodyLimit::max(upload_limit)),
        )
        // Files uploaded from the message box before sending (checked first)
        .route(
            "/api/channels/{id}/drafts",
            post(drafts::upload).layer(DefaultBodyLimit::max(file_limit + 1024 * 1024)),
        )
        .route("/api/drafts/sweep", post(drafts::sweep_now))
        .route("/api/drafts/{id}", get(drafts::get).delete(drafts::delete))
        .route(
            "/api/channels/{id}/messages/{message}",
            patch(messages::edit).delete(messages::delete),
        )
        .route(
            "/api/channels/{id}/messages/{message}/reactions/{emoji}",
            put(messages::add_reaction).delete(messages::remove_reaction),
        )
        .route("/api/channels/{id}/typing", post(messages::typing))
        .route("/api/channels/{id}/pins", get(messages::list_pins))
        .route(
            "/api/channels/{id}/pins/{message}",
            put(messages::pin).delete(messages::unpin),
        )
        .route("/api/guilds/{id}/search", get(search::search))
        // Threads and polls
        .route(
            "/api/channels/{id}/threads",
            get(threads::list).post(threads::create),
        )
        .route("/api/threads/{id}/ack", post(threads::ack))
        .route(
            "/api/threads/{id}",
            get(threads::get)
                .patch(threads::rename)
                .delete(threads::delete),
        )
        .route("/api/channels/{id}/polls", post(polls::create))
        .route("/api/channels/{id}/polls/{message}/votes", put(polls::vote))
        .route(
            "/api/channels/{id}/polls/{message}/close",
            post(polls::close),
        )
        // Direct messages
        .route("/api/dms", get(dms::list).post(dms::create))
        .route("/api/dms/requests", get(requests::list))
        .route(
            "/api/dms/requests/{id}/accept",
            post(requests::accept_route),
        )
        .route(
            "/api/dms/requests/{id}/ignore",
            post(requests::ignore_route),
        )
        .route("/api/dms/{id}", patch(dms::update))
        .route("/api/dms/{id}/recipients", post(dms::add_recipient))
        .route("/api/dms/{id}/recipients/@me", delete(dms::leave))
        .route("/api/users/@me/contacts", get(dms::contacts))
        // Custom emoji
        .route(
            "/api/guilds/{id}/emojis",
            get(emojis::list)
                .post(emojis::create)
                .layer(DefaultBodyLimit::max(emojis::MAX_EMOJI_BYTES + 64 * 1024)),
        )
        .route(
            "/api/emojis/{id}",
            patch(emojis::rename).delete(emojis::delete),
        )
        .route("/api/users/@me/emojis", get(emojis::list_mine))
        .route("/emojis/{id}", get(files::serve_emoji))
        // Webhooks and news feeds
        .route("/api/guilds/{id}/webhooks", get(webhooks::list))
        .route("/api/channels/{id}/webhooks", post(webhooks::create))
        .route("/api/webhooks/{id}", delete(webhooks::delete))
        .route("/api/webhooks/{id}/{token}", post(webhooks::execute))
        .route("/api/guilds/{id}/feeds", get(feeds::list))
        .route("/api/channels/{id}/feeds", post(feeds::create))
        .route("/api/feeds/{id}", delete(feeds::delete))
        .route("/api/feeds/{id}/check", post(feeds::check_now))
        // Voice and soundboard
        .route("/api/channels/{id}/voice/join", post(voice::join))
        .route("/api/voice/leave", post(voice::leave))
        .route("/api/voice/state", post(voice::update_state))
        .route("/api/guilds/{id}/voice", get(voice::list))
        .route(
            "/api/guilds/{id}/voice/{user}",
            patch(voice::moderate).delete(voice::disconnect),
        )
        .route(
            "/api/guilds/{id}/sounds",
            get(sounds::list)
                .post(sounds::create)
                .layer(DefaultBodyLimit::max(sounds::MAX_SOUND_BYTES + 64 * 1024)),
        )
        .route("/api/users/@me/sounds", get(sounds::list_mine))
        // Golden Throne: personal soundboard sounds
        .route(
            "/api/users/@me/personal-sounds",
            get(sounds::list_personal)
                .post(sounds::create_personal)
                .layer(DefaultBodyLimit::max(sounds::MAX_SOUND_BYTES + 64 * 1024)),
        )
        .route(
            "/api/users/@me/personal-sounds/{id}",
            patch(sounds::edit_personal).delete(sounds::delete_personal),
        )
        .route(
            "/api/users/@me/premium-entrance",
            put(sounds::set_premium_entrance).delete(sounds::clear_premium_entrance),
        )
        .route("/api/builtin-sounds", get(sounds::list_builtins))
        .route(
            "/api/guilds/{id}/hidden-sounds/{key}",
            put(sounds::hide_builtin).delete(sounds::show_builtin),
        )
        .route(
            "/api/sounds/{id}",
            patch(sounds::edit).delete(sounds::delete),
        )
        .route("/api/sounds/{id}/play", post(sounds::play))
        .route(
            "/api/sounds/{id}/favourite",
            put(sounds::add_favourite).delete(sounds::remove_favourite),
        )
        .route(
            "/api/users/@me/entrance-sound",
            get(sounds::get_entrance)
                .post(sounds::set_entrance)
                .put(sounds::set_entrance_builtin)
                .delete(sounds::delete_entrance)
                .layer(DefaultBodyLimit::max(
                    sounds::MAX_ENTRANCE_BYTES + 64 * 1024,
                )),
        )
        // Profiles
        .route("/api/profiles/{id}", get(profiles::get))
        .route("/api/users/{id}/profile/full", get(profiles::full))
        .route(
            "/api/users/@me/avatar",
            post(profiles::upload_avatar)
                .delete(profiles::delete_avatar)
                .layer(DefaultBodyLimit::max(
                    profiles::MAX_AVATAR_BYTES + 64 * 1024,
                )),
        )
        .route(
            "/api/users/@me/banner",
            post(profiles::upload_banner)
                .delete(profiles::delete_banner)
                .layer(DefaultBodyLimit::max(
                    profiles::MAX_BANNER_BYTES + 64 * 1024,
                )),
        )
        // Raid planner
        .route("/api/channels/{id}/events", post(events::create))
        .route("/api/guilds/{id}/events", get(events::list_upcoming))
        .route(
            "/api/events/{id}",
            get(events::get)
                .patch(events::update)
                .delete(events::delete),
        )
        .route(
            "/api/events/{id}/repeat-preview",
            post(events::repeat_preview),
        )
        .route("/api/events/{id}/signup", put(events::signup))
        .route("/api/events/{id}/export", get(events::export))
        .route(
            "/api/guilds/{id}/welcome",
            get(welcome::get).put(welcome::set),
        )
        .route(
            "/api/guilds/{id}/raid-settings",
            get(raid_settings::get).put(raid_settings::set),
        )
        .route("/api/events/{id}/signups/{user}", delete(events::withdraw))
        .route(
            "/api/events/{id}/attendance",
            get(attendance::get).put(attendance::set),
        )
        // Raid composition, soft reserves and the loot log
        .route("/api/events/{id}/composition", get(events::composition))
        .route("/api/events/{id}/loot-table", get(loot::get_table))
        .route("/api/events/{id}/loot-items", post(loot::add_item))
        .route(
            "/api/events/{id}/loot-table/refresh",
            post(loot::refresh_table),
        )
        .route(
            "/api/events/{id}/loot-sources",
            post(loot::add_source).delete(loot::remove_source),
        )
        .route("/api/wow/item-icons/{id}", get(loot::item_icon))
        .route(
            "/api/events/{id}/loot-items/{item}",
            delete(loot::remove_item),
        )
        .route("/api/events/{id}/reserves", put(loot::reserve))
        .route("/api/events/{id}/reserves/lock", put(loot::set_lock))
        .route("/api/events/{id}/reserves/export", get(softres::export))
        .route("/api/events/{id}/softres/gargul", get(softres::gargul))
        .route("/api/events/{id}/reserves/{item}", delete(loot::unreserve))
        .route(
            "/api/events/{id}/loot",
            get(loot::raid_awards).post(loot::award),
        )
        .route("/api/loot/{id}", delete(loot::remove_award))
        .route("/api/guilds/{id}/loot", get(loot_import::guild_log))
        .route(
            "/api/guilds/{id}/loot/summary",
            get(loot_import::guild_summary),
        )
        .route(
            "/api/guilds/{id}/loot/export",
            get(loot_import::guild_export),
        )
        .route(
            "/api/guilds/{id}/loot/preview",
            post(loot_import::guild_preview),
        )
        .route(
            "/api/guilds/{id}/loot/import",
            post(loot_import::guild_import),
        )
        .route(
            "/api/guilds/{id}/loot/imports",
            get(loot_import::list_imports),
        )
        .route("/api/loot/imports/{id}", delete(loot_import::undo_import))
        .route(
            "/api/events/{id}/loot/preview",
            post(loot_import::raid_preview),
        )
        .route(
            "/api/events/{id}/loot/import",
            post(loot_import::raid_import),
        )
        .route("/api/events/{id}/won-locks", get(loot::get_won_locks))
        .route("/api/users/{id}/loot", get(loot_import::user_loot))
        .route("/api/guilds/{id}/loot-instances", get(loot::instances))
        .route("/api/wow/items", get(loot::search_item))
        .route("/api/wow/items/{id}", get(loot::get_item))
        // Attendance from Method Raid Tools
        .route("/api/events/{id}/attendance/mrt", get(mrt::raid_attendance))
        .route("/api/guilds/{id}/attendance", get(mrt::guild_table))
        .route(
            "/api/events/{id}/attendance/mrt/preview",
            post(mrt::raid_preview),
        )
        .route(
            "/api/events/{id}/attendance/mrt/import",
            post(mrt::raid_import),
        )
        .route(
            "/api/events/{id}/attendance/reliability",
            get(mrt::reliability),
        )
        .route(
            "/api/guilds/{id}/attendance/mrt/preview",
            post(mrt::guild_preview),
        )
        .route(
            "/api/guilds/{id}/attendance/mrt/import",
            post(mrt::guild_import),
        )
        .route(
            "/api/guilds/{id}/attendance/mrt/imports",
            get(mrt::list_imports),
        )
        .route(
            "/api/guilds/{id}/attendance/mrt/characters",
            get(mrt::guild_characters),
        )
        .route("/api/attendance/imports/{id}", delete(mrt::delete_import))
        .route("/api/users/{id}/attendance", get(mrt::user_attendance))
        // WoW tools: group finder, items, characters, Battle.net
        .route("/api/wow/info", get(wow::info))
        .route("/api/channels/{id}/lfg", post(lfg::create))
        .route("/api/channels/{id}/lfg/{message}/join", put(lfg::join))
        .route(
            "/api/channels/{id}/lfg/{message}/members/{user}",
            delete(lfg::remove_member),
        )
        .route("/api/channels/{id}/lfg/{message}/close", post(lfg::close))
        .route("/api/channels/{id}/wow/item", post(wow::item_command))
        .route("/api/channels/{id}/wow/char", post(wow::char_command))
        .route(
            "/api/users/@me/characters",
            get(wow::list_mine).post(wow::create_character),
        )
        .route(
            "/api/characters/{id}",
            patch(wow::update_character).delete(wow::delete_character),
        )
        .route("/api/wow/armory/lookup", post(crate::armory::lookup))
        .route("/api/wow/avatars/{key}", get(crate::armory::avatar))
        .route("/api/characters/{id}/refresh", post(crate::armory::refresh))
        .route("/api/bnet/status", get(bnet::status))
        .route("/api/bnet/authorize", post(bnet::authorize))
        .route("/api/bnet/link", delete(bnet::unlink))
        .route("/api/bnet/callback", get(bnet::callback))
        // Bots and slash commands
        .route("/api/guilds/{id}/bots", get(bots::list).post(bots::create))
        .route("/api/bots/{id}", delete(bots::delete))
        .route("/api/bots/{id}/token", post(bots::reset_token))
        .route(
            "/api/guilds/{id}/commands",
            get(bots::list_commands).put(bots::set_commands),
        )
        .route("/api/channels/{id}/interactions", post(bots::interact))
        .route("/api/interactions/{id}/reply", post(bots::reply))
        // Bot message components (buttons, select menus), automod, thread defaults
        .route(
            "/api/channels/{id}/messages/{message}/interactions",
            post(components::use_component),
        )
        .route("/api/interactions/{id}/callback", post(bots::callback))
        .route(
            "/api/channels/{id}/automod",
            get(crate::automod::get_channel).put(crate::automod::set_channel),
        )
        .route(
            "/api/guilds/{id}/automod",
            get(crate::automod::get_guild).put(crate::automod::set_guild),
        )
        .route(
            "/api/channels/{id}/thread-defaults",
            get(threads::get_defaults).put(threads::set_defaults),
        )
        // Audit log, server status, badges
        .route("/api/guilds/{id}/audit-log", get(audit::list))
        .route("/api/guilds/{id}/server-status", get(audit::server_status))
        .route("/api/users/@me/site-owner", get(audit::site_owner))
        .route(
            "/api/guilds/{id}/badges",
            get(badges::list).post(badges::create),
        )
        .route(
            "/api/badges/{id}",
            patch(badges::update).delete(badges::delete),
        )
        .route(
            "/api/badges/{id}/members/{user}",
            put(badges::award).delete(badges::revoke),
        )
        // Notifications and Web Push
        .route("/api/users/@me/notifications", get(notifications::get))
        .route(
            "/api/users/@me/notifications/guilds/{id}",
            put(notifications::set_level),
        )
        .route(
            "/api/users/@me/notifications/channels/{id}",
            put(notifications::set_mute),
        )
        .route(
            "/api/push/subscriptions",
            post(notifications::subscribe).delete(notifications::unsubscribe),
        )
        .route("/api/push/test", post(notifications::test))
        // Friends, blocks and privacy
        .route(
            "/api/users/@me/relationships",
            get(friends::list).post(friends::add_by_username),
        )
        .route(
            "/api/users/@me/relationships/{id}",
            put(friends::add_by_id).delete(friends::remove),
        )
        .route(
            "/api/users/@me/blocks/{id}",
            put(friends::block).delete(friends::unblock),
        )
        .route(
            "/api/users/@me/privacy",
            get(friends::get_privacy).put(friends::set_privacy),
        )
        // Stickers
        .route(
            "/api/guilds/{id}/stickers",
            get(stickers::list)
                .post(stickers::create)
                .layer(DefaultBodyLimit::max(
                    stickers::MAX_STICKER_BYTES + 64 * 1024,
                )),
        )
        .route(
            "/api/stickers/{id}",
            patch(stickers::update).delete(stickers::delete),
        )
        .route("/api/users/@me/stickers", get(stickers::list_mine))
        .route("/api/channels/{id}/stickers", post(stickers::send))
        .route("/stickers/{id}", get(stickers::serve))
        // Forwarding and scheduled messages
        .route(
            "/api/channels/{id}/messages/{message}/forward",
            post(forward::forward),
        )
        .route("/api/users/@me/scheduled", get(scheduled::list))
        .route("/api/channels/{id}/scheduled", post(scheduled::create))
        .route(
            "/api/scheduled/{id}",
            patch(scheduled::update).delete(scheduled::delete),
        )
        .route("/api/scheduled/{id}/send", post(scheduled::send_now))
        // Safety: reports, the site owner's console, teen protections
        .route("/api/reports", post(safety::create))
        .route("/api/users/{id}/contact", get(safety::contact))
        .route("/api/safety/summary", get(safety::summary))
        .route("/api/safety/reports", get(safety::list))
        .route("/api/safety/reports/{id}", get(safety::get))
        .route(
            "/api/safety/reports/{id}/actions",
            post(safety::report_action),
        )
        .route("/api/safety/reports/{id}/export", get(safety::export))
        .route(
            "/api/safety/reports/{id}/files/{key}",
            get(safety::report_file),
        )
        // Handing evidence to police (site owner only; police open /evidence/{token})
        .route(
            "/api/safety/reports/{id}/police-links",
            post(police::create_link),
        )
        .route(
            "/api/safety/reports/{id}/police-links/{link}/revoke",
            post(police::revoke_link),
        )
        .route(
            "/api/safety/reports/{id}/handover-download",
            post(police::download_here),
        )
        .route(
            "/evidence/{token}",
            get(police::police_page).post(police::police_download),
        )
        .route("/api/safety/users", get(safety::find_users))
        .route("/api/safety/users/{id}", get(safety::get_user))
        .route("/api/safety/users/{id}/ips", get(safety::user_ips))
        .route("/api/safety/users/{id}/same-ip", get(safety::same_ip))
        // Site staff (staff.rs): the owner's Staff page, staff activity,
        // two-person approvals
        .route("/api/safety/staff", get(staff::list).post(staff::add))
        .route("/api/safety/staff/candidate", get(staff::candidate))
        .route("/api/safety/staff/activity", get(staff::activity))
        .route(
            "/api/safety/staff/{id}",
            put(staff::update).delete(staff::remove),
        )
        .route("/api/safety/staff-settings", put(staff::set_settings))
        .route("/api/safety/staff-requests", get(staff::list_requests))
        .route(
            "/api/safety/staff-requests/{id}/approve",
            post(staff::approve),
        )
        .route(
            "/api/safety/staff-requests/{id}/decline",
            post(staff::decline),
        )
        .route(
            "/api/safety/staff-requests/{id}/cancel",
            post(staff::cancel),
        )
        // Outhouse ownership transfers (transfers.rs)
        .route("/api/guilds/{id}/transfer", post(transfers::owner_start))
        .route("/api/users/@me/transfers", get(transfers::mine))
        .route("/api/transfers/{id}/accept", post(transfers::accept))
        .route("/api/transfers/{id}/decline", post(transfers::decline))
        .route("/api/transfers/{id}/cancel", post(transfers::cancel))
        .route(
            "/api/transfers/{id}/still-here",
            post(transfers::still_here),
        )
        .route(
            "/api/transfers/confirm-owner/check",
            post(transfers::confirm_check),
        )
        .route(
            "/api/transfers/confirm-owner",
            post(transfers::confirm_owner),
        )
        .route("/api/transfers/sweep", post(transfers::sweep_now))
        .route(
            "/api/safety/outhouses/{id}/transfer",
            post(transfers::staff_start),
        )
        .route("/api/safety/ips/purge", post(safety::purge_ips_now))
        .route(
            "/api/safety/users/{id}/actions",
            post(safety::user_action_route),
        )
        .route("/api/safety/log", get(safety::get_log))
        .route(
            "/api/safety/username-words",
            get(names::list_words)
                .post(names::add_word)
                .delete(names::remove_word),
        )
        .route(
            "/api/safety/settings",
            get(safety::get_settings).put(safety::set_settings),
        )
        .route("/api/safety/guilds/{id}/family", put(safety::set_family))
        .route("/api/safety/digest", get(safety::digest))
        .route("/api/safety/server-status", get(outhouses::server_status))
        // Disk space (site owner): Server status → Storage (storage.rs).
        .route("/api/safety/storage", get(crate::storage::status))
        .route("/api/safety/storage/top", get(crate::storage::top))
        .route(
            "/api/safety/storage/test-disk",
            post(crate::storage::test_disk),
        )
        .route("/api/safety/outhouses", get(outhouses::list))
        .route("/api/safety/outhouses/{id}", get(outhouses::get))
        .route(
            "/api/safety/outhouses/{id}/actions",
            post(outhouses::action),
        )
        .route(
            "/api/safety/outhouses/{id}/remove-members-now",
            post(outhouses::remove_members_now),
        )
        .route(
            "/api/safety/outhouses/{id}/channels/{channel}/messages",
            get(outhouses::channel_history),
        )
        // Blocked networks (permanent suspensions; site owner only)
        .route(
            "/api/safety/users/{id}/ip-block-preview",
            get(ipblocks::preview),
        )
        .route("/api/safety/users/{id}/ip-blocks", post(ipblocks::create))
        .route("/api/safety/ip-blocks", get(ipblocks::list))
        .route("/api/safety/ip-blocks/reload", post(ipblocks::reload_now))
        .route("/api/safety/ip-blocks/{id}/remove", post(ipblocks::remove))
        .route("/api/safety/ip-blocks/{id}/extend", post(ipblocks::extend))
        // The image detector (site owner's settings; revealing held pictures)
        .route(
            "/api/safety/detector",
            get(detector::get_settings).put(detector::set_settings),
        )
        .route(
            "/api/safety/guilds/{id}/detector",
            get(detector::get_guild_settings).put(detector::set_guild_settings),
        )
        .route("/api/attachments/{id}/reveal", get(detector::reveal))
        // Premium: Golden Throne and Golden Outhouse (premium.rs)
        .route("/api/premium/perks", get(premium::perks))
        .route("/api/premium/sweep", post(premium::sweep_now))
        .route("/api/users/@me/premium", get(premium::my_status))
        .route(
            "/api/users/@me/premium/slot",
            put(premium::set_slot).delete(premium::clear_slot),
        )
        .route("/api/users/@me/theme", put(premium::set_theme))
        .route(
            "/api/users/@me/profile-gradient",
            put(premium::set_gradient),
        )
        .route("/api/guilds/{id}/premium", get(premium::guild_status))
        .route(
            "/api/guilds/{id}/premium-settings",
            put(premium::set_guild_settings),
        )
        .route(
            "/api/guilds/{id}/vanity",
            put(premium::set_vanity).delete(premium::clear_vanity),
        )
        .route("/api/safety/premium", get(premium::list))
        .route("/api/safety/premium-settings", put(premium::set_switches))
        .route("/api/safety/users/{id}/premium", post(premium::grant_user))
        .route(
            "/api/safety/users/{id}/premium/revoke",
            post(premium::revoke_user),
        )
        .route(
            "/api/safety/outhouses/{id}/premium",
            post(premium::grant_guild),
        )
        .route(
            "/api/safety/outhouses/{id}/premium/revoke",
            post(premium::revoke_guild),
        )
        // GIFs, files, gateway
        .route("/api/gifs", get(gifs::search))
        // Remote pictures and videos, fetched and cached by this server.
        .route("/api/media/sign", post(crate::media_proxy::sign_urls))
        .route("/api/media/{sig}", get(crate::media_proxy::serve))
        .route("/files/{key}/{name}", get(files::serve))
        .route("/api/gateway", get(gateway::gateway))
        // Each request gets its own staff context (for the safety log).
        .layer(axum::middleware::from_fn(staff::scope_ctx))
        .with_state(state)
}
