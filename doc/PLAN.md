# Audify — план реализации

Источник требований: `tz.txt`.
Стек: **Tauri 2 + Rust + Axum + SQLite (sqlx) + Leptos (CSR) + Tailwind CSS 4**.
Дизайн-референс: `~/workspace/dev-tools` (палитра, семантические Tailwind-токены, светлая/тёмная тема, скруглённые карточки и pill-кнопки); исходная Svelte-версия — `~/workspace/dev_tools_svelte`.
Сборочный пайплайн: **cargo-leptos**, без Trunk. Структура workspace и настройка CSR повторяют `~/workspace/dev-tools`.

---

## 1. Решения и допущения

| Вопрос | Решение |
|---|---|
| Роль Axum | Локальный HTTP-сервер внутри процесса Tauri: REST API + раздача `site/` (wasm/CSS/ассеты) + SPA-shell + стриминг аудио с поддержкой `Range`. |
| Фронтенд | Leptos 0.8 с фичей `csr`; `app` — библиотека компонентов, `frontend` — wasm-крейт с `mount_to_body`. Сборка через cargo-leptos в `site/pkg` (`audify.js`, `audify.wasm`, `audify.css`). |
| Как открывается окно | В dev — `cargo leptos watch` поднимает тот же Axum-сервер на `127.0.0.1:3000`, Tauri открывает его как `devUrl`; в prod — Tauri запускает Axum и открывает `http://127.0.0.1:<port>/`. |
| Порт | Dev: `site-addr = 127.0.0.1:3000`, `reload-port = 3001`. Prod: фиксированный `38471` (или следующий свободный), окно получает фактический адрес. |
| Dev-сервер | Это не отдельный mock: `bin-package = "server"` запускает реальный Axum с API, БД и статикой, поэтому прокси не нужен. |
| Индексная страница | `server` рендерит Leptos-shell (`AutoReload` + `HydrationScripts`) и кэширует HTML в памяти; готового `index.html` в репозитории нет. |
| Tailwind | Tailwind 4 через cargo-leptos (`LEPTOS_TAILWIND_VERSION`), входной файл `style/tailwind.css`, токены объявлены в `@theme inline`. Node/npm для сборки не обязательны. |
| БД | SQLite в `app_data_dir/library.db`, режим WAL, миграции sqlx. |
| Медиатека | Копирование файлов в `app_data_dir/media/...`, обложки в `app_data_dir/covers/...`. |
| Метаданные | `lofty` (теги, длительность, встроенные обложки). Онлайн-обогащение — опционально, через AcoustID + Cover Art Archive. |
| Плейлисты | В ТЗ есть только страница плейлиста. Для MVP добавляем минимальный CRUD: создание, редактирование, добавление/удаление треков. |
| Жанр/описание артиста | Жанр выводится из тегов треков/альбомов; описание хранится в БД (онлайн-биография — опционально, фаза 7). |
| Поиск | По названию трека, артисту, альбому, плейлисту. SQLite FTS5 + debounce 250 мс. |
| Стриминг | `<audio>` + `GET /api/media/tracks/:id`, ответ `206 Partial Content`. |

---

## 2. Архитектура

```
┌──────────────────────────── Tauri (Rust) ────────────────────────────┐
│                                                                       │
│  ┌──────────────────┐      HTTP 127.0.0.1:<port>   ┌───────────────┐  │
│  │  Axum server     │◄────────────────────────────►│  WebView       │  │
│  │  /api/*          │                              │  Leptos CSR    │  │
│  │  /media/*        │                              │  Tailwind      │  │
│  │  / (SPA assets)  │                              └───────────────┘  │
│  └───────┬──────────┘                                                │
│          │                                                            │
│  ┌───────▼──────────┐   ┌────────────────┐   ┌────────────────────┐  │
│  │ model            │   │ importer       │   │ tauri-plugin-dialog│  │
│  │ repo / models    │   │ walkdir+lofty  │   │ выбор папки        │  │
│  └───────┬──────────┘   └───────┬────────┘   └────────────────────┘  │
│          │                      │                                     │
│  ┌───────▼──────────────────────▼──────────────────────────────────┐  │
│  │ SQLite (WAL) + файловая медиатека + кэш обложек                 │  │
│  └──────────────────────────────────────────────────────────────────┘  │
└───────────────────────────────────────────────────────────────────────┘
```

