// Bridge between the Slint window and the launcher engine. The engine wants a Tauri AppHandle for progress
// events, so a window-less Tauri app runs on its own thread and only its handle is used here.
use millida_launcher_lib::{commands, commands::profiles, engine};
use tauri::{Listener, Wry};

pub struct Engine {
    pub app: tauri::AppHandle,
    pub rt: tokio::runtime::Runtime,
}

pub fn start() -> Engine {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let app = tauri::Builder::<Wry>::new()
            .any_thread()
            .build(tauri::test::mock_context(tauri::test::noop_assets()))
            .expect("headless tauri app");
        tx.send(app.handle().clone()).unwrap();
        app.run(|_, _| {});
    });
    Engine { app: rx.recv().expect("app handle"), rt: tokio::runtime::Runtime::new().expect("tokio") }
}

/// (name, version, loader shown to the player)
pub fn builds() -> Vec<(String, String, String)> {
    engine::load_profiles()
        .into_iter()
        .map(|p| {
            let loader = p.loader.clone().unwrap_or_else(|| "vanilla".into());
            (p.name, p.version, capitalize(&loader))
        })
        .collect()
}

pub struct BuildRow {
    pub name: String,
    pub version: String,
    pub loader: String,
    pub group: String,
    /// 0..11, index into the icon set of the UI
    pub icon: i32,
}

/// Builds with their group (empty: none) and icon.
pub fn build_rows() -> Vec<BuildRow> {
    let groups = commands::profiles::get_profile_groups();
    engine::load_profiles()
        .into_iter()
        .map(|p| BuildRow {
            group: groups[&p.name].as_str().unwrap_or("").to_string(),
            icon: icon_index(p.icon.as_deref().unwrap_or("")),
            loader: capitalize(p.loader.as_deref().unwrap_or("vanilla")),
            name: p.name,
            version: p.version,
        })
        .collect()
}

/// The profile stores the icon as "md:N"; anything else (an old emoji icon) reads as the first one.
fn icon_index(stored: &str) -> i32 {
    stored.strip_prefix("md:").and_then(|n| n.parse::<i32>().ok()).map(|n| n.clamp(0, 11)).unwrap_or(0)
}

pub fn set_build_group(build: &str, group: &str) {
    commands::profiles::set_profile_group(build.into(), group.trim().into());
}

pub fn set_build_icon(build: &str, icon: i32) {
    commands::profiles::set_profile_icon(build.into(), format!("md:{}", icon.clamp(0, 11)));
}

pub fn create_build(name: &str, version: &str, loader: &str) -> Result<(), String> {
    let id = loader.to_lowercase();
    profiles::create_profile(name.into(), version.into(), id == "fabric", Some(id), None, None).map(|_| ())
}

pub async fn launch(app: tauri::AppHandle, build: String) -> Result<String, String> {
    let (nick, ram, auth) = launch_args().await;
    profiles::launch_profile(app, build, nick, ram, auth).await
}

/// Nick, memory and Microsoft auth of the active account. A licence token lives about a day, so it is
/// renewed first; if the renewal fails the game still starts, in offline mode.
async fn launch_args() -> (String, u32, Option<engine::AuthArgs>) {
    let ram = settings::string("ram_mb").and_then(|v| v.parse().ok()).unwrap_or(4096);
    match accounts::active() {
        Some(a) if a.kind == "microsoft" => {
            let _ = commands::accounts::ms_session_refresh(a.id.clone()).await;
            let auth = engine::AuthArgs { kind: Some("microsoft".into()), account_id: Some(a.id), uuid: Some(a.uuid), xuid: Some(a.xuid) };
            (a.nick, ram, Some(auth))
        }
        Some(a) => (a.nick, ram, None),
        None => (std::env::var("MILLIDA_NICK").unwrap_or_else(|_| "Player".into()), ram, None),
    }
}

/// Engine progress events (`launch-progress`, pct 0..100) as (fraction 0..1, text).
pub fn on_progress(app: &tauri::AppHandle, f: impl Fn(f32, String) + Send + Sync + 'static) {
    app.listen("launch-progress", move |ev| {
        if let Ok(v) = serde_json::from_str::<serde_json::Value>(ev.payload()) {
            let pct = v["pct"].as_f64().unwrap_or(0.0) as f32 / 100.0;
            f(pct.clamp(0.0, 1.0), v["msg"].as_str().unwrap_or("").to_string());
        }
    });
}

// ---- catalog (Modrinth) ----

pub struct ModRow {
    pub id: String,
    pub name: String,
    pub author: String,
    pub downloads: String,
    pub category: String,
}

/// Mods that fit the build's game version and loader. Modrinth asks for a User-Agent.
pub async fn search_mods(query: &str, build: Option<&str>) -> Result<Vec<ModRow>, String> {
    let mut facets = vec![vec!["project_type:mod".to_string()]];
    if let Some(p) = build.and_then(|b| engine::load_profiles().into_iter().find(|p| p.name == b)) {
        facets.push(vec![format!("versions:{}", p.version)]);
        match p.loader.as_deref() {
            Some(l) if l != "vanilla" => facets.push(vec![format!("categories:{l}")]),
            _ => {}
        }
    }
    let r = http()
        .get("https://api.modrinth.com/v2/search")
        .header("User-Agent", "millida-native/0.1")
        .query(&[("query", query), ("limit", "20"), ("facets", &serde_json::to_string(&facets).unwrap())])
        .send()
        .await
        .map_err(|e| e.to_string())?;
    if !r.status().is_success() {
        return Err(format!("modrinth {}", r.status()));
    }
    let v: serde_json::Value = r.json().await.map_err(|e| e.to_string())?;
    let hits = v["hits"].as_array().cloned().unwrap_or_default();
    Ok(hits
        .iter()
        .map(|h| ModRow {
            id: h["project_id"].as_str().unwrap_or("").into(),
            name: h["title"].as_str().unwrap_or("").into(),
            author: h["author"].as_str().unwrap_or("").into(),
            downloads: human(h["downloads"].as_u64().unwrap_or(0)),
            category: h["categories"][0].as_str().map(capitalize).unwrap_or_default(),
        })
        .collect())
}

