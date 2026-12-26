# Контракт прототипа клиент ↔ Rust-движок

Прототип на Slint. Движка пока нет: все данные в `ui/app.slint` моковые, колбэки ничего не делают.
Rust-движок подключается к свойствам и колбэкам ниже. Имена по смыслу, в kebab-case (в Rust — snake_case).

## Структура

- `ui/theme.slint` — генерируется `tools/gen_theme.py` из matugen. Не править руками.
- `ui/models.slint` — структуры данных: `NavItem`, `BuildItem`, `ModItem`, `FriendItem`, `SettingItem`.
- `ui/components/` — `button`, `card`, `text-field`, `chip`, `switch`, `dialog`, `nav-rail`, `list-item`, `tile`, `icon`.
- `ui/screens/` — `home`, `builds`, `catalog`, `settings`, `stub` (Серверы и Скины пока заглушки).
- `ui/app.slint` — окно, навигация, переходы (300 мс, emphasized-decelerate), мок-данные.

## Свойства (App, входящие/исходящие)

| Свойство | Тип | Смысл |
|---|---|---|
| `section` | int, in-out | текущий раздел: 0 главная, 1 сборки, 2 каталог, 3 серверы, 4 скины, 5 настройки |
| `builds` | [BuildItem], in-out | список сборок |
| `mods` | [ModItem], in-out | результаты каталога |
| `friends` | [FriendItem], in-out | друзья онлайн |
| `settings` | [SettingItem], in-out | переключатели настроек (`key`, `on`) |
| `status` | string, in-out | строка статуса для отладки |

## Колбэки (App)

| Колбэк | Аргументы | Когда |
|---|---|---|
| `launch` | `build: string` (имя сборки) | «Играть» на главной и в списке сборок |
| `create-build` | `name: string, version: string, loader: string` | «Создать» в диалоге, loader: Fabric / Forge / NeoForge / Vanilla |
| `install-mod` | `id: string` | «Установить» в каталоге |
| `search-mods` | `query: string` | ввод в поиск каталога |
| `set-filter` | `filter: string` | выбор чипа-фильтра каталога |
| `set-setting` | `key: string, on: bool` | переключатель в настройках (`auto-update`, `news`, `tray`, `fast-download`) |
| `set-theme-mode` | `mode: string` | `light` / `dark` / `system` |
| `set-seed` | `hex: string` | акцентный цвет без `#`, например `5EC64D`; движок пересчитывает matugen |
| `save-api-key` | `key: string` | кнопка «Сохранить» у ключа ИИ |
| `open-section` | `name: string` | плитки главной: `store`, `skins`, `servers` |

## Что останется на движке

- Загрузка данных в `builds`, `mods`, `friends`, `settings`.
- Реакция на колбэки и обновление моделей.
- Тема: `set-theme-mode` переключает `Theme.dark`. Режим `system` пока тёмный (системной схемы в прототипе нет).
- Seed: пересчёт палитры через matugen; в прототипе палитра статична (сгенерирована от `#5EC64D`).

## Служебное

- `PROTO_SECTION=1..5` — открыть раздел сразу (для снимков; в движке убрать).
- Иконки: `fonts/MaterialSymbolsRounded.ttf` (Apache-2.0, лицензия рядом). Глифы — `\u{XXXX}` из `fonts/MaterialSymbolsRounded.codepoints`.
- Шрифт: `fonts/GoogleSansFlex.ttf` (OFL, лицензия `fonts/OFL-GoogleSansFlex.txt`).
- Диалог «Новая сборка» открывается кнопкой «Создать сборку» (свойство `dialog-open` в `BuildsScreen`).
- Серверы и Скины — заглушки (`screens/stub.slint`), данных и колбэков пока нет.

## Перенос оригинала (с этапа «порт из src/»)

Главная (`ui/screens/home.slint`) повторяет секции `src/screens/PlayHub.tsx` в том же порядке:
«Мои сборки» (или полка версий), поиск с «Собрать с ИИ», «Сборки» (ForYou), «Режимы», «Играть вдвоём», «Серверы» со ссылкой «Все серверы».

