# Audify — автоопределение метаданных при импорте: план реализации

Источник задачи: при импорте треков определять метаданные, если их нет в файле.
Основа: существующий импорт в `model/src/importer`, `lofty` в `model/src/importer/tags.rs`,
фоновая очередь анализа в `model/src/analysis`, SQLite-схема в `migrations/`,
Axum API в `server/`, Leptos CSR в `app/`.

Документ описывает полный путь: обнаружение отсутствующих полей → аудиофингерпринт →
AcoustID → MusicBrainz → Cover Art Archive → слияние с существующими тегами →
запись тегов обратно в файл → API, UI, тесты и поставка.

Референсы:

- Chromaprint: <https://acoustid.org/chromaprint>
- Rust-порт Chromaprint: <https://crates.io/crates/rusty-chromaprint>
- AcoustID API: <https://acoustid.org/webservice>
- MusicBrainz API: <https://musicbrainz.org/doc/MusicBrainz_API>
- Cover Art Archive: <https://coverartarchive.org/>
- `lofty`: <https://docs.rs/lofty>

---

## 1. Цель, границы и ключевые решения

### 1.1. Цель

Для каждого импортированного трека, у которого не хватает или испорчены метаданные:

1. Вычислить звуковой отпечаток локально, без отправки аудио.
2. Найти запись в AcoustID по отпечатку и длительности.
3. Получить из MusicBrainz название, исполнителя, альбом, год, жанр, номер трека и диска.
4. При наличии — скачать обложку из Cover Art Archive.
5. Заполнить **только отсутствующие** поля, не затирая нормальные теги и ручные правки.
6. Обновить БД (artist/album/track/FTS), при необходимости перепривязать трек к найденному
   альбому и очистить временные заглушки «Неизвестный артист» / «Синглы».
7. Записать найденные теги обратно в копию файла в медиатеке.
8. Показать прогресс, ошибки и кандидатов на проверку в UI.

Всё выполняется в фоне: импорт не ждёт сеть, библиотека остаётся доступной,
незавершённая очередь переживает перезапуск приложения.

### 1.2. Границы MVP

Входит:

- определение отсутствующих полей на этапе импорта;
- фоновый `IdentificationManager` с очередью в SQLite;
- полное декодирование файла и Chromaprint-отпечаток;
- AcoustID lookup с API-ключом приложения;
- MusicBrainz lookup по `recording_mbid`, выбор релиза;
- скачивание обложки в `covers/albums/` через общий helper;
- слияние по правилу «заполняем только пустое»;
- запись тегов в медиафайл через `lofty`;
- ручная блокировка трека (`locked`) и применение кандидата из UI;
- статусы `pending/running/done/review/no_match/failed/skipped`;
- backfill для уже импортированной библиотеки;
- настройки, API, SSE-события, прогресс;
- тесты на фикстурах и mock-провайдере.

Не входит в MVP (отдельные фазы):

- распознавание по текстовому поиску без отпечатка (ручной поиск «артист + название»);
- загрузка отпечатков и метаданных обратно в AcoustID/MusicBrainz;
- Discogs, Spotify, Last.fm и другие провайдеры;
- автоматическое переименование/перемещение файлов;
- дедупликация одинаковых треков по отпечатку;
- определение обложки для артиста;
- редактирование текста песни, BPM и других полей, которых нет в MusicBrainz;
- ML-валидация соответствия найденной записи.

### 1.3. Принципиальные решения

| Вопрос | Решение |
|---|---|
| Когда определять | После импорта, в фоне; плюс backfill при старте и ручной запуск. |
| Что считать «нет метаданных» | Поля `None` в `AudioMeta` + известные заглушки (`Unknown Artist`, `Синглы`, имя файла вместо названия). |
| Чем считать отпечаток | `rusty-chromaprint` (чистый Rust), конфигурация TEST2 (default, совместима с `fpcalc`), 11025 Гц, моно. |
| Чем декодировать | `symphonia`, полное декодирование файла, а не 120-секундный фрагмент анализа. |
| Где искать | AcoustID → MusicBrainz → Cover Art Archive. |
| HTTP-клиент | `reqwest` с `rustls`, единый клиент для AcoustID/MusicBrainz/CAA. |
| Ключ AcoustID | Ключ приложения: build-time `AUDIFY_ACOUSTID_KEY` или runtime override в настройках. |
| Приватность | По умолчанию выключено; наружу уходит только отпечаток и длительность, не аудио и не имена файлов. |
| Перезапись тегов | Только пустые/заглушечные поля; нормальные теги и `locked` не трогаем. |
| Куда писать теги | В копию файла в медиатеке; исходная папка пользователя не изменяется. |
| `file_hash` | Остаётся хешем исходного файла на момент импорта, после записи тегов не пересчитывается. |
| Обложка | Скачивается только если у альбома/трека её ещё нет; кладётся в общий `covers/albums/`. |
| Очередь | Отдельная таблица `track_identification`, состояние переживает перезапуск. |
| Потоки | 1 воркер по умолчанию: узкое место — сеть и лимиты API, а не CPU. |
| Порог автоприменения | `0.85`; ниже `0.65` — `no_match`; между ними — `review` без изменения трека. |
| Откат | `locked=1` и повторный запуск; ручная правка метаданных всегда сильнее автоматики. |
| Версия алгоритма | `IDENTIFICATION_VERSION`; повышение переочередит незаблокированные треки. |

### 1.4. Пользовательский сценарий

```text
Импорт папки
  → трек без тегов: title = имя файла, artist = «Неизвестный артист», album = «Синглы»
  → в той же транзакции создаётся track_identification(missing_fields = [...], status = pending)
  → импорт завершён, UI показывает «Определяем метаданные: 0 из 120»
  → воркер декодирует трек, считает отпечаток
  → AcoustID находит запись, MusicBrainz отдаёт альбом/год/жанр/номер
  → при score ≥ 0.85 метаданные применяются автоматически
  → трек переезжает в настоящий альбом, заглушки удаляются
  → теги пишутся в файл, обложка появляется в библиотеке
  → SSE-событие обновляет прогресс и таблицу треков
```

---

## 2. Что уже есть и что переиспользуем

| Компонент | Файлы | Как используем |
|---|---|---|
| Импорт | `model/src/importer/mod.rs`, `scan.rs` | Добавляем `missing_fields` и постановку в очередь идентификации. |
| Чтение тегов | `model/src/importer/tags.rs` | Расширяем `AudioMeta` признаками отсутствия полей; пишем теги через `lofty`. |
| Обложки | `model/src/importer/covers.rs` | Выносим `store_cover_bytes()` и используем для CAA. |
| Анализ и очередь | `model/src/analysis/{manager,event_bus}.rs`, `model/src/repo/analysis.rs` | Повторяем архитектуру для `IdentificationManager` и SSE. |
| Декодирование | `model/src/analysis/decode.rs` | Переиспользуем логику symphonia/downmix/resample, но без skip/окна. |
| БД и миграции | `model/src/db.rs`, `migrations/` | Новые миграции `0007+`; WAL и `busy_timeout` уже настроены. |
| Репозитории | `model/src/repo/*` | Добавляем `identification.rs`; расширяем `library.rs`, `settings.rs`. |
| API | `server/src/app_router/api_router.rs` | Новые роуты, DTO, problem+json через `ApiError`. |
| SSE | `model/src/importer/event_bus.rs`, `model/src/analysis/event_bus.rs` | Третий именованный поток `metadata` в `/api/events`. |
| UI-настройки | `app/src/state.rs`, `app/src/api.rs` | Добавляем `MetadataStore` и сохранение настроек. |
| Таблица треков | `app/src/components/table.rs` | Бейдж/пункт меню для ручной проверки кандидата. |
| Тесты | `model/src/**/tests`, `server/src/**/tests` | Mock-провайдер вместо сети. |

