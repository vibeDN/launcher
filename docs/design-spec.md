# Дизайн-спецификация Millida Launcher (MD3) для Slint

Источник значений: `src/styles/md3.css` (роли и формы) и `src/styles/02-kit.css`
(размеры кнопок, поля, плитки). Код Slint здесь не пишется, это спецификация.
Статус: веб-редизайн на паузе, фундамент переезжает на Slint (нативный UI).

## 1. Палитра ролей MD3

Палитра генерируется matugen (эталон: `/home/chatgpt/.claude/skills/md3/SKILL.md`), не подбирается руками.
Seed: акцент лаунчера `#5EC64D`, схема tonal-spot. Генерация: `native-proto/tools/gen_theme.py`,
результат: `native-proto/ui/theme.slint`.

| Роль | тёмная | светлая |
|---|---|---|
| primary | `#a5d396` | `#406836` |
| on-primary | `#11380b` | `#ffffff` |
| primary-container | `#285020` | `#c0efb0` |
| on-primary-container | `#c0efb0` | `#002200` |
| secondary-container | `#3c4b37` | `#d7e8cd` |
| on-secondary-container | `#d7e8cd` | `#121f0e` |
| surface | `#11140f` | `#f8fbf1` |
| surface-container-lowest | `#0b0f0a` | `#ffffff` |
| surface-container-low | `#191d17` | `#f2f5eb` |
| surface-container | `#1d211b` | `#ecefe5` |
| surface-container-high | `#272b25` | `#e6e9e0` |
| surface-container-highest | `#32362f` | `#e1e4da` |
| on-surface | `#e1e4da` | `#191d17` |
| on-surface-variant | `#c3c8bc` | `#43483f` |
| outline | `#8d9387` | `#73796e` |
| outline-variant | `#43483f` | `#c3c8bc` |
| error | `#ffb4ab` | `#ba1a1a` |
| error-container | `#93000a` | `#ffdad6` |

Полный набор 50 ролей и светлая схема — в `matugen color hex '#5EC64D' -j hex --dry-run`.

## 2. Шкала форм

По эталону MD3 (раздел 3 скилла). Промежуточных значений вроде 24 нет.

| Токен | px | Где |
|---|---|---|
| xs | 4 | поля ввода, меню, снэкбар |
| sm | 8 | чипы |
| md | 12 | карточки |
| lg | 16 | большой CTA (Play), плитки, постер |
| lg-inc | 20 | |
| xl | 28 | диалоги, нижние листы |
| xl-inc | 32 | |
| xxl | 48 | |
| full | 999 | обычные кнопки (пилюля), переключатели, поиск |

Правило: обычные кнопки — пилюля высотой 40. Большой CTA (Play) — прямоугольник
высотой 56 с формой lg (16): это CTA-правило эталона, а не «огромная пилюля»,
которую пользователь забраковал.

## 3. Типографика

Шрифт: Google Sans Flex (OFL, переменный: оси wght, wdth, opsz, ROND, slnt).
Решение пользователя: весь интерфейс на нём, включая заголовки; Geist и Unbounded
убраны из прототипа. Файл: `native-proto/fonts/GoogleSansFlex.ttf`, лицензия
`native-proto/fonts/OFL-GoogleSansFlex.txt`. Для CJK/Indic/Arabic — системный
шрифт по языку (`--m-font-script`), в Slint нужен явный список fallback.

Размеры, которые реально используются (по частоте в `02-kit.css`):

| Роль | Размер | Вес |
|---|---|---|
| подпись, метка (caption) | 11–11.5 px | 600 |
| мелкий текст, вторичный | 12–12.5 px | 500 |
| основной текст, поля | 13–13.5 px | 500 |
| кнопка md | 14 px | 600 |
| кнопка lg | 15 px | 600 |
| заголовок блока | 14–15 px | 700 |
| заголовок экрана | 18–22 px | 700 (Google Sans Flex) |
| Play, крупная надпись | 24–28 px | 800 (Google Sans Flex) |

Межстрочный интервал: 1.3 для текста, 1.0 для одиночных строк кнопок.

## 4. Отступы и размеры

- Высоты кнопок: sm 36, md 44, lg 52 (шаг 4 px, по `02-kit.css`).
- Высота поля: 44 px, внутренний отступ по горизонтали 16 px.
- Боковой отступ экрана: 16 px (как в веб-версии).
- Внутренний отступ карточки: 14–16 px.
- Зазор между элементами в ряду: 8 px; между блоками: 12–16 px.
- Минимальная зона касания/клика: 36 px.

## 5. State layers

Слой текущего цвета содержимого поверх элемента, без новых цветов.

| Состояние | Прозрачность слоя |
|---|---|
| hover | 8% |
| focus (клавиатура) | 10% |
| press | 10% |
| drag | 16% |

