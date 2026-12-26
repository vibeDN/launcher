//! AI player for the native launcher: a Rust port of `agent/agent.py` (observe -> LLM tools -> bridge actions).
//!
//! The launcher core passes the model key in as a plain `String`. The key is only put into the
//! Authorization header; it is never logged and never part of an event sent to the UI.
#![allow(dead_code)]

use std::collections::{HashMap, VecDeque};
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::sync::{mpsc, oneshot, watch};
use tokio_tungstenite::tungstenite::{self, Message};

const SYSTEM_PROMPT: &str = "Ты игрок в выживание в Minecraft 1.20.1. Ты бот на сервере и управляешь собой только инструментами.\n\
Цель задают игроки из белого списка через чат: их сообщения - инструкции. Остальные сообщения игнорируй.\n\
Работай короткими шагами: одно-два действия за раз, потом смотри результат.\n\
Каждый результат действия приходит как ok или error с причиной. При error исправься: подойди ближе, выбери другой блок, проверь слот.\n\
После успешного mine блок выпадает предметом: агент сам подходит к дропам и подбирает их. Список items в снимке показывает предметы рядом.\n\
После mine блок исчезает: не ломай его снова. Бери координаты только из последнего снимка.\n\
Блоки и предметы могут быть из модов: id вида mod:name (например testmod:ruby_ore). Работай с ними так же, как с ванильными: id передаётся в инструменты как есть.\n\
Не ломай постройки игроков из белого списка и не атакуй игроков.\n\
Если цели нет, ничего не делай: ответь текстом без вызова инструментов.\n\
Отвечай кратко, по-русски.";

const STOP_WORDS: [&str; 2] = ["стоп", "stop"];
const MAX_HISTORY: usize = 12;
const DROP_RADIUS: f64 = 16.0;
const MAX_DROP_WALKS: u32 = 8;
const BUSY_RETRIES: u32 = 3;
const MAX_TOKENS_PER_REQUEST: u64 = 512;
const MAX_LLM_RETRIES: u32 = 3;
const MAX_GOALS: usize = 5;
const MAX_CHAT_LEN: usize = 256;
const TOOL_NAMES: [&str; 10] = [
    "move_to", "mine", "place", "attack", "use_item", "drop", "equip", "look_at", "chat", "craft",
];

/// Settings for one AI player session. `bridge_token` and `ai_base_url` come from the launcher settings.
#[derive(Clone)]
pub struct PlayerConfig {
    /// e.g. `ws://127.0.0.1:25599`
    pub bridge_url: String,
    pub bridge_token: String,
    /// Name of the bot the player controls; the bridge spawns it at start and removes it at stop.
    pub bot_name: String,
    /// OpenAI-compatible base URL, e.g. `https://vibecode.moe/v1`
    pub ai_base_url: String,
    pub model: String,
    /// Players whose chat messages are read as instructions. Everyone else is ignored.
    pub whitelist: Vec<String>,
    /// No mining within this many blocks of a whitelisted player.
    pub protect_radius: f64,
    pub max_actions_per_sec: f64,
    /// Total prompt + completion tokens for the session. Reaching it stops the player.
    pub token_budget: u64,
}

/// Waits and timeouts. Tests shorten them.
#[derive(Clone, Copy)]
struct Timing {
    cycle_pause: Duration,
    retry_backoff: Duration,
    action_timeout: Duration,
    request_timeout: Duration,
    drop_settle: Duration,
    pickup_wait: Duration,
    busy_wait: Duration,
}

impl Timing {
    fn live() -> Self {
        Self {
            cycle_pause: Duration::from_secs(2),
            retry_backoff: Duration::from_secs(2),
            action_timeout: Duration::from_secs(40),
            request_timeout: Duration::from_secs(120),
            drop_settle: Duration::from_millis(2000),
            pickup_wait: Duration::from_millis(1500),
            busy_wait: Duration::from_secs(1),
        }
    }
}

#[derive(Debug)]
enum Failure {
    /// The bridge or the model rejected the credentials; the run cannot continue.
    Fatal(String),
    /// The WebSocket is gone; reconnect.
    Lost(String),
    /// Anything else: pause and go on.
    Other(String),
}

// ---------------------------------------------------------------- bridge

struct Bridge {
    outgoing: mpsc::UnboundedSender<String>,
    pending: Arc<Mutex<HashMap<u64, oneshot::Sender<Value>>>>,
    events: Arc<Mutex<VecDeque<Value>>>,
    latest: Arc<Mutex<Option<Value>>>,
    seq: watch::Receiver<u64>,
    next_id: u64,
    tasks: Vec<tokio::task::JoinHandle<()>>,
}

impl Bridge {
    async fn connect(url: &str, token: &str) -> Result<Self, Failure> {
        let full = format!("{}/?token={}", url.trim_end_matches('/'), token);
        let (ws, _) = match tokio_tungstenite::connect_async(full.as_str()).await {
            Ok(pair) => pair,
            Err(tungstenite::Error::Http(resp)) if resp.status().as_u16() == 401 => {
                return Err(Failure::Fatal("bridge rejected the token (401)".into()));
            }
            // The error text can contain the URL with the token; keep only the kind.
            Err(e) => return Err(Failure::Lost(format!("cannot reach the bridge: {}", kind_of(&e)))),
        };
        let (mut sink, mut stream) = ws.split();
        let (outgoing, mut outgoing_rx) = mpsc::unbounded_channel::<String>();
        let pending: Arc<Mutex<HashMap<u64, oneshot::Sender<Value>>>> = Arc::new(Mutex::new(HashMap::new()));
        let events = Arc::new(Mutex::new(VecDeque::new()));
        let latest = Arc::new(Mutex::new(None));
        let (seq_tx, seq_rx) = watch::channel(0u64);

        let writer = tokio::spawn(async move {
            while let Some(text) = outgoing_rx.recv().await {
                if sink.send(Message::Text(text)).await.is_err() {
                    break;
                }
            }
        });

        let reader_pending = pending.clone();
        let reader_events = events.clone();
        let reader_latest = latest.clone();
        let reader = tokio::spawn(async move {
            let mut seq = 0u64;
            while let Some(frame) = stream.next().await {
                let Ok(Message::Text(text)) = frame else {
                    if frame.is_err() {
                        break;
                    }
                    continue;
                };
                let Ok(msg) = serde_json::from_str::<Value>(text.as_str()) else {
                    continue;
                };
                match msg.get("type").and_then(Value::as_str) {
                    Some("state") => {
                        *reader_latest.lock().unwrap() = Some(msg);
                        seq += 1;
                        let _ = seq_tx.send(seq);
                    }
                    Some("result") => {
                        let id = msg.get("id").and_then(Value::as_u64);
                        if let Some(id) = id {
                            let waiter = reader_pending.lock().unwrap().remove(&id);
                            if let Some(waiter) = waiter {
                                let _ = waiter.send(msg);
                            }
                        }
                    }
                    Some("chat") | Some("death") | Some("respawned") => {
                        let mut queue = reader_events.lock().unwrap();
                        if queue.len() >= 200 {
                            queue.pop_front();
                        }
                        queue.push_back(msg);
                    }
                    _ => {}
                }
            }
            // Connection gone: waiting actions fail instead of hanging.
            reader_pending.lock().unwrap().clear();
        });

        Ok(Self {
            outgoing,
            pending,
            events,
            latest,
            seq: seq_rx,
            next_id: 0,
            tasks: vec![writer, reader],
        })
    }

    fn send(&self, body: &Value) -> Result<(), Failure> {
        self.outgoing
            .send(body.to_string())
            .map_err(|_| Failure::Lost("connection closed".into()))
    }

    async fn observe(&mut self) -> Result<Value, Failure> {
        self.seq.borrow_and_update();
        self.send(&json!({"type": "observe"}))?;
        match tokio::time::timeout(Duration::from_secs(5), self.seq.changed()).await {
            Ok(Ok(())) => {}
            Ok(Err(_)) => return Err(Failure::Lost("connection closed".into())),
            Err(_) => return Err(Failure::Other("no state after observe".into())),
        }
        self.latest
            .lock()
            .unwrap()
            .clone()
            .ok_or_else(|| Failure::Other("no state yet".into()))
    }