/// Installs a project into the build together with the dependencies it requires.
pub async fn install_mod(app: tauri::AppHandle, build: String, project_id: String) -> Result<String, String> {
    let item = engine::PlanItem { source: "modrinth".into(), project_id, version_id: String::new() };
    let r = commands::content::install_dep_items(app, build, "mod".into(), vec![item]).await?;
    match r.failed.first() {
        Some(e) => Err(e.clone()),
        None => Ok(format!("Установлено: {}", r.installed.len())),
    }
}

// ---- build page ----

/// (version, loader shown to the player)
pub fn build_info(build: &str) -> Option<(String, String)> {
    let p = engine::load_profiles().into_iter().find(|p| p.name == build)?;
    Some((p.version, capitalize(p.loader.as_deref().unwrap_or("vanilla"))))
}

/// (file name, enabled, size, version) of the mods in the build.
pub fn build_mods(build: &str) -> Vec<(String, bool, String, String)> {
    commands::content::list_mods(build.into())
        .into_iter()
        .map(|m| (m.name, m.enabled, bytes(m.size), m.version_number.unwrap_or_default()))
        .collect()
}

pub fn toggle_mod(build: &str, name: &str, on: bool) -> Result<(), String> {
    commands::content::toggle_mod(build.into(), name.into(), on)
}

pub fn delete_mod(build: &str, name: &str) -> Result<(), String> {
    commands::content::delete_content(build.into(), "mod".into(), name.into())
}

/// Opens a folder of the build in the file manager. Only these folder names are accepted.
pub fn open_folder(build: &str, kind: &str) -> Result<(), String> {
    if !["mods", "resourcepacks", "shaderpacks", "saves", "screenshots", ""].contains(&kind) {
        return Err("неизвестная папка".into());
    }
    let dir = engine::profile_dir(build).join(kind);
    // ponytail: xdg-open is Linux; Windows and macOS need their own opener
    std::process::Command::new("xdg-open").arg(dir).spawn().map(|_| ()).map_err(|e| e.to_string())
}

/// Other launchers that have builds to move over (for the import dialog).
pub async fn found_launchers() -> Vec<String> {
    let mut names: Vec<String> = profiles::plan_moves().await.unwrap_or_default().into_iter().map(|c| c.launcher).collect();
    names.sort();
    names.dedup();
    names
}

/// One line for the AI player journal from an event of `player::run`; empty means nothing to show.
pub fn player_log_line(e: &serde_json::Value) -> String {
    let text = |k: &str| e[k].as_str().unwrap_or("").to_string();
    match e["type"].as_str().unwrap_or("") {
        "model" => format!("Модель: {}", text("text")),
        "action" if e["ok"] == true => format!("{}: ok", text("name")),
        "action" => format!("{}: ошибка: {}", text("name"), text("error")),
        "usage" => format!("Токенов за сессию: {}", e["tokens"]),
        "stopping" => format!("Остановка: {}", text("reason")),
        "status" => text("text"),
        _ => String::new(),
    }
}

fn bytes(n: u64) -> String {
    match n {
        1_048_576.. => format!("{:.1} МБ", n as f64 / 1_048_576.0),
        1_024.. => format!("{} КБ", n / 1024),
        _ => format!("{n} Б"),
    }
}

// ---- build page: other tabs, settings, build actions ----

/// Resource packs ("resourcepack") or shaders ("shader"): (file name, enabled, size).
pub fn content_files(build: &str, kind: &str) -> Vec<(String, bool, String)> {
    commands::content::list_content(build.into(), kind.into()).into_iter().map(|m| (m.name, m.enabled, bytes(m.size))).collect()
}

fn content_kind(kind: &str) -> Result<&'static str, String> {
    match kind {
        "resourcepack" => Ok("resourcepack"),
        "shader" => Ok("shader"),
        "mod" => Ok("mod"),
        _ => Err("неизвестный тип".into()),
    }
}

pub fn toggle_content(build: &str, kind: &str, name: &str, on: bool) -> Result<(), String> {
    commands::content::toggle_content(build.into(), content_kind(kind)?.into(), name.into(), on)
}

pub fn delete_content(build: &str, kind: &str, name: &str) -> Result<(), String> {
    commands::content::delete_content(build.into(), content_kind(kind)?.into(), name.into())
}

/// (name, folder, "how long ago")
pub fn worlds(build: &str) -> Vec<(String, String, String)> {
    commands::launch::list_worlds(build.into()).into_iter().map(|w| (w.name, w.folder, ago(w.last_played))).collect()
}

pub fn delete_world(build: &str, folder: &str) -> Result<(), String> {
    commands::launch::delete_world(build.into(), folder.into())
}

pub fn screenshots(build: &str) -> Vec<String> {
    engine::gallery(build).into_iter().map(|s| s.name).collect()
}

/// The tail of the newest game log.
pub fn log_tail(build: &str) -> String {
    let logs = commands::launch::list_logs(build.into());
    match logs.iter().find(|n| n.contains("latest")).or(logs.first()) {
        Some(name) => commands::launch::read_log(build.into(), name.clone()),
        None => String::new(),
    }
}

/// (Java path, JVM arguments) of the build; empty means the defaults.
pub fn build_settings(build: &str) -> (String, String) {
    let v = commands::profiles::load_profile_settings(build.into());
    (v["javaPath"].as_str().unwrap_or("").into(), v["jvmArgs"].as_str().unwrap_or("").into())
}

/// Changes one of the two fields and keeps the rest (window size) as it was. The core validates both values.
pub fn set_build_settings(build: &str, java: Option<&str>, jvm_args: Option<&str>) -> Result<(), String> {
    let v = commands::profiles::load_profile_settings(build.into());
    let (cur_java, cur_args) = (v["javaPath"].as_str().unwrap_or(""), v["jvmArgs"].as_str().unwrap_or(""));
    commands::profiles::save_profile_settings(
        build.into(),
        jvm_args.unwrap_or(cur_args).into(),
        v["width"].as_u64().unwrap_or(0) as u32,
        v["height"].as_u64().unwrap_or(0) as u32,
        Some(java.unwrap_or(cur_java).into()),
    )
}

