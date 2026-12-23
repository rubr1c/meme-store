//! What the bot does when it is used inside Discord:
//!
//! - **`/meme`** searches the library. Picking one of the suggestions posts that meme (its
//!   Discord link, or the words of a text meme). Pressing Enter on plain words opens a preview
//!   only the user sees, with ◀ ▶ to page through the matches and a Send button.
//! - **Save to Meme Store** (a message's *Apps* menu) adds that message's memes.
//! - **The inbox channel**: whatever is posted there is added.
//!
//! Commands reach the app over the gateway ([`crate::gateway`]), so they only work while the
//! app runs. Only the bot's owner may use them, unless `/meme` is opened to the server.

use crate::client::{snowflake_ms, url_expiry_ms, ApiError, Client, Message, Page};
use crate::sync::{self, DiscordSettings, LinkResult};
use anyhow::Result;
use meme_core::jobs;
use meme_core::search::{SearchRequest, Sort};
use meme_core::{now_ms, ItemSummary, Kind, Library};
use rusqlite::{params, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::future::Future;
use std::sync::Mutex;
use std::time::{Duration, Instant};

pub const KEY_BOT_ON: &str = "discord_bot_on";
pub const KEY_BOT_EVERYONE: &str = "discord_bot_everyone";
pub const KEY_INBOX: &str = "discord_inbox_channel";
/// `channel:message`: the newest inbox message already looked at.
const KEY_INBOX_LAST: &str = "discord_inbox_last";
/// The command list Discord was last given, so it is only sent again when it changes.
const KEY_COMMANDS: &str = "discord_bot_commands";

pub const SAVE_COMMAND: &str = "Save to Meme Store";

/// Discord drops a command that isn't answered within 3 s; past this, say "thinking…" first.
const PATIENCE: Duration = Duration::from_millis(1500);
/// A preview's buttons work for as long as Discord accepts answers to its command.
const SESSION_LIFE: Duration = Duration::from_secs(14 * 60);
/// Flag for an answer only the person who asked can see.
const ONLY_YOU: u64 = 64;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct BotSettings {
    /// Listen for commands at all.
    pub on: bool,
    /// Let everyone in the user's server use `/meme` (never "Save to Meme Store").
    pub everyone: bool,
    pub inbox_channel_id: Option<String>,
}

pub fn load_bot_settings(lib: &Library) -> BotSettings {
    let get = |k: &str| lib.get_setting(k).ok().flatten();
    BotSettings {
        on: get(KEY_BOT_ON).as_deref() != Some("0"),
        everyone: get(KEY_BOT_EVERYONE).as_deref() == Some("1"),
        inbox_channel_id: get(KEY_INBOX).filter(|s| !s.is_empty()),
    }
}

pub fn save_bot_settings(lib: &Library, s: &BotSettings) -> Result<()> {
    if load_bot_settings(lib).inbox_channel_id != s.inbox_channel_id {
        // Another inbox (or the same one chosen again later): it starts from now.
        lib.set_setting(KEY_INBOX_LAST, "")?;
    }
    lib.set_setting(KEY_BOT_ON, if s.on { "1" } else { "0" })?;
    lib.set_setting(KEY_BOT_EVERYONE, if s.everyone { "1" } else { "0" })?;
    lib.set_setting(KEY_INBOX, s.inbox_channel_id.as_deref().unwrap_or(""))?;
    Ok(())
}

// ------------------------------------------------------------------ setting the bot up

/// The bot's application, as far as commands care.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BotInfo {
    pub app_id: String,
    /// Who the library belongs to: the application's owner (or its team).
    pub owners: Vec<String>,
    /// The application can be added to an account, so commands work in any chat.
    pub user_install: bool,
}

impl BotInfo {
    /// Link that adds the bot to the user's own account.
    pub fn install_url(&self) -> String {
        format!("https://discord.com/oauth2/authorize?client_id={}&integration_type=1&scope=applications.commands", self.app_id)
    }
}

