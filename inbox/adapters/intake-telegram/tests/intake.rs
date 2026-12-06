//! The intake against a fake bot and a `Topics` that keeps its topics in
//! memory.

#![allow(clippy::unwrap_used)]

use std::collections::{BTreeMap, VecDeque};
use std::os::unix::fs::PermissionsExt as _;

use inbox::{Failed, Held, Intake, ItemId, Source, Topics, intake_topic};
use inbox_intake_telegram::{
    Bot, BotError, Config, ConfigError, Entity, RunError, Token, item_of, links, load, read_update,
    run, save,
};
use serde_json::{Value, json};
use wire::{Name, Path, Topic};

#[derive(Default)]
struct Memory {
    store: BTreeMap<Topic, Value>,
    /// Every publish fails.
    down: bool,
}

impl Topics for Memory {
    async fn declare(&mut self, _: &Topic, _: Value) -> Result<(), Failed> {
        Ok(())
    }

    async fn publish(&mut self, topic: &Topic, value: Value) -> Result<(), Failed> {
        if self.down {
            return Err(Failed("hub down".into()));
        }
        self.store.insert(topic.clone(), value);
        Ok(())
    }

    async fn held(&mut self, under: &Path, prefix: &Name) -> Result<Held, Failed> {
        Ok(Held(
            self.store
                .iter()
                .filter(|(t, _)| t.owner.is_at_or_below(under) && t.name.is_at_or_below(prefix))
                .map(|(t, v)| (t.clone(), v.clone()))
                .collect(),
        ))
    }
}

/// A bot that answers `updates` from a script, then `Unauthorized`, which
/// ends the run.
#[derive(Default)]
struct Fake {
    answers: VecDeque<Result<Vec<Value>, BotError>>,
    confirmed: Vec<i64>,
    webhook: bool,
    polls: usize,
}

impl Fake {
    fn answering(answers: Vec<Result<Vec<Value>, BotError>>) -> Fake {
        Fake {
            answers: answers.into(),
            ..Fake::default()
        }
    }
}

impl Bot for Fake {
    async fn updates(&mut self, timeout_s: u32) -> Result<Vec<Value>, BotError> {
        assert!(timeout_s > 0, "a long poll");
        self.polls += 1;
        self.answers
            .pop_front()
            .unwrap_or(Err(BotError::Unauthorized))
    }

    async fn confirm(&mut self, offset: i64) -> Result<(), BotError> {
        self.confirmed.push(offset);
        Ok(())
    }

    async fn webhook_set(&mut self) -> Result<bool, BotError> {
        Ok(self.webhook)
    }
}

const ME: &str = "/a1b2c3d4";
const CHAT: i64 = 77;

fn me() -> Path {
    Path::parse(ME).unwrap()
}

fn message(update: i64, chat: i64, message: i64, text: &str) -> Value {
    json!({
        "update_id": update,
        "message": {
            "message_id": message,
            "date": 1_700_000_000,
            "chat": {"id": chat, "type": "private"},
            "text": text,
        }
    })
}

fn stored(memory: &Memory, chat: i64, message: i64) -> Option<Intake> {
    let topic = intake_topic(&me(), &ItemId::telegram(chat, message));
    memory
        .store
        .get(&topic)
        .map(|v| serde_json::from_value(v.clone()).unwrap())
}

/// Runs the intake until the fake ends it, and gives what it said.
async fn ran(bot: &mut Fake, memory: &mut Memory, chats: Vec<i64>) -> (RunError, String) {
    let mut said = Vec::new();
    let ended = run(bot, memory, &me(), &Config::new(chats), &mut said).await;
    (ended.unwrap_err(), String::from_utf8(said).unwrap())
}

#[tokio::test(start_paused = true)]
async fn an_update_is_confirmed_after_its_item_is_stored() {
    let mut bot = Fake::answering(vec![Ok(vec![message(900, CHAT, 5, "hi")])]);
    let mut memory = Memory::default();
    ran(&mut bot, &mut memory, vec![CHAT]).await;
    assert!(stored(&memory, CHAT, 5).is_some());
    assert_eq!(bot.confirmed, [901]);

    let mut bot = Fake::answering(vec![Ok(vec![message(900, CHAT, 5, "hi")])]);
    let mut down = Memory {
        down: true,
        ..Memory::default()
    };
    let (_, said) = ran(&mut bot, &mut down, vec![CHAT]).await;
    assert!(bot.confirmed.is_empty(), "confirmed {:?}", bot.confirmed);
    assert!(said.contains("hub down"), "{said}");
}

