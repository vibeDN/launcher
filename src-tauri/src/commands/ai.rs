// Own AI chat: an OpenAI-compatible endpoint chosen by the player. The API key lives in the secret vault
// and never reaches the webview; the webview only learns whether one is set.
use crate::{engine, secrets};

const KEY: &str = "ai-key";

#[tauri::command]
pub fn ai_set_key(key: String) -> Result<(), String> {
    let key = key.trim().to_string();
    if key.is_empty() {
        return secrets::delete(KEY);
    }
    secrets::set_many(vec![(KEY.into(), key)])
}

#[tauri::command]
pub fn ai_has_key() -> bool {
    secrets::get(KEY).is_some_and(|k| !k.is_empty())
}

/// https only, plain http just for a model running on this machine.
fn chat_url(base: &str) -> Result<String, String> {
    let u = url::Url::parse(base.trim()).map_err(|_| "bad url")?;
    let local = matches!(u.host_str(), Some("localhost" | "127.0.0.1" | "::1"));
    if u.scheme() != "https" && !(u.scheme() == "http" && local) {
        return Err("bad url".into());
    }
    Ok(format!("{}/chat/completions", u.as_str().trim_end_matches('/')))
}

/// One chat-completions round trip. `body` is the OpenAI request (model, messages, tools).
#[tauri::command]
pub async fn ai_chat(base_url: String, body: serde_json::Value) -> Result<serde_json::Value, String> {
    let url = chat_url(&base_url)?;
    let key = secrets::get(KEY).filter(|k| !k.is_empty());
    let client = engine::chat_client();
    // Retried: a send that dies on the way (timeout, dropped connection) and a gateway answer 502/503/504 (the
    // model side is briefly down; such answers do not reach the model). Other HTTP errors are returned as they are.
    let mut attempt = 0;
    let resp = loop {
        attempt += 1;
        let mut req = client.post(url.clone()).timeout(std::time::Duration::from_secs(180)).json(&body);
        if let Some(key) = &key {
            req = req.bearer_auth(key);
        }
        match req.send().await {
            Ok(resp) if matches!(resp.status().as_u16(), 502..=504) && attempt < 3 => {}
            Ok(resp) => break resp,
            Err(_) if attempt < 3 => {}
            Err(e) => return Err(e.to_string()),
        }
        tokio::time::sleep(std::time::Duration::from_secs(2 * attempt)).await;
    };
    let status = resp.status();
    let text = resp.text().await.map_err(|e| e.to_string())?;
    if !status.is_success() {
        let tail: String = text.chars().take(300).collect();
        return Err(format!("http {} {}", status.as_u16(), tail));
    }
    serde_json::from_str(&text).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::chat_url;

    #[test]
    fn url_rules() {
        assert_eq!(chat_url("https://vibecode.moe/v1/").unwrap(), "https://vibecode.moe/v1/chat/completions");
        assert!(chat_url("http://localhost:11434/v1").is_ok());
        assert!(chat_url("http://evil.example/v1").is_err());
        assert!(chat_url("file:///etc/passwd").is_err());
    }
}