pub fn read_application(app: &Value) -> BotInfo {
    let mut owners: Vec<String> = Vec::new();
    let mut add = |v: &Value| {
        if let Some(id) = v.as_str().filter(|s| !s.is_empty()) {
            if !owners.iter().any(|o| o == id) {
                owners.push(id.to_string());
            }
        }
    };
    add(&app["owner"]["id"]);
    add(&app["team"]["owner_user_id"]);
    for m in app["team"]["members"].as_array().into_iter().flatten() {
        add(&m["user"]["id"]);
    }
    BotInfo {
        app_id: app["id"].as_str().unwrap_or_default().to_string(),
        owners,
        user_install: app["integration_types_config"].get("1").is_some(),
    }
}

/// The bot's commands. With `user_install` they also work in DMs and other servers.
pub fn commands(user_install: bool) -> Value {
    let (installs, places) = if user_install { (json!([0, 1]), json!([0, 1, 2])) } else { (json!([0]), json!([0, 1])) };
    json!([
        {
            "name": "meme", "type": 1,
            "description": "Find a meme in Meme Store and post it",
            "options": [{
                "type": 3, "name": "search", "required": true, "autocomplete": true,
                "description": "Words on the meme, its title or a tag",
            }],
            "integration_types": installs, "contexts": places,
        },
        { "name": SAVE_COMMAND, "type": 3, "integration_types": installs, "contexts": places },
    ])
}

/// Read the bot's application and make sure Discord knows its commands.
pub async fn prepare(lib: &Library, client: &Client) -> Result<BotInfo> {
    let info = read_application(&client.application().await?);
    register(lib, client, &info).await?;
    Ok(info)
}

async fn register(lib: &Library, client: &Client, info: &BotInfo) -> Result<()> {
    let list = commands(info.user_install);
    let mark = format!("{}:{list}", info.app_id);
    if lib.get_setting(KEY_COMMANDS)?.as_deref() == Some(mark.as_str()) {
        return Ok(());
    }
    client.set_commands(&info.app_id, &list).await?;
    lib.set_setting(KEY_COMMANDS, &mark)?;
    Ok(())
}

/// Let the application be added to an account (the "User Install" switch in Discord's
/// developer portal), then offer the commands there too.
pub async fn enable_user_install(lib: &Library, client: &Client) -> Result<BotInfo> {
    let app = client.application().await?;
    if !read_application(&app).user_install {
        let mut config = app["integration_types_config"].as_object().cloned().unwrap_or_default();
        config.entry("0".to_string()).or_insert_with(|| json!({}));
        config.insert("1".into(), json!({ "oauth2_install_params": { "scopes": ["applications.commands"], "permissions": "0" } }));
        if let Err(first) = client.edit_application(&json!({ "integration_types_config": config })).await {
            // Some applications only take the bare form.
            config.insert("1".into(), json!({}));
            if client.edit_application(&json!({ "integration_types_config": config })).await.is_err() {
                return Err(first.into());
            }
        }
    }
    prepare(lib, client).await
}

// ------------------------------------------------------------------ answering

/// Open previews: which memes each one pages through.
#[derive(Default)]
pub struct Sessions(Mutex<HashMap<String, Session>>);

#[derive(Clone)]
struct Session {
    ids: Vec<i64>,
    /// Token of the `/meme` that opened the preview (to remove it once a meme is sent).
    token: String,
    at: Instant,
}

impl Sessions {
    fn put(&self, key: &str, ids: Vec<i64>, token: &str) {
        let mut map = self.0.lock().unwrap();
        map.retain(|_, s| s.at.elapsed() < SESSION_LIFE);
        map.insert(key.to_string(), Session { ids, token: token.to_string(), at: Instant::now() });
    }
    fn get(&self, key: &str) -> Option<Session> {
        self.0.lock().unwrap().get(key).filter(|s| s.at.elapsed() < SESSION_LIFE).cloned()
    }
    fn remove(&self, key: &str) {
        self.0.lock().unwrap().remove(key);
    }
}

/// What handling one interaction came to.
#[derive(Debug, Default)]
pub struct Handled {
    /// One line for the bot's log.
    pub log: String,
    /// Downloads or link jobs were queued: wake the workers.
    pub queued: bool,
}

fn handled(log: impl Into<String>) -> Handled {
    Handled { log: log.into(), queued: false }
}

fn only_you(text: impl Into<String>) -> Value {
    json!({ "content": text.into(), "flags": ONLY_YOU })
}