Почему так:
- ТЗ требует одновременно Rust/Axum и Leptos — локальный HTTP-слой даёт чистый контракт, удобное тестирование и нативный стриминг файлов.
- `tauri-plugin-dialog` вызывается из фронтенда только для выбора папки; всё остальное — через API.
- Медиатека и БД живут вне фронтенда, поэтому переустановка UI не ломает данные.
- Биндинг только на loopback + проверка `Origin`/`Host`, чтобы порт не был доступен из сети.
- cargo-leptos сам собирает wasm + JS-glue + Tailwind CSS, запускает dev-watch и hot-reload; отдельный Trunk не нужен.

Crate-структура повторяет `dev-tools` (`bin-package` — сервер, `lib-package` — wasm-фронтенд):

```
audiofy/
├── Cargo.toml                    # workspace + [workspace.metadata.leptos]
├── justfile                      # dev/build-рецепты, LEPTOS_TAILWIND_VERSION
├── rustfmt.toml
├── PLAN.md
├── tz.txt
├── style/tailwind.css            # Tailwind 4: палитра, @theme inline, base-стили
├── public/                       # favicon, manifest, прочие статические ассеты
├── site/                         # генерируется cargo-leptos, в git не попадает
│   └── pkg/                      # audify.js, audify_bg.wasm, audify.css
├── app/                          # Leptos-компоненты, страницы, состояние
│   ├── Cargo.toml                # default = ["csr"]
│   └── src/
│       ├── lib.rs
│       ├── app.rs
│       ├── api/{client.rs,models.rs}
│       ├── state/{player.rs,library.rs,import.rs,toast.rs}
│       ├── components/{layout,player,cards,table,ui}
│       └── pages/{home.rs,artist.rs,album.rs,playlist.rs}
├── frontend/                     # crate-type = ["cdylib", "rlib"]
│   ├── Cargo.toml
│   └── src/lib.rs                # #[wasm_bindgen] hydrate() -> mount_to_body(App)
├── model/                        # доменные модели, sqlx-репозитории, конфиг
├── server/                       # Axum: API, стриминг, статика, Leptos-shell
│   └── src/{main.rs,lib.rs,server_starter.rs,app_router/,common/}
├── src-tauri/                    # Tauri builder, запуск сервера, окно
│   ├── Cargo.toml
│   ├── tauri.conf.json
│   ├── capabilities/
│   └── src/{main.rs,lib.rs}
└── migrations/                   # sqlx migrations, встроенные через include/embed
```

Ключевой блок `Cargo.toml` (аналог `dev-tools`):

```toml
[workspace]
resolver = "2"
members = ["app", "frontend", "model", "server", "src-tauri"]

[workspace.metadata.leptos]
output-name = "audify"
bin-package = "server"
lib-package = "frontend"
site-root = "site"
assets-dir = "public"
site-pkg-dir = "pkg"
tailwind-input-file = "style/tailwind.css"
site-addr = "127.0.0.1:3000"
reload-port = 3001
browserquery = "defaults"
lib-features = []
lib-default-features = false
lib-profile-release = "wasm-release"
```

Связи фич:
- `app`: `default = ["csr"]`, `csr = ["leptos/csr"]`; никакой SSR-логики внутри компонентов.
- `frontend`: `default-features = false`, зависит от `app` с фичей `csr` и от `leptos` с фичей `csr`; экспортирует `hydrate()` (имя ожидает cargo-leptos), который очищает `body` и вызывает `mount_to_body(App)`.
- `server`: зависит от `leptos` с фичей `ssr` только для генерации shell и `HydrationScripts`; SQLite/API живут здесь и в `model`.
- `src-tauri`: в dev не стартует второй сервер, а открывает `devUrl`; в prod вызывает `server::start_axum_server(...)` и затем `WebviewWindowBuilder` с `WebviewUrl::External`.

`tauri.conf.json` (ключевые поля):
```json
{
  "build": {
    "beforeDevCommand": "cargo leptos watch",
    "beforeBuildCommand": "cargo leptos build --frontend-only --release",
    "devUrl": "http://localhost:3000"
  },
  "bundle": {
    "resources": ["../site/"]
  }
}
```
Prod-сервер получает `resource_dir/_up_/site` как `LEPTOS_SITE_ROOT`; отсутствующий `index.html` не проблема — его генерирует `index_handler`. Каталог данных в dev задаётся `AUDIFY_DATA_DIR`, в prod — `app.path().app_data_dir()`.

