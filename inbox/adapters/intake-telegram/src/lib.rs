//! The inbox's Telegram intake: long-polls a bot and takes each message from
//! an allowed chat in as an item, confirming an update only once its item is
//! stored. The contract is `inbox/docs/design.md`, *The Telegram intake*.

mod http;

use std::future::Future;
use std::io::Write;
use std::os::unix::fs::{OpenOptionsExt as _, PermissionsExt as _};
use std::time::Duration;

use inbox::{Item, ItemId, Source, Topics, take_in};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use wire::Path;

pub use http::HttpBot;

/// The chats whose messages are taken in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Config {
    chats: Vec<i64>,
}

impl Config {
    /// Takes messages from `chats` only.
    pub fn new(chats: Vec<i64>) -> Config {
        Config { chats }
    }

    /// The allowed chats' ids.
    pub fn chats(&self) -> &[i64] {
        &self.chats
    }
}

/// A bot's token. It shows as `Token(…)`, never its text.
#[derive(Clone)]
pub struct Token(String);

impl Token {
    /// The token `text`.
    pub fn new(text: String) -> Token {
        Token(text)
    }
}

impl std::fmt::Debug for Token {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Token(…)")
    }
}

/// Why a config file was not read. No variant holds the token.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ConfigError {
    /// There is no file.
    #[error("no config file")]
    Missing,
    /// The file is readable or writable by its group or others.
    #[error("the config file is open to others: chmod 600 it")]
    Loose,
    /// The file is not `{"token": "...", "chats": [<id>, ...]}`.
    #[error("the config file is not {{\"token\": \"...\", \"chats\": [<chat id>, ...]}}: {0}")]
    Malformed(String),
    /// The file allows no chat, so every message would be dropped.
    #[error("no chat is allowed: run godel inbox setup telegram")]
    NoChats,
}

/// The config file as it is written.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    token: String,
    chats: Vec<i64>,
}

/// The config and token in the file at `path`, which only its owner may
/// read or write, and which allows at least one chat.
pub fn load(path: &std::path::Path) -> Result<(Config, Token), ConfigError> {
    let meta = match std::fs::metadata(path) {
        Ok(meta) => meta,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Err(ConfigError::Missing),
        Err(e) => return Err(ConfigError::Malformed(e.kind().to_string())),
    };
    if meta.permissions().mode() & 0o077 != 0 {
        return Err(ConfigError::Loose);
    }
    let text = std::fs::read(path).map_err(|e| ConfigError::Malformed(e.kind().to_string()))?;
    // serde's own text may quote the file; only where it went wrong is said.
    let file: File = serde_json::from_slice(&text).map_err(|e| {
        ConfigError::Malformed(format!(
            "{:?} at line {} column {}",
            e.classify(),
            e.line(),
            e.column()
        ))
    })?;
    if file.chats.is_empty() {
        return Err(ConfigError::NoChats);
    }
    Ok((Config::new(file.chats), Token(file.token)))
}

/// Writes `token` and `chats` to `path`, made only its owner's before
/// anything is written to it.
pub fn save(path: &std::path::Path, token: &Token, chats: &[i64]) -> std::io::Result<()> {
    let file = File {
        token: token.0.clone(),
        chats: chats.to_vec(),
    };
    let mut out = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .open(path)?;
    // A file that was there keeps its mode on open; make it private first.
    out.set_permissions(std::fs::Permissions::from_mode(0o600))?;
    out.set_len(0)?;
    out.write_all(&serde_json::to_vec(&file).map_err(std::io::Error::other)?)?;
    out.sync_all()
}

/// A Telegram update, as far as the intake reads it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Update {
    /// The update's id.
    pub update_id: i64,
    /// The chat's id.
    pub chat: i64,
    /// The message's id within its chat.
    pub message: i64,
    /// When it was sent, in seconds since the epoch.
    pub date: i64,
    /// The text, or the caption.
    pub text: Option<String>,
    /// The text's entities, or the caption's.
    pub entities: Vec<Entity>,
    /// The kind of media it carries, if any: `photo`, `video` and so on.
    pub media: Option<&'static str>,
}