/// The answer to one interaction: sent at once, or after a "thinking…" when the work was slow.
struct Reply<'a> {
    client: &'a Client,
    app_id: &'a str,
    id: &'a str,
    token: &'a str,
    deferred: bool,
}

impl Reply<'_> {
    /// Wait for `work`. If it outlasts Discord's patience, tell Discord the answer is coming
    /// (`kind` 4: a new message, private or not; 7: a change to the preview).
    async fn slow<T>(&mut self, kind: u8, private: bool, work: impl Future<Output = T>) -> T {
        tokio::pin!(work);
        match tokio::time::timeout(PATIENCE, &mut work).await {
            Ok(v) => v,
            Err(_) => {
                let wait = match kind {
                    7 => json!({ "type": 6 }),
                    _ => json!({ "type": 5, "data": { "flags": if private { ONLY_YOU } else { 0 } } }),
                };
                if self.client.interaction_callback(self.id, self.token, &wait).await.is_ok() {
                    self.deferred = true;
                }
                work.await
            }
        }
    }

    async fn send(&self, kind: u8, mut data: Value) -> Result<(), ApiError> {
        if self.deferred {
            // Whether it is private was settled by the "thinking…".
            if let Some(o) = data.as_object_mut() {
                o.remove("flags");
            }
            self.client.edit_original(self.app_id, self.token, &data).await
        } else {
            self.client.interaction_callback(self.id, self.token, &json!({ "type": kind, "data": data })).await
        }
    }
}

/// Handle one interaction from the gateway: a command, a request for suggestions or a
/// button press. Always answers Discord, also when something goes wrong.
pub async fn handle(lib: &Library, client: &Client, info: &BotInfo, sessions: &Sessions, it: &Value) -> Handled {
    match handle_inner(lib, client, info, sessions, it).await {
        Ok(h) => h,
        Err(e) => {
            if matches!(it["type"].as_u64(), Some(2 | 3)) {
                let (id, token) = (it["id"].as_str().unwrap_or(""), it["token"].as_str().unwrap_or(""));
                let sorry = json!({ "type": 4, "data": only_you(format!("That didn't work: {e:#}")) });
                let _ = client.interaction_callback(id, token, &sorry).await;
            }
            handled(format!("failed: {e:#}"))
        }
    }
}