pub fn rename_build(build: &str, new_name: &str) -> Result<(), String> {
    commands::profiles::rename_profile(build.into(), new_name.trim().into()).map(|_| ())
}

pub fn duplicate_build(build: &str) -> Result<(), String> {
    commands::profiles::duplicate_profile(build.into()).map(|_| ())
}

pub fn delete_build(build: &str) -> Result<(), String> {
    commands::profiles::delete_profile(build.into()).map(|_| ())
}

pub struct ProjectRow {
    pub id: String,
    pub title: String,
    pub author: String,
    pub description: String,
    pub downloads: String,
    pub categories: Vec<String>,
    pub versions: Vec<String>,
}

/// A Modrinth project with the versions that fit the build.
pub async fn project_info(id: &str, build: Option<&str>) -> Result<ProjectRow, String> {
    let client = http();
    let get = |url: String| {
        let client = client.clone();
        async move {
            let r = client.get(url).header("User-Agent", "millida-native/0.1").send().await.map_err(|e| e.to_string())?;
            r.json::<serde_json::Value>().await.map_err(|e| e.to_string())
        }
    };
    let p = get(format!("https://api.modrinth.com/v2/project/{id}")).await?;
    if p["title"].is_null() {
        return Err("проект не найден".into());
    }
    let author = get(format!("https://api.modrinth.com/v2/project/{id}/members")).await.ok().and_then(|m| m[0]["user"]["username"].as_str().map(String::from)).unwrap_or_default();
    let mut url = format!("https://api.modrinth.com/v2/project/{id}/version");
    if let Some(prof) = build.and_then(|b| engine::load_profiles().into_iter().find(|p| p.name == b)) {
        let loaders = match prof.loader.as_deref() {
            Some(l) if l != "vanilla" => format!("&loaders=[\"{l}\"]"),
            _ => String::new(),
        };
        url = format!("{url}?game_versions=[\"{}\"]{loaders}", prof.version);
    }
    let versions = get(url).await.ok().and_then(|v| v.as_array().cloned()).unwrap_or_default();
    Ok(ProjectRow {
        id: id.into(),
        title: p["title"].as_str().unwrap_or("").into(),
        author,
        description: p["description"].as_str().unwrap_or("").into(),
        downloads: human(p["downloads"].as_u64().unwrap_or(0)),
        categories: p["categories"].as_array().map(|c| c.iter().filter_map(|x| x.as_str().map(capitalize)).collect()).unwrap_or_default(),
        versions: versions.iter().take(20).filter_map(|v| v["version_number"].as_str().map(String::from)).collect(),
    })
}

pub fn open_url(url: &str) -> Result<(), String> {
    if !url.starts_with("https://") {
        return Err("только https".into());
    }
    // ponytail: xdg-open is Linux
    std::process::Command::new("xdg-open").arg(url).spawn().map(|_| ()).map_err(|e| e.to_string())
}

/// "сегодня", "вчера", "5 дн. назад"
fn ago(epoch: u64) -> String {
    if epoch == 0 {
        return String::new();
    }
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    match now.saturating_sub(epoch) / 86_400 {
        0 => "сегодня".into(),
        1 => "вчера".into(),
        d => format!("{d} дн. назад"),
    }
}

// ---- stats, versions, updates ----

/// "12 ч 40 мин"
pub fn format_duration(seconds: u64) -> String {
    match (seconds / 3600, seconds % 3600 / 60) {
        (0, m) => format!("{m} мин"),
        (h, m) => format!("{h} ч {m} мин"),
    }
}

/// (total play time, sessions, last server)
pub fn play_stats() -> (String, u64, String) {
    let s = commands::launch::get_play_stats();
    let server = if s.last_server_name.is_empty() { s.last_server } else { s.last_server_name };
    (format_duration(s.total_seconds), s.sessions, server)
}

/// Release versions, newest first.
pub async fn release_versions() -> Vec<String> {
    commands::content::list_versions_typed().await.map(|v| v.into_iter().filter(|x| x.kind == "release").map(|x| x.id).collect()).unwrap_or_default()
}

/// Mods with a newer version in the build.
pub async fn updates_count(build: &str) -> usize {
    commands::content::check_updates(build.into(), "mod".into()).await.map(|u| u.len()).unwrap_or(0)
}

pub async fn update_all_mods(build: &str) -> Result<u32, String> {
    commands::content::update_all(build.into(), "mod".into()).await
}

// ---- import ----

/// Pack file (.mrpack/.zip); the core opens its own file dialog, only a native pick may name a file.
pub async fn import_file(app: tauri::AppHandle) -> Result<String, String> {
    profiles::import_pack_file(app, None).await.map(|p| p.name)
}

/// Share code or link of a pack published by another player.
pub async fn import_code(app: tauri::AppHandle, code: &str) -> Result<String, String> {
    // a link ends with the code
    let code = code.trim().trim_end_matches('/').rsplit('/').next().unwrap_or("").to_string();
    if code.is_empty() {
        return Err("пустой код".into());
    }
    profiles::install_shared_pack(app, code, None).await.map(|p| p.name)
}

/// Folder with builds: the core asks for the folder, every build found in it is imported. None: dialog closed.
pub async fn import_folder() -> Result<Option<usize>, String> {
    let Some(found) = profiles::pick_import_dir().await? else { return Ok(None) };
    let mut done = 0;
    for f in found {
        if profiles::import_instance(f.path, f.name, f.version, f.loader).is_ok() {
            done += 1;
        }
    }
    Ok(Some(done))
}