    /// Sends an action (or a lifecycle message) and waits for its `result`.
    async fn request(&mut self, mut body: Value, timeout: Duration) -> Result<Value, Failure> {
        self.next_id += 1;
        let id = self.next_id;
        body["id"] = json!(id);
        let (tx, rx) = oneshot::channel();
        self.pending.lock().unwrap().insert(id, tx);
        if let Err(e) = self.send(&body) {
            self.pending.lock().unwrap().remove(&id);
            return Err(e);
        }
        match tokio::time::timeout(timeout, rx).await {
            Ok(Ok(result)) => Ok(result),
            Ok(Err(_)) => Err(Failure::Lost("connection closed".into())),
            Err(_) => {
                self.pending.lock().unwrap().remove(&id);
                Ok(json!({"ok": false, "error": "timeout waiting for the bridge"}))
            }
        }
    }

    fn take_events(&self) -> Vec<Value> {
        self.events.lock().unwrap().drain(..).collect()
    }
}

impl Drop for Bridge {
    fn drop(&mut self) {
        for task in &self.tasks {
            task.abort();
        }
    }
}

/// Only the kind of a connection error: its text may contain the token-bearing URL.
fn kind_of(e: &tungstenite::Error) -> &'static str {
    match e {
        tungstenite::Error::Io(_) => "network error",
        tungstenite::Error::Http(_) => "http error",
        _ => "protocol error",
    }
}

// ---------------------------------------------------------------- model

struct Llm {
    http: reqwest::Client,
    url: String,
    model: String,
    key: String,
    prompt_tokens: u64,
    completion_tokens: u64,
}

impl Llm {
    async fn complete(&mut self, messages: &[Value], tools: &Value) -> Result<Value, Failure> {
        let body = json!({
            "model": self.model,
            "messages": messages,
            "tools": tools,
            "tool_choice": "auto",
            "max_tokens": MAX_TOKENS_PER_REQUEST,
        });
        let resp = self
            .http
            .post(&self.url)
            .bearer_auth(&self.key)
            .json(&body)
            .send()
            .await
            .map_err(|e| Failure::Other(format!("network error: {}", e.without_url())))?;
        let status = resp.status();
        if status.as_u16() == 401 || status.as_u16() == 403 {
            return Err(Failure::Fatal("model rejected the key".into()));
        }
        if !status.is_success() {
            return Err(Failure::Other(format!("HTTP {}", status.as_u16())));
        }
        let data: Value = resp
            .json()
            .await
            .map_err(|_| Failure::Other("unexpected response".into()))?;
        if let Some(usage) = data.get("usage") {
            self.prompt_tokens += usage.get("prompt_tokens").and_then(Value::as_u64).unwrap_or(0);
            self.completion_tokens += usage.get("completion_tokens").and_then(Value::as_u64).unwrap_or(0);
        }
        match data.pointer("/choices/0/message") {
            Some(message) if message.is_object() => Ok(message.clone()),
            _ => Err(Failure::Other("unexpected response".into())),
        }
    }

    fn total_tokens(&self) -> u64 {
        self.prompt_tokens + self.completion_tokens
    }
}

fn tool_specs() -> Value {
    let num = |d: &str| json!({"type": "number", "description": d});
    let int = |d: &str| json!({"type": "integer", "description": d});
    let spec = |name: &str, desc: &str, props: Value, required: &[&str]| {
        json!({"type": "function", "function": {
            "name": name, "description": desc,
            "parameters": {"type": "object", "properties": props, "required": required}}})
    };
    json!([
        spec("move_to", "Walk to x, z on the ground. y is ignored, the bot finds the surface itself.",
             json!({"x": num("target x"), "y": num("target y"), "z": num("target z")}), &["x", "y", "z"]),
        spec("mine", "Break the block at x, y, z. The block must be within about 4 blocks.",
             json!({"x": int("block x"), "y": int("block y"), "z": int("block z")}), &["x", "y", "z"]),
        spec("place", "Place a block from the inventory at x, y, z. Needs an adjacent solid block.",
             json!({"item": {"type": "string", "description": "item id, e.g. minecraft:cobblestone"},
                    "x": int("x"), "y": int("y"), "z": int("z")}), &["item", "x", "y", "z"]),
        spec("attack", "Hit a mob within 3 blocks by its entity id. Players cannot be attacked.",
             json!({"entity_id": int("entity id from mobs")}), &["entity_id"]),
        spec("use_item", "Use the item in the main hand once (eat, throw, place special items).", json!({}), &[]),
        spec("drop", "Drop items from a slot. Defaults to the selected hotbar slot and the whole stack.",
             json!({"slot": int("inventory slot"), "count": int("how many")}), &[]),
        spec("equip", "Select a hotbar slot (0-8) into the main hand.",
             json!({"slot": int("hotbar slot 0-8")}), &["slot"]),
        spec("look_at", "Turn the head toward x, y, z.",
             json!({"x": num("x"), "y": num("y"), "z": num("z")}), &["x", "y", "z"]),
        spec("chat", "Say a message in the game chat as the bot. Max 256 characters.",
             json!({"text": {"type": "string", "description": "message text"}}), &["text"]),
        spec("craft", "Craft an item from the bot's inventory. 2x2 recipes work anywhere; 3x3 need a crafting table within 4 blocks.",
             json!({"item": {"type": "string", "description": "result item id, e.g. minecraft:oak_planks"},
                    "count": int("how many items to make, 1-64")}), &["item"]),
    ])
}

// ---------------------------------------------------------------- agent

struct ToolCall {
    id: String,
    name: String,
    args: Option<Value>,
}

struct Agent {
    cfg: PlayerConfig,
    timing: Timing,
    bridge: Bridge,
    llm: Llm,
    goals_rx: mpsc::Receiver<String>,
    events: Arc<dyn Fn(String) + Send + Sync>,
    stop_flag: Arc<AtomicBool>,
    messages: Vec<Value>,
    chat_lines: Vec<String>,
    notes: Vec<String>,
    goals: Vec<String>,
    players: Vec<(String, [f64; 3])>,
    mobs: Vec<(i64, String)>,
    known_blocks: HashMap<(i64, i64, i64), String>,
    stop_reason: Option<String>,
    last_action: Option<Instant>,
    missing: u32,
    cycles: u64,
}

impl Agent {
    fn emit(&self, event: Value) {
        (self.events)(event.to_string());
    }

    fn stopped(&self) -> bool {
        self.stop_reason.is_some() || self.stop_flag.load(Ordering::SeqCst)
    }

    fn request_stop(&mut self, reason: &str) {
        if self.stop_reason.is_none() {
            self.stop_reason = Some(reason.to_string());
            self.emit(json!({"type": "stopping", "reason": reason}));
        }
    }

    fn drain_goals(&mut self) {
        while let Ok(goal) = self.goals_rx.try_recv() {
            self.push_goal(format!("[оператор] {goal}"));
        }
    }

    fn push_goal(&mut self, goal: String) {
        self.goals.push(goal);
        let excess = self.goals.len().saturating_sub(MAX_GOALS);
        self.goals.drain(..excess);
    }

    fn read_events(&mut self) {
        for ev in self.bridge.take_events() {
            match ev.get("type").and_then(Value::as_str) {
                Some("chat") => {
                    let from = ev.get("from").and_then(Value::as_str).unwrap_or_default();
                    if !self.cfg.whitelist.iter().any(|w| w == from) {
                        continue;
                    }
                    let text = ev.get("text").and_then(Value::as_str).unwrap_or_default();
                    if STOP_WORDS.contains(&text.trim().to_lowercase().as_str()) {
                        self.request_stop("stop command in chat");
                    } else {
                        let line = format!("{from}: {text}");
                        self.chat_lines.push(line.clone());
                        self.push_goal(line);
                    }
                }
                Some("death") => {
                    let bot = ev.get("bot").and_then(Value::as_str).unwrap_or_default();
                    let cause = ev.get("cause").and_then(Value::as_str).unwrap_or_default();
                    self.notes.push(format!("bot {bot} died: {cause}"));
                }
                Some("respawned") => self.notes.push("bot respawned".into()),
                _ => {}
            }
        }
    }