/// A marked span of a message's text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entity {
    /// Telegram's `type`: `url`, `text_link`, `bold`, ...
    pub kind: String,
    /// Where it starts, in UTF-16 code units.
    pub offset: usize,
    /// How long it is, in UTF-16 code units.
    pub length: usize,
    /// A `text_link`'s target.
    pub url: Option<String>,
}

/// The media a message may carry, by its field name.
const MEDIA: [&str; 12] = [
    "photo",
    "video",
    "animation",
    "audio",
    "voice",
    "video_note",
    "document",
    "sticker",
    "location",
    "contact",
    "poll",
    "venue",
];

/// The message or channel post `raw` carries; none for any other update.
pub fn read_update(raw: &Value) -> Option<Update> {
    let update_id = raw.get("update_id")?.as_i64()?;
    let message = raw.get("message").or_else(|| raw.get("channel_post"))?;
    let (text, entities) = match message.get("text") {
        Some(text) => (text, message.get("entities")),
        None => (
            message.get("caption").unwrap_or(&Value::Null),
            message.get("caption_entities"),
        ),
    };
    let entities = entities
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(entity)
        .collect();
    Some(Update {
        update_id,
        chat: message.get("chat")?.get("id")?.as_i64()?,
        message: message.get("message_id")?.as_i64()?,
        date: message.get("date").and_then(Value::as_i64).unwrap_or(0),
        text: text.as_str().map(str::to_owned),
        entities,
        media: MEDIA.into_iter().find(|m| message.get(*m).is_some()),
    })
}

fn entity(raw: &Value) -> Option<Entity> {
    Some(Entity {
        kind: raw.get("type")?.as_str()?.to_owned(),
        offset: usize::try_from(raw.get("offset")?.as_u64()?).ok()?,
        length: usize::try_from(raw.get("length")?.as_u64()?).ok()?,
        url: raw.get("url").and_then(Value::as_str).map(str::to_owned),
    })
}

/// The URLs in `text`: each `url` entity's span, cut by UTF-16 code units,
/// and each `text_link` entity's target, in the entities' order.
pub fn links(text: &str, entities: &[Entity]) -> Vec<String> {
    let units: Vec<u16> = text.encode_utf16().collect();
    entities
        .iter()
        .filter_map(|e| match e.kind.as_str() {
            "url" => {
                let span = units.get(e.offset..e.offset.checked_add(e.length)?)?;
                String::from_utf16(span).ok()
            }
            "text_link" => e.url.clone(),
            _ => None,
        })
        .collect()
}

/// The item `update` gives: its text, or `[<media>]` for media with none.
pub fn item_of(update: &Update) -> Item {
    let text = match (&update.text, update.media) {
        (Some(text), _) if !text.is_empty() => text.clone(),
        (_, Some(media)) => format!("[{media}]"),
        _ => "[message]".to_owned(),
    };
    Item {
        source: Source::Telegram,
        links: links(update.text.as_deref().unwrap_or(""), &update.entities),
        text,
        received: u64::try_from(update.date).unwrap_or(0).saturating_mul(1000),
    }
}

/// Why a call to the bot did not complete. No variant holds the token or a
/// request's URL.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum BotError {
    /// Telegram answered 409: another reader polls this bot.
    #[error("another intake is reading this bot (409)")]
    Conflict,
    /// Telegram refused the token.
    #[error("telegram refused the bot token")]
    Unauthorized,
    /// Anything else: the network, or another answer.
    #[error("{0}")]
    Other(String),
}

/// The bot, as the intake reaches it.
pub trait Bot: Send {
    /// `getUpdates` with no `offset`, waiting up to `timeout_s`: the earliest
    /// unconfirmed updates, raw.
    fn updates(
        &mut self,
        timeout_s: u32,
    ) -> impl Future<Output = Result<Vec<Value>, BotError>> + Send;