#[tokio::test(start_paused = true)]
async fn an_update_with_a_lower_id_is_still_taken() {
    let mut bot = Fake::answering(vec![
        Ok(vec![message(900, CHAT, 5, "first")]),
        Ok(vec![message(500, CHAT, 6, "after a quiet week")]),
    ]);
    let mut memory = Memory::default();
    ran(&mut bot, &mut memory, vec![CHAT]).await;
    assert!(stored(&memory, CHAT, 6).is_some());
    assert_eq!(bot.confirmed, [901, 501]);
}

#[tokio::test(start_paused = true)]
async fn a_stranger_is_dropped() {
    let mut bot = Fake::answering(vec![Ok(vec![message(900, 666, 5, "spam")])]);
    let mut memory = Memory::default();
    ran(&mut bot, &mut memory, vec![CHAT]).await;
    assert!(memory.store.is_empty(), "{:?}", memory.store);
    assert_eq!(bot.confirmed, [901]);
}

#[tokio::test(start_paused = true)]
async fn an_update_with_no_message_is_confirmed_and_skipped() {
    let edited = json!({"update_id": 900, "edited_message": {"message_id": 5}});
    let mut bot = Fake::answering(vec![Ok(vec![edited])]);
    let mut memory = Memory::default();
    ran(&mut bot, &mut memory, vec![CHAT]).await;
    assert!(memory.store.is_empty());
    assert_eq!(bot.confirmed, [901]);
}

#[test]
fn a_url_after_emoji_is_cut_exactly() {
    let text = "🎬 look https://instagram.com/reel/Cx1";
    let url = Entity {
        kind: "url".into(),
        offset: 8,
        length: 30,
        url: None,
    };
    assert_eq!(links(text, &[url]), ["https://instagram.com/reel/Cx1"]);
    let past = Entity {
        kind: "url".into(),
        offset: 30,
        length: 30,
        url: None,
    };
    assert!(links(text, &[past]).is_empty(), "an entity past the end");
}

#[test]
fn a_text_link_gives_its_url() {
    let raw = json!({
        "update_id": 1,
        "channel_post": {
            "message_id": 9,
            "date": 1_700_000_000,
            "chat": {"id": -100_123, "type": "channel"},
            "text": "this one",
            "entities": [
                {"type": "bold", "offset": 0, "length": 4},
                {"type": "text_link", "offset": 5, "length": 3, "url": "https://example.com/x"}
            ]
        }
    });
    let update = read_update(&raw).unwrap();
    assert_eq!(update.chat, -100_123);
    let item = item_of(&update);
    assert_eq!(item.links, ["https://example.com/x"]);
    assert_eq!(item.text, "this one");
    assert_eq!(item.source, Source::Telegram);
    assert_eq!(item.received, 1_700_000_000_000);
}

#[test]
fn media_without_caption_is_named() {
    let raw = json!({
        "update_id": 1,
        "message": {
            "message_id": 9,
            "date": 1,
            "chat": {"id": CHAT},
            "photo": [{"file_id": "x", "width": 1, "height": 1}]
        }
    });
    assert_eq!(item_of(&read_update(&raw).unwrap()).text, "[photo]");

    let captioned = json!({
        "update_id": 1,
        "message": {
            "message_id": 9,
            "date": 1,
            "chat": {"id": CHAT},
            "video": {"file_id": "x"},
            "caption": "see https://a.example/v",
            "caption_entities": [{"type": "url", "offset": 4, "length": 19}]
        }
    });
    let item = item_of(&read_update(&captioned).unwrap());
    assert_eq!(item.text, "see https://a.example/v");
    assert_eq!(item.links, ["https://a.example/v"]);
}

#[tokio::test(start_paused = true)]
async fn a_conflict_is_reported_and_retried() {
    let mut bot = Fake::answering(vec![
        Err(BotError::Conflict),
        Err(BotError::Conflict),
        Ok(vec![message(900, CHAT, 5, "hi")]),
    ]);
    let mut memory = Memory::default();
    let (ended, said) = ran(&mut bot, &mut memory, vec![CHAT]).await;
    assert_eq!(ended, RunError::Unauthorized);
    assert_eq!(
        said.matches("another intake is reading this bot").count(),
        2,
        "{said}"
    );
    assert!(said.contains("retrying in 1 s"), "{said}");
    assert!(said.contains("retrying in 2 s"), "{said}");
    assert!(stored(&memory, CHAT, 5).is_some());
    assert_eq!(bot.polls, 4);
}