---

## 3. Архитектура

```text
┌────────────────────────────── Tauri / Axum ───────────────────────────────┐
│                                                                           │
│  POST /api/import                                                         │
│        │                                                                  │
│        ▼                                                                  │
│  ImportManager ── upsert track + track_analysis + track_identification ──┐ │
│        │                        (одна транзакция)                        │ │
│        │ done/canceled → identification.kick()                           │ │
│        ▼                                                                 ▼ │
│  IdentificationManager (1 воркер, spawn_blocking для DSP) ◄── SQLite ─────┘ │
│        │                                                                   │
│        │ decode full → mono 11025 Hz → Chromaprint → base64               │
│        ▼                                                                   │
│  AcoustID lookup (fingerprint + duration)                                 │
│        │ recording_mbid + score                                           │
│        ▼                                                                   │
│  MusicBrainz recording/release lookup                                     │
│        │ title, artist, album, year, genre, track/disc, cover flag        │
│        ▼                                                                   │
│  Cover Art Archive (если обложки нет)                                     │
│        │                                                                   │
│        ▼                                                                   │
│  MergePolicy: только missing_fields, score ≥ auto_apply                   │
│        │                                                                   │
│        ├─ done   → DB transaction → lofty write-back → SSE                │
│        ├─ review → сохранить кандидата, ждать решения пользователя        │
│        ├─ no_match / skipped / failed                                     │
│        ▼                                                                   │
│  GET /api/metadata/status, /api/tracks/:id/identification                 │
└───────────────────────────────────────────────────────────────────────────┘
```

Почему так:

- импорт остаётся быстрым и работает без сети;
- декодирование и FFT не занимают tokio-воркеры (`spawn_blocking`);
- очередь в SQLite переживает закрытие приложения;
- отпечаток можно сохранить и повторно использовать без повторного декодирования;
- сетевые лимиты и ошибки не влияют на воспроизведение и анализ;
- `review` отделяет «уверенное совпадение» от «похоже, но пусть решит человек»;
- при отключённой настройке ничего не отправляется наружу, но очередь не теряется.

---

## 4. Модель данных

### 4.1. Миграция `0007_track_identification.sql`

```sql
-- Состояние и результат распознавания одного трека.
CREATE TABLE track_identification (
    track_id            INTEGER PRIMARY KEY REFERENCES tracks(id) ON DELETE CASCADE,
    status              TEXT NOT NULL DEFAULT 'pending'
                        CHECK (status IN (
                            'pending','running','done','review',
                            'no_match','failed','skipped'
                        )),
    version             INTEGER NOT NULL DEFAULT 0,
    attempts            INTEGER NOT NULL DEFAULT 0,
    next_attempt_at     TEXT,
    error               TEXT,
    locked              INTEGER NOT NULL DEFAULT 0,

    -- Какие поля были пустыми на момент постановки в очередь (JSON array).
    missing_fields      TEXT NOT NULL DEFAULT '[]',
    -- Что реально применили (JSON array), чтобы UI мог показать источник.
    applied_fields      TEXT NOT NULL DEFAULT '[]',

    -- Отпечаток храним, чтобы retry не декодировал файл заново и чтобы
    -- переиспользовать результат для того же трека в другом формате.
    fingerprint         TEXT,          -- base64 от FingerprintCompressor
    fingerprint_hash    TEXT,          -- BLAKE3 от сжатых байтов
    fingerprint_algo    INTEGER,
    duration_s          INTEGER,

    source              TEXT,          -- acoustid|musicbrainz|manual
    acoustid_id         TEXT,
    recording_mbid      TEXT,
    release_mbid        TEXT,
    release_group_mbid  TEXT,
    artist_mbid         TEXT,
    match_score         REAL,
    candidate           TEXT,          -- JSON MetadataCandidate для review

    tags_written_at     TEXT,
    tag_error           TEXT,

    identified_at       TEXT,
    applied_at          TEXT,
    created_at          TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    updated_at          TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);

CREATE INDEX idx_track_identification_queue
    ON track_identification (status, next_attempt_at, version);
CREATE INDEX idx_track_identification_fp
    ON track_identification (fingerprint_hash, duration_s);
CREATE INDEX idx_track_identification_review
    ON track_identification (status, match_score DESC);

-- Backfill: проверяем всю библиотеку. Воркер сам пересчитает missing_fields
-- по текущим данным и завершит трек без сети, если заполнять нечего.
INSERT INTO track_identification (track_id, status, version)
SELECT id, 'pending', 0 FROM tracks;
```

`status`:

| Статус | Значение |
|---|---|
| `pending` | Ждёт обработки. |
| `running` | Взят воркером; при старте сбрасывается в `pending`. |
| `done` | Кандидат найден и автоматически применён. |
| `review` | Кандидат найден, но score ниже порога автоприменения; трек не изменён. |
| `no_match` | AcoustID не нашёл совпадений или score ниже `review_score`. |
| `failed` | Исчерпаны попытки или ошибка, которую можно повторить. |
| `skipped` | Нет смысла повторять: кодек/файл не поддержан, функция выключена, полей не хватает только на ручную правку. |

`locked=1` — пользователь запретил автоматику для этого трека. Воркер такие строки
не берёт, backfill и смена `IDENTIFICATION_VERSION` их не сбрасывают.

### 4.2. Миграция `0008_identification_jobs.sql`

```sql
CREATE TABLE identification_jobs (
    id            INTEGER PRIMARY KEY AUTOINCREMENT,
    trigger       TEXT NOT NULL, -- import|backfill|manual|version
    status        TEXT NOT NULL DEFAULT 'queued',
    total         INTEGER NOT NULL DEFAULT 0,
    processed     INTEGER NOT NULL DEFAULT 0,
    identified    INTEGER NOT NULL DEFAULT 0,
    review        INTEGER NOT NULL DEFAULT 0,
    no_match      INTEGER NOT NULL DEFAULT 0,
    skipped       INTEGER NOT NULL DEFAULT 0,
    failed        INTEGER NOT NULL DEFAULT 0,
    current_track TEXT,
    error         TEXT,
    started_at    TEXT,
    finished_at   TEXT
);

CREATE INDEX idx_identification_jobs_status ON identification_jobs (status);
```

Одновременно активен один job, как у анализа. Новый триггер во время работы не
создаёт второй job, а добавляет треки в `pending` и обновляет `total`.

### 4.3. Миграция `0009_identification_cache.sql`

```sql
-- Кэш ответов провайдеров: одинаковый отпечаток в MP3/FLAC/M4A не должен
-- ходить в сеть повторно. Ключ — провайдер + хеш отпечатка + длительность.
CREATE TABLE metadata_cache (
    provider    TEXT NOT NULL,
    cache_key   TEXT NOT NULL,
    response    TEXT NOT NULL,
    fetched_at  TEXT NOT NULL,
    expires_at  TEXT,
    PRIMARY KEY (provider, cache_key)
);
```

TTL: AcoustID/MusicBrainz — 30 дней; отрицательные ответы — 7 дней.
Кэш можно очистить из настроек.

### 4.4. Миграция `0010_fts_track_identity.sql`

Существующий триггер `tracks_au` обновляет FTS только при изменении `title`.
При идентификации меняются `artist_id` и `album_id`, поэтому поиск останется
со старыми именем артиста и названием альбома. Исправляем:

```sql
DROP TRIGGER IF EXISTS tracks_au;

CREATE TRIGGER tracks_au
AFTER UPDATE OF title, artist_id, album_id ON tracks
BEGIN
    DELETE FROM tracks_fts WHERE rowid = old.id;
    INSERT INTO tracks_fts (rowid, title, artist, album)
    VALUES (
        new.id,
        new.title,
        (SELECT name FROM artists WHERE id = new.artist_id),
        (SELECT COALESCE(albums.title, '') FROM albums WHERE albums.id = new.album_id)
    );
END;
```

### 4.5. Состояние и переходы

```text
pending ──claim──► running ──score ≥ auto_apply────► done
                        ├──review_score ≤ score────► review
                        ├──score < review_score─────► no_match
                        ├──network/parse error──────► pending (retry)
                        └──attempts ≥ 3─────────────► failed

disabled / no key / unsupported codec ─────────────► skipped
manual apply из review ────────────────────────────► done
locked=1 ──────────────────────────────────────────► не берётся воркером
```

Повторные попытки: `attempts < 3`, задержки 1 минута → 10 минут → 1 час.
`no_match` автоматически не повторяется; только вручную с `retry_no_match=true`
или после смены версии алгоритма.

### 4.6. Версия алгоритма

`pub const IDENTIFICATION_VERSION: i64 = 1;` в `model/src/identification/mod.rs`.

При старте:

```sql
UPDATE track_identification
SET status = 'pending', attempts = 0, next_attempt_at = NULL
WHERE version < ? AND locked = 0
  AND status IN ('done','review','no_match','failed','skipped');

UPDATE track_identification
SET status = 'pending', attempts = 0, next_attempt_at = NULL
WHERE status = 'running';
```

Повышаем версию при изменении правил слияния, выбора релиза или порогов —
библиотека переобрабатывается фоново, без миграции схемы.

---

## 5. Обнаружение отсутствующих метаданных

### 5.1. Расширение `AudioMeta`

В `model/src/importer/tags.rs` добавляем вычисляемый набор отсутствующих полей
до подстановки fallback-имён:

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MissingField {
    Title,
    Artist,
    Album,
    Year,
    Genre,
    TrackNo,
    DiscNo,
    Cover,
}

impl AudioMeta {
    /// Поля, которых нет в файле или которые содержат известную заглушку.
    /// Вызывать до подстановки fallback-имён в импортёре.
    pub fn missing_fields(&self, file_stem: &str) -> Vec<MissingField> {
        let mut out = Vec::new();
        if self.title.as_deref().is_none_or(|v| is_placeholder_title(v, file_stem)) {
            out.push(MissingField::Title);
        }
        if self.artist.as_deref().is_none_or(is_placeholder_artist) {
            out.push(MissingField::Artist);
        }
        if self.album.as_deref().is_none_or(is_placeholder_album) {
            out.push(MissingField::Album);
        }
        if self.year.is_none() {
            out.push(MissingField::Year);
        }
        if self.genre.as_deref().is_none_or(|v| v.trim().is_empty()) {
            out.push(MissingField::Genre);
        }
        if self.track_no.is_none() {
            out.push(MissingField::TrackNo);
        }
        if self.disc_no.is_none() {
            out.push(MissingField::DiscNo);
        }
        if self.picture.is_none() {
            out.push(MissingField::Cover);
        }
        out
    }
}
```

Заглушки (без учёта регистра, после trim):

```text
artist: unknown, unknown artist, various, va, неизвестный артист, неизвестен
album:  unknown, unknown album, singles, синглы, без альбома
title:  unknown, untitled, без названия, track, audio track,
        «01», «track 01», имя файла без расширения
```

`cover` на уровне трека означает «нет встроенной обложки». При слиянии
дополнительно проверяем `albums.cover_path`: если альбом уже имеет обложку,
скачивание не нужно.

### 5.2. Изменения в импортёре

В `process_file` вычисляем missing до fallback:

```rust
let stem = source.file_stem().and_then(|s| s.to_str()).unwrap_or_default();
let missing = meta.missing_fields(stem);
```

В `upsert_track` в той же транзакции, где создаются `track_analysis`, добавляем:

```sql
INSERT INTO track_identification (track_id, status, version, missing_fields)
VALUES (?, 'pending', 0, ?)
```

`missing_fields` сериализуем через `serde_json::to_string`.

Если функция выключена в настройках, строку всё равно создаём: при включении
пользователь сможет запустить backfill без повторного импорта.

### 5.3. Backfill существующей библиотеки

Миграция `0007` создаёт `pending` для всех треков. Воркер при взятии трека
пересчитывает missing по текущим данным БД:

```rust
pub async fn missing_fields_for_track(pool: &DbPool, track_id: i64)
    -> Result<Vec<MissingField>, AppError>
```

Правила:

- `title` пустой или равен имени файла;
- артист — `Неизвестный артист` / `Unknown Artist`;
- альбом отсутствует или называется `Синглы` / `Unknown Album`;
- `albums.year IS NULL`, `artists.genre IS NULL` и `albums.genre IS NULL`;
- `albums.cover_path IS NULL`;
- `track_no`/`disc_no` равны `NULL`.

Если список пуст — `status='done'`, `applied_fields='[]'`, без сети.
Это делает backfill безопасным для библиотеки с нормальными тегами.

---

## 6. Аудиофингерпринт

### 6.1. Зависимости

В `[workspace.dependencies]`:

```toml
rusty-chromaprint = "0.3"
reqwest = { version = "0.12", default-features = false, features = [
  "json", "rustls-tls-native-roots", "gzip"
] }
base64 = "0.22"
```

В `model/Cargo.toml`:

```toml
rusty-chromaprint.workspace = true
reqwest.workspace = true
base64.workspace = true
```

`reqwest` с `rustls` выбран, чтобы не тянуть OpenSSL и не ломать сборку
Windows/Linux/macOS. Сетевые вызовы живут в Rust-процессе, поэтому CSP и
capabilities Tauri менять не нужно.

`acoustid` и `musicbrainz_rs` не берём в MVP: оба добавляют собственные
HTTP/rate-limit стеки, а `musicbrainz_rs` по умолчанию использует блокирующий
`ureq`. Единый `reqwest` + собственный лимитер проще тестировать и
контролировать. При желании провайдеры можно заменить, не меняя остальной код:
они спрятаны за trait.

### 6.2. Полное декодирование

`analysis::decode::decode_fragment` не подходит: он пропускает ~17.5% трека и
читает максимум 120 секунд. Для отпечатка нужен весь файл.

Добавляем в `model/src/identification/fingerprint.rs`:

```rust
pub struct PcmMono {
    /// i16 PCM, моно, 11025 Гц — формат Chromaprint.
    pub samples: Vec<i16>,
    pub duration_s: u32,
}

/// Полное декодирование файла для отпечатка.
/// Читает пакеты потоково, downmix → mono, resample → 11025 Гц, f32 → i16.
pub fn decode_for_fingerprint(path: &Path) -> Result<PcmMono, FingerprintError>;
```

Реализация повторяет `analysis/decode.rs`:

1. `symphonia::probe` по расширению, `Hint`.
2. Выбрать аудиодорожку.
3. Декодировать все пакеты, битые пакеты пропускать.
4. Interleaved f32 → downmix в моно.
5. Ресемплинг в 11025 Гц. Можно переиспользовать `rubato` и вынести
   `downmix`/`resample_mono` из `analysis::decode` в общий модуль
   `model/src/audio/pcm.rs`.
6. `f32` → `i16` с clamp `[-1.0, 1.0]` и округлением.
7. Длительность — фактическая длина PCM, а не тег: AcoustID принимает целые
   секунды и чувствителен к расхождению.

Почему 11025 Гц: это стандартная частота Chromaprint; отпечаток устойчив к
битрейту, кодеку и небольшим различиям громкости. Ресемплинг из 44.1/48 кГц
делается тем же `rubato`, что и в анализе.

Ограничения:

- максимум 30 минут на трек (защита от битых файлов с огромной длительностью);
- пустой/слишком короткий (< 5 секунд) PCM → `skipped('too_short')`;
- неподдержанный кодек → `skipped('codec')`;
- ошибка чтения/декодирования → `failed`, повтор по общей схеме.

### 6.3. Генерация отпечатка

```rust
use rusty_chromaprint::{Configuration, FingerprintCompressor, Fingerprinter};

