//! A client for agy's local ConversationService HTTP endpoint: renames a
//! conversation so its title matches its godel session.

#![allow(dead_code)] // Wired in Task 3.

use std::time::Duration;

use serde_json::json;
use tokio::io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader};
use tokio::net::TcpStream;

/// How long the HTTP exchange may take.
const TIMEOUT: Duration = Duration::from_secs(2);

/// Updates an agy conversation's title via `ConversationService/UpdateConversation`.
pub async fn set_conversation_title(
    address: &str,
    csrf_token: &str,
    conversation_id: &str,
    title: &str,
) -> Result<(), String> {
    match tokio::time::timeout(
        TIMEOUT,
        post_update(address, csrf_token, conversation_id, title),
    )
    .await
    {
        Ok(result) => result,
        Err(_) => Err("agy's language server did not answer within 2 seconds".to_owned()),
    }
}

async fn post_update(
    address: &str,
    csrf_token: &str,
    conversation_id: &str,
    title: &str,
) -> Result<(), String> {
    let body = json!({
        "conversationId": conversation_id,
        "annotations": { "title": title },
    })
    .to_string();
    let request = format!(
        "POST /product.v1.ConversationService/UpdateConversation HTTP/1.1\r\n\
         Host: {address}\r\n\
         Content-Type: application/json\r\n\
         Connect-Protocol-Version: 1\r\n\
         x-antigravity-csrf-token: {csrf_token}\r\n\
         Content-Length: {}\r\n\
         Connection: close\r\n\
         \r\n\
         {body}",
        body.len()
    );
    let mut stream = TcpStream::connect(address)
        .await
        .map_err(|e| format!("could not connect to agy's language server: {e}"))?;
    stream
        .write_all(request.as_bytes())
        .await
        .map_err(|e| format!("could not write to agy's language server: {e}"))?;
    let mut reader = BufReader::new(stream);
    let mut status_line = String::new();
    let n = reader
        .read_line(&mut status_line)
        .await
        .map_err(|e| format!("could not read from agy's language server: {e}"))?;
    if n == 0 {
        return Err("agy's language server closed the connection".to_owned());
    }
    let code = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse::<u16>().ok());
    match code {
        Some(200..=299) => Ok(()),
        _ => Err(format!(
            "agy's language server refused UpdateConversation: {}",
            status_line.trim_end()
        )),
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    use tokio::net::TcpListener;

    use super::*;

    async fn read_request(listener: &TcpListener, status_line: &str) -> String {
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut buf = Vec::new();
        let mut chunk = [0u8; 4096];
        let mut content_len: Option<usize> = None;
        let mut header_end: Option<usize> = None;
        loop {
            let n = stream.read(&mut chunk).await.unwrap();
            if n == 0 {
                break;
            }
            buf.extend_from_slice(&chunk[..n]);
            if header_end.is_none()
                && let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n")
            {
                let end = pos + 4;
                header_end = Some(end);
                let head = String::from_utf8_lossy(&buf[..pos]);
                for line in head.lines() {
                    if let Some((k, v)) = line.split_once(':')
                        && k.eq_ignore_ascii_case("content-length")
                    {
                        content_len = v.trim().parse().ok();
                    }
                }
            }
            if let (Some(end), Some(len)) = (header_end, content_len)
                && buf.len() >= end + len
            {
                break;
            }
        }
        let reply = format!("{status_line}\r\nContent-Length: 2\r\n\r\n{{}}");
        stream.write_all(reply.as_bytes()).await.unwrap();
        String::from_utf8(buf).unwrap()
    }

    #[tokio::test]
    async fn set_conversation_title_posts_expected_http_request() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap().to_string();
        let server = tokio::spawn(async move { read_request(&listener, "HTTP/1.1 200 OK").await });

        set_conversation_title(&addr, "tok", "c1", "godel/worker")
            .await
            .unwrap();

        let raw = server.await.unwrap();
        let (head, body) = raw.split_once("\r\n\r\n").unwrap();
        assert!(
            head.starts_with(
                "POST /product.v1.ConversationService/UpdateConversation HTTP/1.1\r\n"
            ),
            "{head}"
        );
        assert!(head.contains("Connect-Protocol-Version: 1\r\n"), "{head}");
        assert!(head.contains("x-antigravity-csrf-token: tok\r\n"), "{head}");
        assert!(
            head.contains("Content-Type: application/json\r\n"),
            "{head}"
        );
        let parsed: serde_json::Value = serde_json::from_str(body).unwrap();
        assert_eq!(
            parsed,
            serde_json::json!({
                "conversationId": "c1",
                "annotations": {"title": "godel/worker"}
            })
        );
    }

    #[tokio::test]
    async fn set_conversation_title_sends_utf8_byte_length() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap().to_string();
        let server = tokio::spawn(async move { read_request(&listener, "HTTP/1.1 200 OK").await });

        set_conversation_title(&addr, "tok", "c1", "godel/café")
            .await
            .unwrap();

        let raw = server.await.unwrap();
        let (head, body) = raw.split_once("\r\n\r\n").unwrap();
        let expected_header = format!("Content-Length: {}\r\n", body.len());
        assert!(head.contains(&expected_header), "{head}");
        assert!(body.len() > body.chars().count());
    }

    #[tokio::test]
    async fn set_conversation_title_returns_err_on_non_2xx_and_bad_address() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap().to_string();
        let server =
            tokio::spawn(async move { read_request(&listener, "HTTP/1.1 403 Forbidden").await });

        let err = set_conversation_title(&addr, "tok", "c1", "godel/worker")
            .await
            .unwrap_err();
        assert!(err.contains("403"), "{err}");
        let _ = server.await.unwrap();

        let err = set_conversation_title("127.0.0.1:1", "tok", "c1", "godel/worker")
            .await
            .unwrap_err();
        assert!(!err.is_empty());
    }
}