#[tokio::test(start_paused = true)]
async fn the_backoff_doubles_to_a_minute_and_resets() {
    let mut answers: Vec<Result<Vec<Value>, BotError>> = (0..8)
        .map(|_| Err(BotError::Other("down".into())))
        .collect();
    answers.push(Ok(vec![]));
    answers.push(Err(BotError::Other("down".into())));
    let mut bot = Fake::answering(answers);
    let (_, said) = ran(&mut bot, &mut Memory::default(), vec![CHAT]).await;
    let waits: Vec<&str> = said
        .lines()
        .filter_map(|l| l.split("retrying in ").nth(1))
        .collect();
    assert_eq!(
        waits,
        [
            "1 s", "2 s", "4 s", "8 s", "16 s", "32 s", "60 s", "60 s", "1 s"
        ]
    );
}

#[tokio::test(start_paused = true)]
async fn the_token_is_never_published() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("telegram.json");
    save(&file, &Token::new("123:SECRET".into()), &[CHAT]).unwrap();
    let (config, token) = load(&file).unwrap();
    assert!(!format!("{token:?}").contains("SECRET"));
    assert_eq!(format!("{token:?}"), "Token(…)");
    assert!(!format!("{config:?}").contains("SECRET"));

    let mut bot = Fake::answering(vec![
        Ok(vec![message(900, CHAT, 5, "hi")]),
        Err(BotError::Other("telegram answered 500".into())),
    ]);
    let mut memory = Memory::default();
    let mut said = Vec::new();
    let ended = run(&mut bot, &mut memory, &me(), &config, &mut said)
        .await
        .unwrap_err();
    let said = String::from_utf8(said).unwrap();
    assert!(!said.contains("SECRET"), "{said}");
    assert!(!ended.to_string().contains("SECRET"));
    for value in memory.store.values() {
        assert!(!value.to_string().contains("SECRET"), "{value}");
    }

    std::fs::write(&file, r#"{"token": "123:SECRET", "chats": ["x"]}"#).unwrap();
    let malformed = load(&file).unwrap_err();
    assert!(matches!(malformed, ConfigError::Malformed(_)));
    assert!(!malformed.to_string().contains("SECRET"), "{malformed}");
    std::fs::write(&file, r#"{"token": ["123:SECRET"], "chats": []}"#).unwrap();
    assert!(!load(&file).unwrap_err().to_string().contains("SECRET"));
}

#[test]
fn a_loose_config_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("telegram.json");
    save(&file, &Token::new("123:SECRET".into()), &[CHAT]).unwrap();
    let mode = std::fs::metadata(&file).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644)).unwrap();
    assert_eq!(load(&file).unwrap_err(), ConfigError::Loose);
    assert_eq!(
        load(&dir.path().join("none.json")).unwrap_err(),
        ConfigError::Missing
    );
}

#[test]
fn save_makes_an_existing_file_private_before_writing() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("telegram.json");
    std::fs::write(&file, "an older, longer file than the config").unwrap();
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644)).unwrap();
    save(&file, &Token::new("1:a".into()), &[CHAT]).unwrap();
    let mode = std::fs::metadata(&file).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
    assert_eq!(load(&file).unwrap().0.chats(), [CHAT]);
}

#[test]
fn a_config_that_allows_no_chat_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("telegram.json");
    save(&file, &Token::new("123:SECRET".into()), &[]).unwrap();
    let refused = load(&file).unwrap_err();
    assert_eq!(refused, ConfigError::NoChats);
    assert_eq!(
        refused.to_string(),
        "no chat is allowed: run godel inbox setup telegram"
    );
}

#[test]
fn a_saved_config_loads_its_chats() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("telegram.json");
    save(&file, &Token::new("1:a".into()), &[CHAT, -5]).unwrap();
    let (config, _) = load(&file).unwrap();
    assert_eq!(config.chats(), [CHAT, -5]);
}

#[tokio::test(start_paused = true)]
async fn a_webhook_stops_the_intake_saying_why() {
    let mut bot = Fake {
        webhook: true,
        ..Fake::answering(vec![Ok(vec![message(900, CHAT, 5, "hi")])])
    };
    let mut memory = Memory::default();
    let (ended, _) = ran(&mut bot, &mut memory, vec![CHAT]).await;
    assert_eq!(ended, RunError::Webhook);
    assert!(ended.to_string().contains("webhook"), "{ended}");
    assert_eq!(bot.polls, 0);
    assert!(memory.store.is_empty());
}