---

## 3. Модель данных (SQLite)

Миграции: `migrations/0001_init.sql`, далее по одной на изменение.

```
artists
  id INTEGER PK, name TEXT NOT NULL UNIQUE COLLATE NOCASE,
  genre TEXT, bio TEXT, image_path TEXT, created_at TEXT

albums
  id INTEGER PK, artist_id INTEGER NOT NULL REFERENCES artists(id) ON DELETE CASCADE,
  title TEXT NOT NULL, year INTEGER, genre TEXT, cover_path TEXT,
  created_at TEXT, UNIQUE(artist_id, title)

tracks
  id INTEGER PK,
  album_id INTEGER REFERENCES albums(id) ON DELETE SET NULL,
  artist_id INTEGER NOT NULL REFERENCES artists(id) ON DELETE CASCADE,
  title TEXT NOT NULL, track_no INTEGER, disc_no INTEGER,
  duration_ms INTEGER NOT NULL, path TEXT NOT NULL UNIQUE,
  file_hash TEXT NOT NULL UNIQUE, size_bytes INTEGER, codec TEXT,
  bitrate INTEGER, sample_rate INTEGER, channels INTEGER,
  play_count INTEGER NOT NULL DEFAULT 0, last_played_at TEXT,
  added_at TEXT NOT NULL

playlists
  id INTEGER PK, title TEXT NOT NULL, genre TEXT, description TEXT,
  cover_path TEXT, created_at TEXT, updated_at TEXT

playlist_tracks
  playlist_id INTEGER NOT NULL REFERENCES playlists(id) ON DELETE CASCADE,
  track_id INTEGER NOT NULL REFERENCES tracks(id) ON DELETE CASCADE,
  position INTEGER NOT NULL, PRIMARY KEY(playlist_id, track_id)

play_history
  id INTEGER PK, track_id INTEGER NOT NULL REFERENCES tracks(id) ON DELETE CASCADE,
  played_at TEXT NOT NULL

import_jobs
  id INTEGER PK, source_path TEXT, status TEXT,      -- queued|running|done|failed|cancelled
  total INTEGER, processed INTEGER, imported INTEGER, skipped INTEGER, failed INTEGER,
  current_file TEXT, error TEXT, started_at TEXT, finished_at TEXT

settings
  key TEXT PRIMARY KEY, value TEXT NOT NULL

tracks_fts (VIRTUAL TABLE, fts5)
  title, artist, album, content='', tokenize='unicode61 remove_diacritics 2'
```

Индексы: `tracks(artist_id)`, `tracks(album_id)`, `tracks(last_played_at)`, `albums(artist_id)`,
`play_history(track_id, played_at)`, `playlist_tracks(track_id)`.

Правила:
- `file_hash` — BLAKE3 файла; дубликаты при импорте пропускаются (`skipped`).
- Повторный импорт идемпотентен: upsert артиста/альбома, `INSERT ... ON CONFLICT(path) DO NOTHING`.
- FTS-таблица наполняется триггерами `AFTER INSERT/UPDATE/DELETE` на `tracks` с денормализованными именами.
- «Недавние» на главной: `play_history` (последние прослушанные) + новые треки за 30 дней, `DISTINCT track_id`, лимит 20.
- Настройки плеера (громкость, shuffle, repeat, позиция панели) — `settings` с префиксом `player.`.

---

## 4. HTTP API (Axum)

Формат ошибок: `application/problem+json` (`status`, `code`, `message`).
Все ответы — JSON, кроме стриминга и статики.