| Секция | Свойство в App | Колбэк App | Команда движка (`src/ipc/commands.ts`) |
|---|---|---|---|
| Мои сборки | `builds` | `launch(name)` | `launch_profile` (`profile`, `nick`, `ramMb`, `auth`) |
| Мои сборки | `builds` | `open-build(name)` | страница сборки (в движке через `list_profiles`) |
| Поиск | — | `search(query)` | каталог модпаков (`open-section` «modpack» + запрос) |
| Собрать с ИИ | — | `open-ai-build()` | чат ИИ (AiChat) |
| Сборки | `packs` | `open-pack(id)` | страница пака (каталог Millida) |
| Режимы | `modes` | `launch-mode(id)` | запуск режима (`launch_profile` с режимом) |
| Играть вдвоём | — | `open-section("together")` | раздел «С другом» |
| Серверы | `servers` | `launch-server(address)` | запуск сервера (`launch_profile` с адресом) |
| Все серверы | — | `open-section("servers")` | экран серверов |

Пока данные секций «Сборки», «Режимы» и «Серверы» моковые (`app.slint`). Подключить: `packs` и `modes` — из каталога Millida, `servers` — из ленты серверов.
Не перенесено: `HubTop` (герой), `ForYou` (полный набор полок и эксклюзивы), `PlayTogether` (карточки «С другом»), `HubFind` (подсказки и «Найти» по каталогу), `MyBuildCard` (наведение: «Играть» и «Изменить»), PvP, хостинг, OneBlock/Anarchy баннеры.

### Расхождения главной с оригиналом (`PlayHub.tsx`), этап адаптивной сетки
- Нет герой-блока `HubTop` и его анимированного фона.
- Полки «Сборки» (`ForYou`) без вложенных полок, эксклюзивов, OneBlock и Anarchy баннеров.
- «Мои сборки» без наведения (кнопки «Играть» и «Изменить» на карточке), без «Ещё N».
- «Играть вдвоём» — заглушка-карточка, без `PlayTogether` и хост-плитки.
- Поиск без подсказок `HubFind`.
- Серверы — простые карточки без `ServerTile` (пинг, режим, онлайн).
- Обложки — нейтральные подложки с иконкой по типу (сборка, режим, сервер); реальные обложки позже.
- Сетка адаптивная: колонки = floor((ширина окна − 48) / 276), карточки растягиваются.
- Сравнение снимков с живым оригиналом не сделано: окно `millida-launcher` не на экране.

## Сборки (`ui/screens/builds.slint`, по `src/screens/Builds.tsx`)

| Элемент | Колбэк / свойство | Команда движка |
|---|---|---|
| Карточка сборки, «Играть» | `launch(name)` | `launch_profile` (`profile`, `nick`, `ramMb`, `auth`) |
| «Новая сборка», диалог | `create-build(name, version, loader)` | `create_profile` (`name`, `version`, `fabric`, `loader`, `loaderVersion`, `icon`) |
| «Обновить моды (N)» | `update-all-mods()`, `updates-count` | `check_updates` (`profile`, `kind`) + обновление |
| «Импорт» | `open-import()` | `import_pack_file` / `import_instance` |
| «Готовые сборки» (пустое состояние) | `open-mods()` | переход в каталог |
| «Наиграно», «Играть» у последнего сервера | `total-playtime`, `sessions`, `last-server`, `quick-join(address)` | `get_play_stats`; запуск сервера через `launch_profile` |
| Группы сборок | не перенесено | `get_profile_groups` |

Свойства `total-playtime`, `sessions`, `last-server`, `updates-count` — моковые значения по умолчанию; движок задаёт их из `get_play_stats` и `check_updates`.
Не перенесено: группы, иконки «Раздать» (`icon-nudge`), страница сборки `InstancePage` (отдельный этап), NewBuild.tsx (пока старый диалог).

## Новая сборка (`ui/modals/new-build.slint`, по `src/modals/NewBuild.tsx`)