    /// Confirms every update below `offset`: `getUpdates` with that offset,
    /// timeout 0 and limit 1.
    fn confirm(&mut self, offset: i64) -> impl Future<Output = Result<(), BotError>> + Send;

    /// Whether the bot has a webhook set, so `getUpdates` does not work.
    fn webhook_set(&mut self) -> impl Future<Output = Result<bool, BotError>> + Send;
}

/// Why the intake stopped.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum RunError {
    /// Telegram refused the token.
    #[error("telegram refused the bot token: run godel inbox setup telegram again")]
    Unauthorized,
    /// The bot has a webhook set.
    #[error(
        "the bot has a webhook set, and getUpdates does not work while it does: remove it with the Bot API's deleteWebhook"
    )]
    Webhook,
}

/// How long a long poll waits for an update.
pub const POLL_S: u32 = 50;
/// The first wait after an error; each error after it doubles it.
const FIRST_WAIT: Duration = Duration::from_secs(1);
/// The longest wait after an error.
const LONGEST_WAIT: Duration = Duration::from_secs(60);

/// Takes in, as `me`, each message `bot` gets from a chat `config` allows,
/// and confirms a batch only once every item of it is stored. It says each
/// error to `said` and waits before it tries again, 1 s doubling to 60 s,
/// back to 1 s on a success. It returns only where the bot has a webhook set
/// or Telegram refuses the token.
pub async fn run<B: Bot, T: Topics, W: Write + Send>(
    bot: &mut B,
    topics: &mut T,
    me: &Path,
    config: &Config,
    said: &mut W,
) -> Result<(), RunError> {
    let mut wait = FIRST_WAIT;
    let mut checked = false;
    loop {
        let done = if checked {
            batch(bot, topics, me, config).await
        } else {
            no_webhook(bot).await.map(|()| checked = true)
        };
        match done {
            Ok(()) => wait = FIRST_WAIT,
            Err(Trouble::Stop(why)) => return Err(why),
            Err(Trouble::Retry(why)) => {
                // Where nobody reads what it says, the intake goes on all the same.
                let _ = writeln!(said, "intake: {why}; retrying in {} s", wait.as_secs());
                tokio::time::sleep(wait).await;
                wait = (wait * 2).min(LONGEST_WAIT);
            }
        }
    }
}

/// What went wrong in a step of the run.
enum Trouble {
    /// The run ends.
    Stop(RunError),
    /// The run waits, then tries again.
    Retry(String),
}

fn trouble(error: BotError) -> Trouble {
    match error {
        BotError::Unauthorized => Trouble::Stop(RunError::Unauthorized),
        error => Trouble::Retry(error.to_string()),
    }
}

async fn no_webhook<B: Bot>(bot: &mut B) -> Result<(), Trouble> {
    match bot.webhook_set().await {
        Ok(true) => Err(Trouble::Stop(RunError::Webhook)),
        Ok(false) => Ok(()),
        Err(error) => Err(trouble(error)),
    }
}

/// One long poll: stores each allowed message's item, then confirms the
/// whole batch, or confirms nothing where a store failed.
async fn batch<B: Bot, T: Topics>(
    bot: &mut B,
    topics: &mut T,
    me: &Path,
    config: &Config,
) -> Result<(), Trouble> {
    let raws = bot.updates(POLL_S).await.map_err(trouble)?;
    let Some(last) = raws
        .iter()
        .filter_map(|raw| raw.get("update_id")?.as_i64())
        .max()
    else {
        return Ok(());
    };
    for raw in &raws {
        let Some(update) = read_update(raw) else {
            continue;
        };
        if !config.chats().contains(&update.chat) {
            continue;
        }
        let id = ItemId::telegram(update.chat, update.message);
        take_in(topics, me, &id, item_of(&update))
            .await
            .map_err(|e| Trouble::Retry(format!("could not store {}: {e}", id.as_str())))?;
    }
    bot.confirm(last.saturating_add(1)).await.map_err(trouble)
}