| Метод | Путь | Назначение |
|---|---|---|
| GET | `/api/health` | Проверка живости |
| GET | `/api/search?q=&limit=20` | Группированный поиск: tracks/artists/albums/playlists |
| GET | `/api/recent?limit=20` | Недавние треки для главной |
| GET | `/api/tracks?limit=&offset=` | Список треков (для отладки/плейлистов) |
| GET | `/api/tracks/:id` | Трек |
| GET | `/api/artists` | Артисты |
| GET | `/api/artists/:id` | Артист + альбомы + агрегаты |
| GET | `/api/albums/:id` | Альбом + треки |
| GET | `/api/playlists` | Плейлисты |
| GET | `/api/playlists/:id` | Плейлист + треки по `position` |
| POST | `/api/playlists` | Создать плейлист |
| PATCH | `/api/playlists/:id` | Изменить название/жанр/описание |
| DELETE | `/api/playlists/:id` | Удалить |
| POST | `/api/playlists/:id/tracks` | Добавить `track_id` |
| DELETE | `/api/playlists/:id/tracks/:trackId` | Удалить трек |
| POST | `/api/playlists/:id/reorder` | Перестановка (массив id) |
| POST | `/api/import` `{path}` | Запустить импорт, вернуть `job_id` |
| GET | `/api/imports/:id` | Статус импорта |
| POST | `/api/imports/:id/cancel` | Отмена |
| GET | `/api/events` | SSE: прогресс импорта |
| POST | `/api/tracks/:id/played` | Инкремент истории |
| GET | `/api/media/tracks/:id` | Аудио, `Range`, `Accept-Ranges`, `Cache-Control` |
| GET | `/api/media/covers/:kind/:id` | Обложка (`artist|album|playlist`), 404 → фронт показывает плейсхолдер |
| GET/PUT | `/api/settings` | Чтение/запись настроек UI |

Стриминг:
- Открывать файл по `track.path`, отдавать `206` с `Content-Range` для диапазонов; `416` при неверном диапазоне.
- `Content-Type` по расширению (`audio/mpeg`, `audio/flac`, `audio/ogg`, `audio/wav`, `audio/mp4`).
- Проверять, что путь лежит внутри media root (защита от path traversal).

Безопасность:
- Слушать `127.0.0.1`, порт из ОС.
- Проверять `Host` и `Origin` (разрешён только адрес приложения).
- Лимит тела запроса 1 МБ, таймауты башни.

---

## 5. Импорт и метаданные

Поток:

1. Кнопка «Импорт треков» → `open({directory:true})` из `@tauri-apps/plugin-dialog`.
2. `POST /api/import {path}` → запись в `import_jobs`, spawn tokio-задачи, ответ `202 {job_id}`.
3. Сканирование `walkdir`: расширения `mp3, flac, ogg, opus, wav, m4a, aac, wma`; пропуск скрытых и служебных файлов.
4. На каждый файл:
   - BLAKE3-хеш + проверка на дубликат;
   - `lofty`: title/artist/album/albumartist/genre/year/track/disc/duration/codec/bitrate;
   - fallback-имена: `title` = имя файла, `artist` = «Неизвестный артист», `album` = «Синглы»;
   - sanitize пути, копирование в `media/<artist>/<album>/<NN> - <title>.<ext>`;
   - извлечение встроенной обложки в `covers/albums/<hash>.<ext>`;
   - транзакция: upsert artist → album → insert track → FTS;
   - обновление счётчиков job (`processed/imported/skipped/failed`) + SSE-событие.
5. Завершение: `done` или `failed` с текстом ошибки; частичный успех остаётся в библиотеке.
6. Ошибка одного файла не останавливает импорт (пишется в `failed`, лог `tracing::warn`).

Онлайн-обогащение (опционально, отдельный шаг после офлайн-импорта):
- Настройка «Искать обложки в интернете» (по умолчанию выключена).
- AcoustID: определение трека по аудиоотпечатку, затем Cover Art Archive
  (`/release-group/{mbid}/front-500` по release-group MBID из AcoustID).
- Кэш отрицательных результатов, лимит 1 req/s, `User-Agent: Audify/0.1 (local)`.
- Ошибки сети игнорируются, импорт не блокируется.
- Точка расширения — trait `MetadataEnricher`, чтобы позже добавить Last.fm/Spotify с ключами.

Обложки-плейсхолдеры: SVG с инициалами и градиентом на основе хеша имени (генерируется на фронтенде, без запроса).

---

## 6. Дизайн-система

Берём палитру и визуальный язык `dev-tools` (Tailwind 4). В компонентах используются семантические утилиты (`bg-app`, `bg-surface`, `text-ink`, `border-line`, `bg-primary`, `shadow-panel`), а не прямые цвета:

```css
/* style/tailwind.css */
@import "tailwindcss";
@custom-variant dark (&:where(.dark, .dark *));

:root { /* светлые значения из таблицы ниже */ }
html.dark, html[data-theme="dark"] { /* тёмные значения */ }
html[data-style="neutral"] { /* нейтральный стиль, светлая тема */ }
html.dark[data-style="neutral"] { /* нейтральный стиль, тёмная тема */ }

@theme inline {
  --font-sans: "Segoe UI", system-ui, -apple-system, BlinkMacSystemFont, sans-serif;
  --color-app: var(--app-bg);
  --color-surface: var(--panel-bg);
  --color-surface-alt: var(--panel-bg-alt);
  --color-ink: var(--text);
  --color-ink-muted: var(--text-muted);
  --color-line: var(--border);
  --color-primary: var(--accent);
  --color-primary-hover: var(--accent-hover);
  --color-nav: var(--nav-bg);
  --color-nav-active: var(--nav-active-bg);
  --shadow-panel: var(--shadow);
}
```

Токены:

| Токен | Light | Dark |
|---|---|---|
| `--app-bg` | `#f5f5f5` | `#181818` |
| `--panel-bg` | `#ffffff` | `#1e1e1e` |
| `--panel-bg-alt` | `#f3f4f6` | `#242424` |
| `--text` | `#111827` | `#e5e5e5` |
| `--text-muted` | `#4b5563` | `#9ca3af` |
| `--border` | `#d1d5db` | `#333333` |
| `--nav-bg` | `#d97706` | `#e09f1f` |
| `--nav-active-bg` | `#1f2937` | `#0f0f0f` |
| `--accent` | `#d97706` | `#e5a00d` |
| `--accent-hover` | `#b45309` | `#ffb71b` |
| `--danger` | `#dc2626` | `#f87171` |
| `--shadow` | `0 18px 40px -24px rgba(17,24,39,.35)` | `0 24px 60px -30px rgba(0,0,0,.85)` |

Правила:
- Шрифт `Segoe UI, system-ui, sans-serif`, базовый размер 15px.
- Тёмная/светлая тема через класс `dark` на `<html>`, тема в `localStorage` + настройка в БД.
- Стиль интерфейса — атрибут `data-style` на `<html>` (`standard` — янтарная палитра, `neutral` — приглушённый синий); хранится в `localStorage` (`audify.style`), переключается в настройках и применяется скриптом до первой отрисовки. Нейтральный стиль переопределяет акцентные токены (`--nav-*`, `--accent*`, `--focus*`) и тинты поверхностей (`--panel-bg-alt*`, `--border-soft`, `--row-hover-bg`) поверх обеих тем.
- Шапка приложения — янтарная (`--nav-bg`), высота 68px; внутри поиск и кнопка импорта.
- Карточки: `--panel-bg`, радиус 12–16px, тонкая рамка, hover-подъём и тень.
- Play-кнопка: круг, `--accent`, поверх обложки по центру, появляется на hover/фокусе с затемняющим scrim.
- Таблицы треков: sticky-заголовок, hover-строка, активный трек — янтарный акцент слева.
- Кнопки-переключатели (shuffle/repeat) — круглые, активное состояние заливка `--accent` + иконка контрастного цвета.
- Анимация появления панели плеера — `fade-in` 180 мс (как в референсе).
- Скроллбары, `::selection`, `button:disabled` — перенести из `style/tailwind.css` референса.
- Tailwind собирается cargo-leptos; конфиг `tailwind.config.js` не нужен, все токены и `@theme` живут в `style/tailwind.css`.
- Тема применяется до первой отрисовки маленьким inline-скриптом в Leptos-shell (как `THEME_SCRIPT` в `dev-tools`), чтобы не было вспышки светлой темы.

---

## 7. UI: страницы и компоненты

### Общий layout
- `AppShell`: сайдбар не нужен; верхняя янтарная шапка + контентная область со скроллом.
- Шапка: логотип/название «Audify», строка поиска (по центру/слева), справа кнопка «Импорт треков», переключатель темы.
- `PlayerPanel` рендерится поверх всех страниц (fixed).
- `ToastHost` — уведомления (импорт завершён, ошибки API).
- `ImportProgress` — компактная карточка/тост с прогрессом и отменой.