| Элемент | Колбэк / свойство | Команда движка |
|---|---|---|
| Имя | `name` (пусто → «Новая сборка») | — |
| Загрузчик (6 чипов) | `loader-index`, `blocks[i]` (причина блокировки) | — |
| Версия Minecraft (чипы, первые 24) | `versions`, `version` | `list_versions_typed` (release) |
| Версия загрузчика | `loader-version` (пусто — рекомендуемая) | `create_profile.loaderVersion` |
| Буст FPS | `fps` (только fabric, forge, neoforge, quilt) | — (флаг в `create_profile`) |
| «Создать» | `create-profile(name, version, loader, loader-version, fps)` | `create_profile(name, version, fabric, loader, loaderVersion, icon)` |
| «Собрать с Милли» | `ai-build()` | открыть чат ИИ с пресетом |
| «Отмена», закрытие | `cancel()` | — |

Список версий в прототипе — моковый по умолчанию (`versions` в `builds.slint`). Поиск версий (`Найти`) и «Изменить иконку» пока не перенесены. Vanilla не даёт подтверждения «Всё равно Vanilla»: вместо этого текст под чипами перечисляет потери.
Мост: `create-profile` в `app.slint` пока вызывает `create-build(name, version, loader)`, то есть `loader-version` и `fps` движок ещё не получает.

## Каталог (`ui/screens/catalog.slint`, по `src/components/catalog/SiteCatalog.tsx`)

| Элемент | Колбэк / свойство | Источник / команда |
|---|---|---|
| Группы (Все, Сборки, Моды, Графика, Миры, Внешность) и вкладки | `group-index`, `tab-index`, `tabs` (из sections.ts) | `CATALOG_GROUPS` |
| Поиск «Найти» | `search(query)` | `cf_search`, поиск Modrinth/Millida |
| «Установить» у карточки | `install-mod(id)` | `install_content` / `install_mod` |
| «Подробнее» | `open-item(id)`, `close-item()`, `item-id/title/author` | страница элемента ItemPage |
| «Опубликовать» | `publish()` | ссылка millida.net/zagruzit |
| Оффлайн-заметка | `offline` | navigator.onLine |

Сетка: адаптивные колонки (`min-width` 240px), карточки растягиваются. Фильтры по версии и загрузчику, сортировка и страница элемента с описанием, версиями и зависимостями пока не перенесены (ItemPage, SiteFilters).

## Настройки (`ui/screens/settings.slint`, по `src/modals/Settings.tsx`)

Разделы: Вид, Звук, Игра, Клипы, Файлы, Аккаунт, Лаунчер (порядок из Settings.tsx). Поиск по настройкам — поле есть, фильтрации пока нет.

| Раздел | Строки | Колбэк |
|---|---|---|
| Вид | Язык интерфейса (кнопка «Сменить»), Оптимизация, Персонаж танцует, Живой фон, Переход между вкладками, Вид лаунчера, Тема, Цвет кнопок (seed) | `set-setting(key, on)`, `act(key)`, `set-theme-mode(mode)`, `set-seed(hex)` |
| Звук | Музыка сейчас, Музыка при запуске, Звуки Minecraft, Громкость звуков | `set-setting` |
| Игра | Карточки поверх окон, Напоминать о серии, Сколько висит карточка, Откуда брать скин, Мод Millida, Память (RAM), Лаунчер при запуске игры, Вернуть лаунчер после игры, Чат друзей поверх игры, Снапшоты | `set-setting`, `act` |
| Клипы | Клипы (открыть) | `act("clips")` |
| Файлы | Папка игры (открыть), Кэш (очистить), Java для всех сборок, Скачать Java | `set-setting`, `act("game-dir" | "cache" | "java-download")` |
| Аккаунт | Баланс, Кто может звать, Активность в Discord, Статистика использования | `set-setting` |
| Лаунчер | Новости Minecraft, Тестовые версии, Запускать вместе с системой, Крестик прячет в трей, Гайд, Версия | `set-setting`, `act("guide")` |

Значения (RAM, громкость, язык, баланс) — моковые, в движке их нужно подставить из настроек. Ключ ИИ-ассистента (`save-api-key`) и разделы «Аккаунт» со входом в Millida пока не перенесены.

## Серверы (`ui/screens/servers.slint`, по `src/screens/Servers.tsx`)