/// Moves whole builds of another launcher ("Prism", "MultiMC", "Modrinth App"...) into this one.
pub async fn import_launcher(name: &str) -> Result<usize, String> {
    let want = name.to_lowercase();
    let mut done = 0;
    for c in profiles::plan_moves().await? {
        if c.launcher.to_lowercase().contains(&want) && profiles::move_instance(c.path).await.is_ok() {
            done += 1;
        }
    }
    Ok(done)
}

// ---- modpacks (Modrinth) ----

/// (project id, title, short description, icon url) of the most downloaded modpacks.
pub async fn popular_packs() -> Result<Vec<(String, String, String, String)>, String> {
    let r = http()
        .get("https://api.modrinth.com/v2/search")
        .header("User-Agent", "millida-native/0.1")
        .query(&[("facets", "[[\"project_type:modpack\"]]"), ("index", "downloads"), ("limit", "6")])
        .send()
        .await
        .map_err(|e| e.to_string())?;
    let v: serde_json::Value = r.json().await.map_err(|e| e.to_string())?;
    Ok(v["hits"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|h| {
            let s = |k: &str| h[k].as_str().unwrap_or("").to_string();
            (s("project_id"), s("title"), s("description"), s("icon_url"))
        })
        .collect())
}

/// RGBA pixels no larger than `max` on the long side (ratio kept), or None for something that is not an image.
pub fn decode_thumb(bytes: &[u8], max: u32) -> Option<(Vec<u8>, u32, u32)> {
    let img = image::load_from_memory(bytes).ok()?;
    let img = if img.width().max(img.height()) > max { img.thumbnail(max, max) } else { img };
    let rgba = img.to_rgba8();
    Some((rgba.width(), rgba.height(), rgba.into_raw())).map(|(w, h, px)| (px, w, h))
}

/// A picture of a Modrinth page. Only Modrinth's own CDN, at most 8 MB: the address comes from a network answer.
pub async fn fetch_image(url: &str, max: u32) -> Option<(Vec<u8>, u32, u32)> {
    if !url.starts_with("https://cdn.modrinth.com/") {
        return None;
    }
    let r = http().get(url).header("User-Agent", "millida-native/0.1").send().await.ok()?;
    if !r.status().is_success() || r.content_length().is_some_and(|n| n > 8 * 1024 * 1024) {
        return None;
    }
    let bytes = r.bytes().await.ok()?;
    if bytes.len() > 8 * 1024 * 1024 {
        return None;
    }
    decode_thumb(&bytes, max)
}

pub struct PackPage {
    pub id: String,
    pub title: String,
    pub author: String,
    pub description: String,
    pub downloads: String,
    pub categories: Vec<String>,
    /// featured gallery picture, else the icon
    pub cover: Option<String>,
    pub shots: Vec<String>,
}

async fn modrinth_get(url: &str) -> Result<serde_json::Value, String> {
    let r = http().get(url).header("User-Agent", "millida-native/0.1").send().await.map_err(|e| e.to_string())?;
    r.json().await.map_err(|e| e.to_string())
}

/// The page of a modpack: text, cover and up to four screenshots (addresses; pictures come from `fetch_image`).
pub async fn pack_page(id: &str) -> Result<PackPage, String> {
    let p = modrinth_get(&format!("https://api.modrinth.com/v2/project/{id}")).await?;
    if p["title"].is_null() {
        return Err("сборка не найдена".into());
    }
    let author = modrinth_get(&format!("https://api.modrinth.com/v2/project/{id}/members")).await.ok().and_then(|m| m[0]["user"]["username"].as_str().map(String::from)).unwrap_or_default();
    let gallery = p["gallery"].as_array().cloned().unwrap_or_default();
    let url = |g: &serde_json::Value| g["url"].as_str().map(String::from);
    let featured = gallery.iter().find(|g| g["featured"] == true).and_then(url);
    let cover = featured.clone().or_else(|| p["icon_url"].as_str().map(String::from));
    let shots: Vec<String> = gallery.iter().filter_map(url).filter(|u| Some(u) != featured.as_ref()).take(4).collect();
    Ok(PackPage {
        id: id.into(),
        title: p["title"].as_str().unwrap_or("").into(),
        author,
        description: p["description"].as_str().unwrap_or("").into(),
        downloads: human(p["downloads"].as_u64().unwrap_or(0)),
        categories: p["categories"].as_array().map(|c| c.iter().filter_map(|x| x.as_str().map(capitalize)).collect()).unwrap_or_default(),
        cover,
        shots,
    })
}

/// HTTP client with timeouts: without them a stalled connection hangs the UI forever.
fn http() -> reqwest::Client {
    reqwest::Client::builder()
        .connect_timeout(std::time::Duration::from_secs(15))
        .read_timeout(std::time::Duration::from_secs(60))
        .build()
        .unwrap_or_default()
}

/// Downloads the newest .mrpack of the project and imports it as a build. Returns the build name.
pub async fn install_pack(app: tauri::AppHandle, project_id: &str) -> Result<String, String> {
    let client = http();
    let versions: serde_json::Value = client
        .get(format!("https://api.modrinth.com/v2/project/{project_id}/version"))
        .header("User-Agent", "millida-native/0.1")
        .send()
        .await
        .map_err(|e| e.to_string())?
        .json()
        .await
        .map_err(|e| e.to_string())?;
    let files = versions[0]["files"].as_array().ok_or("у сборки нет версий")?;
    let file = files.iter().find(|f| f["primary"] == true).or(files.first()).ok_or("у версии нет файла")?;
    let url = file["url"].as_str().ok_or("у файла нет адреса")?;
    // Only Modrinth's own CDN: the address comes from a network answer.
    if !url.starts_with("https://cdn.modrinth.com/") {
        return Err("адрес файла не с cdn.modrinth.com".into());
    }
    let bytes = client.get(url).header("User-Agent", "millida-native/0.1").send().await.map_err(|e| e.to_string())?.bytes().await.map_err(|e| e.to_string())?;
    let path = std::env::temp_dir().join(format!("millida-pack-{project_id}.mrpack"));
    std::fs::write(&path, &bytes).map_err(|e| e.to_string())?;
    let r = engine::import_pack_path(app, path.clone()).await;
    let _ = std::fs::remove_file(&path);
    r.map(|p| p.name)
}