### Главная (`/`)
- Поиск: debounce 250 мс, выпадающие группы «Треки / Артисты / Альбомы / Плейлисты»; Enter — переход к первому результату.
- «Недавние треки»: сетка карточек (адаптив 2–6 колонок).
  - Обложка (или плейсхолдер), поверх — Play.
  - Название трека, ниже ссылка на артиста (ведёт на страницу артиста).
- Клик Play → запуск очереди из недавних, показ панели плеера.
- Пустое состояние: иллюстрация + кнопка «Импортировать музыку».

### Страница плейлиста (`/playlists/:id`)
- Надпись «Плейлист», заголовок, жанр, описание с «Развернуть» при > 3 строк, справа обложка.
- Строка действий: Play и переключатель случайного воспроизведения с автозапуском.
- Таблица: `#`, обложка + название (Play поверх), альбом, длительность.
- Меню действий: переименовать/изменить описание, удалить плейлист, убрать трек, изменить порядок (drag-n-drop — после MVP).
- Play на строке — играть с этой позиции в контексте плейлиста.

### Страница артиста (`/artists/:id`)
- Надпись «Артист», имя, жанр, описание с «Развернуть», справа фото.
- Play + shuffle-переключатель с автозапуском; очередь — все треки артиста.
- Сетка альбомов: обложка (Play поверх), название, год. Клик вне Play → `/albums/:id`.

### Страница альбома (`/albums/:id`)
- Хлебные крошки/строка: имя артиста, надпись «Альбом», год.
- Заголовок, жанр, справа обложка.
- Play + shuffle с автозапуском; таблица треков (`#`, обложка + название, альбом, длительность), Play поверх обложки и на строке.

### Компоненты
```
components/layout: AppShell, Header, SearchBar, ThemeToggle
components/ui:     Button, IconButton, Icon (inline SVG), Card, Cover, DescriptionClamp,
                   Modal, Toast, EmptyState, Spinner, Toggle
components/cards:  TrackCard, AlbumCard, PlayButtonOverlay
components/table:  TrackTable, TrackRow, DurationCell
components/player: PlayerPanel, PlayerControls, VolumeSlider, RepeatButton, ShuffleButton,
                   NowPlaying, ProgressBar
```

---

## 8. Плеер

Состояние (`state/player.rs`, Leptos signals):
```
queue: Vec<Track>
original_queue: Vec<Track>      // для выключения shuffle
current_index: usize
is_playing: bool
volume: f32 (0..1)
shuffle: bool
repeat: Off | All | One
position_ms: u64
panel_position: (i32, i32)
panel_visible: bool
```

Поведение:
- `play_context(tracks, start_index, autoplay)` — устанавливает очередь и запускает.
- Один экземпляр `HtmlAudioElement`, создаётся лениво; `src = /api/media/tracks/{id}`.
- `ended`: `Repeat::One` → перезапуск; иначе следующий трек; в конце очереди `Repeat::All` → с начала, `Off` → стоп.
- Shuffle: перемешивание Фишера–Йетса с сохранением текущего трека первым; повторное нажатие возвращает исходный порядок.
- Prev: при `position > 3s` — в начало трека, иначе предыдущий по очереди.
- Volume slider 0–100, mute по клику на иконку.
- При старте трека — `POST /api/tracks/:id/played` (не чаще одного раза на трек).
- Панель:
  - строка 1: обложка, название + артист, prev, play/pause, next;
  - строка 2: громкость, shuffle, repeat;
  - drag за свободную область (pointer events + `setPointerCapture`), ограничение в границах окна, позиция сохраняется с debounce 300 мс;
  - кнопка сворачивания/закрытия (дополнительно к ТЗ);
  - прогресс-бар трека (дополнительно, полезно и не противоречит ТЗ).
- Клавиши: `Space` play/pause (когда фокус не в input), `←/→` ±5 c.
- Смена страницы не прерывает воспроизведение (плеер живёт в корне приложения).

---

## 9. Этапы работ