pub struct Fingerprint {
    pub compressed: Vec<u8>,
    pub base64: String,
    pub hash: String,
    pub duration_s: u32,
    pub algo: u8,
}

pub fn fingerprint_pcm(pcm: &PcmMono) -> Result<Fingerprint, FingerprintError> {
    // preset_test2 — default-конфигурация Chromaprint, совместима с `fpcalc`.
    let config = Configuration::preset_test2();
    let mut printer = Fingerprinter::new(&config);
    printer.start(11_025, 1).map_err(FingerprintError::Reset)?;
    printer.consume(&pcm.samples);
    printer.finish();

    let compressor = FingerprintCompressor::from(&config);
    let compressed = compressor.compress(printer.fingerprint());
    let hash = blake3::hash(&compressed).to_hex().to_string();
    let base64 = base64::engine::general_purpose::STANDARD.encode(&compressed);

    Ok(Fingerprint {
        compressed,
        base64,
        hash,
        duration_s: pcm.duration_s,
        algo: config.id(),
    })
}
```

Проверка на тестовом примере: `Configuration::preset_test2()` +
`start(11025, 1)` + `consume(i16)` + `finish()` + `fingerprint()`.

### 6.4. Кэш и дедупликация

Перед декодированием:

1. Если в `track_identification` уже есть `fingerprint` — используем его.
2. Если `fingerprint_hash` встречается у другого трека, и он `done`/`review`
   с тем же `duration_s` — копируем кандидата без сети и без декодирования.
3. Иначе декодируем и считаем.

После генерации сохраняем `fingerprint`, `fingerprint_hash`, `duration_s`,
`fingerprint_algo` в той же строке. Это ускоряет retry и повторный импорт
того же трека в другом формате.

Отпечаток не является аудио, но всё равно считается чувствительным:
в логах храним только `fingerprint_hash`, не base64.

---

## 7. Провайдеры метаданных

### 7.1. Абстракция

```rust
pub struct LookupRequest {
    pub fingerprint_b64: String,
    pub duration_s: u32,
    pub missing: Vec<MissingField>,
    pub existing: ExistingTags,
}

pub struct LookupResult {
    pub candidate: MetadataCandidate,
    pub acoustid_id: Option<String>,
    pub score: f64,
    pub source: &'static str,
}

#[async_trait::async_trait]
pub trait MetadataProvider: Send + Sync {
    async fn lookup(&self, req: &LookupRequest) -> Result<Option<LookupResult>, ProviderError>;
}
```

Для тестов — `MockProvider`, который возвращает заранее заданного кандидата.
Сетевые тесты помечаем `#[ignore]` и запускаем вручную с ключом.

### 7.2. AcoustID

Запрос:

```text
POST https://api.acoustid.org/v2/lookup
Content-Type: application/x-www-form-urlencoded

client=<APP_KEY>
duration=245
fingerprint=<base64>
meta=recordings+releasegroups
```

`POST`, а не `GET`: base64-отпечаток длинный и не помещается в URL.

Ответ:

```json
{
  "status": "ok",
  "results": [
    {
      "id": "acoustid-uuid",
      "score": 0.98,
      "recordings": [
        {
          "id": "recording-mbid",
          "title": "Song",
          "artists": [{ "id": "artist-mbid", "name": "Artist" }],
          "releasegroups": [{ "id": "rg-mbid", "type": "Album", "title": "Album" }]
        }
      ]
    }
  ]
}
```

Правила:

- берём результат с максимальным `score`;
- `score < review_score (0.65)` → `no_match`;
- `score ≥ auto_apply_score (0.85)` → кандидат на автоприменение;
- между порогами → `review`;
- `status != "ok"` или пустой `results` → `no_match`;
- `401/403`/`invalid API key` → `failed` с понятной ошибкой в настройках,
  job останавливаем, чтобы не долбить API;
- `429` → ждём `Retry-After`, повторяем, не считаем попытку;
- `5xx`/таймаут → retry с backoff.

Лимит: не более 3 запросов/с, на практике 2.5 (400 мс между запросами).

### 7.3. MusicBrainz

По `recording_mbid`:

```text
GET https://musicbrainz.org/ws/2/recording/{mbid}
    ?inc=artist-credits+releases+release-groups+genres+tags
    &fmt=json
User-Agent: Audify/0.1.0 ( https://github.com/<owner>/audify )
```

Обязательно:

- осмысленный `User-Agent` с версией и контактом;
- не более 1 запроса/с;
- таймаут 15 секунд;
- не более 3 retry на 5xx/429.

Ответ содержит `artist-credit`, `releases[]`. У релиза берём:

- `title` → альбом;
- `date` → год (первые 4 цифры);
- `artist-credit` → album artist (для сборников это может быть `Various Artists`);
- `release-group.primary-type` (`Album`, `EP`, `Single`, …);
- `status` (`Official`, `Promotion`, `Bootleg`);
- `media[].position` → disc_no;
- `media[].track[].position`/`number` → track_no;
- `media[].track[].length` → длительность для проверки;
- `genres`/`tags` → жанр.

Выбор релиза (MVP):

```text
score = 0
+ 3, если status == Official
+ 2, если primary-type == Album
+ 1, если primary-type == EP
+ 1, если date известна
+ 2, если |track.length/1000 - duration_s| ≤ 3
+ 1, если release-country совпадает с настройкой (опционально)
- 2, если primary-type == Compilation и трек — не Various Artists
при равенстве — более ранняя дата, затем более короткое название
```

Если `releases` пуст — `review` с тем, что есть из AcoustID (title/artist),
альбом не подставляем.

Жанр: `genres[0].name` релиз-группы → релиза → записи → тегов; нормализуем в
существующий `genre` (свободный текст); `genre_family` для умных плейлистов
посчитает анализ.

### 7.4. Cover Art Archive

Если `cover` в missing и у выбранного альбома нет `cover_path`:

```text
GET https://coverartarchive.org/release/{release_mbid}/front-500
```

Fallback: `https://coverartarchive.org/release-group/{rg_mbid}/front-500`.
Правила:

- таймаут 20 секунд, максимум 5 МБ;
- принимать только `image/jpeg`, `image/png`, `image/webp`;
- проверить заголовок через `imagesize::blob_size`;
- сохранить через общий `store_cover_bytes()` c именем
  `blake3(bytes)` и правильным расширением;
- 404 — не ошибка, просто нет обложки;
- ошибка скачивания не мешает применить остальные поля.

### 7.5. Лимиты, таймауты, ретраи

```rust
struct RateLimiter {
    min_interval: Duration,
    next_at: Mutex<Instant>,
}

impl RateLimiter {
    async fn wait(&self) { /* sleep до next_at, затем сдвинуть next_at */ }
}
```

- AcoustID: 400 мс между запросами.
- MusicBrainz: 1000 мс.
- CAA: 1000 мс.
- Один общий `reqwest::Client` с пулом соединений.
- Таймауты: connect 5 с, request 15 с, cover 20 с.
- Ретраи: 3 попытки, backoff 1 мин → 10 мин → 1 ч; `Retry-After` важнее.
- Ошибки не логируем с отпечатком; только `track_id`, `fingerprint_hash`,
  провайдер и статус.

### 7.6. Ключ AcoustID и согласие

