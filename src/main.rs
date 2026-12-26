slint::include_modules!();

mod ai;
mod engine_bridge;
mod player;
mod theme;
mod theme_apply;

use engine_bridge::settings;
use slint::{ComponentHandle, Model, ModelRc, SharedString, VecModel, Weak};
use std::sync::{Arc, Mutex};

fn load_builds(app: &App) {
    let rows = engine_bridge::build_rows();
    let item = |r: &engine_bridge::BuildRow| BuildItem {
        initial: r.name.chars().next().map(|c| c.to_uppercase().to_string()).unwrap_or_default().into(),
        name: r.name.as_str().into(),
        version: r.version.as_str().into(),
        loader: r.loader.as_str().into(),
        last_played: "".into(),
    };
    app.set_builds(ModelRc::new(VecModel::from(rows.iter().map(item).collect::<Vec<_>>())));
    let names: Vec<SharedString> = rows.iter().map(|r| r.name.as_str().into()).collect();
    app.set_builds_names(ModelRc::new(VecModel::from(names)));
    // Groups appear only once the player made one; before that the UI shows a flat grid.
    let mut groups: Vec<BuildGroupItem> = vec![];
    if rows.iter().any(|r| !r.group.is_empty()) {
        let mut names: Vec<&str> = rows.iter().map(|r| r.group.as_str()).collect();
        names.sort();
        names.dedup();
        for g in names {
            let cards: Vec<BuildCardItem> =
                rows.iter().filter(|r| r.group == g).map(|r| BuildCardItem { build: item(r), icon: r.icon }).collect();
            groups.push(BuildGroupItem { name: g.into(), cards: ModelRc::new(VecModel::from(cards)) });
        }
    }
    app.set_build_groups(ModelRc::new(VecModel::from(groups)));
}

/// Stored toggles override the defaults the UI starts with.
fn load_settings(app: &App) {
    let items: Vec<SettingItem> = app
        .get_settings()
        .iter()
        .map(|mut s| {
            s.on = settings::flag(&s.key, s.on);
            s
        })
        .collect();
    app.set_settings(ModelRc::new(VecModel::from(items)));
}

/// Servers saved in the build; each row is pinged in the background and updated when it answers.
fn load_servers(app: &App, build: Option<String>, rt: &tokio::runtime::Handle) {
    let Some(build) = build else { return };
    let rows = engine_bridge::servers(&build);
    let items: Vec<ServerItem> = rows
        .iter()
        .map(|(name, address)| ServerItem {
            initial: name.chars().next().map(|c| c.to_uppercase().to_string()).unwrap_or_default().into(),
            name: name.as_str().into(),
            address: address.as_str().into(),
            ping: -1,
            players: "".into(),
            online: false,
        })
        .collect();
    app.set_servers(ModelRc::new(VecModel::from(items)));
    for (_, address) in rows {
        let weak = app.as_weak();
        rt.spawn(async move {
            let Some((ms, online, max)) = engine_bridge::ping(&address).await else { return };
            let _ = weak.upgrade_in_event_loop(move |a| {
                let servers = a.get_servers();
                if let Some(i) = servers.iter().position(|s| s.address == address.as_str()) {
                    let mut s = servers.row_data(i).unwrap();
                    (s.ping, s.players, s.online) = (ms as i32, format!("{online}/{max}").into(), true);
                    servers.set_row_data(i, s);
                }
            });
        });
    }
}

fn load_skins(app: &App) {
    let items: Vec<SkinItem> = engine_bridge::skins()
        .into_iter()
        .map(|(_, name, slim, active, data)| SkinItem {
            preview: match engine_bridge::skin_head(&data) {
                Some((px, w, h)) => slint::Image::from_rgba8(slint::SharedPixelBuffer::<slint::Rgba8Pixel>::clone_from_slice(&px, w, h)),
                None => slint::Image::default(),
            },
            initial: name.chars().next().map(|c| c.to_uppercase().to_string()).unwrap_or_default().into(),
            name: name.into(),
            model: if slim { "slim" } else { "classic" }.into(),
            active,
        })
        .collect();
    app.set_skins(ModelRc::new(VecModel::from(items)));
}

/// Shows the active account in the UI: nick and kind ("offline" | "microsoft" | "").
fn show_account(app: &App) {
    let a = engine_bridge::accounts::active();
    app.set_account_kind(a.as_ref().map(|a| a.kind.clone()).unwrap_or_default().into());
    app.set_account_nick(a.map(|a| a.nick).unwrap_or_default().into());
}

/// Play statistics and the number of mod updates; the update check goes to the network, so it runs in the background.
fn load_stats(app: &App, build: Option<String>, rt: &tokio::runtime::Handle) {
    let (total, sessions, server) = engine_bridge::play_stats();
    app.set_total_playtime(total.into());
    app.set_sessions(sessions as i32);
    app.set_last_server(server.into());
    let Some(build) = build else { return };
    let weak = app.as_weak();
    rt.spawn(async move {
        let n = engine_bridge::updates_count(&build).await;
        let _ = weak.upgrade_in_event_loop(move |a| a.set_updates_count(n as i32));
    });
}