| Элемент | Колбэк / свойство | Команда / источник |
|---|---|---|
| Поиск | `search(query)` | список серверов (поиск по Millida rating) |
| Категория, Сортировка, Лицензия, Онлайн (чипы) | `filter-changed(name, value)` | фильтры `SERVER_TABS`, `SORTS`, `LICENSES`, `ONLINE_FILTERS` |
| Сбросить | `reset-filters()` | сброс фильтров |
| Присоединиться | `join-server(address)` | `quickJoin` (запуск игры на сервере) |
| Свой сервер | `add-server(name, address)` | `add_server` (`profile`, `name`, `ip`) |
| Повторить (ошибка загрузки) | `retry()`, свойство `loading-failed` | повторная загрузка |

Версия (фильтр `Версия`) и `ServerRow` с наведением не перенесены. Список серверов в прототипе моковый.

## Страница сборки: вкладки и настройки (`ui/screens/instance.slint`)

Открывается по `open-build(name)` (App.instance-name). Вкладки: Моды, Ресурспаки, Шейдеры, Миры, Скриншоты, Логи, Настройки. Удаление мода, ресурспака, шейдера, мира и сборки — с подтверждением в UI.

| Вкладка | Свойство App | Колбэк App | Команда движка |
|---|---|---|---|
| Моды | `instance-mods: [ModFileItem]` | `toggle-mod(build, name, on)`, `delete-mod(build, name)` | list_mods / toggle / delete |
| Ресурспаки | `instance-resourcepacks: [ContentFileItem]` | `toggle-content(build, "resourcepack", name, on)`, `delete-content(build, "resourcepack", name)` | list / toggle / delete |
| Шейдеры | `instance-shaders: [ContentFileItem]` | `toggle-content(build, "shader", name, on)`, `delete-content(build, "shader", name)` | то же |
| Миры | `instance-worlds: [WorldItem]` | `delete-world(build, folder)` | delete_world |
| Скриншоты | `instance-screenshots: [string]` | `open-folder(build, "screenshots")` | — |
| Логи | `instance-log: string` | `refresh-log(build)` | хвост лога |
| Настройки | `instance-java`, `instance-jvm-args` | `set-ram(МБ)`, `set-java(build, path)`, `set-jvm-args(build, args)` | set_profile_ram / set-java / set-jvm-args |
| Настройки | — | `rename-build(build, new_name)`, `duplicate-build(build)`, `delete-build(build)` | rename / duplicate / delete |

Папка: `open-folder(build, kind)`, kind: mods, resourcepacks, shaderpacks, saves, screenshots.
`instance-version`, `instance-loader`, `instance-mods` заполняет движок при `open-build`.

## Страница мода из каталога (`ui/modals/project.slint`)

Открывается по «Подробнее» в каталоге: `open-item(id)` → `project-open = true` и `open-project(id)`.

| Элемент | Свойство / колбэк |
|---|---|
| Данные проекта | `project-info: ProjectInfo { id, title, author, description, downloads, categories, icon-url }` |
| Список версий (ComboBox) | `project-versions: [string]` |
| «Установить» | `install-mod(id)` (версия в колбэк не передаётся, выбранная в списке — `version-index` в диалоге) |
| «На сайте» | `open-project-site(id)` |

Иконка проекта (`icon-url`) в диалоге пока не выводится.

## Главная (обновление)

Секции: «Мои сборки», поиск, «Сборки» (модпаки Modrinth, `open-pack(id)`, статус скачивания под полкой), «Серверы» (`servers`, клик = `join-server(address)`, полка скрыта без серверов). «Режимы» и «Играть вдвоём» убраны: им нет данных без аккаунта Millida.

## Millida-аккаунт: удалён

Раздел «Millida» (друзья, магазин, рубины, PLUS, хостинг, чат, PvP) и его моки убраны из навигации и из `app.slint`, файл `screens/millida.slint` удалён. В «Скинах» убран раздел «Магазин» (он открывался только при аккаунте Millida). Вход остаётся только через Лицензию и Офлайн (`account-kind` "microsoft" | "offline"). Карточка «Добавь аккаунт» на главной сохранена.