### Фаза 0. Каркас проекта (0.5–1 день)
- [ ] Workspace `Cargo.toml`, crates `app`/`frontend`/`model`/`server`/`src-tauri`, блок `[workspace.metadata.leptos]`.
- [ ] `cargo-leptos` + `wasm32-unknown-unknown`; проверить `cargo leptos watch` с фичей `csr` у `app`.
- [ ] `frontend/src/lib.rs` с `#[wasm_bindgen] hydrate()` и `mount_to_body(App)`; `app` без SSR-зависимостей.
- [ ] `style/tailwind.css` (Tailwind 4, `@import "tailwindcss"`, `@theme inline`, палитра из референса), `public/`.
- [ ] `tauri init` (Tauri 2), `tauri-plugin-dialog`, capabilities только для dialog.
- [ ] `tauri.conf.json`: `beforeDevCommand = cargo leptos watch`, `devUrl = http://localhost:3000`, `beforeBuildCommand = cargo leptos build --frontend-only --release`, `resources = ["../site/"]`, окно 1280×800, min 1024×700.
- [ ] `server`: router-заглушка, `index_handler` с Leptos-shell (`AutoReload` + `HydrationScripts`), `ServeDir` для `site/pkg`; проверка в браузере и в Tauri.
- [ ] `justfile`: `watch`, `tauri-dev`, `build`, `github-release`; `LEPTOS_TAILWIND_VERSION` в env.
- [ ] CI-скрипты: `cargo fmt`, `cargo clippy -D warnings`, `cargo test`, `cargo leptos build --release`.

### Фаза 1. Ядро и БД (1–1.5 дня)
- [ ] Модели `Artist`, `Album`, `Track`, `Playlist`, `ImportJob`, `Settings`.
- [ ] Пул sqlx, миграции, WAL, `foreign_keys=ON`, `busy_timeout`.
- [ ] Репозитории: library, playlists, history, settings, import jobs.
- [ ] FTS5 + триггеры, запрос поиска с ранжированием.
- [ ] Ошибки `thiserror`, маппинг в HTTP.
- [ ] Unit-тесты репозиториев на in-memory/temp SQLite.

### Фаза 2. Импорт (1.5–2 дня)
- [ ] `walkdir` + фильтр расширений + прогресс.
- [ ] BLAKE3-дедупликация.
- [ ] `lofty`: теги, длительность, обложки; fallback-имена.
- [ ] Копирование в медиатеку, sanitize, коллизии имён.
- [ ] Транзакции upsert, счётчики job, SSE-события.
- [ ] Отмена импорта (флаг + проверка между файлами).
- [ ] Тесты на фикстурах (сгенерированные WAV + теги).
- [ ] Onлайн-обогащение обложек (опционально, можно вынести в фазу 7).

### Фаза 3. Axum API и стриминг (1 день)
- [ ] Роутер, DTO, валидация, problem+json.
- [ ] `Range`-стриминг, MIME, кэш-заголовки, защита путей.
- [ ] Статика SPA: `ServeDir` для `/pkg/*`, favicon и прочих ассетов из `site/`; остальные GET-пути отдают сгенерированный Leptos-shell (без файла `index.html`).
- [ ] SSE `/api/events`.
- [ ] Интеграционные тесты через `tower::ServiceExt::oneshot`.

### Фаза 4. Layout, тема, главная (1.5–2 дня)
- [ ] `AppShell`, шапка, поиск, кнопка импорта, тосты.
- [ ] API-клиент (`gloo-net`/`reqwest-wasm`), типы, обработка ошибок.
- [ ] Главная: недавние, карточки, Play, ссылки на артиста.
- [ ] Диалог выбора папки + прогресс импорта.
- [ ] Адаптив и пустые состояния.

### Фаза 5. Страницы артиста, альбома, плейлиста (2 дня)
- [ ] Общие `DescriptionClamp`, `TrackTable`, `Cover`, `AlbumCard`.
- [ ] Артист: данные, описание, Play/shuffle, сетка альбомов.
- [ ] Альбом: шапка, Play/shuffle, таблица.
- [ ] Плейлист: шапка, Play/shuffle, таблица, CRUD-меню.
- [ ] Навигация Leptos Router, 404, сохранение скролла.

### Фаза 6. Плеер (2 дня)
- [ ] Store и аудио-элемент, очередь, repeat/shuffle, next/prev.
- [ ] Панель: вёрстка по ТЗ, drag, сохранение позиции.
- [ ] Volume, прогресс, клавиши, отметка прослушивания.
- [ ] Синхронизация активного трека в таблицах/карточках.
- [ ] Тесты логики очереди (чистые функции).