async fn handle_inner(lib: &Library, client: &Client, info: &BotInfo, sessions: &Sessions, it: &Value) -> Result<Handled> {
    let (id, token) = (it["id"].as_str().unwrap_or(""), it["token"].as_str().unwrap_or(""));
    let user = it["member"]["user"]["id"].as_str().or_else(|| it["user"]["id"].as_str()).unwrap_or("");
    let guild = it["guild_id"].as_str();
    let data = &it["data"];
    let settings = sync::load_settings(lib)?;
    let bot = load_bot_settings(lib);
    let owner = !user.is_empty() && info.owners.iter().any(|o| o == user);
    let may_search = owner || (bot.everyone && guild.is_some() && guild == settings.guild_id.as_deref());
    let mut reply = Reply { client, app_id: &info.app_id, id, token, deferred: false };

    match (it["type"].as_u64(), data["type"].as_u64()) {
        // Suggestions while typing `/meme`.
        (Some(4), _) => {
            let typed = data["options"]
                .as_array()
                .and_then(|o| o.iter().find(|o| o["focused"].as_bool() == Some(true)))
                .and_then(|o| o["value"].as_str())
                .unwrap_or("");
            let choices = if may_search { suggest(lib, typed) } else { Vec::new() };
            let n = choices.len();
            client.interaction_callback(id, token, &json!({ "type": 8, "data": { "choices": choices } })).await?;
            Ok(handled(format!("{n} suggestions")))
        }
        // "Save to Meme Store" on a message.
        (Some(2), Some(3)) => {
            if !owner {
                reply.send(4, only_you("Only the owner of this Meme Store can save memes to it.")).await?;
                return Ok(handled("save refused: not the owner"));
            }
            let target = data["target_id"].as_str().unwrap_or("");
            let Ok(msg) = serde_json::from_value::<Message>(data["resolved"]["messages"][target].clone()) else {
                reply.send(4, only_you("Couldn't read that message.")).await?;
                return Ok(handled("save: unreadable message"));
            };
            let saved = save_message(lib, &settings, guild, &msg)?;
            reply.send(4, only_you(saved.words())).await?;
            Ok(Handled { log: format!("save: {} queued, {} already there", saved.queued, saved.already), queued: saved.queued > 0 })
        }
        // `/meme`.
        (Some(2), _) => {
            if !may_search {
                reply.send(4, only_you("This is a private meme library.")).await?;
                return Ok(handled("/meme refused: not allowed"));
            }
            let typed = data["options"]
                .as_array()
                .and_then(|o| o.iter().find(|o| o["name"].as_str() == Some("search")))
                .and_then(|o| o["value"].as_str())
                .unwrap_or("")
                .trim();
            // A picked suggestion arrives as `#<id>`.
            if let Some(item) = typed.strip_prefix('#').and_then(|n| n.parse::<i64>().ok()) {
                let sent = send_item(lib, &mut reply, item).await?;
                return Ok(handled(if sent { format!("/meme: sent meme {item}") } else { format!("/meme: meme {item} can't be sent") }));
            }
            let ids: Vec<i64> = find(lib, typed, 50).iter().map(|i| i.id).collect();
            if ids.is_empty() {
                reply.send(4, only_you(format!("Nothing found for “{}”.", clip(typed, 80)))).await?;
                return Ok(handled("/meme: nothing found"));
            }
            sessions.put(id, ids.clone(), token);
            let preview = reply.slow(4, true, page(lib, client, id, &ids, 0)).await;
            reply.send(4, preview).await?;
            Ok(handled(format!("/meme: preview of {} matches", ids.len())))
        }
        // A button under a preview: `ms:<preview>:<position>:<prev|next|send>`.
        (Some(3), _) => {
            if !may_search {
                return Ok(handled("button refused: not allowed"));
            }
            let custom = data["custom_id"].as_str().unwrap_or("");
            let mut parts = custom.split(':');
            let (Some("ms"), Some(key), Some(at), Some(act)) = (parts.next(), parts.next(), parts.next().and_then(|n| n.parse::<usize>().ok()), parts.next())
            else {
                return Ok(handled("unknown button"));
            };
            let Some(session) = sessions.get(key).filter(|s| at < s.ids.len()) else {
                let gone = json!({ "content": "That search has run out. Use /meme again.", "embeds": [], "components": [] });
                reply.send(7, gone).await?;
                return Ok(handled("button: search ran out"));
            };
            match act {
                "send" => {
                    let item = session.ids[at];
                    if send_item(lib, &mut reply, item).await? {
                        sessions.remove(key);
                        // The meme is posted; take the preview away.
                        let _ = client.delete_original(&info.app_id, &session.token).await;
                        return Ok(handled(format!("/meme: sent meme {item} from the preview")));
                    }
                    Ok(handled(format!("/meme: meme {item} can't be sent")))
                }
                _ => {
                    let to = if act == "prev" { at.saturating_sub(1) } else { (at + 1).min(session.ids.len() - 1) };
                    let preview = reply.slow(7, true, page(lib, client, key, &session.ids, to)).await;
                    reply.send(7, preview).await?;
                    Ok(handled(format!("preview: {} of {}", to + 1, session.ids.len())))
                }
            }
        }
        _ => Ok(handled("ignored")),
    }
}

/// What gets posted for a meme, or why it can't be.
enum Post {
    Ready(String),
    No(String),
}

async fn post_for(lib: &Library, client: &Client, item_id: i64) -> Post {
    if lib.is_trashed(item_id).unwrap_or(true) {
        return Post::No("That meme isn't in the library any more.".into());
    }
    let Ok(item) = lib.get_item(item_id) else {
        return Post::No("That meme isn't in the library any more.".into());
    };
    if item.summary.kind == Kind::Text {
        let text = item.text_body.trim();
        return if text.is_empty() { Post::No("That text meme is empty.".into()) } else { Post::Ready(clip(text, 2000)) };
    }
    match sync::fresh_link(lib, Some(client), item_id).await {
        Ok(LinkResult::Ready { url }) => Post::Ready(url),
        Ok(LinkResult::Uploading) => Post::No("That meme isn't on Discord yet. It is uploading now, so try again in a bit.".into()),
        Ok(LinkResult::NotOnDiscord) => Post::No("That meme isn't on Discord, and there is no vault channel to upload it to.".into()),
        Err(e) => Post::No(format!("Couldn't get that meme's link: {e:#}")),
    }
}