/// Recolors the whole window from one accent color; false for a malformed hex.
fn apply_seed(app: &App, hex: &str) -> bool {
    let Some(roles) = theme::palette(hex) else { return false };
    for (role, dark, light) in roles {
        theme_apply::set_role(app, role, &dark, &light);
    }
    true
}

/// Version, loader and mod files of the build opened on its own page.
fn load_instance(app: &App, build: &str) {
    if let Some((version, loader)) = engine_bridge::build_info(build) {
        app.set_instance_version(version.into());
        app.set_instance_loader(loader.into());
    }
    let mods: Vec<ModFileItem> = engine_bridge::build_mods(build)
        .into_iter()
        .map(|(name, enabled, size, version)| ModFileItem { name: name.into(), enabled, size: size.into(), version: version.into() })
        .collect();
    app.set_instance_mods(ModelRc::new(VecModel::from(mods)));
    if let Some(r) = engine_bridge::build_rows().into_iter().find(|r| r.name == build) {
        app.set_instance_group(r.group.into());
        app.set_instance_icon(r.icon);
    }
    let files = |kind: &str| -> ModelRc<ContentFileItem> {
        let rows: Vec<ContentFileItem> = engine_bridge::content_files(build, kind)
            .into_iter()
            .map(|(name, enabled, size)| ContentFileItem { name: name.into(), enabled, size: size.into() })
            .collect();
        ModelRc::new(VecModel::from(rows))
    };
    app.set_instance_resourcepacks(files("resourcepack"));
    app.set_instance_shaders(files("shader"));
    let worlds: Vec<WorldItem> = engine_bridge::worlds(build)
        .into_iter()
        .map(|(name, folder, played)| WorldItem { name: name.into(), size: folder.into(), last_played: played.into(), mode: "".into() })
        .collect();
    app.set_instance_worlds(ModelRc::new(VecModel::from(worlds)));
    let shots: Vec<SharedString> = engine_bridge::screenshots(build).into_iter().map(Into::into).collect();
    app.set_instance_screenshots(ModelRc::new(VecModel::from(shots)));
    app.set_instance_log(engine_bridge::log_tail(build).into());
    let (java, args) = engine_bridge::build_settings(build);
    app.set_instance_java(java.into());
    app.set_instance_jvm_args(args.into());
}

/// Appends a line to the AI player journal (the last 100 lines stay).
fn push_log(app: &App, line: String) {
    let mut lines: Vec<SharedString> = app.get_ai_player_log().iter().collect();
    lines.push(line.into());
    let start = lines.len().saturating_sub(100);
    app.set_ai_player_log(ModelRc::new(VecModel::from(lines[start..].to_vec())));
}

/// A decoded picture as a Slint image (images are not Send, so this runs on the UI thread).
fn image_of((px, w, h): (Vec<u8>, u32, u32)) -> slint::Image {
    slint::Image::from_rgba8(slint::SharedPixelBuffer::<slint::Rgba8Pixel>::clone_from_slice(&px, w, h))
}

fn first_build() -> Option<String> {
    engine_bridge::builds().into_iter().next().map(|b| b.0)
}

fn set_status(app: &Weak<App>, text: String) {
    let _ = app.upgrade_in_event_loop(move |a| a.set_status(SharedString::from(text)));
}