### Фаза 7. Полировка и поставка (1.5–2 дня)
- [ ] Онлайн-обложки (Cover Art Archive) + настройка.
- [ ] Редактирование описаний артиста/плейлиста.
- [ ] Обработка удалённых файлов (трек недоступен → пометка в UI).
- [ ] Логи в файл, обработка паник, graceful shutdown Axum.
- [ ] Пакетирование Tauri (Windows/Linux), иконки, подпись.
- [ ] Ручной e2e-чеклист по всем разделам ТЗ.

Итого: ~11–13 рабочих дней для одного разработчика.

---

## 10. Тестирование

| Уровень | Что проверяем |
|---|---|
| Unit (model) | sanitize путей, парсинг тегов, дедупликация, FTS-запрос |
| Unit (app) | очередь/shuffle/repeat, форматирование длительности, clamp описания |
| Integration (server) | CRUD плейлистов, поиск, импорт на temp-БД, `Range` (200/206/416), 404 |
| Frontend | чистые функции плеера, форматирование длительности, clamp описания |
| E2E (ручной) | импорт папки → появление треков → play → навигация артист/альбом/плейлист → перезапуск приложения (позиция панели и громкость сохранены) |
| Нагрузка | импорт 5 000 файлов: UI не блокируется, прогресс обновляется, память стабильна |

Критерии приёмки по ТЗ:
- [ ] Поиск на главной находит трек по названию/артисту/альбому.
- [ ] Импорт открывает системный выбор папки, копирует аудио, создаёт записи, извлекает обложки.
- [ ] Главная показывает недавние карточки; Play запускает трек и показывает панель; ссылка открывает артиста.
- [ ] Панель в правом нижнем углу поверх контента, перетаскивается, позиция сохраняется.
- [ ] В панели есть иконка, название/артист, prev/play/next, громкость, shuffle, repeat.
- [ ] Страницы артиста/альбома/плейлиста соответствуют блокам 42–93 ТЗ, включая «Развернуть», Play/shuffle с автозапуском и таблицы.
- [ ] Клик по альбому вне Play открывает страницу альбома; Play запускает альбом.
- [ ] Светлая/тёмная тема и стилистика соответствуют референсу.

---

## 11. Риски и меры

| Риск | Мера |
|---|---|
| Кодеки WebView (FLAC/WMA) различаются по ОС | Проверить на Windows/Linux/macOS; для неподдерживаемых — понятная ошибка и опция транскодинга в фазу 7 |
| Огромные библиотеки и долгий импорт | Потоковая обработка, батчи по 50 треков, индексы, SSE-прогресс, отмена |
| Дубликаты и кривые теги | BLAKE3, fallback-имена, отчёт `skipped/failed`, ручное редактирование позже |
| Онлайн-API лимиты/недоступность | Опциональность, кэш, rate limit, таймауты, импорт не зависит от сети |
| Безопасность локального порта | loopback, проверка Host/Origin, ограничение размера тела, path traversal guard |
| Потеря файлов медиатеки | Не удалять исходники, хранить `path`, помечать отсутствующие треки, не падать при 404 |
| Расхождение Leptos/Tauri версий | Зафиксировать версии в lock-файлах, CI собирает оба профиля |
| Требование «плейлист» без UI создания | Минимальный CRUD в MVP, drag-n-drop позже |

---

## 12. Команды разработки

```bash
# однократная подготовка инструментов
rustup target add wasm32-unknown-unknown
cargo install cargo-leptos --locked
export LEPTOS_TAILWIND_VERSION=v4.3.3   # или через justfile

# web-режим: cargo-leptos собирает wasm/CSS и запускает Axum на 127.0.0.1:3000
cargo leptos watch

# desktop-режим: beforeDevCommand сам запускает cargo leptos watch
cargo tauri dev

# desktop-релиз: beforeBuildCommand собирает site/, затем Tauri пакует приложение
cargo tauri build

# альтернатива для web/серверного запуска без Tauri
cargo leptos build --release

# проверки
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo leptos build --frontend-only --release
```

Trunk, `index.html`, `Trunk.toml`, `tailwind.config.js`, Vite и npm-сборка в проекте не используются. Node остаётся опциональным (IDE/линтеры), Tailwind CLI ставится cargo-leptos.