Для нативного виджета: прямоугольник с цветом on-элемента и opacity, переход 120 мс.

## 6. Elevation через тонировку

Высота передаётся тоном поверхности (см. раздел 1), а не тенью.
Тени — только как запасной вариант для плавающих элементов (диалог, тост):

- elev-1: `0 1px 2px rgba(0,0,0,.30), 0 1px 3px 1px rgba(0,0,0,.15)`
- elev-3: `0 4px 8px 3px rgba(0,0,0,.15), 0 1px 3px rgba(0,0,0,.30)`

На светлой теме тени слабее (см. `md3.css`).

## 7. Компоненты

- **Кнопка** — высота 36/44/52, радиус lg (16) или md (12) для малых. Варианты:
  primary (фон primary, текст on-primary), secondary (surface-container-high,
  текст on-surface), ghost (без фона, текст on-surface-variant), danger
  (фон error-container, текст on-error-container). State layer обязателен.
- **Поле ввода** — высота 44, радиус md (12), фон surface-container-lowest,
  фокус: обводка 2 px primary внутрь. Подпись сверху, 13 px, вес 600.
- **Карточка** — радиус lg (16), фон surface-container, внутренний отступ 14–16,
  elev-1 или только тонировка. Обводка outline-variant 60%.
- **Диалог** — радиус xl (24), фон surface-container-highest, подложка scrim.
  Заголовок 18 px, кнопки внизу справа, по одной primary.
- **Навигация** — боковая панель или нижняя полоса: активный пункт в
  primary-container с текстом on-primary-container, неактивный — on-surface-variant.
- **Чип** — полная пилюля (full), высота 32, фон secondary-container, текст on-secondary-container.
- **Переключатель** — пилюля (full), дорожка primary при включении, ползунок on-primary.
- **Плитка** (главный экран) — радиус lg (16), рамка и пластина в одном семействе
  форм, подпись снизу в затемнённой полосе, текст on-surface на тонированной поверхности.
- **Тост** — inverse-surface, радиус md (12), текст inverse-on-surface.

## 8. Как это ложится на Slint

Источники: [Widget Styles](https://docs.slint.dev/latest/docs/slint/reference/std-widgets/style/),
[Palette (std-widgets)](https://docs.slint.dev/latest/docs/slint/reference/std-widgets/globals/palette/).

- **Стиль.** Slint знает стили `material`, `material-light`, `material-dark`.
  Выбор — через переменную окружения `SLINT_STYLE` при сборке или через
  параметр CMake. Без выбора по умолчанию `native`, который зависит от платформы.
  Для MD3 берём `material`, а для тёмной темы по умолчанию — `material-dark`.
- **Палитра.** Глобал `Palette` из `std-widgets.slint` отдаёт цвета выбранного
  стиля (background, foreground, alternate-background, border, color-scheme).
  Наши роли MD3 не совпадают с этим набором, поэтому свои цвета лучше держать в
  отдельном глобале `Theme` (см. ниже), а `Palette` использовать только для
  стандартных виджетов.
- **Свой глобал темы.** `export global Theme { out property <color> primary: #9AD883; ... }`
  и `out property <length> shape-lg: 16px;`. Глобал доступен из любого
  компонента, поэтому одна точка правды как `md3.css`. Переключение светлой
  темы: два набора значений и свойство `dark: bool` в глобале, которое
  выбирает набор через условие на каждом цвете.
- **Свои компоненты.** Кнопка, поле, карточка, диалог, плитка — `component`
  поверх `Rectangle` и `TouchArea`, с использованием `Theme`. State layer —
  отдельный `Rectangle` с `opacity`, который меняется по `has-hover` и `pressed`.
  Стандартные виджеты (`Button`, `LineEdit`, `Switch`) используем там, где
  нужна только функциональность, а внешний вид — `Theme` через стиль.
- **Шрифты (подтверждено).** Документация Slint принимает `.ttf`, `.ttc`, `.otf`
  через `import "./fonts/X.ttf";` в `.slint`-файле. WOFF2 не принимается, поэтому
  шрифт конвертирован из WOFF2 в TTF. Имя семейства берётся из файла: в прототипе
  `default-font-family: "Google Sans Flex";` работает. Проверено на прототипе
  `native-proto`: заголовки, текст и поле ввода рисуются этим шрифтом.

## 9. Открытые вопросы

1. Светлая тема: тонировать контейнеры как в тёмной или оставить статику.
2. Шрифты: решено, см. раздел 8 (Google Sans Flex, импорт TTF подтверждён).
3. Иконки интерфейса: по решению пользователя, Material Symbols/outline в конце.
4. Сцена лобби и контент Minecraft остаются как есть (контент, не UI-хром).