// ---- servers (per build) ----

/// (name, address) saved for the build.
pub fn servers(build: &str) -> Vec<(String, String)> {
    commands::launch::list_servers(build.into()).into_iter().map(|s| (s.name, s.ip)).collect()
}

pub fn add_server(build: &str, name: &str, address: &str) {
    commands::launch::add_server(build.into(), name.into(), address.into());
}

/// (ping ms, players online, max) or None when the server does not answer.
pub async fn ping(address: &str) -> Option<(u64, i64, i64)> {
    commands::launch::ping_server(address.into()).await.ok().map(|p| (p.ms, p.online, p.max))
}

/// Starts the game straight into the server.
pub async fn join(app: tauri::AppHandle, build: String, address: String) -> Result<String, String> {
    let (nick, ram, auth) = launch_args().await;
    commands::launch::quick_play(app, build, nick, ram, None, Some(address), auth).await
}

// ---- skins (local wardrobe) ----

/// (file id, name, slim, is the active one, PNG data URL)
pub fn skins() -> Vec<(String, String, bool, bool, String)> {
    let active = settings::string("active_skin");
    engine::list_textures("skin")
        .unwrap_or_default()
        .into_iter()
        .map(|t| {
            let on = active.as_deref() == Some(t.file.as_str());
            (t.file, t.name, t.slim, on, t.data)
        })
        .collect()
}

/// Makes the skin the one worn in offline games (CustomSkinLoader reads it from the launcher folder).
pub fn select_skin(name: &str) -> Result<(), String> {
    let t = engine::list_textures("skin")?.into_iter().find(|t| t.name == name).ok_or("скин не найден")?;
    engine::set_local_skin(Some(t.data), None, t.slim)?;
    settings::set("active_skin", serde_json::Value::String(t.file));
    Ok(())
}

/// Asks for a PNG and adds it to the wardrobe. Blocking: call it off the UI thread.
pub fn add_skin_from_dialog() -> Result<bool, String> {
    use base64::Engine as _;
    let Some(path) = rfd::FileDialog::new().add_filter("PNG", &["png"]).set_title("Выбери скин").pick_file() else {
        return Ok(false);
    };
    let bytes = std::fs::read(&path).map_err(|e| e.to_string())?;
    let name = path.file_stem().and_then(|s| s.to_str()).unwrap_or("skin").to_string();
    let data = format!("data:image/png;base64,{}", base64::engine::general_purpose::STANDARD.encode(bytes));
    // ponytail: classic arms by default; the slim flag can be flipped later in the wardrobe
    engine::save_texture("skin", &name, &data, false)?;
    Ok(true)
}

// ---- AI player (mod bridge) ----

pub mod ai_player {
    //! Puts the AI Bridge mod into a build: the jar for its game version, Fabric API and a config with a random token.
    use millida_launcher_lib::engine;

    // The jars come from /home/chatgpt/millida-ai-bridge (dist/ or versions/*/build/libs); copy new ones to assets/ai-bridge/.
    const JAR_1_20_1: &[u8] = include_bytes!("../assets/ai-bridge/ai-bridge-mc1.20.1.jar");
    const JAR_1_21_11: &[u8] = include_bytes!("../assets/ai-bridge/ai-bridge-mc1.21.11.jar");
    const FABRIC_API: &str = "P7dR8mSH";
    pub const PORT: u16 = 25599;

