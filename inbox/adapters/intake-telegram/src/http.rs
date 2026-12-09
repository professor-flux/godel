//! The bot over HTTPS, at `api.telegram.org`.

use std::time::Duration;

use serde_json::{Value, json};

use crate::{Bot, BotError, Token};

/// Where every call goes; the token goes nowhere else.
const API: &str = "https://api.telegram.org";
/// How long connecting may take.
const CONNECT: Duration = Duration::from_secs(10);
/// How much longer than its long poll a call may take.
const SLACK: Duration = Duration::from_secs(10);

/// The bot `token` names, reached over HTTPS.
pub struct HttpBot {
    client: reqwest::Client,
    base: String,
    token: Token,
}

impl HttpBot {
    /// The bot `token` names, at `api.telegram.org`. It follows no redirect,
    /// so the token's URL goes nowhere else.
    pub fn new(token: Token) -> Result<HttpBot, BotError> {
        HttpBot::at(API, token)
    }

    fn at(base: &str, token: Token) -> Result<HttpBot, BotError> {
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(CONNECT)
            .build()
            .map_err(|e| BotError::Other(said(&e)))?;
        Ok(HttpBot {
            client,
            base: base.to_owned(),
            token,
        })
    }

    /// Calls `method` with `params`, waiting up to `wait` past the connect,
    /// and gives its `result`.
    async fn call(&self, method: &str, params: Value, wait: Duration) -> Result<Value, BotError> {
        let url = format!("{}/bot{}/{method}", self.base, self.token.0);
        let answer = self
            .client
            .post(url)
            .json(&params)
            .timeout(wait + SLACK)
            .send()
            .await
            .map_err(|e| BotError::Other(said(&e)))?;
        let status = answer.status();
        let body: Value = answer.json().await.unwrap_or(Value::Null);
        match status.as_u16() {
            409 => return Err(BotError::Conflict),
            // 404 is Telegram's answer to a token that is not one.
            401 | 404 => return Err(BotError::Unauthorized),
            _ => {}
        }
        match body.get("ok").and_then(Value::as_bool) {
            Some(true) if status.is_success() => {
                Ok(body.get("result").cloned().unwrap_or(Value::Null))
            }
            _ => {
                let description = body
                    .get("description")
                    .and_then(Value::as_str)
                    .unwrap_or("no description");
                Err(BotError::Other(format!(
                    "telegram answered {method} with {}: {description}",
                    status.as_u16()
                )))
            }
        }
    }
}

/// What a failed request says: what kind of failure, never the URL, which
/// holds the token.
fn said(error: &reqwest::Error) -> String {
    let what = if error.is_timeout() {
        "telegram did not answer in time"
    } else if error.is_connect() {
        "cannot connect to telegram"
    } else if error.is_builder() {
        "cannot make a request to telegram"
    } else {
        "a request to telegram failed"
    };
    what.to_owned()
}

impl Bot for HttpBot {
    async fn updates(&mut self, timeout_s: u32) -> Result<Vec<Value>, BotError> {
        let result = self
            .call(
                "getUpdates",
                json!({"timeout": timeout_s}),
                Duration::from_secs(u64::from(timeout_s)),
            )
            .await?;
        match result {
            Value::Array(updates) => Ok(updates),
            _ => Err(BotError::Other("getUpdates gave no list".into())),
        }
    }

    async fn confirm(&mut self, offset: i64) -> Result<(), BotError> {
        let params = json!({"offset": offset, "timeout": 0, "limit": 1});
        self.call("getUpdates", params, Duration::ZERO)
            .await
            .map(|_| ())
    }

    async fn webhook_set(&mut self) -> Result<bool, BotError> {
        let info = self
            .call("getWebhookInfo", json!({}), Duration::ZERO)
            .await?;
        Ok(info
            .get("url")
            .and_then(Value::as_str)
            .is_some_and(|url| !url.is_empty()))
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use std::io::{Read as _, Write as _};
    use std::net::TcpListener;

    use super::*;

    /// A server on this machine that answers one request with `status` and
    /// `body`, and gives what it was sent.
    fn answering(status: &str, body: &str) -> (String, std::thread::JoinHandle<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let response = format!(
            "HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
            body.len()
        );
        let served = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = vec![0; 4096];
            let n = stream.read(&mut request).unwrap();
            stream.write_all(response.as_bytes()).unwrap();
            String::from_utf8_lossy(&request[..n]).into_owned()
        });
        (base, served)
    }

    fn bot(base: &str) -> HttpBot {
        HttpBot::at(base, Token::new("123:SECRET".into())).unwrap()
    }

    #[tokio::test]
    async fn an_error_never_holds_the_token() {
        let (base, served) = answering(
            "500 Internal Server Error",
            r#"{"ok":false,"error_code":500,"description":"Internal"}"#,
        );
        let error = bot(&base).updates(1).await.unwrap_err();
        assert!(served.join().unwrap().contains("/bot123:SECRET/getUpdates"));
        let text = error.to_string();
        assert!(text.contains("500") && text.contains("Internal"), "{text}");
        assert!(!text.contains("SECRET"), "{text}");

        // Nothing listens on a port just freed: a connect error, whose own
        // text would carry the URL.
        let free = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", free.local_addr().unwrap());
        drop(free);
        let error = bot(&base).updates(1).await.unwrap_err();
        let text = format!("{error} {error:?}");
        assert!(!text.contains("SECRET"), "{text}");
        assert!(matches!(error, BotError::Other(_)));
    }

    #[tokio::test]
    async fn answers_are_read_by_status() {
        let (base, _) = answering("409 Conflict", r#"{"ok":false,"error_code":409}"#);
        assert_eq!(bot(&base).updates(1).await, Err(BotError::Conflict));
        let (base, _) = answering("401 Unauthorized", r#"{"ok":false}"#);
        assert_eq!(bot(&base).updates(1).await, Err(BotError::Unauthorized));
        let (base, served) = answering("200 OK", r#"{"ok":true,"result":[{"update_id":4}]}"#);
        assert_eq!(
            bot(&base).updates(7).await,
            Ok(vec![json!({"update_id": 4})])
        );
        assert!(served.join().unwrap().contains(r#"{"timeout":7}"#));
        let (base, served) = answering("200 OK", r#"{"ok":true,"result":[]}"#);
        bot(&base).confirm(901).await.unwrap();
        let sent = served.join().unwrap();
        assert!(
            sent.contains(r#""offset":901"#) && sent.contains(r#""limit":1"#),
            "{sent}"
        );
        let (base, _) = answering("200 OK", r#"{"ok":true,"result":{"url":"https://x"}}"#);
        assert_eq!(bot(&base).webhook_set().await, Ok(true));
        let (base, _) = answering("200 OK", r#"{"ok":true,"result":{"url":""}}"#);
        assert_eq!(bot(&base).webhook_set().await, Ok(false));
    }
}