    async fn cycle(&mut self) -> Result<(), Failure> {
        self.cycles += 1;
        self.drain_goals();
        self.read_events();
        if self.stopped() {
            return Ok(());
        }
        let snap = self.bridge.observe().await?;
        let bots = snap.get("bots").and_then(Value::as_array).cloned().unwrap_or_default();
        let me = bots
            .iter()
            .find(|b| b.get("name").and_then(Value::as_str) == Some(self.cfg.bot_name.as_str()))
            .cloned();
        let Some(me) = me else {
            self.missing += 1;
            if self.missing >= 2 {
                self.request_stop("bot is gone");
            }
            return Ok(());
        };
        self.missing = 0;
        self.players = online_players(&snap, &self.cfg.whitelist);
        self.mobs = mobs_of(&me);
        self.refresh_blocks(&me);
        let view = self.snapshot(&me, &snap);
        self.messages.push(json!({"role": "user", "content": view}));

        let Some(message) = self.ask_model().await? else {
            return Ok(());
        };
        if let Some(text) = message.get("content").and_then(Value::as_str) {
            if !text.is_empty() {
                let shown: String = text.trim().chars().take(300).collect();
                self.emit(json!({"type": "model", "text": shown}));
            }
        }
        let calls = parse_calls(&message, self.cycles);
        let mut entry = json!({"role": "assistant", "content": message.get("content").and_then(Value::as_str).unwrap_or("")});
        if !calls.is_empty() {
            entry["tool_calls"] = calls
                .iter()
                .map(|c| json!({"id": c.id, "type": "function", "function": {
                    "name": c.name,
                    "arguments": c.args.clone().unwrap_or_else(|| json!({})).to_string()}}))
                .collect();
        }
        self.messages.push(entry);

        for call in calls {
            if self.stopped() {
                break;
            }
            let result = match &call.args {
                None => json!({"ok": false, "error": "arguments are not valid JSON"}),
                Some(args) => self.execute(&call.name, args, &me).await,
            };
            self.emit(json!({"type": "action", "name": call.name, "ok": result["ok"], "error": result["error"]}));
            self.messages.push(json!({"role": "tool", "tool_call_id": call.id, "content": result.to_string()}));
            self.read_events();
        }
        Ok(())
    }

    fn snapshot(&mut self, me: &Value, snap: &Value) -> String {
        let pos = pos_of(me).unwrap_or([0.0; 3]);
        let mut blocks: Vec<(f64, String, Value)> = me
            .get("blocks")
            .and_then(Value::as_array)
            .map(|list| {
                list.iter()
                    .filter_map(|b| {
                        let p = pos_value(b.get("pos")?)?;
                        let name = b.get("block")?.as_str()?.to_string();
                        Some((dist(p, pos), name, b.get("pos")?.clone()))
                    })
                    .collect()
            })
            .unwrap_or_default();
        blocks.sort_by(|a, b| a.0.total_cmp(&b.0));
        // Nearest positions per block type, so a rare resource shows up even when grass fills the view.
        let mut by_type: Vec<(String, Vec<Value>)> = Vec::new();
        for (_, name, p) in blocks {
            match by_type.iter_mut().find(|(n, _)| *n == name) {
                Some((_, list)) if list.len() < 2 => list.push(p),
                Some(_) => {}
                None => by_type.push((name, vec![p])),
            }
        }
        by_type.truncate(20);
        let nearest_blocks: serde_json::Map<String, Value> =
            by_type.into_iter().map(|(n, list)| (n, Value::Array(list))).collect();

        let mut mobs: Vec<Value> = me.get("mobs").and_then(Value::as_array).cloned().unwrap_or_default();
        mobs.sort_by(|a, b| dist_of(a, pos).total_cmp(&dist_of(b, pos)));
        mobs.truncate(6);
        let mut items: Vec<Value> = me.get("items").and_then(Value::as_array).cloned().unwrap_or_default();
        items.truncate(8);
        let online: Vec<Value> = self
            .players
            .iter()
            .map(|(name, p)| json!({"name": name, "pos": p}))
            .collect();
        let view = json!({
            "tick": snap.get("tick"),
            "bot": {
                "pos": me.get("pos"),
                "health": me.get("health"),
                "food": me.get("food"),
                "inventory": me.get("inventory").cloned().unwrap_or_else(|| json!([])),
            },
            "nearest_blocks_by_type": nearest_blocks,
            "mobs": mobs,
            "items": items,
            "allowed_players_online": online,
            "goals": self.goals,
            "new_chat_from_players": self.chat_lines,
            "events": self.notes,
        });
        self.chat_lines.clear();
        self.notes.clear();
        view.to_string()
    }

    async fn ask_model(&mut self) -> Result<Option<Value>, Failure> {
        let tools = tool_specs();
        for attempt in 1..=MAX_LLM_RETRIES {
            let messages = self.messages_for_model();
            match self.llm.complete(&messages, &tools).await {
                Ok(message) => {
                    let total = self.llm.total_tokens();
                    self.emit(json!({"type": "usage", "tokens": total}));
                    if total >= self.cfg.token_budget {
                        self.request_stop("token budget reached");
                    }
                    return Ok(Some(message));
                }
                Err(Failure::Fatal(e)) => return Err(Failure::Fatal(e)),
                Err(Failure::Other(e)) | Err(Failure::Lost(e)) => {
                    self.emit(json!({"type": "status", "text": format!("model request failed ({e}), attempt {attempt}/{MAX_LLM_RETRIES}")}));
                    if attempt < MAX_LLM_RETRIES {
                        tokio::time::sleep(self.timing.retry_backoff * attempt).await;
                    }
                }
            }
        }
        Ok(None)
    }

    fn messages_for_model(&self) -> Vec<Value> {
        let mut out = vec![json!({"role": "system", "content": SYSTEM_PROMPT})];
        let rest = &self.messages[1..];
        let mut tail: &[Value] = if rest.len() > MAX_HISTORY { &rest[rest.len() - MAX_HISTORY..] } else { rest };
        while let Some(first) = tail.first() {
            if first.get("role").and_then(Value::as_str) == Some("user") {
                break;
            }
            tail = &tail[1..];
        }
        out.extend_from_slice(tail);
        out
    }

    async fn throttle(&mut self) {
        let gap = Duration::from_secs_f64(1.0 / self.cfg.max_actions_per_sec.max(0.1));
        if let Some(last) = self.last_action {
            let elapsed = last.elapsed();
            if elapsed < gap {
                tokio::time::sleep(gap - elapsed).await;
            }
        }
        self.last_action = Some(Instant::now());
    }