/// Post a meme where the command was used. False (with a private note why) if it can't be.
async fn send_item(lib: &Library, reply: &mut Reply<'_>, item_id: i64) -> Result<bool> {
    let client = reply.client;
    match reply.slow(4, false, post_for(lib, client, item_id)).await {
        Post::Ready(text) => {
            // Never let a meme's words ping people.
            reply.send(4, json!({ "content": text, "allowed_mentions": { "parse": [] } })).await?;
            let _ = lib.mark_used(&[item_id]);
            Ok(true)
        }
        Post::No(why) => {
            reply.send(4, only_you(why)).await?;
            Ok(false)
        }
    }
}

/// One page of a preview: the meme at `at`, with ◀ Send ▶ under it.
async fn page(lib: &Library, client: &Client, key: &str, ids: &[i64], at: usize) -> Value {
    let id = ids[at];
    let summary = lib.summaries(&[id]).ok().and_then(|mut v| v.pop());
    let ocr = lib.ocr_snippets(&[id], 120).unwrap_or_default();
    let name = summary.as_ref().map(|s| label(s, ocr.get(&id))).unwrap_or_else(|| format!("meme {id}"));
    let head = format!("**{} of {}** · {name}", at + 1, ids.len());
    let kind = summary.as_ref().map(|s| s.kind).unwrap_or(Kind::Image);
    let (content, embeds, can_send) = match post_for(lib, client, id).await {
        Post::No(why) => (format!("{head}\n{why}"), json!([]), false),
        Post::Ready(text) => match kind {
            Kind::Text => (format!("{head}\n>>> {}", clip(&text, 1500)), json!([]), true),
            Kind::Image | Kind::Gif => (head, json!([{ "image": { "url": text } }]), true),
            Kind::Video => (format!("{head}\n[video]({text})"), json!([]), true),
            Kind::Audio => (format!("{head}\n[sound]({text})"), json!([]), true),
        },
    };
    let button = |label: &str, act: &str, style: u8, disabled: bool| {
        json!({ "type": 2, "style": style, "label": label, "custom_id": format!("ms:{key}:{at}:{act}"), "disabled": disabled })
    };
    json!({
        "content": content,
        "embeds": embeds,
        "flags": ONLY_YOU,
        "allowed_mentions": { "parse": [] },
        "components": [{ "type": 1, "components": [
            button("◀", "prev", 2, at == 0),
            button("Send", "send", 3, !can_send),
            button("▶", "next", 2, at + 1 >= ids.len()),
        ] }],
    })
}

// ------------------------------------------------------------------ searching

/// Memes matching what was typed that can be posted (on Discord, or text), best first.
/// Nothing typed lists the ones used most and latest.
fn find(lib: &Library, typed: &str, want: usize) -> Vec<ItemSummary> {
    let query = typed.trim();
    let req = SearchRequest {
        query: query.to_string(),
        sort: if query.is_empty() { Sort::Frecent } else { Sort::Auto },
        limit: Some(want as i64 * 2 + 10),
        ..Default::default()
    };
    let can_post = |i: &ItemSummary| i.on_discord || i.kind == Kind::Text;
    let found = lib.search(&req).map(|r| r.items).unwrap_or_default();
    let mut out: Vec<ItemSummary> = found.into_iter().filter(can_post).take(want).collect();
    // Not enough by words: add the memes that show what was typed (picture search, if on).
    let words = meme_core::search::plain_words(query);
    if out.len() < want && !words.is_empty() {
        if let Some(look) = PICTURE_SEARCH.get() {
            let ranked = look(&words);
            if !ranked.is_empty() {
                let more = lib.search_ranked(&req, &ranked).map(|r| r.items).unwrap_or_default();
                for i in more.into_iter().filter(can_post) {
                    if out.len() >= want {
                        break;
                    }
                    if !out.iter().any(|o| o.id == i.id) {
                        out.push(i);
                    }
                }
            }
        }
    }
    out
}

/// Finds memes by what they show: words in, content hashes out (best first).
pub type PictureSearch = Box<dyn Fn(&str) -> Vec<String> + Send + Sync>;
static PICTURE_SEARCH: std::sync::OnceLock<PictureSearch> = std::sync::OnceLock::new();