    pub fn jar_for(mc_version: &str) -> Option<&'static [u8]> {
        match mc_version {
            "1.20.1" => Some(JAR_1_20_1),
            "1.21.11" => Some(JAR_1_21_11),
            _ => None,
        }
    }

    /// 128 random bits as hex; RandomState is seeded by the OS.
    fn random_token() -> String {
        use std::hash::{BuildHasher, Hasher};
        (0..2).map(|i| {
            let mut h = std::collections::hash_map::RandomState::new().build_hasher();
            h.write_u8(i);
            format!("{:016x}", h.finish())
        }).collect()
    }

    /// Reads the token of the build (creates the config on first use).
    pub fn ensure_config(build: &str) -> Result<(u16, String), String> {
        let path = engine::profile_dir(build).join("config").join("millida-ai-bridge.json");
        let existing = std::fs::read_to_string(&path).ok().and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok());
        let stored = existing.as_ref().and_then(|v| {
            let token = v["token"].as_str().filter(|t| !t.is_empty())?;
            Some((v["port"].as_u64().unwrap_or(PORT as u64) as u16, token.to_string()))
        });
        if let Some(found) = stored {
            return Ok(found);
        }
        let token = random_token();
        std::fs::create_dir_all(path.parent().unwrap()).map_err(|e| e.to_string())?;
        std::fs::write(&path, serde_json::json!({"port": PORT, "token": token}).to_string()).map_err(|e| e.to_string())?;
        Ok((PORT, token))
    }

    pub async fn install(app: tauri::AppHandle, build: &str) -> Result<String, String> {
        let p = engine::load_profiles().into_iter().find(|p| p.name == build).ok_or("сборка не найдена")?;
        if p.loader.as_deref() != Some("fabric") {
            return Err(format!("нужна сборка на Fabric, а эта на {}", p.loader.as_deref().unwrap_or("vanilla")));
        }
        let jar = jar_for(&p.version).ok_or_else(|| format!("мод есть для 1.20.1 и 1.21.11, а сборка на {}", p.version))?;
        super::install_mod(app, build.into(), FABRIC_API.into()).await.map_err(|e| format!("Fabric API: {e}"))?;
        let mods = engine::profile_dir(build).join("mods");
        std::fs::create_dir_all(&mods).map_err(|e| e.to_string())?;
        // an older copy (any version in the name) must not stay next to the new one
        for e in std::fs::read_dir(&mods).map_err(|e| e.to_string())?.flatten() {
            let n = e.file_name().to_string_lossy().to_string();
            if n.starts_with("millida-ai-bridge") || n.starts_with("ai-bridge") {
                let _ = std::fs::remove_file(e.path());
            }
        }
        std::fs::write(mods.join(format!("millida-ai-bridge-mc{}.jar", p.version)), jar).map_err(|e| e.to_string())?;
        ensure_config(build)?;
        Ok(format!("ИИ-игрок установлен в {build}"))
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        // Live: network; makes a throwaway Fabric 1.20.1 build, installs the AI player, checks the files, deletes the build.
        #[test]
        #[ignore]
        fn install_puts_mod_api_and_config_in_the_build() {
            let eng = super::super::start();
            let name = format!("ai-install-test-{}", std::process::id());
            super::super::create_build(&name, "1.20.1", "fabric").unwrap();
            let r = eng.rt.block_on(install(eng.app.clone(), &name));
            let mods: Vec<String> = std::fs::read_dir(engine::profile_dir(&name).join("mods")).map(|d| d.flatten().map(|e| e.file_name().to_string_lossy().to_string()).collect()).unwrap_or_default();
            let cfg = ensure_config(&name);
            println!("install: {r:?}\nmods: {mods:?}\nconfig: {:?}", cfg.as_ref().map(|c| c.0));
            let wrong = eng.rt.block_on(install(eng.app.clone(), "no-such-build"));
            let _ = super::super::profiles::delete_profile(name);
            assert!(r.is_ok(), "{r:?}");
            assert!(mods.iter().any(|m| m.starts_with("millida-ai-bridge")) && mods.iter().any(|m| m.to_lowercase().contains("fabric-api")), "{mods:?}");
            assert!(cfg.unwrap().1.len() == 32);
            assert!(wrong.is_err());
        }

        #[test]
        fn jars_are_real_jars_and_versions_are_matched() {
            for mc in ["1.20.1", "1.21.11"] {
                assert_eq!(&jar_for(mc).unwrap()[..2], b"PK", "{mc} is not a zip");
            }
            assert!(jar_for("26.2.1").is_none() && jar_for("1.21.4").is_none());
        }

        #[test]
        fn tokens_are_32_hex_and_different() {
            let (a, b) = (random_token(), random_token());
            assert_eq!(a.len(), 32);
            assert!(a.chars().all(|c| c.is_ascii_hexdigit()));
            assert_ne!(a, b);
        }
    }
}

// ---- accounts ----

pub mod accounts {
    //! One active account: offline (a nick) or a Microsoft licence (tokens stay in the core vault).
    use super::settings;
    use millida_launcher_lib::commands;
    use serde_json::{json, Value};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;

    #[derive(Clone)]
    pub struct Account {
        pub kind: String,
        pub id: String,
        pub nick: String,
        pub uuid: String,
        pub xuid: String,
    }

    pub fn active() -> Option<Account> {
        let v = settings::get("account")?;
        let s = |k: &str| v[k].as_str().unwrap_or("").to_string();
        Some(Account { kind: s("kind"), id: s("id"), nick: s("nick"), uuid: s("uuid"), xuid: s("xuid") })
    }

    fn store(a: &Account) {
        settings::set("account", json!({"kind": a.kind, "id": a.id, "nick": a.nick, "uuid": a.uuid, "xuid": a.xuid}));
    }

    /// Minecraft nicks: 3-16 of letters, digits and underscore.
    pub fn valid_nick(n: &str) -> bool {
        (3..=16).contains(&n.chars().count()) && n.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
    }

    pub fn set_offline(nick: &str) -> Result<(), String> {
        let nick = nick.trim();
        if !valid_nick(nick) {
            return Err("ник: 3-16 символов, латиница, цифры и _".into());
        }
        store(&Account { kind: "offline".into(), id: String::new(), nick: nick.into(), uuid: String::new(), xuid: String::new() });
        Ok(())
    }

    pub fn logout() {
        if let Some(a) = active().filter(|a| a.kind == "microsoft") {
            let _ = commands::accounts::ms_session_forget(a.id);
        }
        settings::remove("account");
    }

    /// Device flow: `on_code(code, url)` shows the code, then Microsoft is polled until the player signs in,
    /// `cancel` is set, or the code expires.
    pub async fn ms_login(on_code: impl Fn(String, String), cancel: Arc<AtomicBool>) -> Result<Account, String> {
        let start = commands::accounts::ms_device_start().await?;
        let device = start["device_code"].as_str().unwrap_or("").to_string();
        let url = start["verification_uri"].as_str().unwrap_or("https://microsoft.com/link").to_string();
        let interval = start["interval"].as_u64().unwrap_or(5).max(2);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(start["expires_in"].as_u64().unwrap_or(900));
        on_code(start["user_code"].as_str().unwrap_or("").to_string(), url);
        while !cancel.load(Ordering::Relaxed) && std::time::Instant::now() < deadline {
            tokio::time::sleep(std::time::Duration::from_secs(interval)).await;
            let r: Value = commands::accounts::ms_device_poll(device.clone()).await?;
            if r["status"] == "ok" {
                let uuid = r["uuid"].as_str().unwrap_or("").to_string();
                commands::accounts::ms_session_commit(device, uuid.clone())?;
                let a = Account { kind: "microsoft".into(), id: uuid.clone(), nick: r["nick"].as_str().unwrap_or("").into(), uuid, xuid: r["xuid"].as_str().unwrap_or("").into() };
                store(&a);
                return Ok(a);
            }
        }
        Err(if cancel.load(Ordering::Relaxed) { "вход отменён".into() } else { "код истёк, начни заново".into() })
    }

    #[cfg(test)]
    mod tests {
        use super::valid_nick;

        #[test]
        fn nick_rules() {
            assert!(valid_nick("vibdn") && valid_nick("Steve_01"));
            assert!(!valid_nick("ab") && !valid_nick("имя") && !valid_nick("a_very_long_nickname_x") && !valid_nick("bad nick"));
        }
    }
}