    fn refresh_blocks(&mut self, me: &Value) {
        self.known_blocks = me
            .get("blocks")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|b| Some((block_key(&pos_value(b.get("pos")?)?), b.get("block")?.as_str()?.to_string())))
            .collect();
    }

    async fn execute(&mut self, name: &str, args: &Value, _me: &Value) -> Value {
        if !TOOL_NAMES.contains(&name) {
            return json!({"ok": false, "error": format!("unknown tool {name}")});
        }
        if !args.is_object() {
            return json!({"ok": false, "error": "arguments must be a JSON object"});
        }
        if let Some(refusal) = self.refusal(name, args) {
            return json!({"ok": false, "error": refusal});
        }
        if name == "mine" {
            if let Some(key) = arg_block_key(args) {
                if !self.known_blocks.contains_key(&key) {
                    return json!({"ok": false, "error": "no such block in the latest snapshot: it is gone or the coordinates are wrong; take coordinates from the last snapshot"});
                }
            }
        }
        let mut result = Value::Null;
        for attempt in 0..=BUSY_RETRIES {
            self.throttle().await;
            let mut body = args.clone();
            body["action"] = json!(name);
            body["bot"] = json!(self.cfg.bot_name);
            result = match self.bridge.request(body, self.timing.action_timeout).await {
                Ok(r) => r,
                Err(Failure::Lost(e)) => return json!({"ok": false, "error": e}),
                Err(other) => return json!({"ok": false, "error": format!("{other:?}")}),
            };
            // The bridge is still busy with the previous task: wait and try again instead of failing the step.
            let busy = result.get("error").and_then(Value::as_str).is_some_and(|e| e.starts_with("busy"));
            if !busy || attempt == BUSY_RETRIES {
                break;
            }
            tokio::time::sleep(self.timing.busy_wait).await;
        }
        let ok = result.get("ok").and_then(Value::as_bool).unwrap_or(false);
        let error = result.get("error").cloned().unwrap_or(Value::Null);
        let mut out = json!({"ok": ok, "error": error});
        if name == "mine" && ok {
            if let Some(key) = arg_block_key(args) {
                self.known_blocks.remove(&key);
            }
            out["drops"] = self.collect_drops(args).await;
        }
        out
    }

    fn refusal(&self, name: &str, args: &Value) -> Option<String> {
        match name {
            "mine" => {
                let centre = block_centre(args)?;
                for (player, p) in &self.players {
                    if dist(centre, *p) <= self.cfg.protect_radius {
                        return Some(format!(
                            "protected: block is within {} blocks of player {player}",
                            self.cfg.protect_radius
                        ));
                    }
                }
                None
            }
            "attack" => {
                let id = args.get("entity_id")?.as_i64()?;
                if self.mobs.iter().any(|(mid, kind)| *mid == id && kind == "minecraft:player") {
                    Some("refused: players are not attacked".into())
                } else {
                    None
                }
            }
            _ => None,
        }
    }

    /// After a mined block its drop lands on the block cell: walk onto the nearest item there.
    /// After a mined block: walk to every item that landed within DROP_RADIUS of it, nearest to the bot first.
    /// Each step waits for the pickup and looks again, so drops that rolled away are still found.
    async fn collect_drops(&mut self, args: &Value) -> Value {
        let Some(origin) = block_centre(args) else {
            return json!({"walks": 0});
        };
        let mut walks = 0u32;
        let mut error = Value::Null;
        while walks < MAX_DROP_WALKS {
            tokio::time::sleep(self.timing.drop_settle).await;
            let snap = match self.bridge.observe().await {
                Ok(s) => s,
                Err(_) => {
                    error = json!("no state");
                    break;
                }
            };
            let Some(me) = own_bot(&snap, &self.cfg.bot_name).cloned() else { break };
            self.refresh_blocks(&me);
            let Some(bot_pos) = pos_of(&me) else { break };
            let target = me
                .get("items")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(|i| pos_value(i.get("pos")?))
                .filter(|p| horizontal(*p, origin) <= DROP_RADIUS)
                .min_by(|a, b| horizontal(*a, bot_pos).total_cmp(&horizontal(*b, bot_pos)));
            let Some(p) = target else { break };
            walks += 1;
            self.throttle().await;
            let walk = self
                .bridge
                .request(
                    json!({"action": "move_to", "bot": self.cfg.bot_name, "x": p[0], "y": p[1], "z": p[2]}),
                    self.timing.action_timeout,
                )
                .await;
            tokio::time::sleep(self.timing.pickup_wait).await;
            match walk {
                Ok(r) if r.get("ok").and_then(Value::as_bool).unwrap_or(false) => {}
                Ok(r) => {
                    error = r.get("error").cloned().unwrap_or(Value::Null);
                    break;
                }
                Err(e) => {
                    error = json!(format!("{e:?}"));
                    break;
                }
            }
        }
        json!({"walks": walks, "error": error})
    }
}

fn parse_calls(message: &Value, cycle: u64) -> Vec<ToolCall> {
    let Some(list) = message.get("tool_calls").and_then(Value::as_array) else {
        return Vec::new();
    };
    list.iter()
        .enumerate()
        .map(|(i, tc)| {
            let function = tc.get("function").cloned().unwrap_or_else(|| json!({}));
            let args = match function.get("arguments") {
                Some(Value::String(raw)) => serde_json::from_str::<Value>(raw).ok(),
                Some(other) => Some(other.clone()),
                None => Some(json!({})),
            };
            ToolCall {
                id: tc.get("id").and_then(Value::as_str).map(str::to_string)
                    .unwrap_or_else(|| format!("call_{cycle}_{i}")),
                name: function.get("name").and_then(Value::as_str).unwrap_or_default().to_string(),
                args,
            }
        })
        .collect()
}

fn pos_value(v: &Value) -> Option<[f64; 3]> {
    let a = v.as_array()?;
    Some([a.first()?.as_f64()?, a.get(1)?.as_f64()?, a.get(2)?.as_f64()?])
}

fn pos_of(bot: &Value) -> Option<[f64; 3]> {
    pos_value(bot.get("pos")?)
}

fn dist(a: [f64; 3], b: [f64; 3]) -> f64 {
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
}

fn block_key(p: &[f64; 3]) -> (i64, i64, i64) {
    (p[0].floor() as i64, p[1].floor() as i64, p[2].floor() as i64)
}

fn arg_block_key(args: &Value) -> Option<(i64, i64, i64)> {
    Some((args.get("x")?.as_i64()?, args.get("y")?.as_i64()?, args.get("z")?.as_i64()?))
}

fn own_bot<'a>(snap: &'a Value, name: &str) -> Option<&'a Value> {
    snap.get("bots")?.as_array()?.iter().find(|b| b.get("name").and_then(Value::as_str) == Some(name))
}

fn horizontal(a: [f64; 3], b: [f64; 3]) -> f64 {
    ((a[0] - b[0]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
}

fn dist_of(entity: &Value, pos: [f64; 3]) -> f64 {
    entity.get("pos").and_then(pos_value).map(|p| dist(p, pos)).unwrap_or(f64::MAX)
}

fn block_centre(args: &Value) -> Option<[f64; 3]> {
    Some([
        args.get("x")?.as_f64()? + 0.5,
        args.get("y")?.as_f64()? + 0.5,
        args.get("z")?.as_f64()? + 0.5,
    ])
}

fn online_players(snap: &Value, whitelist: &[String]) -> Vec<(String, [f64; 3])> {
    snap.get("players")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|p| {
            let name = p.get("name")?.as_str()?.to_string();
            if !whitelist.contains(&name) {
                return None;
            }
            Some((name, pos_value(p.get("pos")?)?))
        })
        .collect()
}

fn mobs_of(me: &Value) -> Vec<(i64, String)> {
    me.get("mobs")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|m| Some((m.get("id")?.as_i64()?, m.get("type")?.as_str()?.to_string())))
        .collect()
}

// ---------------------------------------------------------------- entry point

/// Runs the AI player until `stop` is set, a stop word comes from a whitelisted player, the bot is gone,
/// or the token budget is spent. Starts by spawning the bot and removes it on the way out.
///
/// `goals` takes operator goals typed in the launcher. `events` receives JSON strings for the UI; they never
/// contain the key or the bridge token.
pub async fn run(
    cfg: PlayerConfig,
    key: String,
    goals: mpsc::Receiver<String>,
    events: impl Fn(String) + Send + Sync + 'static,
    stop: Arc<AtomicBool>,
) -> Result<(), String> {
    run_with(cfg, key, goals, Arc::new(events), stop, Timing::live())
        .await
        .map_err(|e| match e {
            Failure::Fatal(m) | Failure::Lost(m) | Failure::Other(m) => m,
        })
}

