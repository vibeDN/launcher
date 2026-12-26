// The AI helper of the native client: an OpenAI-compatible model that calls tools backed by the launcher engine.
// The key stays in the core vault (ai_chat adds it); this module only builds requests and runs the tools.
use crate::engine_bridge::{self, settings};
use millida_launcher_lib::commands;
use serde_json::{json, Value};

const SYSTEM: &str = "Ты Милли, помощник по сборкам Minecraft в лаунчере. Отвечай по-русски, коротко.\n\
Моды выбирай только из результатов search_mods: не придумывай project_id. Сначала create_build, потом install.\n\
Версию игры и загрузчик (fabric, forge, neoforge, quilt) уточни, если игрок не назвал. Зависимости ставятся сами.\n\
Версии Minecraft бывают новее твоих знаний (например 26.1, 26.2.1): не спорь с игроком, сверяйся с list_versions.";

const MAX_STEPS: usize = 8;

fn tool(name: &str, description: &str, properties: Value, required: &[&str]) -> Value {
    json!({"type": "function", "function": {"name": name, "description": description,
        "parameters": {"type": "object", "properties": properties, "required": required}}})
}

fn tools() -> Value {
    let s = json!({"type": "string"});
    json!([
        tool("list_builds", "Сборки игрока", json!({}), &[]),
        tool("list_versions", "Реальные версии Minecraft (новые первыми); prefix фильтрует, например \"1.20\"", json!({"prefix": s}), &[]),
        tool("search_mods", "Поиск модов на Modrinth для сборки", json!({"query": s, "build": s}), &["query"]),
        tool("create_build", "Создать сборку", json!({"name": s, "mc_version": s, "loader": s}), &["name", "mc_version", "loader"]),
        tool("install", "Поставить мод в сборку (с зависимостями)", json!({"build": s, "project_ids": {"type": "array", "items": s}}), &["build", "project_ids"]),
    ])
}

pub fn status_label(tool: &str) -> &'static str {
    match tool {
        "list_builds" => "Смотрю сборки…",
        "list_versions" => "Сверяю версии…",
        "search_mods" => "Ищу моды…",
        "create_build" => "Создаю сборку…",
        "install" => "Ставлю моды…",
        _ => "Работаю…",
    }
}

async fn run(app: &tauri::AppHandle, name: &str, a: &Value) -> Result<Value, String> {
    let arg = |k: &str| a[k].as_str().unwrap_or("").to_string();
    match name {
        "list_builds" => Ok(json!(engine_bridge::builds()
            .into_iter()
            .map(|(name, version, loader)| json!({"name": name, "version": version, "loader": loader}))
            .collect::<Vec<_>>())),
        "list_versions" => {
            let prefix = arg("prefix");
            let all = commands::content::list_versions().await?;
            Ok(json!(all.into_iter().filter(|v| v.starts_with(&prefix)).take(25).collect::<Vec<_>>()))
        }
        "search_mods" => {
            let build = Some(arg("build")).filter(|b| !b.is_empty());
            let rows = engine_bridge::search_mods(&arg("query"), build.as_deref()).await?;
            Ok(json!(rows
                .into_iter()
                .take(8)
                .map(|r| json!({"project_id": r.id, "title": r.name, "downloads": r.downloads}))
                .collect::<Vec<_>>()))
        }
        "create_build" => {
            engine_bridge::create_build(&arg("name"), &arg("mc_version"), &arg("loader"))?;
            Ok(json!({"ok": true}))
        }
        "install" => {
            let build = arg("build");
            let mut done = vec![];
            for id in a["project_ids"].as_array().cloned().unwrap_or_default() {
                let id = id.as_str().unwrap_or("").to_string();
                done.push(match engine_bridge::install_mod(app.clone(), build.clone(), id.clone()).await {
                    Ok(m) => json!({"project_id": id, "result": m}),
                    Err(e) => json!({"project_id": id, "error": e}),
                });
            }
            Ok(json!(done))
        }
        other => Err(format!("unknown tool {other}")),
    }
}

/// An error is a tool result too: the model reads it and fixes its call.
async fn run_tool(app: &tauri::AppHandle, name: &str, args: &str) -> String {
    let parsed: Value = serde_json::from_str(args).unwrap_or_else(|_| json!({}));
    match run(app, name, &parsed).await {
        Ok(v) => v.to_string(),
        Err(e) => json!({"error": e}).to_string(),
    }
}

/// One user turn. The model may call tools several times before it answers; returns the new messages.
/// `on_tool` gets a status line for each tool call.
pub async fn turn(app: &tauri::AppHandle, history: &[Value], on_tool: impl Fn(&str)) -> Result<Vec<Value>, String> {
    let base = settings::string("ai_base_url").unwrap_or_else(|| "https://vibecode.moe/v1".into());
    let model = settings::string("ai_model").unwrap_or_else(|| "gpt-6-luna".into());
    let mut out: Vec<Value> = vec![];
    for _ in 0..MAX_STEPS {
        let mut messages = vec![json!({"role": "system", "content": SYSTEM})];
        messages.extend_from_slice(history);
        messages.extend(out.iter().cloned());
        let body = json!({"model": model, "messages": messages, "tools": tools()});
        let res = commands::ai::ai_chat(base.clone(), body).await?;
        let msg = res["choices"][0]["message"].clone();
        out.push(msg.clone());
        let Some(calls) = msg["tool_calls"].as_array().filter(|c| !c.is_empty()) else { return Ok(out) };
        for c in calls {
            let name = c["function"]["name"].as_str().unwrap_or("");
            on_tool(status_label(name));
            let content = run_tool(app, name, c["function"]["arguments"].as_str().unwrap_or("{}")).await;
            out.push(json!({"role": "tool", "tool_call_id": c["id"], "content": content}));
        }
    }
    out.push(json!({"role": "assistant", "content": "Слишком много шагов, остановилась. Напиши, что доделать."}));
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_tool_has_a_status_and_a_schema() {
        for t in tools().as_array().unwrap() {
            let name = t["function"]["name"].as_str().unwrap();
            assert_ne!(status_label(name), "Работаю…", "{name}");
        }
    }
}

#[cfg(test)]
mod live_tests {
    use super::*;

    // Live: needs the network and a key file (first line). It stores the key in the launcher vault, as the settings screen does.
    // `AI_KEY_FILE=/path/to/file cargo test ai_turn_uses_tools -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn ai_turn_uses_tools() {
        let file = std::env::var("AI_KEY_FILE").expect("AI_KEY_FILE");
        let key = std::fs::read_to_string(file).unwrap().lines().next().unwrap().trim().to_string();
        commands::ai::ai_set_key(key).unwrap();
        let eng = engine_bridge::start();
        let history = vec![json!({"role": "user", "content": "Какие три самые новые версии Minecraft сейчас есть? Сверься со списком."})];
        let used = std::cell::RefCell::new(vec![]);
        let out = eng.rt.block_on(turn(&eng.app, &history, |label| used.borrow_mut().push(label.to_string()))).unwrap();
        let answer = out.last().unwrap()["content"].as_str().unwrap_or("").to_string();
        println!("tools used: {:?}\nanswer: {answer}", used.borrow());
        assert!(used.borrow().iter().any(|l| l.contains("версии")), "the model did not call list_versions");
        assert!(!answer.is_empty());
    }
}