/// Face with the hat layer, scaled 8x with sharp pixels: RGBA 64x64, or None for a broken PNG.
pub fn skin_head(data_url: &str) -> Option<(Vec<u8>, u32, u32)> {
    use base64::Engine as _;
    let raw = data_url.rsplit(',').next()?;
    let bytes = base64::engine::general_purpose::STANDARD.decode(raw).ok()?;
    let skin = image::load_from_memory_with_format(&bytes, image::ImageFormat::Png).ok()?.to_rgba8();
    if skin.width() < 64 || skin.height() < 16 {
        return None;
    }
    let mut head = image::imageops::crop_imm(&skin, 8, 8, 8, 8).to_image();
    let hat = image::imageops::crop_imm(&skin, 40, 8, 8, 8).to_image();
    image::imageops::overlay(&mut head, &hat, 0, 0);
    let big = image::imageops::resize(&head, 64, 64, image::imageops::FilterType::Nearest);
    Some((big.into_raw(), 64, 64))
}

/// One clipboard for the whole run: on X11 the copied text lives only as long as its owner.
pub fn copy_text(text: &str) -> Result<(), String> {
    use std::sync::{Mutex, OnceLock};
    static CLIP: OnceLock<Mutex<Option<arboard::Clipboard>>> = OnceLock::new();
    let mut guard = CLIP.get_or_init(|| Mutex::new(None)).lock().map_err(|e| e.to_string())?;
    if guard.is_none() {
        *guard = Some(arboard::Clipboard::new().map_err(|e| e.to_string())?);
    }
    guard.as_mut().unwrap().set_text(text.to_string()).map_err(|e| e.to_string())
}

// ---- settings and the AI key ----

pub fn save_api_key(key: &str) -> Result<(), String> {
    commands::ai::ai_set_key(key.into())
}

/// The model key for the AI player. The vault is the core's; the UI never sees the value.
pub fn api_key() -> Option<String> {
    millida_launcher_lib::secrets::get("ai-key").filter(|k| !k.is_empty())
}

pub fn has_api_key() -> bool {
    commands::ai::ai_has_key()
}

pub mod settings {
    //! Native settings: one JSON file next to the launcher data.
    use millida_launcher_lib::engine;
    use serde_json::{Map, Value};

    fn path() -> std::path::PathBuf {
        engine::data_dir().join("native-settings.json")
    }
    fn load() -> Map<String, Value> {
        std::fs::read_to_string(path()).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
    }
    fn save(m: &Map<String, Value>) {
        let _ = std::fs::write(path(), serde_json::to_string_pretty(m).unwrap_or_default());
    }
    pub fn set(key: &str, v: Value) {
        let mut m = load();
        m.insert(key.into(), v);
        save(&m);
    }
    pub fn get(key: &str) -> Option<Value> {
        load().get(key).cloned()
    }
    pub fn remove(key: &str) {
        let mut m = load();
        m.remove(key);
        save(&m);
    }
    pub fn flag(key: &str, default: bool) -> bool {
        load().get(key).and_then(Value::as_bool).unwrap_or(default)
    }
    pub fn string(key: &str) -> Option<String> {
        load().get(key).and_then(Value::as_str).map(String::from).filter(|s| !s.is_empty())
    }
}

fn human(n: u64) -> String {
    match n {
        1_000_000.. => format!("{:.1} млн", n as f64 / 1e6),
        1_000.. => format!("{} тыс", n / 1000),
        _ => n.to_string(),
    }
}

fn capitalize(s: &str) -> String {
    let mut c = s.chars();
    c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn icons_survive_the_round_trip() {
        assert_eq!((icon_index("md:7"), icon_index("🔥"), icon_index("md:x"), icon_index("md:99")), (7, 0, 0, 11));
    }

    #[test]
    fn player_log_lines_read_naturally() {
        use serde_json::json;
        assert_eq!(player_log_line(&json!({"type": "action", "name": "mine", "ok": true})), "mine: ok");
        assert_eq!(player_log_line(&json!({"type": "action", "name": "mine", "ok": false, "error": "blocked"})), "mine: ошибка: blocked");
        assert_eq!(player_log_line(&json!({"type": "model", "text": "иду к дереву"})), "Модель: иду к дереву");
        assert_eq!(player_log_line(&json!({"type": "usage", "tokens": 1200})), "Токенов за сессию: 1200");
        assert_eq!(player_log_line(&json!({"type": "stopping", "reason": "стоп"})), "Остановка: стоп");
        assert_eq!(player_log_line(&json!({"type": "weird"})), "");
    }

    #[test]
    fn thumbnails_keep_the_ratio_and_refuse_non_images() {
        let mut png = std::io::Cursor::new(vec![]);
        image::RgbaImage::new(1000, 500).write_to(&mut png, image::ImageFormat::Png).unwrap();
        let (px, w, h) = decode_thumb(&png.into_inner(), 256).unwrap();
        assert_eq!((w, h, px.len() as u32), (256, 128, 256 * 128 * 4));
        assert!(decode_thumb(b"not an image", 256).is_none());
        // only Modrinth's CDN is fetched, and that is decided before any network call
        let rt = tokio::runtime::Runtime::new().unwrap();
        assert!(rt.block_on(fetch_image("https://evil.example/a.png", 256)).is_none());
        assert!(rt.block_on(fetch_image("http://cdn.modrinth.com/a.png", 256)).is_none());
    }

    #[test]
    #[ignore]
    fn a_pack_page_has_text_and_a_decodable_cover() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let page = rt.block_on(pack_page("1KVo5zza")).unwrap(); // Fabulously Optimized
        println!("{} by {}: {} dl, cover {:?}, {} shots", page.title, page.author, page.downloads, page.cover, page.shots.len());
        let (_, w, h) = rt.block_on(fetch_image(page.cover.as_deref().expect("a cover"), 640)).expect("cover decodes");
        assert!(w > 0 && h > 0 && !page.description.is_empty());
    }

    #[test]
    fn ago_reads_naturally() {
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
        assert_eq!(ago(0), "");
        assert_eq!(ago(now), "сегодня");
        assert_eq!(ago(now - 86_400), "вчера");
        assert_eq!(ago(now - 5 * 86_400), "5 дн. назад");
    }

    #[test]
    fn sizes_read_naturally() {
        assert_eq!(bytes(512), "512 Б");
        assert_eq!(bytes(204_800), "200 КБ");
        assert_eq!(bytes(3_145_728), "3.0 МБ");
    }

    #[test]
    fn durations_read_naturally() {
        assert_eq!(format_duration(59), "0 мин");
        assert_eq!(format_duration(45_240), "12 ч 34 мин");
    }

    #[test]
    fn download_counts_are_short() {
        assert_eq!(human(999), "999");
        assert_eq!(human(45_200), "45 тыс");
        assert_eq!(human(120_400_000), "120.4 млн");
    }

    #[test]
    #[ignore]
    fn popular_packs_come_back() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let packs = rt.block_on(popular_packs()).unwrap();
        println!("{packs:?}");
        assert!(packs.len() >= 3 && packs.iter().all(|p| !p.0.is_empty() && !p.1.is_empty()));
    }

    // Live: needs the network. `cargo test -- --ignored`
    #[test]
    #[ignore]
    fn modrinth_search_finds_sodium() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let rows = rt.block_on(search_mods("sodium", None)).unwrap();
        assert!(rows.iter().any(|r| r.name.to_lowercase().contains("sodium")));
    }
}