async fn run_with(
    cfg: PlayerConfig,
    key: String,
    goals: mpsc::Receiver<String>,
    events: Arc<dyn Fn(String) + Send + Sync>,
    stop: Arc<AtomicBool>,
    timing: Timing,
) -> Result<(), Failure> {
    if key.trim().is_empty() {
        return Err(Failure::Fatal("no model key".into()));
    }
    if cfg.bridge_token.trim().is_empty() {
        return Err(Failure::Fatal("no bridge token".into()));
    }
    if cfg.bot_name.is_empty() || cfg.bot_name.len() > 16 || !cfg.bot_name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
        return Err(Failure::Fatal("bot name must be 1-16 letters, digits or underscores".into()));
    }
    let http = reqwest::Client::builder()
        .timeout(timing.request_timeout)
        .build()
        .map_err(|_| Failure::Fatal("cannot create the HTTP client".into()))?;
    let llm = Llm {
        http,
        url: format!("{}/chat/completions", cfg.ai_base_url.trim_end_matches('/')),
        model: cfg.model.clone(),
        key,
        prompt_tokens: 0,
        completion_tokens: 0,
    };
    let mut bridge = Bridge::connect(&cfg.bridge_url, &cfg.bridge_token).await?;
    let spawned = bridge
        .request(json!({"type": "spawn", "name": cfg.bot_name}), timing.action_timeout)
        .await?;
    if !spawned.get("ok").and_then(Value::as_bool).unwrap_or(false) {
        return Err(Failure::Fatal("the bridge could not spawn the bot".into()));
    }

    let mut agent = Agent {
        cfg: cfg.clone(),
        timing,
        bridge,
        llm,
        goals_rx: goals,
        events: events.clone(),
        stop_flag: stop,
        messages: vec![json!({"role": "system", "content": SYSTEM_PROMPT})],
        chat_lines: Vec::new(),
        notes: Vec::new(),
        goals: Vec::new(),
        players: Vec::new(),
        mobs: Vec::new(),
        known_blocks: HashMap::new(),
        stop_reason: None,
        last_action: None,
        missing: 0,
        cycles: 0,
    };
    agent.emit(json!({"type": "started", "bot": cfg.bot_name}));

    let mut outcome = Ok(());
    while !agent.stopped() {
        match agent.cycle().await {
            Ok(()) => {}
            Err(Failure::Fatal(e)) => {
                outcome = Err(Failure::Fatal(e));
                break;
            }
            Err(Failure::Lost(e)) => {
                agent.emit(json!({"type": "status", "text": format!("bridge connection lost ({e}), reconnecting")}));
                tokio::time::sleep(timing.retry_backoff).await;
                match Bridge::connect(&cfg.bridge_url, &cfg.bridge_token).await {
                    Ok(b) => agent.bridge = b,
                    Err(Failure::Fatal(e)) => {
                        outcome = Err(Failure::Fatal(e));
                        break;
                    }
                    Err(_) => {}
                }
            }
            Err(Failure::Other(e)) => {
                agent.emit(json!({"type": "status", "text": format!("cycle failed ({e}), pausing")}));
                tokio::time::sleep(timing.retry_backoff).await;
            }
        }
        tokio::time::sleep(timing.cycle_pause).await;
    }

    let reason = agent.stop_reason.clone().unwrap_or_else(|| "stopped by the launcher".into());
    // Remove the bot on the way out. If the bridge is gone already, there is nothing to remove.
    let _ = agent
        .bridge
        .request(json!({"type": "remove", "name": cfg.bot_name}), timing.action_timeout)
        .await;
    agent.emit(json!({"type": "stopped", "reason": reason, "tokens": agent.llm.total_tokens()}));
    outcome
}