/// Let `/meme` also find memes by what they show (the app sets this once at start).
pub fn set_picture_search(f: PictureSearch) {
    let _ = PICTURE_SEARCH.set(f);
}

/// Up to 25 suggestions for `/meme` (Discord's limit); each one's value is `#<id>`.
pub fn suggest(lib: &Library, typed: &str) -> Vec<Value> {
    let items = find(lib, typed, 25);
    let ids: Vec<i64> = items.iter().map(|i| i.id).collect();
    let ocr = lib.ocr_snippets(&ids, 120).unwrap_or_default();
    items.iter().map(|i| json!({ "name": label(i, ocr.get(&i.id)), "value": format!("#{}", i.id) })).collect()
}

/// How a meme is named in a list: its kind, title and the words on it (at most 100 letters).
fn label(i: &ItemSummary, ocr: Option<&String>) -> String {
    let icon = match i.kind {
        Kind::Image => "🖼️",
        Kind::Gif => "🎞️",
        Kind::Video => "🎬",
        Kind::Text => "📝",
        Kind::Audio => "🔊",
    };
    let squash = |s: &str| s.split_whitespace().collect::<Vec<_>>().join(" ");
    let words = if i.kind == Kind::Text { squash(&i.text_preview) } else { ocr.map(|s| squash(s)).unwrap_or_default() };
    let mut parts: Vec<String> = [squash(&i.title), words].into_iter().filter(|s| !s.is_empty()).collect();
    if parts.is_empty() {
        parts.push(if i.source_name.is_empty() { format!("meme {}", i.id) } else { i.source_name.clone() });
    }
    clip(&format!("{icon} {}", parts.join(" · ")), 100)
}

/// As much of `s` as fits in `max` of Discord's units of length, with … when something was
/// cut. Discord counts the way JavaScript does, where an emoji is two; one name over the
/// limit makes it refuse the whole list of suggestions.
fn clip(s: &str, max: usize) -> String {
    if s.encode_utf16().count() <= max {
        return s.to_string();
    }
    let mut out = String::new();
    let mut used = 1; // the …
    for c in s.chars() {
        used += c.len_utf16();
        if used > max {
            break;
        }
        out.push(c);
    }
    out.push('…');
    out
}

// ------------------------------------------------------------------ saving messages

/// What saving a message came to.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Saved {
    /// Memes now being fetched (or taken back out of the trash).
    pub queued: usize,
    /// Memes that were in the library already.
    pub already: usize,
}

impl Saved {
    pub fn words(&self) -> String {
        let memes = |n: usize| if n == 1 { "1 meme".to_string() } else { format!("{n} memes") };
        match (self.queued, self.already) {
            (0, 0) => "Nothing to save in that message: no picture, video or link.".into(),
            (0, _) => "Already in Meme Store.".into(),
            (q, 0) => format!("Saving {} to Meme Store.", memes(q)),
            (q, a) => format!("Saving {} to Meme Store ({a} already there).", memes(q)),
        }
    }
}

/// Links in a message (`https://…`), without the `<>` Discord allows around them.
fn links_in(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for word in text.split_whitespace() {
        let w = word.trim_start_matches('<').trim_end_matches(['>', ',', '.', ')', '!']);
        if (w.starts_with("https://") || w.starts_with("http://")) && w.len() > 10 && !out.iter().any(|o| o == w) {
            out.push(w.to_string());
        }
    }
    out
}