Ключ — это идентификатор приложения, а не пользователя. Варианты:

1. build-time: `option_env!("AUDIFY_ACOUSTID_KEY")`;
2. runtime: переменная окружения `AUDIFY_ACOUSTID_KEY`;
3. настройка `metadata.acoustid_key` (переопределяет).

Если ключа нет: `GET /api/metadata/status` возвращает
`disabled_reason: "no_key"`, воркер переводит треки в `skipped` с `error`
`no_key`/`disabled`/`no_consent`, импорт не страдает. При включении функции,
добавлении ключа или сохранении согласия такие строки возвращаются в очередь:

```sql
UPDATE track_identification
SET status = 'pending', attempts = 0, next_attempt_at = NULL, error = NULL
WHERE status = 'skipped'
  AND error IN ('disabled', 'no_key', 'no_consent');
```

Дополнительно можно запустить backfill вручную из настроек.

Приватность:

- по умолчанию `metadata.enabled = false`;
- при первом включении показываем объяснение: «Отправляется только отпечаток
  и длительность; аудио и имена файлов остаются на устройстве»;
- согласие хранится в `settings` (`metadata.consent_at`);
- без согласия воркер не делает сетевых запросов.

---

## 8. Слияние и применение метаданных

### 8.1. Политика слияния

Главное правило: **никогда не перезаписываем нормальные существующие значения**.

| Поле | Когда применяем | Источник |
|---|---|---|
| `title` | missing или placeholder или равен имени файла | MusicBrainz recording |
| `artist` | missing/placeholder | recording artist-credit |
| `album` | missing/placeholder | выбранный release |
| album artist | missing/placeholder | release artist-credit |
| `year` | `NULL` | release date |
| `genre` | пусто у трека и альбома/артиста | release group/release/recording genres |
| `track_no` | `NULL` | выбранный medium/track |
| `disc_no` | `NULL` | media.position |
| `cover` | `albums.cover_path IS NULL` | CAA |
| `acoustid_id` | всегда | AcoustID |
| MBID-поля | всегда | AcoustID/MusicBrainz |

Если пользователь заполнил поле вручную — оно не пустое, поэтому автоматика
его не тронет. Для полного запрета автоматики на треке — `locked=1`.

### 8.2. Ручная проверка (`review`)

- `done` — применено автоматически, `applied_fields` заполнен.
- `review` — кандидат сохранён в `candidate`, трек не изменён.
- UI показывает список review-треков: текущие значения, найденные значения,
  score, ссылки на MusicBrainz.
- Кнопка «Применить» → `POST /api/tracks/:id/identification/apply`.
  Можно выбрать подмножество полей.
- Кнопка «Это не тот трек» → `POST /api/tracks/:id/identification/reject`
  (`status='no_match'`, `locked=1`).
- «Не трогать автоматически» → `POST /api/tracks/:id/identification/lock`.

### 8.3. Транзакция применения

Порядок:

1. Ещё раз прочитать текущие значения (защита от гонки с ручной правкой).
2. Проверить `locked` и `missing_fields`.
3. Upsert артиста (только если artist missing).
4. Upsert альбома под album artist (если album missing) с `ON CONFLICT(artist_id,title)`.
5. `UPDATE tracks`: title, artist_id, album_id, track_no, disc_no.
6. Обновить жанр/год альбома, `cover_path`.
7. Обновить `track_identification`: `status='done'`, `applied_fields`,
   `identified_at`, `applied_at`, MBID/score.
8. Удалить пустые заглушки:
   ```sql
   DELETE FROM albums
   WHERE title IN ('Синглы','Unknown Album')
     AND NOT EXISTS (SELECT 1 FROM tracks WHERE album_id = albums.id);

   DELETE FROM artists
   WHERE name IN ('Неизвестный артист','Unknown Artist')
     AND NOT EXISTS (SELECT 1 FROM tracks WHERE artist_id = artists.id)
     AND NOT EXISTS (SELECT 1 FROM albums WHERE artist_id = artists.id);
   ```
9. `COMMIT`.

FTS обновится новым триггером `tracks_au` (раздел 4.4). Если триггер ещё не
применён, в транзакции явно обновляем `tracks_fts`.

Важно: альбом создаётся под **album artist** релиза, а `tracks.artist_id` —
под исполнителя записи. Для сборников это разные значения, и схема это
допускает (`albums.artist_id` и `tracks.artist_id` независимы).

### 8.4. Запись тегов в файл

После успешной транзакции БД (UI уже видит правильные данные):

1. Если `metadata.write_tags = false` — пропускаем, ставим `tags_written_at=NULL`.
2. Открываем файл `track.path` через `media_path_for` (защита от traversal).
3. Читаем `lofty::Probe`, берём primary tag или создаём тег типа
   `primary_tag_type()`.
4. Выставляем только применённые поля:
   - `title`, `artist`, `album`, `genre`, `year`, `track`, `disk`;
   - `album_artist` — если поддерживается тегом;
   - обложку — если скачана и в теге ещё нет картинок.
5. Пишем не «на месте», а в временный файл рядом:
   - копируем/сохраняем в `<name>.audify-tmp.<ext>`;
   - проверяем, что временный файл открывается `lofty` и длительность не
     изменилась;
   - атомарно переименовываем поверх оригинала;
   - при ошибке удаляем временный файл, оригинал не трогаем.
6. Обновляем `size_bytes` трека.
7. `tags_written_at=now`, `tag_error=NULL`.

Если запись не удалась (файл занят плеером, read-only, нет прав):

- `tag_error` сохраняем, job не валим;
- в UI — бейдж «теги не записаны» и кнопка «Записать ещё раз»;
- повторная запись при следующем запуске/вручную.

`file_hash` не пересчитываем. Это идентификатор исходного файла на момент
импорта: повторный импорт той же папки должен находить дубликат по исходному
хешу, а не по изменённой медиатеке. В комментарии к полю и в коде фиксируем
это соглашение.

### 8.5. Конфликты и ограничения

- Если AcoustID нашёл запись, но альбом уже есть с другим названием —
  не перезаписываем: `album` не входит в missing.
- Если `title` есть, но явно мусорный (`Track 01`) — считаем placeholder.
- Если исполнитель есть, но это `Various Artists` — для трека оставляем
  исполнителя записи, для альбома — `Various Artists`.
- Если `locked=1`, транзакция не применяется даже при `force`.
- Если файл исчез — `failed`, `error='file missing'`, не удаляем трек.
- Если имя файла осталось `track01.mp3`, путь не меняем: переименование
  вынесено за MVP, чтобы не ломать плейлисты и историю.

---

## 9. Фоновый менеджер

### 9.1. Модуль

Новый модуль `model/src/identification/`:

```text
mod.rs          — публичные типы, IDENTIFICATION_VERSION
fingerprint.rs  — полное декодирование + Chromaprint
providers.rs    — trait MetadataProvider, ProviderError
acoustid.rs     — AcoustID client
musicbrainz.rs  — MusicBrainz + CAA client
merge.rs        — MissingField, MergePolicy, MetadataCandidate
manager.rs      — очередь, воркеры, retry, SSE
event_bus.rs    — IdentificationEvents
cache.rs        — metadata_cache
```

`model/src/repo/identification.rs` — SQL-операции:

```rust
pub struct QueuedTrack {
    pub track_id: i64,
    pub title: String,
    pub path: String,
    pub attempts: i64,
}

pub async fn enqueue(pool: &DbPool, track_id: i64, missing: &[MissingField]) -> Result<(), AppError>;
pub async fn claim_next(pool: &DbPool, version: i64) -> Result<Option<QueuedTrack>, AppError>;
pub async fn save_result(pool: &DbPool, track_id: i64, attempts: i64, version: i64, result: &LookupResult) -> Result<(), AppError>;
pub async fn save_skipped(pool: &DbPool, track_id: i64, attempts: i64, version: i64, reason: &str) -> Result<(), AppError>;
pub async fn save_failed(pool: &DbPool, track_id: i64, attempts: i64, error: &str) -> Result<(), AppError>;
pub async fn reset_running(pool: &DbPool) -> Result<(), AppError>;
pub async fn reset_versions(pool: &DbPool, version: i64) -> Result<(), AppError>;
pub async fn backlog_count(pool: &DbPool) -> Result<i64, AppError>;
pub async fn create_job(pool: &DbPool, trigger: &str, total: i64) -> Result<IdentificationJob, AppError>;
pub async fn update_job(...);
pub async fn finish_if_drained(...);
pub async fn active_job(...);
```

### 9.2. Manager

```rust
pub struct IdentificationManager {
    pool: DbPool,
    paths: AppPaths,
    events: IdentificationEvents,
    notify: Arc<Notify>,
    http: HttpClient,          // reqwest + rate limiters
    settings: SettingsCache,   // enabled, score, key, write_tags
    started: AtomicBool,
}

impl IdentificationManager {
    pub fn new(pool: DbPool, paths: AppPaths) -> Self;
    pub fn events(&self) -> &IdentificationEvents;
    pub fn kick(&self);
    pub async fn resume(&self) -> Result<(), AppError>;
    pub async fn start(&self, trigger: &str, track_ids: &[i64], force: bool) -> Result<IdentificationJob, AppError>;
    pub async fn cancel(&self, job_id: i64) -> Result<(), AppError>;
}
```

Воркер:

```text
loop {
    job = active_job() или ждать notify/60 с
    track = claim_next()
    if none {
        finish_if_drained(job)
        wait
        continue
    }

    missing = missing_fields_for_track(track)
    if missing.is_empty() {
        save_done(no changes)
        continue
    }
    if !settings.enabled {
        save_skipped("disabled")
        continue
    }

    fp = fingerprint(track)            // spawn_blocking, decode + chromaprint
    candidate = provider.lookup(fp)    // async, network, rate limit
    decision = merge::decide(missing, candidate, settings)

    match decision {
        AutoApply(c) => apply(c)       // DB tx → tags → counters
        Review(c)    => save_review(c)
        NoMatch      => save_no_match()
    }
    update_job(...)
    publish каждые 500 мс / 10 треков
}
```

`claim_next` — атомарный `UPDATE ... RETURNING`, как в анализе:

```sql
UPDATE track_identification
SET status = 'running', attempts = attempts + 1, updated_at = ?
WHERE track_id = (
    SELECT track_id
    FROM track_identification
    WHERE status = 'pending'
      AND locked = 0
      AND (next_attempt_at IS NULL OR next_attempt_at <= ?)
      AND version < ?
    ORDER BY
      CASE WHEN attempts = 0 THEN 0 ELSE 1 END,
      next_attempt_at,
      track_id
    LIMIT 1
)
RETURNING track_id;
```

### 9.3. Интеграция с импортом

В `server/src/server_starter.rs`:

```rust
let analysis = Arc::new(AnalysisManager::new(pool.clone(), paths.clone()));
analysis.resume().await?;

let identification = Arc::new(IdentificationManager::new(pool.clone(), paths.clone()));
identification.resume().await?;

let importer = ImportManager::new(pool.clone(), paths.clone(), analysis, identification);
```

В `ImportManager`:

- поле `identification: Arc<IdentificationManager>`;
- после завершения импорта: `identification.kick()` / `start("import", &[], false)`;
- при отмене — не создавать job, но `kick()` безопасен;
- `run_job` не ждёт идентификацию.

### 9.4. Возобновление после перезапуска

`IdentificationManager::resume()`:

1. `reset_running()` → `pending`.
2. `reset_versions(IDENTIFICATION_VERSION)`.
3. `requeue_unavailable()` — вернуть в `pending` строки, пропущенные из-за
   `disabled`/`no_key`/`no_consent` (раздел 7.6).
4. Если есть backlog и нет активного job — создать `backfill`.
5. Запустить воркер(ы), `kick()`.

Настройки читаются из БД перед каждым треком (или кэшируются на 5 секунд),
чтобы включение/выключение из UI применялось без перезапуска. Изменение
`metadata.enabled`, ключа или согласия дополнительно вызывает
`requeue_unavailable()` и `kick()`.

### 9.5. SSE

```rust
#[derive(Clone, Serialize)]
pub struct IdentificationEvent {
    pub job: IdentificationJob,
}
```

В `api_router::events` добавляем третий поток:

```rust
event("metadata").json_data(IdentificationEvent { job })
```

Имена событий: `import`, `analysis`, `metadata`. Существующие обработчики не
меняются. Фронтенд подписывается на `metadata` в `MetadataStore`.

---

## 10. HTTP API

Все ответы — JSON, ошибки — существующий `application/problem+json`.

| Метод | Путь | Назначение |
|---|---|---|
| GET | `/api/metadata/status` | Счётчики, активный job, настройки, причина disabled |
| POST | `/api/metadata/run` | Запустить/возобновить идентификацию |
| POST | `/api/metadata/jobs/{id}/cancel` | Отмена активного job |
| GET | `/api/tracks/{id}/identification` | Статус, кандидат, применённые поля |
| POST | `/api/tracks/{id}/identification/apply` | Применить кандидата (можно частично) |
| POST | `/api/tracks/{id}/identification/reject` | Отклонить кандидата |
| POST | `/api/tracks/{id}/identification/lock` | Заблокировать/разблокировать автоматику |
| GET | `/api/metadata/review` | Список треков в статусе `review` |
| GET | `/api/events` | SSE, добавляется событие `metadata` |

### 10.1. `GET /api/metadata/status`

```json
{
  "status": "running",
  "total": 1200,
  "done": 980,
  "review": 12,
  "no_match": 150,
  "pending": 50,
  "failed": 8,
  "skipped": 0,
  "locked": 4,
  "version": 1,
  "enabled": true,
  "write_tags": true,
  "auto_apply_score": 0.85,
  "review_score": 0.65,
  "disabled_reason": null,
  "job": {
    "id": 7,
    "trigger": "import",
    "status": "running",
    "total": 1200,
    "processed": 1050,
    "identified": 980,
    "review": 12,
    "no_match": 150,
    "failed": 8,
    "current_track": "Song"
  }
}
```

`disabled_reason`: `no_key` | `disabled` | `no_consent` | null.

### 10.2. `POST /api/metadata/run`

```json
{
  "track_ids": [1, 2, 3],
  "force": false,
  "retry_no_match": false,
  "retry_failed": true
}
```

- пустой `track_ids` → вся библиотека;
- `force=true` — сбросить `done/review/no_match` в `pending` (кроме `locked`);
- `retry_no_match=true` — повторить `no_match`;
- `retry_failed=true` — повторить `failed`;
- ответ `202 + IdentificationJob`;
- если job уже идёт — возвращаем его и добавляем треки в очередь.

### 10.3. `GET /api/tracks/:id/identification`

```json
{
  "track_id": 17,
  "status": "review",
  "score": 0.78,
  "source": "acoustid",
  "missing_fields": ["title", "artist", "album", "year", "cover"],
  "applied_fields": [],
  "locked": false,
  "candidate": {
    "title": "Weightless",
    "artist": "Marconi Union",
    "album": "Ambient Transmissions",
    "year": 2012,
    "genre": "Ambient",
    "track_no": 1,
    "disc_no": 1,
    "recording_mbid": "…",
    "release_mbid": "…",
    "release_group_mbid": "…",
    "artist_mbid": "…",
    "cover_available": true
  },
  "links": {
    "recording": "https://musicbrainz.org/recording/…",
    "release": "https://musicbrainz.org/release/…"
  },
  "error": null,
  "tags_written_at": null
}
```