## Группы сборок и иконки (`ui/screens/builds.slint`, `ui/models.slint`)

Структура `BuildItem` не менялась (чтобы не ломать литералы в Rust). Группы передаются отдельно.

| Элемент | Свойство / колбэк | Источник |
|---|---|---|
| Группы | `build-groups: [BuildGroupItem { name, cards: [BuildCardItem] }]` | `get_profile_groups` |
| Карточка сборки в группе | `BuildCardItem { build: BuildItem, icon: int }` | `icon` 0..11 — индекс в `icon-glyphs` |
| Пустое имя группы | «Без группы» | — |
| Сворачивание | локально в UI, по клику на заголовок группы | — |
| Без групп | плоская сетка `builds` (иконка по умолчанию 0) | — |
| Набор иконок (12 Material Symbols) | `icon-glyphs` в BuildsScreen и InstanceScreen | — |
| Группа сборки (страница сборки) | `instance-group: string`, колбэк `set-build-group(build, group)` | `set_profile_group` |
| Иконка сборки (страница сборки) | `instance-icon: int`, колбэк `set-build-icon(build, icon)` | `set_profile_icon` |

Пока `build-groups` пустой, «Сборки» показывают плоскую сетку, как раньше.

## ИИ-игрок (`ui/screens/ai-player.slint`, пункт навигации «ИИ-игрок», раздел 7)

| Элемент | Свойство / колбэк |
|---|---|
| Список сборок для выбора | `builds-names: [string]` (движок заполняет по списку сборок) |
| Добавить ИИ-игрока | `add-ai-player(build)` |
| Переключатель «Агент включён» | `ai-player-on: bool`, `set-ai-player-on(on)` |
| Состояние | `ai-player-state: string` — "off" \| "installing" \| "running" \| "error" |
| Цели | `ai-player-goals: [string]`, `ai-player-goal(text)` (новая цель) |
| Журнал событий | `ai-player-log: [string]` |
| Белый список ников | `ai-whitelist: string` (через запятую), `set-ai-whitelist(text)` |

Состояние в экране показывается подписью под переключателем; при "error" подпись красная.

## Что сделано в последнем шаге (лимит сессии исчерпан)

- Заголовок окна «Millida Launcher» (без «(proto)»), иконка `ui/assets/icon.png` (из `src-tauri/icons/icon.png`), минимальный размер окна 800×560.
- Esc закрывает диалоги (`components/dialog.slint`): при открытии фокус переходит в область Esc.

Не сделано из списка пира: проверка светлой темы на всех экранах, проверка узкого окна (954 и 1912 при высоте ~600), полный Tab-обход и проверка фокуса по всем экранам, пустые и ошибочные состояния на каждом экране с данными движка.

## Пустые и ошибочные состояния, узкое окно, фокус

- Каталог: `catalog-error: string` (нет сети, сбой Modrinth) — карточка с текстом и кнопкой «Повторить» (`retry` → `search-mods` с последним запросом `catalog-query`). Пустой результат — «Ничего не найдено. Попробуйте другой запрос.»
- Серверы: без серверов — «Нет серверов в этой сборке», с ошибкой загрузки — `loading-failed` и «Повторить».
- Скины: без скинов — «Скинов пока нет», кнопка «Загрузить PNG» (`upload-skin`).
- Сборки: без сборок — «Создай первую сборку» (новая сборка, готовые сборки, импорт).
- Страница сборки: нет модов — «В сборке нет модов»; нет миров — «Миров пока нет»; логов нет — «Лог пуст».
- Чат ИИ: без ключа — подсказка и кнопка «Настройки» (переход в раздел настроек).
- Узкое окно: проверено 954×600 на главной, скинах, настройках. Исправлено: поле ссылки в скинах занимает всю ширину, рейка разделов прокручивается по высоте.
- Фокус: кнопка, чип, переключатель, плитка, пункт рейки, карточка игры — FocusScope с кольцом 3px primary и Enter/Space; Esc закрывает диалоги; текстовые поля — встроенный фокус TextInput.
- Не проверено: полный Tab-обход по всем экранам и светлая тема визуально (переключатель темы не кликается из инструментов).