#[cfg(test)]
mod live_tests {
    use super::*;

    // Live: downloads the game and Java, starts Minecraft for a few seconds. `cargo test launch_vanilla -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn launch_vanilla_offline() {
        let eng = start();
        let name = format!("native-test-{}", std::process::id());
        create_build(&name, "1.21.4", "vanilla").expect("create");
        let r = eng.rt.block_on(profiles::launch_profile(eng.app.clone(), name.clone(), "NativeTest".into(), 2048, None));
        println!("launch result: {r:?}");
        let started = r.is_ok();
        std::thread::sleep(std::time::Duration::from_secs(20));
        let running = engine::running_games();
        println!("running games: {running:?}");
        let _ = engine::stop_game(None);
        // the game process releases its files a moment after the stop
        std::thread::sleep(std::time::Duration::from_secs(5));
        let deleted = profiles::delete_profile(name.clone());
        assert!(deleted.is_ok(), "test build was not deleted: {:?}", deleted.as_ref().err());
        assert!(started, "launch failed");
    }
}

#[cfg(test)]
mod live_checks {
    use super::*;

    fn rt() -> tokio::runtime::Runtime {
        tokio::runtime::Runtime::new().unwrap()
    }

    // Live: `cargo test live_checks -- --ignored --nocapture`

    /// The first step of the licence login needs no account: Microsoft answers with a code to type.
    #[test]
    #[ignore]
    fn microsoft_login_gives_a_code() {
        let start = rt().block_on(commands::accounts::ms_device_start()).unwrap();
        println!("code: {} url: {}", start["user_code"], start["verification_uri"]);
        assert!(!start["user_code"].as_str().unwrap_or("").is_empty());
        assert!(start["verification_uri"].as_str().unwrap_or("").starts_with("https://"));
    }

    #[test]
    #[ignore]
    fn a_public_server_answers_the_ping() {
        let r = rt().block_on(ping("mc.hypixel.net"));
        println!("ping: {r:?}");
        assert!(r.is_some());
    }

    /// Face red, hat layer empty: the head must come out red and 64x64.
    #[test]
    #[ignore]
    fn skin_head_is_cut_from_the_face() {
        use base64::Engine as _;
        let mut img = image::RgbaImage::new(64, 64);
        for y in 8..16 {
            for x in 8..16 {
                img.put_pixel(x, y, image::Rgba([200, 30, 30, 255]));
            }
        }
        let mut png = std::io::Cursor::new(vec![]);
        img.write_to(&mut png, image::ImageFormat::Png).unwrap();
        let url = format!("data:image/png;base64,{}", base64::engine::general_purpose::STANDARD.encode(png.into_inner()));
        let (px, w, h) = skin_head(&url).unwrap();
        assert_eq!((w, h, px.len()), (64, 64, 64 * 64 * 4));
        assert_eq!(&px[0..4], &[200, 30, 30, 255]);
        assert!(skin_head("data:image/png;base64,AAAA").is_none());
    }

    /// Reads the existing build page data (read-only): version, loader, no panic on any tab.
    #[test]
    #[ignore]
    fn build_page_data_loads() {
        let build = builds().into_iter().next().expect("a build exists");
        let info = build_info(&build.0).unwrap();
        println!("{} -> {info:?}; mods {}, packs {}, shaders {}, worlds {}, shots {}, log {} bytes", build.0, build_mods(&build.0).len(),
            content_files(&build.0, "resourcepack").len(), content_files(&build.0, "shader").len(), worlds(&build.0).len(),
            screenshots(&build.0).len(), log_tail(&build.0).len());
        assert_eq!(info.0, build.1);
        assert!(toggle_content(&build.0, "nonsense", "x", true).is_err());
        assert!(open_folder(&build.0, "../../etc").is_err());
    }

    #[test]
    #[ignore]
    fn other_launchers_are_scanned() {
        let found = rt().block_on(found_launchers());
        println!("launchers with builds: {found:?}");
    }

    /// A project page for a known project: fields filled, versions limited to the build.
    #[test]
    #[ignore]
    fn project_page_fills_in() {
        let p = rt().block_on(project_info("AANobbMI", None)).unwrap(); // Sodium
        println!("{} by {}: {} downloads, {} categories, {} versions", p.title, p.author, p.downloads, p.categories.len(), p.versions.len());
        assert_eq!(p.title, "Sodium");
        assert!(!p.versions.is_empty() && !p.description.is_empty());
    }
}