/// Add a message's memes to the library, in no folder.
///
/// From the user's own server the meme keeps pointing at that message (nothing is uploaded).
/// From anywhere else (other servers, DMs) the message isn't the user's to rely on, so the
/// file is fetched like a link and uploaded to the vault as a new meme. A message with only
/// links (an X post, a video page) has each link fetched.
pub fn save_message(lib: &Library, settings: &DiscordSettings, guild: Option<&str>, msg: &Message) -> Result<Saved> {
    let found = sync::media_in(msg);
    let mut saved = Saved::default();
    let conn = lib.conn();
    if found.is_empty() {
        for url in links_in(&msg.content) {
            jobs::enqueue(&conn, jobs::FETCH, None, json!({ "url": url }))?;
            saved.queued += 1;
        }
        return Ok(saved);
    }

    let own = guild.is_some() && guild == settings.guild_id.as_deref();
    let posted = snowflake_ms(&msg.id).unwrap_or_else(now_ms);
    let mut from_trash: Vec<i64> = Vec::new();
    for f in found {
        if own {
            let inserted = conn.execute(
                "INSERT OR IGNORE INTO discord_refs(guild_id, channel_id, message_id, attachment_id, filename, size, cdn_url, url_expires_at, origin, posted_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 'imported', ?9)",
                params![guild.unwrap_or_default(), msg.channel_id, msg.id, f.attachment_id, f.filename, f.size, f.url, url_expiry_ms(&f.url), posted],
            )?;
            let fetch = |ref_id: i64| jobs::enqueue(&conn, sync::download_kind(f.size), None, json!({ "ref_id": ref_id, "force": true, "unfiled": true }));
            if inserted == 1 {
                fetch(conn.last_insert_rowid())?;
                saved.queued += 1;
                continue;
            }
            // Seen before: in the library, in its trash, or skipped / still waiting.
            let known: Option<(i64, Option<i64>, bool)> = conn
                .query_row(
                    "SELECT d.id, d.item_id, COALESCE((SELECT i.deleted_at IS NOT NULL FROM items i WHERE i.id = d.item_id), 0)
                     FROM discord_refs d WHERE d.attachment_id = ?1",
                    [&f.attachment_id],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .optional()?;
            match known {
                Some((_, Some(item), true)) => {
                    from_trash.push(item);
                    saved.queued += 1;
                }
                Some((_, Some(_), false)) => saved.already += 1,
                Some((ref_id, None, _)) => {
                    fetch(ref_id)?;
                    saved.queued += 1;
                }
                None => {}
            }
        } else {
            let jump = format!("https://discord.com/channels/{}/{}/{}", guild.unwrap_or("@me"), msg.channel_id, msg.id);
            let text = msg.content.trim();
            let note = if text.is_empty() || links_in(text).len() == text.split_whitespace().count() { jump } else { format!("{text}\n\n{jump}") };
            jobs::enqueue(&conn, jobs::FETCH, None, json!({ "url": f.url, "note": note }))?;
            saved.queued += 1;
        }
    }
    drop(conn);
    if !from_trash.is_empty() {
        lib.restore_items(&from_trash)?;
    }
    Ok(saved)
}

// ------------------------------------------------------------------ inbox

/// Add what was posted in the inbox channel since the last look. Returns how many memes
/// were queued. The first look after the channel is chosen only notes where it stands:
/// older posts are the history import's business.
pub async fn poll_inbox(lib: &Library, client: &Client) -> Result<usize> {
    let Some(channel) = load_bot_settings(lib).inbox_channel_id else { return Ok(0) };
    let settings = sync::load_settings(lib)?;
    let mark = lib.get_setting(KEY_INBOX_LAST)?.unwrap_or_default();
    let mut last = match mark.split_once(':') {
        Some((c, id)) if c == channel => id.to_string(),
        _ => {
            let newest = client.messages(&channel, Page::Latest).await?.first().map(|m| m.id.clone()).unwrap_or_else(|| "0".into());
            lib.set_setting(KEY_INBOX_LAST, &format!("{channel}:{newest}"))?;
            return Ok(0);
        }
    };
    let mut queued = 0;
    for _ in 0..20 {
        let msgs = client.messages(&channel, Page::After(&last)).await?;
        if msgs.is_empty() {
            break;
        }
        // Newest first; go through them in the order they were posted.
        for m in msgs.iter().rev() {
            last = sync::max_id(Some(&last), &m.id).to_string();
            // The bot's own posts (vault uploads, backups) are not memes sent in.
            if m.author.as_ref().is_some_and(|a| a.bot) {
                continue;
            }
            let saved = save_message(lib, &settings, settings.guild_id.as_deref(), m)?;
            if saved.queued + saved.already > 0 {
                queued += saved.queued;
                // Shows on the phone that the app has it. Fine if the bot may not react.
                let _ = client.react(&channel, &m.id, "✅").await;
            }
        }
        lib.set_setting(KEY_INBOX_LAST, &format!("{channel}:{last}"))?;
        if msgs.len() < 100 {
            break;
        }
    }
    Ok(queued)
}