fn main() -> Result<(), slint::PlatformError> {
    let engine = engine_bridge::start();
    let app = App::new()?;
    load_builds(&app);
    load_settings(&app);
    app.set_nick(settings::string("nick").unwrap_or_default().into());
    app.set_ram_mb(settings::string("ram_mb").unwrap_or_else(|| "4096".into()).into());
    app.set_ai_model(settings::string("ai_model").unwrap_or_else(|| "gpt-6-luna".into()).into());
    app.set_ai_base_url(settings::string("ai_base_url").unwrap_or_else(|| "https://vibecode.moe/v1".into()).into());
    app.set_ai_key_set(engine_bridge::has_api_key());
    // Для снимков экранов: PROTO_SECTION=1..5 открывает раздел сразу.
    if let Ok(section) = std::env::var("PROTO_SECTION") {
        app.set_section(section.parse().unwrap_or(0));
    }

    let handle = engine.app.clone();
    let rt = engine.rt.handle().clone();
    // The build the catalog searches for and installs into: the last one opened or launched.
    let current: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));

    let weak = app.as_weak();
    engine_bridge::on_progress(&handle, move |pct, msg| {
        let _ = weak.upgrade_in_event_loop(move |a| {
            a.set_busy_progress(pct);
            if !msg.is_empty() {
                a.set_status(msg.into());
            }
        });
    });

    let weak = app.as_weak();
    app.on_create_build(move |name, version, loader| {
        let a = weak.unwrap();
        match engine_bridge::create_build(&name, &version, &loader) {
            Ok(()) => {
                load_builds(&a);
                a.set_status("Сборка создана".into());
            }
            Err(e) => a.set_status(format!("Не удалось создать сборку: {e}").into()),
        }
    });

    load_servers(&app, first_build(), &rt);
    load_skins(&app);
    show_account(&app);
    // Home shelf: the most downloaded Modrinth modpacks.
    let weak = app.as_weak();
    rt.spawn(async move {
        let Ok(packs) = engine_bridge::popular_packs().await else { return };
        let covers_of: Vec<(String, String)> = packs.iter().map(|p| (p.0.clone(), p.3.clone())).collect();
        let _ = weak.upgrade_in_event_loop(move |a| {
            let items: Vec<CardItem> = packs
                .into_iter()
                .map(|(id, title, subtitle, _)| CardItem {
                    initial: title.chars().next().map(|c| c.to_uppercase().to_string()).unwrap_or_default().into(),
                    id: id.into(),
                    title: title.into(),
                    subtitle: subtitle.into(),
                })
                .collect();
            a.set_packs(ModelRc::new(VecModel::from(items)));
        });
        // Covers arrive after the text, so the shelf shows at once.
        let fetched = futures_util::future::join_all(covers_of.into_iter().map(|(id, url)| async move { (id, engine_bridge::fetch_image(&url, 256).await) })).await;
        let _ = weak.upgrade_in_event_loop(move |a| {
            let covers: Vec<PackCover> = fetched.into_iter().filter_map(|(id, img)| Some(PackCover { id: id.into(), cover: image_of(img?) })).collect();
            a.set_pack_covers(ModelRc::new(VecModel::from(covers)));
        });
    });
    // Saved theme: accent color and light/dark ("system" follows dark until a system hook exists).
    if let Some(seed) = settings::string("seed") {
        apply_seed(&app, &seed);
    }
    app.global::<Theme>().set_dark(settings::string("theme_mode").as_deref() != Some("light"));
    load_stats(&app, first_build(), &rt);
    let weak = app.as_weak();
    rt.spawn(async move {
        let versions = engine_bridge::release_versions().await;
        let _ = weak.upgrade_in_event_loop(move |a| {
            let items: Vec<SharedString> = versions.into_iter().map(Into::into).collect();
            a.set_mc_versions(ModelRc::new(VecModel::from(items)));
        });
    });

    let (cur, weak, rt2) = (current.clone(), app.as_weak(), rt.clone());
    app.on_open_build(move |name| {
        *cur.lock().unwrap() = Some(name.to_string());
        let a = weak.unwrap();
        load_servers(&a, Some(name.to_string()), &rt2);
        load_instance(&a, &name);
    });

    let (weak, h, cur, rt2) = (app.as_weak(), handle.clone(), current.clone(), rt.clone());
    app.on_launch(move |build| {
        let (weak, h, build) = (weak.clone(), h.clone(), build.to_string());
        *cur.lock().unwrap() = Some(build.clone());
        let b = build.clone();
        let _ = weak.upgrade_in_event_loop(move |a| {
            a.set_busy_build(b.into());
            a.set_busy_progress(0.0);
        });
        set_status(&weak, format!("Запуск {build}…"));
        rt2.spawn(async move {
            let msg = match engine_bridge::launch(h, build).await {
                Ok(_) => "Игра запущена".to_string(),
                Err(e) => format!("Ошибка запуска: {e}"),
            };
            let _ = weak.upgrade_in_event_loop(move |a| {
                a.set_busy_build("".into());
                a.set_busy_progress(0.0);
                a.set_status(msg.into());
            });
        });
    });

    let (weak, cur, rt2) = (app.as_weak(), current.clone(), rt.clone());
    app.on_search_mods(move |query| {
        let (weak, query) = (weak.clone(), query.to_string());
        let build = cur.lock().unwrap().clone().or_else(|| engine_bridge::builds().into_iter().next().map(|b| b.0));
        let _ = weak.upgrade_in_event_loop(|a| a.set_searching(true));
        rt2.spawn(async move {
            let found = engine_bridge::search_mods(&query, build.as_deref()).await;
            let _ = weak.upgrade_in_event_loop(|a| a.set_searching(false));
            match found {
                Ok(rows) => {
                    let _ = weak.upgrade_in_event_loop(move |a| {
                        a.set_catalog_error("".into());
                        let items: Vec<ModItem> = rows
                            .into_iter()
                            .map(|r| ModItem {
                                initial: r.name.chars().next().map(|c| c.to_uppercase().to_string()).unwrap_or_default().into(),
                                id: r.id.into(),
                                name: r.name.into(),
                                author: r.author.into(),
                                downloads: r.downloads.into(),
                                category: r.category.into(),
                                installed: false,
                            })
                            .collect();
                        a.set_mods(ModelRc::new(VecModel::from(items)));
                    });
                }
                Err(e) => {
                    let _ = weak.upgrade_in_event_loop(move |a| a.set_catalog_error(format!("Поиск не удался: {e}").into()));
                }
            }
        });
    });

    let (weak, h, cur, rt2) = (app.as_weak(), handle.clone(), current.clone(), rt.clone());
    app.on_install_mod(move |id| {
        let Some(build) = cur.lock().unwrap().clone().or_else(|| engine_bridge::builds().into_iter().next().map(|b| b.0)) else {
            set_status(&weak, "Сначала создай сборку".into());
            return;
        };
        let (weak, h, id) = (weak.clone(), h.clone(), id.to_string());
        set_status(&weak, "Устанавливаю…".into());
        rt2.spawn(async move {
            let msg = match engine_bridge::install_mod(h, build, id.clone()).await {
                Ok(m) => {
                    let id2 = id.clone();
                    let _ = weak.upgrade_in_event_loop(move |a| {
                        let mods = a.get_mods();
                        if let Some(i) = mods.iter().position(|m| m.id == id2.as_str()) {
                            let mut m = mods.row_data(i).unwrap();
                            m.installed = true;
                            mods.set_row_data(i, m);
                        }
                    });
                    m
                }
                Err(e) => format!("Не удалось установить: {e}"),
            };
            set_status(&weak, msg);
        });
    });

    let (weak, cur, rt2) = (app.as_weak(), current.clone(), rt.clone());
    app.on_add_server(move |name, address| {
        let Some(build) = cur.lock().unwrap().clone().or_else(first_build) else {
            set_status(&weak, "Сначала создай сборку".into());
            return;
        };
        engine_bridge::add_server(&build, &name, &address);
        load_servers(&weak.unwrap(), Some(build), &rt2);
    });

    for join in [true, false] {
        let (weak, h, cur, rt2) = (app.as_weak(), handle.clone(), current.clone(), rt.clone());
        let go = move |address: slint::SharedString| {
            let Some(build) = cur.lock().unwrap().clone().or_else(first_build) else {
                set_status(&weak, "Сначала создай сборку".into());
                return;
            };
            let (weak, h, address) = (weak.clone(), h.clone(), address.to_string());
            set_status(&weak, format!("Подключаюсь к {address}…"));
            rt2.spawn(async move {
                let msg = match engine_bridge::join(h, build, address).await {
                    Ok(_) => "Игра запущена".to_string(),
                    Err(e) => format!("Не удалось подключиться: {e}"),
                };
                set_status(&weak, msg);
            });
        };
        // join-server (Servers screen) and launch-server / quick-join (home) all start the game on the address
        if join {
            app.on_join_server(go);
        } else {
            let go2 = go.clone();
            app.on_launch_server(go);
            app.on_quick_join(go2);
        }
    }

    let weak = app.as_weak();
    app.on_select_skin(move |name| {
        let msg = match engine_bridge::select_skin(&name) {
            Ok(()) => "Скин выбран".to_string(),
            Err(e) => format!("Не удалось выбрать скин: {e}"),
        };
        let _ = weak.upgrade_in_event_loop(move |a| {
            load_skins(&a);
            a.set_status(msg.into());
        });
    });

    let (weak, rt2) = (app.as_weak(), rt.clone());
    app.on_upload_skin(move || {
        let weak = weak.clone();
        rt2.spawn_blocking(move || {
            let msg = match engine_bridge::add_skin_from_dialog() {
                Ok(true) => "Скин добавлен".to_string(),
                Ok(false) => return,
                Err(e) => format!("Не удалось добавить скин: {e}"),
            };
            let _ = weak.upgrade_in_event_loop(move |a| {
                load_skins(&a);
                a.set_status(msg.into());
            });
        });
    });

    let weak = app.as_weak();
    app.on_set_offline_account(move |nick| {
        let a = weak.unwrap();
        match engine_bridge::accounts::set_offline(&nick) {
            Ok(()) => {
                show_account(&a);
                a.set_status("Аккаунт сохранён".into());
            }
            Err(e) => a.set_status(e.into()),
        }
    });

    let weak = app.as_weak();
    app.on_logout_account(move || {
        engine_bridge::accounts::logout();
        show_account(&weak.unwrap());
    });

    // Microsoft licence: the code is shown in the window and the browser opens on the code page.
    let cancel = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let c = cancel.clone();
    app.on_cancel_ms_login(move || c.store(true, std::sync::atomic::Ordering::Relaxed));
    let (weak, rt2) = (app.as_weak(), rt.clone());
    app.on_start_ms_login(move || {
        cancel.store(false, std::sync::atomic::Ordering::Relaxed);
        let (weak, cancel) = (weak.clone(), cancel.clone());
        rt2.spawn(async move {
            let w = weak.clone();
            let result = engine_bridge::accounts::ms_login(
                move |code, url| {
                    let _ = std::process::Command::new("xdg-open").arg(&url).spawn();
                    let _ = w.upgrade_in_event_loop(move |a| {
                        a.set_ms_code(code.into());
                        a.set_ms_url(url.into());
                    });
                },
                cancel,
            )
            .await;
            let _ = weak.upgrade_in_event_loop(move |a| {
                a.set_ms_code("".into());
                a.set_ms_url("".into());
                match result {
                    Ok(_) => {
                        show_account(&a);
                        a.set_status("Вход выполнен".into());
                    }
                    Err(e) => a.set_status(format!("Вход не удался: {e}").into()),
                }
            });
        });
    });

    let weak = app.as_weak();
    app.on_copy_text(move |code| {
        let msg = match engine_bridge::copy_text(&code) {
            Ok(()) => format!("Код скопирован: {code}"),
            Err(e) => format!("Не удалось скопировать: {e}"),
        };
        set_status(&weak, msg);
    });

    // Import: every way ends with the same refresh of the build list and a status line.
    let done = |weak: &Weak<App>, msg: String| {
        let _ = weak.upgrade_in_event_loop(move |a| {
            load_builds(&a);
            a.set_import_open(false);
            a.set_status(msg.into());
        });
    };
    let (weak, h, rt2) = (app.as_weak(), handle.clone(), rt.clone());
    app.on_import_file(move || {
        let (weak, h) = (weak.clone(), h.clone());
        rt2.spawn(async move {
            match engine_bridge::import_file(h).await {
                Ok(name) => done(&weak, format!("Импортирована сборка {name}")),
                Err(e) => set_status(&weak, format!("Не удалось импортировать: {e}")),
            }
        });
    });
    let (weak, h, rt2) = (app.as_weak(), handle.clone(), rt.clone());
    app.on_import_link(move |code| {
        let (weak, h, code) = (weak.clone(), h.clone(), code.to_string());
        set_status(&weak, "Скачиваю сборку…".into());
        rt2.spawn(async move {
            match engine_bridge::import_code(h, &code).await {
                Ok(name) => done(&weak, format!("Установлена сборка {name}")),
                Err(e) => set_status(&weak, format!("Не удалось установить: {e}")),
            }
        });
    });
    let (weak, rt2) = (app.as_weak(), rt.clone());
    app.on_import_folder(move || {
        let weak = weak.clone();
        rt2.spawn(async move {
            match engine_bridge::import_folder().await {
                Ok(Some(n)) => done(&weak, format!("Импортировано сборок: {n}")),
                Ok(None) => {}
                Err(e) => set_status(&weak, format!("Не удалось импортировать: {e}")),
            }
        });
    });
    let (weak, rt2) = (app.as_weak(), rt.clone());
    app.on_import_launcher(move |name| {
        let (weak, name) = (weak.clone(), name.to_string());
        set_status(&weak, format!("Переношу сборки из {name}…"));
        rt2.spawn(async move {
            match engine_bridge::import_launcher(&name).await {
                Ok(0) => set_status(&weak, format!("В {name} не нашлось сборок")),
                Ok(n) => done(&weak, format!("Перенесено сборок: {n}")),
                Err(e) => set_status(&weak, format!("Не удалось перенести: {e}")),
            }
        });
    });

    let (weak, cur, rt2) = (app.as_weak(), current.clone(), rt.clone());
    app.on_update_all_mods(move || {
        let Some(build) = cur.lock().unwrap().clone().or_else(first_build) else { return };
        let (weak, rt3) = (weak.clone(), rt2.clone());
        set_status(&weak, "Обновляю моды…".into());
        rt2.spawn(async move {
            let msg = match engine_bridge::update_all_mods(&build).await {
                Ok(n) => format!("Обновлено модов: {n}"),
                Err(e) => format!("Не удалось обновить: {e}"),
            };
            let _ = weak.upgrade_in_event_loop(move |a| {
                a.set_status(msg.into());
                load_stats(&a, Some(build), &rt3);
            });
        });
    });

    let weak = app.as_weak();
    app.on_set_seed(move |hex| {
        let a = weak.unwrap();
        if apply_seed(&a, &hex) {
            settings::set("seed", serde_json::Value::String(hex.trim_start_matches('#').to_uppercase()));
        } else {
            a.set_status("Цвет: шесть символов, например 5EC64D".into());
        }
    });
    app.on_set_theme_mode(move |mode| settings::set("theme_mode", serde_json::Value::String(mode.to_string())));

    // Build page: mod files.
    let weak = app.as_weak();
    app.on_toggle_mod(move |build, name, on| {
        let a = weak.unwrap();
        if let Err(e) = engine_bridge::toggle_mod(&build, &name, on) {
            a.set_status(format!("Не удалось переключить мод: {e}").into());
        }
        load_instance(&a, &build);
    });
    let weak = app.as_weak();
    app.on_delete_mod(move |build, name| {
        let a = weak.unwrap();
        match engine_bridge::delete_mod(&build, &name) {
            Ok(()) => a.set_status("Мод удалён".into()),
            Err(e) => a.set_status(format!("Не удалось удалить мод: {e}").into()),
        }
        load_instance(&a, &build);
    });
    let weak = app.as_weak();
    app.on_open_folder(move |build, kind| {
        if let Err(e) = engine_bridge::open_folder(&build, &kind) {
            weak.unwrap().set_status(format!("Не удалось открыть папку: {e}").into());
        }
    });
    // Build page: resource packs, shaders, worlds, log, settings, build actions.
    let weak = app.as_weak();
    app.on_toggle_content(move |build, kind, name, on| {
        let a = weak.unwrap();
        if let Err(e) = engine_bridge::toggle_content(&build, &kind, &name, on) {
            a.set_status(format!("Не удалось переключить: {e}").into());
        }
        load_instance(&a, &build);
    });
    let weak = app.as_weak();
    app.on_delete_content(move |build, kind, name| {
        let a = weak.unwrap();
        match engine_bridge::delete_content(&build, &kind, &name) {
            Ok(()) => a.set_status("Удалено".into()),
            Err(e) => a.set_status(format!("Не удалось удалить: {e}").into()),
        }
        load_instance(&a, &build);
    });
    let weak = app.as_weak();
    app.on_delete_world(move |build, folder| {
        let a = weak.unwrap();
        match engine_bridge::delete_world(&build, &folder) {
            Ok(()) => a.set_status("Мир удалён".into()),
            Err(e) => a.set_status(format!("Не удалось удалить мир: {e}").into()),
        }
        load_instance(&a, &build);
    });
    let weak = app.as_weak();
    app.on_refresh_log(move |build| weak.unwrap().set_instance_log(engine_bridge::log_tail(&build).into()));
    let weak = app.as_weak();
    app.on_set_java(move |build, path| {
        let a = weak.unwrap();
        match engine_bridge::set_build_settings(&build, Some(&path), None) {
            Ok(()) => a.set_status("Java сохранена".into()),
            Err(e) => a.set_status(format!("Не удалось сохранить Java: {e}").into()),
        }
        load_instance(&a, &build);
    });
    let weak = app.as_weak();
    app.on_set_jvm_args(move |build, args| {
        let a = weak.unwrap();
        match engine_bridge::set_build_settings(&build, None, Some(&args)) {
            Ok(()) => a.set_status("Аргументы сохранены".into()),
            Err(e) => a.set_status(format!("Не удалось сохранить аргументы: {e}").into()),
        }
        load_instance(&a, &build);
    });
    let (weak, cur) = (app.as_weak(), current.clone());
    app.on_delete_build(move |build| {
        let a = weak.unwrap();
        match engine_bridge::delete_build(&build) {
            Ok(()) => {
                a.set_instance_name("".into());
                *cur.lock().unwrap() = None;
                load_builds(&a);
                a.set_status("Сборка удалена".into());
            }
            Err(e) => a.set_status(format!("Не удалось удалить сборку: {e}").into()),
        }
    });
    let (weak, cur) = (app.as_weak(), current.clone());
    app.on_rename_build(move |build, new_name| {
        let a = weak.unwrap();
        match engine_bridge::rename_build(&build, &new_name) {
            Ok(()) => {
                let name = new_name.trim().to_string();
                *cur.lock().unwrap() = Some(name.clone());
                a.set_instance_name(name.into());
                load_builds(&a);
            }
            Err(e) => a.set_status(format!("Не удалось переименовать: {e}").into()),
        }
    });
    let weak = app.as_weak();
    app.on_duplicate_build(move |build| {
        let a = weak.unwrap();
        match engine_bridge::duplicate_build(&build) {
            Ok(()) => {
                load_builds(&a);
                a.set_status("Копия создана".into());
            }
            Err(e) => a.set_status(format!("Не удалось сделать копию: {e}").into()),
        }
    });

    let weak = app.as_weak();
    app.on_set_build_group(move |build, group| {
        engine_bridge::set_build_group(&build, &group);
        let a = weak.unwrap();
        load_builds(&a);
        a.set_instance_group(group.trim().into());
    });
    let weak = app.as_weak();
    app.on_set_build_icon(move |build, icon| {
        engine_bridge::set_build_icon(&build, icon);
        let a = weak.unwrap();
        load_builds(&a);
        a.set_instance_icon(icon);
    });

    // AI player: install the bridge mod into a build.
    app.set_ai_whitelist(settings::string("ai_whitelist").unwrap_or_default().into());
    let (weak, h, rt2) = (app.as_weak(), handle.clone(), rt.clone());
    app.on_add_ai_player(move |build| {
        let (weak, h, build) = (weak.clone(), h.clone(), build.to_string());
        let _ = weak.upgrade_in_event_loop(|a| a.set_ai_player_state("installing".into()));
        rt2.spawn(async move {
            let result = engine_bridge::ai_player::install(h, &build).await;
            let _ = weak.upgrade_in_event_loop(move |a| match result {
                Ok(msg) => {
                    a.set_ai_player_state("off".into());
                    a.set_status(msg.into());
                }
                Err(e) => {
                    a.set_ai_player_state("error".into());
                    a.set_status(format!("Не удалось установить ИИ-игрока: {e}").into());
                }
            });
        });
    });
    app.on_set_ai_whitelist(|names| settings::set("ai_whitelist", serde_json::Value::String(names.trim().to_string())));

    // AI player: the agent plays through the bridge mod of the running game. One session at a time.
    struct Session {
        stop: Arc<std::sync::atomic::AtomicBool>,
        goals: tokio::sync::mpsc::Sender<String>,
    }
    let session: Arc<Mutex<Option<Session>>> = Arc::new(Mutex::new(None));
    let (weak, cur, rt2, sess) = (app.as_weak(), current.clone(), rt.clone(), session.clone());
    app.on_set_ai_player_on(move |on| {
        let a = weak.unwrap();
        if !on {
            if let Some(s) = sess.lock().unwrap().as_ref() {
                s.stop.store(true, std::sync::atomic::Ordering::Relaxed);
            }
            return;
        }
        if sess.lock().unwrap().is_some() {
            return;
        }
        let fail = |a: &App, msg: &str| {
            a.set_ai_player_on(false);
            a.set_ai_player_state("error".into());
            a.set_status(msg.into());
        };
        let Some(build) = cur.lock().unwrap().clone().or_else(first_build) else { return fail(&a, "Сначала создай сборку") };
        let Some(key) = engine_bridge::api_key() else { return fail(&a, "Нужен ключ ИИ в настройках") };
        let (port, token) = match engine_bridge::ai_player::ensure_config(&build) {
            Ok(c) => c,
            Err(e) => return fail(&a, &format!("Нет конфига мода: {e}")),
        };
        let cfg = player::PlayerConfig {
            bridge_url: format!("ws://127.0.0.1:{port}"),
            bridge_token: token,
            bot_name: settings::string("ai_bot_name").unwrap_or_else(|| "Milli".into()),
            ai_base_url: settings::string("ai_base_url").unwrap_or_else(|| "https://vibecode.moe/v1".into()),
            model: settings::string("ai_model").unwrap_or_else(|| "gpt-6-luna".into()),
            whitelist: settings::string("ai_whitelist").unwrap_or_default().split(',').map(|n| n.trim().to_string()).filter(|n| !n.is_empty()).collect(),
            protect_radius: 6.0,
            max_actions_per_sec: 2.0,
            token_budget: 200_000,
        };
        let (tx, rx) = tokio::sync::mpsc::channel::<String>(16);
        for g in a.get_ai_player_goals().iter() {
            let _ = tx.try_send(g.to_string());
        }
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        *sess.lock().unwrap() = Some(Session { stop: stop.clone(), goals: tx });
        a.set_ai_player_state("running".into());
        push_log(&a, format!("Подключаюсь к игре «{build}»…"));
        let (weak, sess) = (weak.clone(), sess.clone());
        rt2.spawn(async move {
            let w = weak.clone();
            let events = move |e: String| {
                let line = serde_json::from_str::<serde_json::Value>(&e).map(|v| engine_bridge::player_log_line(&v)).unwrap_or_default();
                if !line.is_empty() {
                    let _ = w.upgrade_in_event_loop(move |a| push_log(&a, line));
                }
            };
            let result = player::run(cfg, key, rx, events, stop).await;
            *sess.lock().unwrap() = None;
            let _ = weak.upgrade_in_event_loop(move |a| {
                a.set_ai_player_on(false);
                match result {
                    Ok(()) => a.set_ai_player_state("off".into()),
                    Err(e) => {
                        a.set_ai_player_state("error".into());
                        push_log(&a, format!("Ошибка: {e}"));
                    }
                }
            });
        });
    });
    let (weak, sess) = (app.as_weak(), session.clone());
    app.on_ai_player_goal(move |text| {
        let text = text.trim().to_string();
        if text.is_empty() {
            return;
        }
        let a = weak.unwrap();
        let mut goals: Vec<SharedString> = a.get_ai_player_goals().iter().collect();
        goals.push(text.as_str().into());
        let start = goals.len().saturating_sub(5);
        a.set_ai_player_goals(ModelRc::new(VecModel::from(goals[start..].to_vec())));
        if let Some(s) = sess.lock().unwrap().as_ref() {
            let _ = s.goals.try_send(text);
        }
    });

    // Catalog: project page.
    let (weak, cur, rt2) = (app.as_weak(), current.clone(), rt.clone());
    app.on_open_project(move |id| {
        let (weak, id) = (weak.clone(), id.to_string());
        let build = cur.lock().unwrap().clone().or_else(first_build);
        rt2.spawn(async move {
            match engine_bridge::project_info(&id, build.as_deref()).await {
                Ok(p) => {
                    let _ = weak.upgrade_in_event_loop(move |a| {
                        let cats: Vec<SharedString> = p.categories.into_iter().map(Into::into).collect();
                        a.set_project_info(ProjectInfo {
                            id: p.id.into(),
                            title: p.title.into(),
                            author: p.author.into(),
                            description: p.description.into(),
                            downloads: p.downloads.into(),
                            categories: ModelRc::new(VecModel::from(cats)),
                            icon_url: "".into(),
                        });
                        let versions: Vec<SharedString> = p.versions.into_iter().map(Into::into).collect();
                        a.set_project_versions(ModelRc::new(VecModel::from(versions)));
                        a.set_project_open(true);
                    });
                }
                Err(e) => set_status(&weak, format!("Не удалось открыть проект: {e}")),
            }
        });
    });
    let weak = app.as_weak();
    app.on_open_project_site(move |id| {
        if let Err(e) = engine_bridge::open_url(&format!("https://modrinth.com/project/{id}")) {
            weak.unwrap().set_status(e.into());
        }
    });

    // ponytail: memory is one global value for now; per-build memory needs a field in the profile
    app.on_set_ram(|mb| settings::set("ram_mb", serde_json::Value::String(mb.to_string())));

    let weak = app.as_weak();
    rt.spawn(async move {
        let names = engine_bridge::found_launchers().await;
        let _ = weak.upgrade_in_event_loop(move |a| {
            let items: Vec<SharedString> = names.into_iter().map(Into::into).collect();
            a.set_found_launchers(ModelRc::new(VecModel::from(items)));
        });
    });

    let (weak, h, rt2) = (app.as_weak(), handle.clone(), rt.clone());
    app.on_install_pack(move |id| {
        let a = weak.unwrap();
        if a.get_pack_busy() {
            return;
        }
        a.set_pack_busy(true);
        let (weak, h, id) = (weak.clone(), h.clone(), id.to_string());
        set_status(&weak, "Скачиваю и ставлю сборку…".into());
        rt2.spawn(async move {
            let result = engine_bridge::install_pack(h, &id).await;
            let _ = weak.upgrade_in_event_loop(move |a| {
                a.set_pack_busy(false);
                match result {
                    Ok(name) => {
                        load_builds(&a);
                        a.set_pack_open(false);
                        a.set_status(format!("Установлена сборка {name}").into());
                    }
                    Err(e) => a.set_status(format!("Не удалось поставить сборку: {e}").into()),
                }
            });
        });
    });

    // Pack page: text first, then the cover and screenshots as they download.
    let (weak, rt2) = (app.as_weak(), rt.clone());
    app.on_open_pack_page(move |id| {
        let a = weak.unwrap();
        a.set_pack_cover(slint::Image::default());
        a.set_pack_shots(ModelRc::new(VecModel::from(Vec::<slint::Image>::new())));
        let (weak, id) = (weak.clone(), id.to_string());
        rt2.spawn(async move {
            let page = match engine_bridge::pack_page(&id).await {
                Ok(p) => p,
                Err(e) => return set_status(&weak, format!("Не удалось открыть сборку: {e}")),
            };
            let (cover_url, shot_urls) = (page.cover.clone(), page.shots.clone());
            let _ = weak.upgrade_in_event_loop(move |a| {
                let cats: Vec<SharedString> = page.categories.into_iter().map(Into::into).collect();
                a.set_pack_info(ProjectInfo {
                    id: page.id.into(),
                    title: page.title.into(),
                    author: page.author.into(),
                    description: page.description.into(),
                    downloads: page.downloads.into(),
                    categories: ModelRc::new(VecModel::from(cats)),
                    icon_url: "".into(),
                });
            });
            let cover = match cover_url {
                Some(u) => engine_bridge::fetch_image(&u, 640).await,
                None => None,
            };
            let shots = futures_util::future::join_all(shot_urls.iter().map(|u| engine_bridge::fetch_image(u, 480))).await;
            let _ = weak.upgrade_in_event_loop(move |a| {
                if let Some(c) = cover {
                    a.set_pack_cover(image_of(c));
                }
                let imgs: Vec<slint::Image> = shots.into_iter().flatten().map(image_of).collect();
                a.set_pack_shots(ModelRc::new(VecModel::from(imgs)));
            });
        });
    });

    let weak = app.as_weak();
    app.on_set_setting(move |key, on| {
        settings::set(&key, serde_json::Value::Bool(on));
        let _ = weak.upgrade_in_event_loop(|a| a.set_status("Сохранено".into()));
    });

    let weak = app.as_weak();
    app.on_set_text_setting(move |key, value| {
        settings::set(&key, serde_json::Value::String(value.trim().to_string()));
        let _ = weak.upgrade_in_event_loop(|a| a.set_status("Сохранено".into()));
    });

    let weak = app.as_weak();
    let weak2 = app.as_weak();
    app.on_save_api_key(move |key| {
        let msg = match engine_bridge::save_api_key(&key) {
            Ok(()) => {
                let _ = weak2.upgrade_in_event_loop(|a| a.set_ai_key_set(engine_bridge::has_api_key()));
                "Ключ сохранён".to_string()
            }
            Err(e) => format!("Не удалось сохранить ключ: {e}"),
        };
        set_status(&weak, msg);
    });

    // AI chat: the history is kept as OpenAI messages; the window shows only user and final assistant texts.
    let history: Arc<Mutex<Vec<serde_json::Value>>> = Arc::new(Mutex::new(vec![]));
    let (weak, h, rt2) = (app.as_weak(), handle.clone(), rt.clone());
    app.on_ai_send(move |text| {
        let text = text.to_string();
        if text.trim().is_empty() {
            return;
        }
        let a = weak.unwrap();
        if !a.get_ai_busy().is_empty() {
            return;
        }
        history.lock().unwrap().push(serde_json::json!({"role": "user", "content": text}));
        push_chat(&a, "user", &text);
        a.set_ai_busy("Думаю…".into());
        let (weak, h, history) = (weak.clone(), h.clone(), history.clone());
        rt2.spawn(async move {
            let snapshot = history.lock().unwrap().clone();
            let w = weak.clone();
            let result = ai::turn(&h, &snapshot, move |label| {
                let label = label.to_string();
                let _ = w.upgrade_in_event_loop(move |a| a.set_ai_busy(label.into()));
            })
            .await;
            let reply = match result {
                Ok(new) => {
                    let text = new.last().and_then(|m| m["content"].as_str()).unwrap_or("").to_string();
                    history.lock().unwrap().extend(new);
                    text
                }
                Err(e) => format!("Ошибка: {e}"),
            };
            let _ = weak.upgrade_in_event_loop(move |a| {
                push_chat(&a, "assistant", &reply);
                a.set_ai_busy("".into());
            });
        });
    });

    // the catalog opens with the popular mods for the first build instead of the mock rows
    app.invoke_search_mods("".into());

    app.run()
}

fn push_chat(app: &App, role: &str, text: &str) {
    let mut msgs: Vec<ChatMsg> = app.get_ai_messages().iter().collect();
    msgs.push(ChatMsg { role: role.into(), text: text.into() });
    app.set_ai_messages(ModelRc::new(VecModel::from(msgs)));
}