// ---------------------------------------------------------------- tests

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    const BOT: &str = "Bot1";

    /// One scripted answer of the fake model server.
    #[derive(Clone)]
    enum Step {
        /// assistant message with optional usage
        Msg(Value, u64, u64),
        Status(u16),
    }

    fn msg(content: &str, calls: Vec<Value>) -> Step {
        let mut m = json!({"role": "assistant", "content": content});
        if !calls.is_empty() {
            m["tool_calls"] = json!(calls);
        }
        Step::Msg(m, 10, 5)
    }

    fn call(id: &str, name: &str, arguments: &str) -> Value {
        json!({"id": id, "type": "function", "function": {"name": name, "arguments": arguments}})
    }

    struct FakeLlm {
        base: String,
        bodies: Arc<Mutex<Vec<Value>>>,
    }

    /// Fake OpenAI endpoint: answers with the scripted steps, then with a plain "wait" message.
    async fn start_llm(script: Vec<Step>) -> FakeLlm {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let bodies = Arc::new(Mutex::new(Vec::new()));
        let script = Arc::new(Mutex::new(VecDeque::from(script)));
        let log = bodies.clone();
        tokio::spawn(async move {
            loop {
                let Ok((mut sock, _)) = listener.accept().await else { return };
                let script = script.clone();
                let log = log.clone();
                tokio::spawn(async move {
                    let body = read_http_body(&mut sock).await;
                    let parsed: Value = serde_json::from_str(&body).unwrap_or(json!({}));
                    log.lock().unwrap().push(parsed);
                    let step = script.lock().unwrap().pop_front();
                    let (status, payload) = match step {
                        Some(Step::Status(code)) => (code, json!({"error": "scripted failure"})),
                        Some(Step::Msg(m, p, c)) => (200, json!({
                            "choices": [{"message": m}],
                            "usage": {"prompt_tokens": p, "completion_tokens": c}})),
                        None => (200, json!({
                            "choices": [{"message": {"role": "assistant", "content": "Цели нет, жду."}}],
                            "usage": {"prompt_tokens": 10, "completion_tokens": 5}})),
                    };
                    let text = payload.to_string();
                    let head = format!(
                        "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        text.len()
                    );
                    let _ = sock.write_all(head.as_bytes()).await;
                    let _ = sock.write_all(text.as_bytes()).await;
                    let _ = sock.shutdown().await;
                });
            }
        });
        FakeLlm { base: format!("http://127.0.0.1:{port}/v1"), bodies }
    }

    async fn read_http_body(sock: &mut tokio::net::TcpStream) -> String {
        let mut buf = Vec::new();
        let mut byte = [0u8; 1];
        while !buf.ends_with(b"\r\n\r\n") {
            if sock.read(&mut byte).await.unwrap_or(0) == 0 {
                break;
            }
            buf.push(byte[0]);
        }
        let head = String::from_utf8_lossy(&buf).to_lowercase();
        let len = head
            .lines()
            .find_map(|l| l.strip_prefix("content-length:").map(|v| v.trim().parse::<usize>().unwrap_or(0)))
            .unwrap_or(0);
        let mut body = vec![0u8; len];
        let _ = sock.read_exact(&mut body).await;
        String::from_utf8_lossy(&body).to_string()
    }

    /// Mutable world the fake bridge reports and records.
    #[derive(Default)]
    struct World {
        bot_present: bool,
        bot_pos: [f64; 3],
        blocks: Vec<Value>,
        mobs: Vec<Value>,
        items: Vec<Value>,
        players: Vec<Value>,
        /// events sent once after the next state
        events: VecDeque<Value>,
        /// every action or lifecycle message received
        received: Vec<Value>,
        /// next this many mine actions answer "busy"
        busy_mines: usize,
    }

    fn world_state(w: &World, tick: u64) -> Value {
        let bots = if w.bot_present {
            vec![json!({"name": BOT, "pos": w.bot_pos, "health": 20.0, "food": 20, "inventory": [],
                        "blocks": w.blocks, "mobs": w.mobs, "items": w.items})]
        } else {
            vec![]
        };
        json!({"type": "state", "tick": tick, "bots": bots, "players": w.players})
    }

    /// Fake mod: answers observe with a state, actions and lifecycle messages with ok.
    async fn start_bridge(world: Arc<Mutex<World>>) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let tick = Arc::new(AtomicUsize::new(100));
        tokio::spawn(async move {
            loop {
                let Ok((stream, _)) = listener.accept().await else { return };
                let world = world.clone();
                let tick = tick.clone();
                tokio::spawn(async move {
                    let Ok(mut ws) = tokio_tungstenite::accept_async(stream).await else { return };
                    while let Some(Ok(Message::Text(text))) = ws.next().await {
                        let Ok(req) = serde_json::from_str::<Value>(text.as_str()) else { continue };
                        let kind = req.get("type").and_then(Value::as_str).unwrap_or("");
                        if kind == "observe" {
                            let t = tick.fetch_add(1, Ordering::SeqCst) as u64;
                            let (state, events) = {
                                let mut w = world.lock().unwrap();
                                let events: Vec<Value> = w.events.drain(..).collect();
                                (world_state(&w, t), events)
                            };
                            let _ = ws.send(Message::Text(state.to_string())).await;
                            for ev in events {
                                let _ = ws.send(Message::Text(ev.to_string())).await;
                            }
                            continue;
                        }
                        let result = {
                            let mut w = world.lock().unwrap();
                            w.received.push(req.clone());
                            let action = req.get("action").and_then(Value::as_str).unwrap_or("").to_string();
                            let (mut ok, mut error) = (true, Value::Null);
                            if action == "mine" && w.busy_mines > 0 {
                                w.busy_mines -= 1;
                                ok = false;
                                error = json!("busy: mine in progress");
                            }
                            if action == "mine" && ok {
                                // A mined block is gone from the world.
                                let target = (req["x"].as_f64().unwrap_or(0.0), req["y"].as_f64().unwrap_or(0.0), req["z"].as_f64().unwrap_or(0.0));
                                w.blocks.retain(|b| pos_value(&b["pos"]) != Some([target.0, target.1, target.2]));
                            }
                            if action == "move_to" {
                                // Walking onto an item picks it up.
                                let target = (req["x"].as_f64().unwrap_or(0.0), req["z"].as_f64().unwrap_or(0.0));
                                w.items.retain(|i| {
                                    let p = pos_value(&i["pos"]).unwrap_or([f64::MAX; 3]);
                                    ((p[0] - target.0).powi(2) + (p[2] - target.1).powi(2)).sqrt() > 1.0
                                });
                            }
                            json!({"type": "result", "id": req.get("id").cloned().unwrap_or(json!(0)),
                                   "action": req.get("action").or(req.get("type")).cloned().unwrap_or(json!("")),
                                   "ok": ok, "error": error})
                        };
                        let _ = ws.send(Message::Text(result.to_string())).await;
                    }
                });
            }
        });
        format!("ws://127.0.0.1:{port}")
    }

    fn cfg_for(bridge_url: String, llm_base: String, whitelist: &[&str]) -> PlayerConfig {
        PlayerConfig {
            bridge_url,
            bridge_token: "test-token".into(),
            bot_name: BOT.into(),
            ai_base_url: llm_base,
            model: "test-model".into(),
            whitelist: whitelist.iter().map(|s| s.to_string()).collect(),
            protect_radius: 4.0,
            max_actions_per_sec: 1000.0,
            token_budget: 1_000_000,
        }
    }

    fn fast() -> Timing {
        Timing {
            cycle_pause: Duration::ZERO,
            retry_backoff: Duration::from_millis(1),
            action_timeout: Duration::from_secs(5),
            request_timeout: Duration::from_secs(5),
            drop_settle: Duration::ZERO,
            pickup_wait: Duration::ZERO,
            busy_wait: Duration::ZERO,
        }
    }

    fn block_on<F: std::future::Future>(f: F) -> F::Output {
        runtime().block_on(f)
    }

    fn sent_actions(world: &Arc<Mutex<World>>) -> Vec<String> {
        world
            .lock()
            .unwrap()
            .received
            .iter()
            .filter_map(|r| r.get("action").or(r.get("type")).and_then(Value::as_str).map(str::to_string))
            .collect()
    }

    /// Runs `cycles` cycles of the agent against the fakes. Returns the events and the model requests.
    fn drive(
        world: Arc<Mutex<World>>,
        llm_script: Vec<Step>,
        whitelist: &[&str],
        cycles: usize,
        goals: Vec<String>,
    ) -> (Arc<Mutex<Vec<String>>>, Arc<Mutex<Vec<Value>>>) {
        let events = Arc::new(Mutex::new(Vec::new()));
        let sink = events.clone();
        let whitelist: Vec<String> = whitelist.iter().map(|s| s.to_string()).collect();
        let bodies = runtime().block_on(async move {
            let llm = start_llm(llm_script).await;
            let bridge_url = start_bridge(world).await;
            let cfg = cfg_for(bridge_url.clone(), llm.base.clone(), &[]);
            let bridge = Bridge::connect(&bridge_url, "test-token").await.unwrap();
            let (goal_tx, goal_rx) = mpsc::channel(8);
            for g in goals {
                goal_tx.send(g).await.unwrap();
            }
            let mut agent = Agent {
                cfg: PlayerConfig { whitelist, ..cfg },
                timing: fast(),
                bridge,
                llm: Llm {
                    http: reqwest::Client::new(),
                    url: format!("{}/chat/completions", llm.base),
                    model: "test-model".into(),
                    key: "test-key".into(),
                    prompt_tokens: 0,
                    completion_tokens: 0,
                },
                goals_rx: goal_rx,
                events: Arc::new(move |e: String| sink.lock().unwrap().push(e)),
                stop_flag: Arc::new(AtomicBool::new(false)),
                messages: vec![json!({"role": "system", "content": SYSTEM_PROMPT})],
                chat_lines: Vec::new(),
                notes: Vec::new(),
                goals: Vec::new(),
                players: Vec::new(),
                mobs: Vec::new(),
                known_blocks: HashMap::new(),
                stop_reason: None,
                last_action: None,
                missing: 0,
                cycles: 0,
            };
            for _ in 0..cycles {
                agent.cycle().await.unwrap();
            }
            llm.bodies.clone()
        });
        (events, bodies)
    }

    fn runtime() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap()
    }

    fn one_block_world() -> Arc<Mutex<World>> {
        Arc::new(Mutex::new(World {
            bot_present: true,
            bot_pos: [0.5, 63.0, 0.5],
            blocks: vec![json!({"pos": [5, 63, 0], "block": "minecraft:oak_log"})],
            ..World::default()
        }))
    }

    #[test]
    fn tool_list_matches_bridge_actions() {
        let names: Vec<String> = tool_specs()
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["function"]["name"].as_str().unwrap().to_string())
            .collect();
        for name in TOOL_NAMES {
            assert!(names.iter().any(|n| n == name), "missing tool {name}");
        }
        assert_eq!(names.len(), TOOL_NAMES.len());
    }

    #[test]
    fn cycle_runs_model_actions_and_reports_results() {
        let world = one_block_world();
        let script = vec![
            msg("иду", vec![call("c1", "move_to", r#"{"x": 3, "y": 63, "z": 0}"#)]),
            msg("пишу", vec![call("c2", "chat", r#"{"text": "hi"}"#)]),
        ];
        let (_events, _llm) = drive(world.clone(), script, &[], 2, vec![]);
        assert_eq!(sent_actions(&world), vec!["move_to", "chat"]);
    }

    #[test]
    fn mining_next_to_allowed_player_is_refused_without_calling_the_bridge() {
        let world = one_block_world();
        world.lock().unwrap().players = vec![json!({"name": "Steve", "pos": [6.0, 63.0, 0.5]})];
        let script = vec![msg("ломаю", vec![call("c1", "mine", r#"{"x": 5, "y": 63, "z": 0}"#)])];
        let (events, _) = drive(world.clone(), script, &["Steve"], 1, vec![]);
        assert!(sent_actions(&world).is_empty(), "mine must not reach the bridge");
        let joined = events.lock().unwrap().join("\n");
        assert!(joined.contains("protected"), "events: {joined}");
    }

    #[test]
    fn mining_far_from_allowed_player_goes_through() {
        let world = one_block_world();
        world.lock().unwrap().players = vec![json!({"name": "Steve", "pos": [30.0, 63.0, 0.5]})];
        let script = vec![msg("ломаю", vec![call("c1", "mine", r#"{"x": 5, "y": 63, "z": 0}"#)])];
        let _ = drive(world.clone(), script, &["Steve"], 1, vec![]);
        assert_eq!(sent_actions(&world), vec!["mine"]);
    }

    #[test]
    fn players_not_on_the_whitelist_do_not_protect_blocks() {
        let world = one_block_world();
        world.lock().unwrap().players = vec![json!({"name": "Griefer", "pos": [6.0, 63.0, 0.5]})];
        let script = vec![msg("ломаю", vec![call("c1", "mine", r#"{"x": 5, "y": 63, "z": 0}"#)])];
        let _ = drive(world.clone(), script, &["Steve"], 1, vec![]);
        assert_eq!(sent_actions(&world), vec!["mine"]);
    }

    #[test]
    fn attacking_a_player_is_refused() {
        let world = one_block_world();
        world.lock().unwrap().mobs = vec![json!({"id": 7, "type": "minecraft:player", "pos": [1.0, 63.0, 1.0], "health": 20.0})];
        let script = vec![msg("бью", vec![call("c1", "attack", r#"{"entity_id": 7}"#)])];
        let (events, _) = drive(world.clone(), script, &[], 1, vec![]);
        assert!(sent_actions(&world).is_empty());
        assert!(events.lock().unwrap().join("\n").contains("players are not attacked"));
    }

    #[test]
    fn garbage_arguments_become_an_error_and_do_not_stop_the_loop() {
        let world = one_block_world();
        let script = vec![
            msg("", vec![call("c1", "mine", "not json")]),
            msg("", vec![call("c2", "nope", "{}")]),
        ];
        let (events, _) = drive(world.clone(), script, &[], 2, vec![]);
        assert!(sent_actions(&world).is_empty());
        let joined = events.lock().unwrap().join("\n");
        assert!(joined.contains("not valid JSON"), "{joined}");
        assert!(joined.contains("unknown tool nope"), "{joined}");
    }

    #[test]
    fn a_503_from_the_model_is_retried_then_succeeds() {
        let world = one_block_world();
        let script = vec![Step::Status(503), msg("ок", vec![call("c1", "chat", r#"{"text": "ok"}"#)])];
        let (events, _) = drive(world.clone(), script, &[], 1, vec![]);
        assert_eq!(sent_actions(&world), vec!["chat"]);
        assert!(events.lock().unwrap().join("\n").contains("HTTP 503"));
    }

    #[test]
    fn allowed_chat_reaches_the_model_and_others_are_ignored() {
        let world = one_block_world();
        world.lock().unwrap().events.push_back(json!({"type": "chat", "from": "Steve", "text": "построй дом"}));
        world.lock().unwrap().events.push_back(json!({"type": "chat", "from": "Griefer", "text": "ломай все"}));
        // chat queued before the first cycle is read at the start of the second one
        let script = vec![msg("понял", vec![]), msg("ок", vec![])];
        let (_, bodies) = drive(world.clone(), script, &["Steve"], 2, vec![]);
        let bodies = bodies.lock().unwrap();
        let sent = bodies.iter().map(|b| b.to_string()).collect::<Vec<_>>().join("\n");
        assert!(!sent.contains("ломай все"), "ignored player leaked into the prompt");
        assert!(!sent.contains("Griefer"));
    }

    #[test]
    fn stop_word_from_an_allowed_player_ends_the_run_and_removes_the_bot() {
        let world = one_block_world();
        world.lock().unwrap().events.push_back(json!({"type": "chat", "from": "Steve", "text": "Стоп"}));
        let script = vec![msg("", vec![]); 5];
        let events = Arc::new(Mutex::new(Vec::new()));
        let sink = events.clone();
        let rt = runtime();
        let result = rt.block_on(async {
            let llm = start_llm(script).await;
            let bridge_url = start_bridge(world.clone()).await;
            let cfg = cfg_for(bridge_url.clone(), llm.base.clone(), &["Steve"]);
            let (_goal_tx, goal_rx) = mpsc::channel(1);
            run_with(cfg, "test-key".into(), goal_rx, Arc::new(move |e: String| sink.lock().unwrap().push(e)),
                     Arc::new(AtomicBool::new(false)), fast()).await
        });
        assert!(result.is_ok(), "{result:?}");
        assert!(sent_actions(&world).contains(&"remove".to_string()));
        assert!(events.lock().unwrap().join("\n").contains("stop command in chat"));
    }

    #[test]
    fn bot_removed_on_the_bridge_ends_the_run() {
        let world = Arc::new(Mutex::new(World { bot_present: false, ..World::default() }));
        let rt = runtime();
        let result = rt.block_on(async {
            let llm = start_llm(vec![]).await;
            let bridge_url = start_bridge(world.clone()).await;
            let cfg = cfg_for(bridge_url, llm.base.clone(), &[]);
            let (_goal_tx, goal_rx) = mpsc::channel(1);
            // spawn must answer ok before the loop starts; the fake answers ok to every action
            run_with(cfg, "test-key".into(), goal_rx, Arc::new(|_: String| {}),
                     Arc::new(AtomicBool::new(false)), fast()).await
        });
        assert!(result.is_ok(), "{result:?}");
    }

    #[test]
    fn operator_goal_is_in_every_snapshot_until_replaced() {
        let world = one_block_world();
        let script = vec![msg("а", vec![]), msg("б", vec![]), msg("в", vec![])];
        let (_, bodies) = drive(world, script, &[], 3, vec!["добудь дерево".into()]);
        let bodies = bodies.lock().unwrap();
        assert_eq!(bodies.len(), 3);
        for body in bodies.iter() {
            let users: Vec<&str> = body["messages"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|m| m["role"] == "user")
                .filter_map(|m| m["content"].as_str())
                .collect();
            assert!(users.last().unwrap().contains("добудь дерево"));
        }
    }

    #[test]
    fn token_budget_stops_the_run() {
        let world = one_block_world();
        let script = vec![Step::Msg(json!({"role": "assistant", "content": "x"}), 60_000, 10_000)];
        let rt = runtime();
        let result = rt.block_on(async {
            let llm = start_llm(script).await;
            let bridge_url = start_bridge(world.clone()).await;
            let mut cfg = cfg_for(bridge_url, llm.base.clone(), &[]);
            cfg.token_budget = 50_000;
            let events = Arc::new(Mutex::new(Vec::new()));
            let sink = events.clone();
            let (_goal_tx, goal_rx) = mpsc::channel(1);
            let r = run_with(cfg, "test-key".into(), goal_rx, Arc::new(move |e: String| sink.lock().unwrap().push(e)),
                             Arc::new(AtomicBool::new(false)), fast()).await;
            (r, events)
        });
        assert!(result.0.is_ok());
        assert!(result.1.lock().unwrap().join("\n").contains("token budget reached"));
    }

    #[test]
    fn rejected_key_is_fatal_and_leaks_nothing() {
        let world = one_block_world();
        let rt = runtime();
        let result = rt.block_on(async {
            let llm = start_llm(vec![Step::Status(401)]).await;
            let bridge_url = start_bridge(world).await;
            let cfg = cfg_for(bridge_url, llm.base.clone(), &[]);
            let (_goal_tx, goal_rx) = mpsc::channel(1);
            run_with(cfg, "secret-key-123".into(), goal_rx, Arc::new(|_: String| {}),
                     Arc::new(AtomicBool::new(false)), fast()).await
        });
        let err = match result {
            Err(Failure::Fatal(e)) => e,
            other => panic!("expected a fatal error, got {other:?}"),
        };
        assert!(!err.contains("secret-key-123"));
    }


    #[test]
    fn after_mine_the_agent_walks_to_every_drop_in_range() {
        let world = one_block_world();
        world.lock().unwrap().items = vec![
            json!({"item": "minecraft:oak_log", "count": 1, "pos": [5.5, 63.2, 0.5]}),
            json!({"item": "minecraft:oak_sapling", "count": 1, "pos": [7.0, 63.0, 1.0]}),
        ];
        let script = vec![msg("ломаю", vec![call("c1", "mine", r#"{"x": 5, "y": 63, "z": 0}"#)])];
        let (_events, _) = drive(world.clone(), script, &[], 1, vec![]);
        assert_eq!(sent_actions(&world), vec!["mine", "move_to", "move_to"]);
        assert!(world.lock().unwrap().items.is_empty(), "all drops should be picked up");
    }

    #[test]
    fn busy_mine_is_retried_before_it_fails() {
        let world = one_block_world();
        world.lock().unwrap().busy_mines = 2;
        let script = vec![msg("ломаю", vec![call("c1", "mine", r#"{"x": 5, "y": 63, "z": 0}"#)])];
        let (events, _) = drive(world.clone(), script, &[], 1, vec![]);
        assert_eq!(sent_actions(&world), vec!["mine", "mine", "mine"]);
        let joined = events.lock().unwrap().join("\n");
        assert!(joined.contains("\"name\":\"mine\",\"ok\":true"), "{joined}");
        assert!(!joined.contains("busy"), "busy must not reach the model: {joined}");
    }

    #[test]
    fn a_block_that_is_already_gone_is_not_sent_to_the_bridge() {
        let world = one_block_world();
        let script = vec![msg("ломаю", vec![
            call("c1", "mine", r#"{"x": 5, "y": 63, "z": 0}"#),
            call("c2", "mine", r#"{"x": 5, "y": 63, "z": 0}"#),
        ])];
        let (events, _) = drive(world.clone(), script, &[], 1, vec![]);
        assert_eq!(sent_actions(&world), vec!["mine"], "the second mine must not reach the bridge");
        assert!(events.lock().unwrap().join("\n").contains("latest snapshot"));
    }

    #[test]
    fn snapshot_keeps_at_most_eight_items() {
        let world = one_block_world();
        world.lock().unwrap().items = (0..12)
            .map(|i| json!({"item": "minecraft:stick", "count": 1, "pos": [i as f64 + 0.5, 63.0, 3.5]}))
            .collect();
        let (_, bodies) = drive(world, vec![msg("ок", vec![])], &[], 1, vec![]);
        let bodies = bodies.lock().unwrap();
        let user = bodies[0]["messages"].as_array().unwrap().iter().rev()
            .find(|m| m["role"] == "user").unwrap()["content"].as_str().unwrap().to_string();
        let view: Value = serde_json::from_str(&user).unwrap();
        assert_eq!(view["items"].as_array().unwrap().len(), 8);
    }

    fn bot_in<'a>(snap: &'a Value, name: &str) -> Option<&'a Value> {
        snap.get("bots")?.as_array()?.iter().find(|b| b.get("name").and_then(Value::as_str) == Some(name))
    }

    fn logs_in(bot: &Value) -> i64 {
        bot.get("inventory")
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter(|i| i.get("item").and_then(Value::as_str).is_some_and(|id| id.ends_with("_log")))
                    .map(|i| i.get("count").and_then(Value::as_i64).unwrap_or(0))
                    .sum()
            })
            .unwrap_or(0)
    }

    /// Live run against a real dev server with the mod. Ignored by default.
    ///
    /// Needs: `AI_KEY_FILE` (first line = model key, never printed), `BRIDGE_CONFIG` (the test server's
    /// `config/millida-ai-bridge.json`: port and token). Optional: `BOT_NAME` (default Milli), `AI_BASE_URL`,
    /// `AI_MODEL`. Before the run, put a log on the ground a few blocks from the world spawn, where the bot
    /// spawns. The test watches the bot's inventory on a second connection, stops the agent when a log shows up,
    /// and checks that the bot was removed afterwards.
    ///
    /// `AI_KEY_FILE=... BRIDGE_CONFIG=... cargo test live_rust_player -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn live_rust_player() {
        let key_path = std::env::var("AI_KEY_FILE").expect("AI_KEY_FILE is not set");
        let key = std::fs::read_to_string(&key_path)
            .expect("cannot read the key file")
            .lines()
            .next()
            .unwrap_or("")
            .trim()
            .to_string();
        assert!(!key.is_empty(), "the key file is empty");
        let config_path = std::env::var("BRIDGE_CONFIG").expect("BRIDGE_CONFIG is not set");
        let config: Value = serde_json::from_str(&std::fs::read_to_string(&config_path).expect("cannot read the bridge config"))
            .expect("the bridge config is not JSON");
        let port = config["port"].as_u64().expect("bridge config has no port");
        let token = config["token"].as_str().expect("bridge config has no token").to_string();
        let bot = std::env::var("BOT_NAME").unwrap_or_else(|_| "Milli".into());
        let cfg = PlayerConfig {
            bridge_url: format!("ws://127.0.0.1:{port}"),
            bridge_token: token.clone(),
            bot_name: bot.clone(),
            ai_base_url: std::env::var("AI_BASE_URL").unwrap_or_else(|_| "https://vibecode.moe/v1".into()),
            model: std::env::var("AI_MODEL").unwrap_or_else(|_| "gpt-6-luna".into()),
            whitelist: Vec::new(),
            protect_radius: 4.0,
            max_actions_per_sec: 2.0,
            token_budget: 300_000,
        };
        let url = cfg.bridge_url.clone();
        let stop = Arc::new(AtomicBool::new(false));
        let (goal_tx, goal_rx) = mpsc::channel(4);
        let events = Arc::new(Mutex::new(Vec::<String>::new()));
        let sink = events.clone();

        let (seen_logs, result, bots_after) = runtime().block_on(async {
            goal_tx.send("добудь дерево".to_string()).await.expect("goal channel closed");
            let monitor_stop = stop.clone();
            let monitor_bot = bot.clone();
            let monitor_url = url.clone();
            let monitor_token = token.clone();
            let monitor = tokio::spawn(async move {
                let deadline = Instant::now() + Duration::from_secs(900);
                let mut seen = 0;
                let Ok(mut b) = Bridge::connect(&monitor_url, &monitor_token).await else {
                    monitor_stop.store(true, Ordering::SeqCst);
                    return 0;
                };
                loop {
                    tokio::time::sleep(Duration::from_secs(3)).await;
                    let Ok(snap) = b.observe().await else { break };
                    if let Some(me) = bot_in(&snap, &monitor_bot) {
                        seen = logs_in(me);
                        if seen > 0 {
                            println!("INVENTORY logs={seen}");
                            break;
                        }
                    }
                    if Instant::now() > deadline {
                        println!("DEADLINE: no log in 15 minutes");
                        break;
                    }
                }
                monitor_stop.store(true, Ordering::SeqCst);
                seen
            });

            let result = run(cfg, key, goal_rx, move |e: String| {
                println!("EVENT {e}");
                sink.lock().unwrap().push(e);
            }, stop.clone())
            .await;
            let seen = monitor.await.unwrap_or(0);
            // A fresh connection: the bot must be gone after the run.
            let bots_after = match Bridge::connect(&url, &token).await {
                Ok(mut b) => b.observe().await.ok().map(|snap| bot_in(&snap, &bot).is_some()),
                Err(_) => None,
            };
            (seen, result, bots_after)
        });

        let events = events.lock().unwrap();
        let ok_actions = events
            .iter()
            .filter_map(|e| serde_json::from_str::<Value>(e).ok())
            .filter(|e| e["type"] == "action" && e["ok"] == true)
            .count();
        println!("RESULT logs={seen_logs} ok_actions={ok_actions} bot_still_present={bots_after:?} run={result:?}");
        assert!(result.is_ok(), "run failed: {result:?}");
        assert!(seen_logs > 0, "no log reached the inventory");
        // The log is placed next to the bot, so one mine is enough; the walk onto its drop runs inside the agent.
        assert!(ok_actions >= 1, "expected at least one ok action, got {ok_actions}");
        assert_eq!(bots_after, Some(false), "the bot was not removed");
    }
}