### 10.4. `POST /api/tracks/:id/identification/apply`

```json
{
  "fields": ["title", "artist", "album", "year", "genre", "track_no", "disc_no", "cover"]
}
```

`fields` отсутствует → применить всё, что есть в кандидате.
Сервер повторно проверяет `locked`, `missing_fields` и `score`; после
применения возвращает обновлённый `TrackView` и `IdentificationStatus`.

### 10.5. `POST /api/tracks/:id/identification/lock`

```json
{ "locked": true }
```

`locked=true` также переводит `review` в `no_match`, чтобы трек не висел в
списке проверки.

---

## 11. Frontend

### 11.1. Состояние

Новый `MetadataStore` в `app/src/state.rs` по образцу `AnalysisStore`:

```rust
pub struct MetadataState {
    pub status: Signal<Option<MetadataStatus>>,
    pub job: Signal<Option<IdentificationJob>>,
    pub last_error: Signal<Option<String>>,
}

impl MetadataStore {
    pub fn new(events: Arc<SharedEvents>) -> Self;
    pub fn connect(&self, toasts: Arc<ToastStore>);
}
```

- подписка на SSE `metadata`;
- тост при завершении: «Метаданные определены: 980 треков, 12 на проверку,
  150 не найдено»;
- `last_error` показывает проблему с ключом/сетью.

### 11.2. Страница настроек `/settings`

Добавляем маршрут и иконку настроек в шапку.

Секция «Метаданные»:

- тумблер «Определять метаданные по отпечатку» (`metadata.enabled`);
- тумблер «Записывать найденные теги в файлы» (`metadata.write_tags`);
- поле «Ключ AcoustID» (если не задан build-time);
- слайдер «Автоприменение от» (`0.5–0.95`, default `0.85`);
- слайдер «Показывать на проверку от» (`0.4–0.85`, default `0.65`);
- чекбокс «Скачивать обложки»;
- кнопки «Запустить», «Остановить», «Повторить неудачные»,
  «Очистить кэш»;
- прогресс-бар и счётчики (как у анализа);
- объяснение приватности и ссылка на AcoustID/MusicBrainz.

### 11.3. Статус в библиотеке

На `/tracks`:

- компактный баннер, если есть `pending/review/failed`:
  «Метаданные: 1050 из 1200 · 12 на проверку»;
- кнопка «Проверить» → `/settings#metadata-review` или модальное окно;
- строки в `review` можно открыть в модальном окне:
  текущие значения ↔ найденные, score, ссылки, «Применить», «Отклонить»,
  «Не трогать».

### 11.4. Меню трека

В существующее меню `TrackTable` добавляем:

- «Найти метаданные» → `POST /api/metadata/run` с одним `track_id`;
- «Метаданные» → модальное окно `GET /api/tracks/:id/identification`;
- бейдж «?» рядом с названием, если `status in (pending, review, failed)`.
  Для этого `TrackView` можно расширить полем `metadata_status` только в
  запросах таблицы, не меняя все DTO сразу; либо отдельный лёгкий запрос
  статусов на страницу.

### 11.5. Импорт

В карточке импорта после завершения:

- «Импорт завершён: 120 треков. Определяем метаданные…»;
- прогресс идентификации не блокирует закрытие карточки;
- если ключа нет — «Включите определение метаданных в настройках».

---

## 12. Файлы: что создать и что изменить

### 12.1. Новые файлы

```text
migrations/0007_track_identification.sql
migrations/0008_identification_jobs.sql
migrations/0009_identification_cache.sql
migrations/0010_fts_track_identity.sql

model/src/identification/mod.rs
model/src/identification/fingerprint.rs
model/src/identification/providers.rs
model/src/identification/acoustid.rs
model/src/identification/musicbrainz.rs
model/src/identification/merge.rs
model/src/identification/cache.rs
model/src/identification/manager.rs
model/src/identification/event_bus.rs
model/src/repo/identification.rs

app/src/pages/settings.rs
app/src/components/metadata.rs
```

### 12.2. Изменяемые файлы

```text
Cargo.toml                                  # rusty-chromaprint, reqwest, base64
model/Cargo.toml                            # новые зависимости
model/src/lib.rs                            # pub mod identification;
model/src/models.rs                         # IdentificationJob, IdentificationStatus, MetadataCandidate
model/src/error.rs                          # Provider/Network варианты AppError
model/src/importer/tags.rs                  # MissingField, missing_fields(), запись тегов
model/src/importer/mod.rs                   # enqueue в транзакции, IdentificationManager
model/src/importer/covers.rs                # store_cover_bytes() для CAA
model/src/analysis/decode.rs                # вынести downmix/resample (опционально)
model/src/repo/mod.rs                       # pub mod identification;
model/src/repo/library.rs                   # при необходимости metadata_status в выборках
server/src/server_starter.rs                # создание и resume IdentificationManager
server/src/app_state.rs                     # поле identification
server/src/app_router/api_router.rs         # роуты, DTO, SSE metadata
app/src/app.rs                              # MetadataStore, /settings
app/src/api.rs                              # типы и вызовы metadata API
app/src/state.rs                            # MetadataStore
app/src/components/layout.rs                # иконка настроек
app/src/components/import.rs                # сообщение после импорта
app/src/components/table.rs                 # бейдж и пункт меню
app/src/components/mod.rs                   # metadata
app/src/pages/mod.rs                        # settings
```

---

## 13. Тестирование

| Уровень | Что проверяем |
|---|---|
| Unit (`missing_fields`) | `None`, пустые строки, `Unknown Artist`, `Синглы`, имя файла вместо title, нормальные теги. |
| Unit (`fingerprint`) | Полное декодирование WAV-фикстуры, моно/стерео, 44.1/48 кГц, стабильность отпечатка на одном файле. |
| Unit (`merge`) | Заполняются только missing; нормальные поля не перезаписываются; `locked` блокирует. |
| Unit (`release ranking`) | Official Album > Bootleg, совпадение длительности, EP/Single/Compilation. |
| Unit (`rate limiter`) | Интервалы и `Retry-After` (с mock clock). |
| Integration (DB) | Транзакция применения: artist/album/track, очистка заглушек, FTS-триггер, `file_hash` не меняется. |
| Integration (importer) | Трек без тегов создаёт `track_identification`; трек с полными тегами — пустой missing. |
| Integration (API) | `/metadata/status`, `/run`, `/identification`, `/apply`, `/lock`, `review`; 404/400. |
| Provider tests | Mock AcoustID/MB/CAA: score, no_match, 429, 5xx, invalid key, битый JSON. |
| Network (`#[ignore]`) | Реальный AcoustID/MB по ключу из env; запуск вручную. |
| Frontend | `MetadataStore` обрабатывает SSE, настройки сохраняются, review-модалка применяет поля. |
| E2E (ручной) | Папка без тегов → метаданные появились, файл тегирован, обложка на месте; папка с тегами не изменилась; выключенная функция ничего не отправляет; повторный запуск не дублирует. |

Фикстуры:

- WAV, сгенерированный в тесте (тон/шум), для декодирования и отпечатка;
- WAV/FLAC с тегами и без;
- JSON-ответы AcoustID/MusicBrainz в `tests/fixtures/`;
- маленький JPEG/PNG для CAA.

Критерии приёмки:

