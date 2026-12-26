# Нативный клиент (Slint + Rust)

Лаунчер без веб-движка: окно рисует Slint, игру, моды, аккаунты и скины ведёт тот же движок, что и в версии на Tauri
(`src-tauri/src/engine`). Телеметрии нет.

## Запуск

```
cargo run --release          # или: cargo build --release && ./target/release/millida-native
```

Данные (сборки, скины, профили, секреты) общие с Tauri-версией: `~/.local/share/net.millida.launcher`.
Настройки клиента: `native-settings.json` в той же папке. Ключ ИИ лежит в зашифрованном хранилище лаунчера.

## Как устроено

- `ui/**.slint`: интерфейс (Material 3), контракт данных и колбэков в `CONTRACT.md`.
- `src/main.rs`: связывает колбэки окна с движком. `src/engine_bridge.rs`: вызовы движка (сборки, запуск, каталог Modrinth, серверы,
  скины, аккаунты, импорт, настройки). `src/ai.rs`: чат с нейросетью и инструменты. `src/theme.rs`: палитра MD3 из любого цвета.
- Движку нужен `AppHandle` Tauri для событий прогресса, поэтому в отдельном потоке работает приложение Tauri без окон
  (`engine_bridge::start`). Окна рисует только Slint.
- Тема: `tools/gen_theme.py` генерирует `ui/theme.slint` и `src/theme_apply.rs` из `matugen`. Не править руками.

## Нейросеть

Любой OpenAI-совместимый адрес и модель: по умолчанию `https://vibecode.moe/v1`, `gpt-6-luna`. Ключ вводится в Настройках.
Модель вызывает инструменты: `list_builds`, `list_versions`, `search_mods`, `create_build`, `install`.

## Проверки

```
cargo test                                   # быстрые
cargo test -- --ignored --nocapture          # живые: сеть, скачивание игры, запуск Minecraft на 20 секунд
AI_KEY_FILE=/путь/к/файлу cargo test ai_turn_uses_tools -- --ignored --nocapture   # живой чат (кладёт ключ в хранилище)
```

## Ограничения

- Открытие папок и ссылок через `xdg-open`: только Linux.
- Режим темы «системная» сейчас тёмная.
- Экраны, которым нужен аккаунт Millida (друзья, магазин, рубины, PLUS, хостинг, чат, PvP), на моковых данных.

## Структура репозитория

- Корень: нативный клиент (`Cargo.toml`, `src/`, `ui/`, `assets/`, `fonts/`, `tools/`).
- `src-tauri/`: движок (сборки, запуск, моды, аккаунты, скины) и прежняя оболочка Tauri. Клиент подключает его как зависимость.
- `legacy/web/`: прежний React-интерфейс (нужен только прежнему приложению на Tauri: `bun --cwd legacy/web run dev`).
- `docs/`: спецификация дизайна и скрипт переезда `migrate_to_root.sh` (откат: `migrate_undo.sh`).