- [ ] Импорт файлов без тегов не падает и не ждёт сеть.
- [ ] Для трека без тегов создаётся запись `pending`, после обработки — `done/review`.
- [ ] Трек с нормальными тегами не перезаписывается.
- [ ] При `score ≥ 0.85` поля заполняются, трек переезжает в настоящий альбом.
- [ ] Заглушки «Неизвестный артист» / «Синглы» удаляются, если опустели.
- [ ] Поиск находит трек по новому артисту/альбому (FTS).
- [ ] Теги записываются в файл, `file_hash` не меняется, повторный импорт видит дубликат.
- [ ] При `locked=1` автоматика не трогает трек.
- [ ] При отсутствии ключа/согласия статус `skipped`, наружу ничего не уходит.
- [ ] Прогресс и ошибки видны в UI и SSE.
- [ ] Перезапуск приложения продолжает очередь.

---

## 14. Этапы работ

### Фаза 0. Схема и репозиторий (1 день)

- [ ] Миграции `0007–0010`.
- [ ] `IdentificationJob`, `IdentificationStatus`, `MetadataCandidate`.
- [ ] `repo::identification`: очередь, claim, job counters, reset, backfill.
- [ ] `SettingsCache` и ключи `metadata.*`.
- [ ] Unit-тесты репозитория на temp SQLite.

### Фаза 1. Декодирование и отпечаток (1–1.5 дня)

- [ ] `decode_for_fingerprint` (полный файл, 11025 Гц, моно, i16).
- [ ] Общий `downmix`/`resample` с анализом (если нужно — рефакторинг).
- [ ] `rusty-chromaprint`: `preset_test2` (default), сжатие, base64, BLAKE3.
- [ ] Тест на WAV-фикстуре и проверка длительности.
- [ ] Обработка коротких/битых/неподдержанных файлов.

### Фаза 2. Провайдеры (1.5–2 дня)

- [ ] `reqwest::Client`, таймауты, User-Agent, rustls.
- [ ] Rate limiter и retry policy.
- [ ] AcoustID client (POST form, `meta=recordings+releasegroups`).
- [ ] MusicBrainz client (recording/releases, genres).
- [ ] Cover Art Archive + `store_cover_bytes`.
- [ ] `metadata_cache` и дедупликация по `fingerprint_hash`.
- [ ] Mock-провайдер и тесты на ошибки 429/5xx/401/404.

### Фаза 3. Слияние и запись (1.5–2 дня)

- [ ] `MissingField`/`missing_fields` в `tags.rs` и импортёре.
- [ ] `MergePolicy`: missing-only, пороги, review.
- [ ] Транзакция применения: artist/album/track/cover, очистка заглушек.
- [ ] FTS-триггер `0010`.
- [ ] `lofty` write-back: temp + rename, проверка, `tag_error`.
- [ ] `file_hash` не меняется; `size_bytes` обновляется.
- [ ] Тесты на конфликты и повторное применение (идемпотентность).

### Фаза 4. Manager и импорт (1 день)

- [ ] `IdentificationManager`, `IdentificationEvents`.
- [ ] `resume`, `start`, `cancel`, claim, retry, counters.
- [ ] Интеграция с `ImportManager` и `server_starter`.
- [ ] SSE `metadata` в `/api/events`.
- [ ] Тест: импорт → pending → done (mock provider).

### Фаза 5. API и UI (1–1.5 дня)

- [ ] Роуты `/api/metadata/*`, `/api/tracks/:id/identification*`.
- [ ] DTO и problem+json.
- [ ] `MetadataStore`, SSE, тосты.
- [ ] Страница `/settings` + иконка в шапке.
- [ ] Баннер на `/tracks`, review-модалка, меню трека.
- [ ] Сообщение после импорта.

### Фаза 6. Полировка и поставка (1–1.5 дня)

- [ ] Прогресс/отмена/возобновление, лимиты, кэш.
- [ ] Ошибки сети и ключа в UI.
- [ ] Логи без отпечатков и персональных данных.
- [ ] Проверка сборки Windows/Linux/macOS (rustls).
- [ ] Ручной e2e-чеклист.
- [ ] Документация настроек и приватности.

Итого: ~7–10 рабочих дней для одного разработчика.

---

## 15. Риски и меры

| Риск | Мера |
|---|---|
| Ложное совпадение и порча библиотеки | Порог `0.85` для автоприменения, `review` для спорных, заполняем только пустые поля, `locked`, ручной откат. |
| Нет ключа AcoustID | `skipped(no_key)`, понятный статус в UI, импорт не страдает. |
| Лимиты и недоступность API | 1 воркер, rate limiter, `Retry-After`, backoff, кэш, офлайн-импорт. |
| Долгое декодирование больших файлов | `spawn_blocking`, лимит 30 минут, потоковое чтение, отмена между треками. |
| Порча файла при записи тегов | Temp + проверка `lofty` + атомарный rename; при ошибке оригинал не трогаем. |
| Файл занят плеером/read-only | `tag_error`, бейдж в UI, повторная запись вручную/при старте. |
| `file_hash` перестал соответствовать файлу | Фиксируем: хеш исходника, не пересчитываем; переимпорт исходной папки работает по исходному хешу. |
| Сборники и `Various Artists` | Album artist из релиза, track artist из записи; схема это допускает. |
| Одинаковые альбомы у разных артистов | `UNIQUE(artist_id,title)` + upsert, не сливаем насильно. |
| FTS показывает старые имена | Новый триггер `AFTER UPDATE OF title, artist_id, album_id`. |
| Приватность | По умолчанию выключено, согласие, наружу только отпечаток и длительность, логи без base64. |
| Авторские права на обложки | Только локальная библиотека, без перепубликации; CAA не гарантирует лицензию на конкретную обложку. |
| MusicBrainz требует User-Agent | Обязательный заголовок с версией и контактом; без него запросы запрещены. |
| Сеть в Tauri | Вызовы в Rust-процессе, не в webview; CSP/capabilities не расширяем. |
| Ошибки парсинга JSON при смене API | Версионируем структуры, тесты на фикстурах, неизвестные поля игнорируем. |

---

## 16. Настройки по умолчанию

| Ключ | Значение | Смысл |
|---|---|---|
| `metadata.enabled` | `false` | Пока пользователь не согласился — ничего не отправляем. |
| `metadata.consent_at` | `NULL` | Время согласия. |
| `metadata.write_tags` | `true` | Записывать теги в медиафайл (если функция включена). |
| `metadata.acoustid_key` | `""` | Пусто → build-time/runtime ключ. |
| `metadata.auto_apply_score` | `0.85` | Порог автоприменения. |
| `metadata.review_score` | `0.65` | Нижний порог кандидата. |
| `metadata.download_covers` | `true` | Скачивать обложки из CAA. |
| `metadata.prefer_album` | `true` | Предпочитать полноценный альбом синглу. |
| `metadata.workers` | `1` | Количество воркеров (1–2). |
| `metadata.cache_days` | `30` | TTL кэша провайдеров. |

Настройки пишутся в существующую таблицу `settings` через `PUT /api/settings`.
Секретный ключ не логируем и не отдаём обратно в UI в открытом виде
(маскируем: `***last4`).

---

## 17. Что осознанно не делаем в MVP

- не переименовываем и не перемещаем файлы;
- не объединяем дубликаты треков;
- не загружаем данные в MusicBrainz/AcoustID;
- не ищем по тексту без отпечатка;
- не поддерживаем несколько провайдеров одновременно;
- не делаем ML-проверку кандидатов;
- не трогаем треки с полными тегами, даже если они выглядят «странно»;
- не применяем `review`-кандидатов без действия пользователя.

Это границы, которые можно расширять после MVP без изменения схемы очереди:
`MetadataProvider` уже позволяет добавить Discogs/Spotify, а `review` — ручной
поиск и выбор другого релиза.
