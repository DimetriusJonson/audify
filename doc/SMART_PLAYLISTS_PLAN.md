# Audify — умные плейлисты: план реализации

Источник задачи: умные плейлисты по времени суток, занятию и другим контекстам.
Основа: существующая библиотека аудио с метаданными, импорт в `model/src/importer`,
SQLite-схема в `migrations/`, Axum API в `server/`, Leptos CSR в `app/`.

Документ описывает полный путь: анализ аудио после импорта → хранение признаков →
генерация динамических плейлистов → API → UI → тесты и поставка.

---

## 1. Цель, границы и ключевые решения

### 1.1. Цель

После импорта треков автоматически и офлайн извлекать из аудио характеристики
(BPM, тональность, энергия, танцевальность, акустичность, настроение, жанровая
семья) и формировать на их основе динамические плейлисты:

- «Утро», «Фокус», «Тренировка», «Дорога», «Вечер», «Ночь», «Вечеринка»,
  «Дождливый день», «Вспомнить забытое»;
- с учётом текущего времени суток и выбранного занятия;
- с учётом истории прослушиваний (что и когда пользователь слушает);
- с объяснением, почему трек попал в подборку;
- без блокировки UI, с прогрессом, отменой и возобновлением после перезапуска.

### 1.2. Границы MVP

Входит:

- фоновый анализ всей библиотеки, включая уже импортированные треки (backfill);
- признаки трека в БД + версия алгоритма;
- встроенные пресеты (код, не пользовательские правила);
- динамическая генерация списка на запрос, без материализации;
- проигрывание через существующий плеер;
- сохранение умного плейлиста как обычного статического;
- подстановка по времени суток и выбор занятия;
- холодный старт: если анализ ещё не готов, работаем по метаданным;
- ручная корректировка признаков трека;
- прогресс анализа через SSE и тосты.

Не входит в MVP (отдельные фазы):

- ML-модель настроений/жанров (ONNX/Essentia и т.п.);
- пользовательский конструктор правил;
- коллаборативная фильтрация и онлайн-сервисы;
- анализ тембра для поиска похожих треков;
- учёт пропусков/дослушивания (можно добавить сразу после MVP).

### 1.3. Принципиальные решения

| Вопрос | Решение |
|---|---|
| Где считать признаки | В `model`, в фоновом `AnalysisManager`, через `spawn_blocking`. |
| Чем декодировать | `symphonia` (чистый Rust), без ffmpeg и GPL-зависимостей. |
| Чем считать DSP | `rustfft`, `rubato` для ресемплинга, `ebur128` для громкости. |
| Очередь анализа | Таблица `track_analysis` + `analysis_jobs`; состояние переживает перезапуск. |
| Когда запускать | После завершения импорта; плюс backfill при старте и ручной запуск. |
| Потоки | По умолчанию 1 воркер, настраивается; не мешает воспроизведению. |
| Как хранить результат | Одна строка `track_analysis` на трек, с `version` и `status`. |
| Как генерировать | SQL-фильтры по признакам + скоринг и диверсификация в Rust. |
| Что хранить в истории | Локальный час, день недели, бакет времени, источник (`smart_key`). |
| Кодеки | mp3, flac, ogg/vorbis, wav, aac/m4a, alac; opus/wma — `skipped` с причиной. |
| Приватность | Всё локально, никаких сетевых запросов. |

---

## 2. Что уже есть и что переиспользуем

| Компонент | Файлы | Как используем |
|---|---|---|
| Импорт | `model/src/importer/mod.rs`, `scan.rs`, `tags.rs` | Добавляем постановку трека в очередь анализа после вставки. |
| БД и миграции | `model/src/db.rs`, `migrations/` | Новые миграции `0004+`, существующие пул/WAL/`busy_timeout`. |
| Репозитории | `model/src/repo/*` | Добавляем `analysis.rs`, `smart.rs`; расширяем `history.rs`. |
| API | `server/src/app_router/api_router.rs` | Новые роуты и DTO, problem+json через `ApiError`. |
| SSE | `model/src/importer/event_bus.rs`, `server/src/app_router/api_router.rs` | Второй поток событий `analysis` в том же `/api/events`. |
| Плеер | `app/src/state.rs` | Расширяем контекст очереди: `playlist_id` + `smart_key`. |
| Плейлисты | `model/src/repo/playlists.rs` | Используем для «Сохранить как обычный плейлист». |
| UI-таблицы/карточки | `app/src/components/*` | Переиспользуем `TrackTable`, `Cover`, `PlayPauseButton`, `ShuffleButton`. |
| Метаданные | `lofty` | Жанр, год, длительность уже есть; используем как fallback. |

---

## 3. Архитектура

```
┌────────────────────────────── Tauri / Axum ──────────────────────────────┐
│                                                                          │
│  POST /api/import                                                        │
│        │                                                                 │
│        ▼                                                                 │
│  ImportManager ── upsert track + track_analysis(pending), одна tx ──┐    │
│        │                                                             │    │
│        │ done/canceled → analysis.kick()                             │    │
│        ▼                                                             ▼    │
│  AnalysisManager (1..N воркеров, spawn_blocking) ◄── SQLite queue ──────┘
│        │                                                                 │
│        │ symphonia → mono 22.05 kHz → STFT → features                  │
│        ▼                                                                 │
│  track_analysis(done, version)                                           │
│        │                                                                 │
│        │ SSE event: analysis                                             │
│        ▼                                                                 │
│  GET /api/smart-playlists/:key                                           │
│        │                                                                 │
│        │ repo::smart: SQL-фильтры + Rust-скоринг + диверсификация        │
│        ▼                                                                 │
│  SmartPlaylist { tracks: [...] } ──► Leptos UI ──► PlayerState           │
│                                              │                           │
│                                              ▼                           │
│                    POST /api/tracks/:id/played?smart_key=...             │
│                    play_history(local_hour, time_bucket, source)          │
└──────────────────────────────────────────────────────────────────────────┘
```

Почему так:

- анализ не блокирует импорт и UI, очередь хранится в БД;
- `spawn_blocking` не занимает tokio-воркеры декодированием;
- версия алгоритма позволяет переанализировать библиотеку без ручной миграции;
- генерация не материализует треки: подборка всегда актуальна и не занимает диск;
- SSE уже есть, добавляем второй именованный поток `analysis`.

---

## 4. Модель данных

### 4.1. Миграция `0004_track_analysis.sql`

```sql
-- Признаки трека и состояние фонового анализа.
CREATE TABLE track_analysis (
    track_id             INTEGER PRIMARY KEY REFERENCES tracks(id) ON DELETE CASCADE,
    status               TEXT NOT NULL DEFAULT 'pending'
                         CHECK (status IN ('pending','running','done','failed','skipped')),
    version              INTEGER NOT NULL DEFAULT 0,
    attempts             INTEGER NOT NULL DEFAULT 0,
    next_attempt_at      TEXT,
    error                TEXT,
    -- Ручная правка: повторный анализ не должен затирать значения пользователя.
    locked               INTEGER NOT NULL DEFAULT 0,

    bpm                  REAL,
    bpm_confidence       REAL,
    musical_key          INTEGER CHECK (musical_key BETWEEN 0 AND 11),
    musical_mode         INTEGER CHECK (musical_mode IN (0, 1)), -- 0 minor, 1 major
    key_confidence       REAL,

    energy               REAL CHECK (energy BETWEEN 0 AND 1),
    valence              REAL CHECK (valence BETWEEN 0 AND 1),
    danceability         REAL CHECK (danceability BETWEEN 0 AND 1),
    acousticness         REAL CHECK (acousticness BETWEEN 0 AND 1),
    instrumentalness     REAL CHECK (instrumentalness BETWEEN 0 AND 1),

    loudness_lufs        REAL,
    dynamic_range_db     REAL,
    spectral_centroid_hz REAL,
    spectral_flatness    REAL,
    onset_rate           REAL,
    duration_analyzed_ms INTEGER,

    genre_family         TEXT,
    mood_tags            TEXT NOT NULL DEFAULT '[]', -- JSON array
    activity_tags        TEXT NOT NULL DEFAULT '[]', -- JSON array

    analyzed_at          TEXT,
    created_at           TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    updated_at           TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);

CREATE INDEX idx_track_analysis_queue
    ON track_analysis (status, next_attempt_at, version);
CREATE INDEX idx_track_analysis_preset
    ON track_analysis (energy, bpm, danceability, acousticness);
CREATE INDEX idx_track_analysis_genre
    ON track_analysis (genre_family);

-- Все уже импортированные треки должны попасть в backfill.
INSERT INTO track_analysis (track_id, status, version)
SELECT id, 'pending', 0 FROM tracks;
```

`status`:

- `pending` — ждёт анализа;
- `running` — взял воркер (при старте приложения сбрасывается в `pending`);
- `done` — признаки готовы;
- `failed` — превышено число попыток;
- `skipped` — кодек/файл не поддержан, повторять бессмысленно.

### 4.2. Миграция `0005_analysis_jobs.sql`

```sql
CREATE TABLE analysis_jobs (
    id            INTEGER PRIMARY KEY AUTOINCREMENT,
    trigger       TEXT NOT NULL, -- import|backfill|manual|version
    status        TEXT NOT NULL DEFAULT 'queued',
    total         INTEGER NOT NULL DEFAULT 0,
    processed     INTEGER NOT NULL DEFAULT 0,
    analyzed      INTEGER NOT NULL DEFAULT 0,
    skipped       INTEGER NOT NULL DEFAULT 0,
    failed        INTEGER NOT NULL DEFAULT 0,
    current_track TEXT,
    error         TEXT,
    started_at    TEXT,
    finished_at   TEXT
);

CREATE INDEX idx_analysis_jobs_status ON analysis_jobs (status);
```

`trigger` нужен для отображения: «Анализ после импорта», «Фоновый анализ библиотеки»,
«Повторный анализ». `status`: `queued|running|done|failed|canceled`.

Одновременно активен один job. Новые триггеры во время работы не создают второй job,
а пересчитывают `total` и оставляют текущий.

### 4.3. Миграция `0006_listening_context.sql`

```sql
-- Локальный контекст прослушивания: нужен для персонального времени суток.
ALTER TABLE play_history ADD COLUMN local_hour     INTEGER;
ALTER TABLE play_history ADD COLUMN local_weekday  INTEGER; -- 0=Mon ... 6=Sun
ALTER TABLE play_history ADD COLUMN time_bucket    TEXT;    -- night|morning|day|evening
ALTER TABLE play_history ADD COLUMN smart_key      TEXT;
ALTER TABLE play_history ADD COLUMN source         TEXT;    -- album|artist|playlist|smart|library|home
ALTER TABLE play_history ADD COLUMN listened_ms    INTEGER;
ALTER TABLE play_history ADD COLUMN completed      INTEGER;

-- Backfill для уже накопленной истории. Часовой пояс — локальный на момент миграции.
UPDATE play_history
SET
    local_hour = CAST(strftime('%H', played_at, 'localtime') AS INTEGER),
    local_weekday = (CAST(strftime('%w', played_at, 'localtime') AS INTEGER) + 6) % 7,
    time_bucket = CASE
        WHEN CAST(strftime('%H', played_at, 'localtime') AS INTEGER) < 5  THEN 'night'
        WHEN CAST(strftime('%H', played_at, 'localtime') AS INTEGER) < 11 THEN 'morning'
        WHEN CAST(strftime('%H', played_at, 'localtime') AS INTEGER) < 17 THEN 'day'
        WHEN CAST(strftime('%H', played_at, 'localtime') AS INTEGER) < 22 THEN 'evening'
        ELSE 'night'
    END
WHERE local_hour IS NULL;

CREATE INDEX idx_play_history_bucket
    ON play_history (time_bucket, track_id, played_at);
CREATE INDEX idx_play_history_smart
    ON play_history (smart_key, played_at);
```

Для новых записей контекст считает приложение через `chrono::Local`, а не SQLite:
это позволяет тестировать функцию с подставным временем и не зависит от локали SQLite.

### 4.4. Миграция `0007_custom_smart_playlists.sql` (после MVP)

```sql
CREATE TABLE smart_playlists (
    id          INTEGER PRIMARY KEY AUTOINCREMENT,
    title       TEXT NOT NULL,
    description TEXT,
    rules       TEXT NOT NULL, -- JSON, схема ниже
    limit_count INTEGER NOT NULL DEFAULT 50,
    created_at  TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    updated_at  TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);
```

Схема `rules` (валидируется в Rust, без сырого SQL):

```json
{
  "activities": ["focus"],
  "time_buckets": ["day", "evening"],
  "genre_families": ["electronic", "ambient", "classical"],
  "bpm": { "min": 70, "max": 120 },
  "energy": { "min": 0.2, "max": 0.6 },
  "valence": { "min": 0.3 },
  "danceability": { "max": 0.7 },
  "acousticness": { "min": 0.2 },
  "instrumentalness": { "min": 0.4 },
  "exclude_played_within_days": 3,
  "min_play_count": 0,
  "max_per_artist": 3,
  "limit": 50
}
```

Правила ограничены: диапазоны 0..1, BPM 30..250, не более 20 условий, только
whitelisted-поля. Пользовательский JSON никогда не вставляется в SQL напрямую.

---

## 5. Анализ аудио

### 5.1. Зависимости

В `model/Cargo.toml`:

```toml
symphonia = { version = "0.6", default-features = false, features = [
  "mp3", "flac", "ogg", "vorbis", "wav", "pcm", "aac", "isomp4", "alac"
] }
rustfft = "6"
rubato = "5"
ebur128 = "0.1"
serde_json.workspace = true
```

Добавить `serde_json` в `[workspace.dependencies]`.

Почему не `bliss-audio`: GPL-3.0 и тяжёлый ffmpeg/ONNX-стек. Для задачи нужны
интерпретируемые признаки и полный контроль над версией/точностью.

### 5.2. Конвейер одного трека

1. Взять `track.path`, проверить через `media_path_for` (защита от traversal).
2. Открыть файл потоково (не читать целиком в память).
3. `symphonia::probe`: определить контейнер и аудиодорожку.
4. Поддержанные кодеки: `mp3`, `flac`, `vorbis`, `pcm/wav`, `aac`, `alac`.
   `opus`, `wma`, неизвестные → `status='skipped'`, `error='codec not supported'`.
5. Выбрать фрагмент для анализа:
   - до 120 секунд;
   - старт с 15–20% длительности (пропускаем длинное вступление);
   - если seek не поддержан — пропускаем пакеты до стартовой точки;
   - треки короче 120 секунд анализируем целиком.
6. Downmix в моно, float32.
7. Ресемплинг в 22050 Гц (`rubato`).
8. Удаление DC, мягкий фейд по краям, обрезка тишины по RMS.
9. STFT: окно Ханна 2048, hop 512.
10. Расчёт признаков (раздел 5.3).
11. Классификация жанра/настроения/занятий (разделы 5.4–5.5).
12. Одна транзакция `UPSERT` в `track_analysis` со `status='done'`,
    `version=ANALYSIS_VERSION`, `analyzed_at=now`.

Ошибки:

- файл не читается / пустой → `failed`, попытка++;
- кодек не поддержан → `skipped`, `version=текущая` (повторно не трогаем);
- паника/некорректный контейнер → `failed`, лог `tracing::warn`, импорт не страдает.

### 5.3. Извлекаемые признаки

| Поле | Как считаем | Зачем |
|---|---|---|
| `bpm` | onset-envelope (спектральный flux) → автокорреляция/гребёнка 60–200 BPM, параболическая интерполяция, коррекция half/double по регулярности | тренировка, фокус, вечер |
| `bpm_confidence` | высота пика к второму пику + регулярность | не показывать BPM при низкой уверенности |
| `musical_key` | хромаграмма из спектральных пиков, профили Крумхансля–Шмуклера | совместимость по тональности, фильтры |
| `musical_mode` | мажор/минор по тем же профилям | valence |
| `key_confidence` | отрыв лучшего профиля от второго | объяснение/фильтры |
| `energy` | LUFS + RMS-перцентили + частота онсетов | основной фильтр занятия |
| `valence` | мажор, темп, энергия, спектральный центроид | утро/вечер/дождь |
| `danceability` | сила бита, регулярность онсетов, попадание в 100–128 BPM | вечеринка/тренировка |
| `acousticness` | обратные spectral flatness/percussiveness + высокочастотная энергия | вечер/ночь/дождь |
| `instrumentalness` | эвристика по вокальной полосе 300–3400 Гц, стабильности хромаграммы + жанровый prior | фокус |
| `loudness_lufs` | `ebur128` по моно-сигналу | ночь, тихие подборки |
| `dynamic_range_db` | разница p95/p10 RMS | качество/характер |
| `spectral_centroid_hz` | средневзвешенная частота спектра | «яркость» |
| `spectral_flatness` | геометрическое/арифметическое среднее спектра | акустичность/шум |
| `onset_rate` | число онсетов в секунду | плотность, энергия |
| `duration_analyzed_ms` | фактически обработано | диагностика |
| `genre_family` | нормализация тега трека/альбома/артиста | жанровые фильтры |
| `mood_tags` | правила по признакам | объяснения, UI |
| `activity_tags` | правила по признакам | быстрые пресеты |

Важно: `instrumentalness` и `valence` — эвристики, а не ML. В UI показываем
«уверенность» и даём ручную правку. Это честнее, чем выдавать шум за точный тег.

### 5.4. Нормализация

Все основные признаки приводим к `0..1`:

```text
energy          = clamp((lufs + 32) / 24, 0, 1), смешанная с перцентилем RMS и onset_rate
valence         = clamp(0.55*major + 0.25*tempo_score + 0.20*energy - 0.15*minor, 0, 1)
danceability    = clamp(0.35*beat_strength + 0.25*tempo_fit + 0.20*onset_regularity + 0.20*energy, 0, 1)
acousticness    = clamp(0.50*(1-flatness_norm) + 0.30*(1-high_freq_ratio) + 0.20*(1-percussiveness), 0, 1)
instrumentalness= clamp(0.35*(1-vocal_band_ratio) + 0.25*(1-flux_variance)
                        + 0.20*genre_prior + 0.20*(1-onset_density), 0, 1)
```

Калибровка абсолютная и документируется в коде. Если на реальной библиотеке
окажется сильный перекос, добавляем перцентильную нормализацию по библиотеке
(отдельная настройка), не меняя контракт API.

### 5.5. Жанровые семьи

`model/src/analysis/genre.rs`: словарь алиасов (рус/англ) → одна из семей:

```
pop, rock, metal, electronic, hiphop, rnb, jazz, classical, folk, country,
reggae, latin, blues, soul, funk, ambient, soundtrack, vocal, children, unknown
```

Примеры: `рэп`, `hip-hop`, `хип-хоп` → `hiphop`; `электроника`, `techno`, `house` →
`electronic`; `саундтрек`, `ost` → `soundtrack`; `классика`, `classical` → `classical`.

Приоритет источника: тег трека → жанр альбома → жанр артиста → `unknown`.
Если тег содержит несколько жанров через `/`, `;`, `,` — берём первый уверенный.

### 5.6. Настроения и занятия

`mood_tags` (примеры): `calm`, `happy`, `melancholic`, `sad`, `aggressive`,
`dark`, `uplifting`, `romantic`, `focused`, `party`.

`activity_tags`:

| Тег | Условие (упрощённо) |
|---|---|
| `sleep` | energy < 0.2, bpm < 80, acousticness > 0.4 |
| `wake_up` | valence > 0.5, energy 0.3..0.6, bpm 80..120 |
| `focus` | instrumentalness > 0.5, energy 0.2..0.55, bpm 70..120 |
| `workout` | bpm > 120, energy > 0.6, danceability > 0.5 |
| `commute` | energy 0.4..0.75, bpm 90..140, valence > 0.45 |
| `party` | danceability > 0.65, energy > 0.65, valence > 0.55 |
| `relax` | energy < 0.4, bpm < 100, acousticness > 0.3 |

Теги — множественные, хранятся JSON-массивом. Они не заменяют числовые признаки,
а используются для объяснений и быстрого выбора пресета.

---

## 6. Фоновый анализ и интеграция с импортом

### 6.1. `AnalysisManager`

Новый модуль `model/src/analysis/manager.rs`:

```rust
pub struct AnalysisManager {
    pool: DbPool,
    paths: AppPaths,
    events: AnalysisEvents,
    notify: Arc<Notify>,
    cancel: Arc<AtomicBool>,
    workers: usize,
}

impl AnalysisManager {
    pub fn new(pool: DbPool, paths: AppPaths) -> Self;
    pub fn events(&self) -> &AnalysisEvents;
    pub fn kick(&self);                              // разбудить воркеры
    pub async fn resume(&self) -> Result<(), AppError>; // после старта приложения
    pub async fn start(&self, trigger: Trigger) -> Result<AnalysisJob, AppError>;
    pub async fn start_tracks(&self, ids: &[i64]) -> Result<AnalysisJob, AppError>;
    pub async fn cancel(&self, job_id: i64) -> Result<(), AppError>;
}
```

Воркер:

```text
loop {
    if cancel → завершить job как canceled
    track = repo::analysis::claim_next(pool)     // атомарно: pending → running
    if track.is_none() {
        если job активен → done, SSE
        ждать notify или 60 секунд
        continue
    }
    result = spawn_blocking(analyze_file(paths, track)).await
    repo::analysis::save_result(...)
    repo::analysis::update_job_counters(...)
    broadcast каждые 10 треков / 500 мс
}
```

`claim_next` — один SQL-запрос с `UPDATE ... RETURNING`, чтобы два воркера не взяли
один трек:

```sql
UPDATE track_analysis
SET status = 'running', attempts = attempts + 1, updated_at = ?
WHERE track_id = (
    SELECT track_id FROM track_analysis
    WHERE status = 'pending'
      AND (next_attempt_at IS NULL OR next_attempt_at <= ?)
      AND version < ?
    ORDER BY
      CASE WHEN attempts = 0 THEN 0 ELSE 1 END,
      next_attempt_at, track_id
    LIMIT 1
)
RETURNING track_id;
```

Повторные попытки: `attempts < 3`, задержки 1 мин → 10 мин → 1 час. После третьей
неудачи — `status='failed'`, `version=текущая`.

### 6.2. Интеграция с импортом

В `model/src/importer/mod.rs`:

1. `upsert_track` меняет возвращаемый тип `bool` → `Option<i64>`:
   - `INSERT ... RETURNING id`;
   - при конфликте `row = None`, транзакция откатывается;
   - после вставки трека и галереи, в той же транзакции:
     `INSERT INTO track_analysis (track_id, status, version) VALUES (?, 'pending', 0);`
2. `run_job_inner` в конце (включая отмену) вызывает `self.analysis.kick()`.
3. `ImportManager::new(pool, paths, analysis)` — анализ создаётся раньше импортёра
   в `server/src/server_starter.rs`.
4. `AnalysisManager::resume()` при старте:
   - `UPDATE track_analysis SET status='pending' WHERE status='running'`;
   - если есть `pending` или `version < ANALYSIS_VERSION` — создать job `backfill`;
   - `kick()`.
5. При старте с уже готовой библиотекой миграция `0004` уже создала `pending`-строки.

Импорт остаётся быстрым: анализ не стартует, пока идёт импорт. После завершения
импортёр будит анализатор. Если приложение закрыли — очередь в БД, анализ продолжится
при следующем запуске.

### 6.3. Версия алгоритма

`pub const ANALYSIS_VERSION: i64 = 1;` в `model/src/analysis/mod.rs`.

- при сохранении результата `version = ANALYSIS_VERSION`;
- при старте: `UPDATE track_analysis SET status='pending', attempts=0,
  next_attempt_at=NULL WHERE version < ANALYSIS_VERSION AND locked=0;`
- при изменении формул/порогов версию увеличиваем — библиотека переанализируется
  фоново, без миграции схемы;
- `locked=1` (ручная правка) не перезаписывается автоматически.

### 6.4. SSE

`model/src/analysis/event_bus.rs` — аналог `importer/event_bus.rs`:

```rust
#[derive(Debug, Clone, Serialize)]
pub struct AnalysisEvent { pub job: AnalysisJob }
```

В `api_router::events` объединяем два broadcast-потока через `tokio::select!`
внутри `async_stream`:

- import → `event("import").json_data(ImportEvent)`;
- analysis → `event("analysis").json_data(AnalysisEvent)`.

Фронтенд подписывается на оба имени. Существующий обработчик `import` не меняется.

---

## 7. Генерация умных плейлистов

### 7.1. Контекст

```rust
pub struct SmartContext {
    pub key: String,                 // morning|focus|...
    pub activity: Option<String>,    // пользовательский выбор
    pub at: DateTime<Local>,         // текущее время или переданное
    pub time_bucket: TimeBucket,     // night|morning|day|evening
    pub weekday: u8,                 // 0=Mon
    pub is_weekend: bool,
    pub limit: usize,                // 20..200, default 50
    pub seed: u64,                   // стабильность подборки
}
```

`time_bucket`:

```text
night    22:00–04:59
morning  05:00–10:59
day      11:00–16:59
evening  17:00–21:59
```

Сервер использует `chrono::Local`, если клиент не передал `at`. В тестах время
передаётся явно.

### 7.2. Встроенные пресеты

Пресеты живут в коде (`model/src/smart/presets.rs`), не в БД: их проще версионировать
и тестировать. У каждого есть ключ, заголовок, описание, иконка, активности,
временные бакеты, фильтры и веса.

| Ключ | Время | Фильтры (основные) | Идея |
|---|---|---|---|
| `morning` | morning | BPM 70–120, energy 0.25–0.65, valence ≥ 0.45, acousticness ≥ 0.2, без metal | мягкий старт |
| `focus` | day | BPM 70–120, energy 0.2–0.6, instrumentalness ≥ 0.4, danceability ≤ 0.75, ambient/classical/electronic/jazz | работа |
| `workout` | day/evening | BPM 120–180, energy ≥ 0.6, danceability ≥ 0.5, valence ≥ 0.4, без ambient/classical | спорт |
| `commute` | morning/evening | BPM 90–140, energy 0.4–0.8, valence ≥ 0.4, 70% знакомых + 30% новых | дорога |
| `evening` | evening | BPM 60–105, energy 0.15–0.5, acousticness ≥ 0.3, valence 0.25–0.75 | отдых |
| `night` | night | BPM 50–90, energy ≤ 0.35, LUFS ≤ -18, acousticness ≥ 0.3 или ambient | ночь |
| `party` | evening/night | BPM 110–140, danceability ≥ 0.65, energy ≥ 0.6, valence ≥ 0.5, max 1 трек на артиста | вечеринка |
| `rainy_day` | day/evening | valenсe ≤ 0.45, acousticness ≥ 0.35, BPM ≤ 100, energy ≤ 0.5 | меланхолия |
| `rediscover` | любое | play_count ≥ 2, last_played_at ≥ 90 дней | забытое |
| `discover` | любое | play_count = 0, added_at ≤ 30 дней | новое |

Пресет — это структура, а не SQL-строка:

```rust
pub struct Preset {
    pub key: &'static str,
    pub title: &'static str,
    pub description: &'static str,
    pub icon: &'static str,
    pub activities: &'static [&'static str],
    pub time_buckets: &'static [TimeBucket],
    pub filters: PresetFilters,
    pub weights: PresetWeights,
    pub recent_days: u32,
    pub max_per_artist: usize,
    pub limit: usize,
}
```

`PresetFilters` содержит только `Option<Range>` и `Option<&[GenreFamily]>`.
Любые пользовательские значения проходят валидацию и биндятся как параметры.

### 7.3. SQL-кандидаты

Один запрос на пресет, без N+1:

```sql
SELECT
    t.id, t.title, t.artist_id, ar.name AS artist_name,
    t.album_id, al.title AS album_title, t.duration_ms,
    t.track_no, t.disc_no, t.play_count, t.added_at,
    ta.bpm, ta.energy, ta.valence, ta.danceability, ta.acousticness,
    ta.instrumentalness, ta.genre_family, ta.mood_tags, ta.activity_tags,
    ta.bpm_confidence, ta.key_confidence,
    hs.total_plays,
    hs.bucket_plays,
    hs.last_played_at
FROM tracks t
JOIN artists ar ON ar.id = t.artist_id
LEFT JOIN albums al ON al.id = t.album_id
JOIN track_analysis ta ON ta.track_id = t.id
LEFT JOIN (
    SELECT
        track_id,
        COUNT(*) AS total_plays,
        SUM(CASE WHEN time_bucket = ? THEN 1 ELSE 0 END) AS bucket_plays,
        MAX(played_at) AS last_played_at
    FROM play_history
    GROUP BY track_id
) hs ON hs.track_id = t.id
WHERE ta.status = 'done'
  AND ta.version = ?
  AND t.duration_ms BETWEEN ? AND ?
  AND (? IS NULL OR ta.bpm >= ?)
  AND (? IS NULL OR ta.bpm <= ?)
  AND (? IS NULL OR ta.energy >= ?)
  AND ...
```

Для больших библиотек (50k+) сначала применяем грубый SQL-фильтр, затем скоринг
в Rust. Для текущих 5–10k треков этого достаточно.

### 7.4. Скоринг

Итоговая оценка:

```text
score = feature_fit
      + 0.20 * personal_affinity
      + 0.15 * bucket_affinity
      + 0.10 * novelty
      + 0.05 * deterministic_jitter
      - 0.20 * recent_penalty
```

Где:

```text
feature_fit      = Σ weight_i * fit_i(feature, target)   // сумма весов = 1
fit_i            = 1 - min(1, |value - target| / span)
personal_affinity= ln(1 + total_plays) / ln(1 + max_plays)
bucket_affinity  = (bucket_plays + α*prior) / (total_plays + α), α = 3
novelty          = 1, если трек не играл или добавлен ≤ 30 дней, иначе 0
recent_penalty   = exp(-days_since_last_play / recent_days)
deterministic_jitter = hash(seed, track_id) → ±0.03
```

`max_plays` считается по кандидатам. Если история пустая, `personal_affinity=0`,
`bucket_affinity=prior=0.5` — холодный старт не ломается.

Веса по пресетам (пример):

| Пресет | feature_fit | personal | bucket | novelty | recent |
|---|---:|---:|---:|---:|---:|
| morning | 0.55 | 0.15 | 0.20 | 0.10 | 0.20 |
| focus | 0.65 | 0.10 | 0.15 | 0.10 | 0.15 |
| workout | 0.60 | 0.15 | 0.10 | 0.15 | 0.20 |
| commute | 0.45 | 0.20 | 0.20 | 0.15 | 0.20 |
| evening | 0.50 | 0.15 | 0.20 | 0.15 | 0.20 |
| night | 0.60 | 0.10 | 0.15 | 0.15 | 0.15 |
| party | 0.55 | 0.15 | 0.10 | 0.20 | 0.25 |
| rediscover | 0.10 | 0.30 | 0.10 | 0.50 | 0.00 |

Это не «магия», а прозрачная формула: каждое слагаемое можно показать в UI.

### 7.5. Диверсификация

После сортировки по score:

1. Жадно берём лучший трек.
2. Для следующих кандидатов добавляем штраф:
   - тот же артист, что предыдущий: −0.15;
   - тот же альбом, что предыдущий: −0.08;
   - артист уже встречался `max_per_artist` раз: исключаем;
   - energy слишком близка к предыдущему треку: −0.03 (плавность).
3. Повторяем до `limit`.

Это даёт «плейлист», а не «топ-50 одного артиста». Для `party` и `workout`
`max_per_artist=1`, для `focus` — 3.

### 7.6. Стабильность и обновление

- `seed` по умолчанию = `YYYY-MM-DD + key`; подборка не меняется при каждом открытии
  страницы в течение дня.
- Кнопка «Обновить» передаёт новый `seed` (timestamp) — пользователь сам просит
  перемешать.
- После импорта/анализа кэш не нужен: генерация идёт на запрос. Если появятся
  задержки, добавляем in-memory TTL-кэш на 5 минут с инвалидацией по событию.

### 7.7. Подбор по времени суток

Прямое правило (MVP):

| Локальное время | Основной пресет |
|---|---|
| 05:00–10:59 | `morning` |
| 11:00–16:59 | `focus` (будни) / `commute` или `party` (выходные) |
| 17:00–21:59 | `evening` (будни) / `party` (пятница/суббота) |
| 22:00–04:59 | `night` |

`GET /api/smart-playlists` возвращает `suggestion` с `reason`:
«Сейчас 08:30, утро — начнём с мягкого плейлиста».

Дальше (фаза 5) добавляем обучение:

- для каждого трека считаем `bucket_affinity` по истории;
- для каждого пресета — среднюю пригодность его топ-кандидатов в текущем бакете;
- выбираем пресет с максимальной ожидаемой оценкой, но сохраняем exploration:
  раз в день или по кнопке «Другое» показываем альтернативу;
- пользователь может закрепить занятие на день (localStorage + настройка).

### 7.8. Холодный старт и деградация

Если `done < 20` или ни один трек не прошёл фильтры:

1. Ослабляем фильтры: сначала BPM, затем energy/valence, затем жанры.
2. Если признаков нет совсем — metadata-fallback:
   - жанровая семья из тегов;
   - длительность, `added_at`, `play_count`;
   - время суток → жанровый prior (утро: pop/folk/jazz; фокус: ambient/classical;
     тренировка: electronic/rock/hiphop; ночь: ambient/classical).
3. Ответ помечается `provisional: true`, UI показывает баннер
   «Анализ ещё идёт — подборка предварительная».
4. Пустой ответ — только если библиотека пуста; иначе 404/пустой список с понятным
   сообщением.

### 7.9. Сохранение как обычный плейлист

`POST /api/smart-playlists/:key/save`:

1. Генерирует текущий список с переданным контекстом.
2. `repo::playlists::create(...)`.
3. В одной транзакции добавляет треки в текущем порядке.
4. Возвращает `PlaylistSummary`; UI переходит на `/playlists/:id`.

Это важно: пользователь может «зафиксировать» подборку, а умный плейлист остаётся
динамическим.

---

## 8. HTTP API

Все ответы — JSON, ошибки — существующий `application/problem+json`.

| Метод | Путь | Назначение |
|---|---|---|
| GET | `/api/smart-playlists` | Список пресетов, suggestion, статус анализа |
| GET | `/api/smart-playlists/:key` | Сгенерировать плейлист по ключу и контексту |
| POST | `/api/smart-playlists/:key/save` | Сохранить как обычный плейлист |
| GET | `/api/tracks/:id/features` | Признаки трека + статус анализа |
| PATCH | `/api/tracks/:id/features` | Ручная правка BPM/energy/mood/жанра |
| GET | `/api/analysis/status` | Счётчики: total/done/pending/failed/skipped |
| POST | `/api/analysis/run` | Запустить/возобновить анализ |
| GET | `/api/analysis/jobs/:id` | Статус job |
| POST | `/api/analysis/jobs/:id/cancel` | Отмена |
| GET | `/api/events` | SSE: события `import` и `analysis` |

### 8.1. `GET /api/smart-playlists`

```json
{
  "suggestion": {
    "key": "morning",
    "title": "Утро",
    "reason": "Сейчас 08:30 — мягкий старт"
  },
  "presets": [
    {
      "key": "morning",
      "title": "Утро",
      "description": "Спокойное начало дня",
      "icon": "sunrise",
      "activities": ["wake_up"],
      "time_buckets": ["morning"],
      "available": true,
      "track_count": 42,
      "provisional": false
    }
  ],
  "analysis": {
    "status": "running",
    "total": 1000,
    "done": 350,
    "pending": 650,
    "failed": 2,
    "skipped": 3,
    "version": 1
  }
}
```

`track_count` — количество кандидатов после грубых фильтров, не гарантия полного
списка. Для UI достаточно.

### 8.2. `GET /api/smart-playlists/:key`

Query:

- `limit` — 20..200, default 50;
- `activity` — необязательный override;
- `at` — RFC3339 с offset, для тестов и «подобрать на вечер»;
- `seed` — для обновления/стабильности.

Response:

```json
{
  "key": "focus",
  "title": "Фокус",
  "description": "Инструментальное и ровное для работы",
  "context": {
    "time_bucket": "day",
    "activity": "focus",
    "local_hour": 14,
    "weekday": 0,
    "generated_at": "2026-12-07T14:00:00+03:00",
    "provisional": false
  },
  "tracks": [
    {
      "id": 17,
      "title": "Weightless",
      "artist_id": 5,
      "artist_name": "Marconi Union",
      "album_id": 9,
      "album_title": "Ambient Transmissions",
      "duration_ms": 481000,
      "track_no": 1,
      "disc_no": 1,
      "play_count": 4,
      "added_at": "2026-11-20T10:00:00Z",
      "match_score": 0.93,
      "reasons": ["Подходит по энергии", "96 BPM", "Спокойный темп"],
      "features": {
        "bpm": 96.0,
        "energy": 0.34,
        "valence": 0.41,
        "danceability": 0.22,
        "acousticness": 0.61,
        "instrumentalness": 0.78,
        "genre_family": "ambient",
        "mood_tags": ["calm", "focused"]
      }
    }
  ],
  "total_candidates": 180
}
```

Чтобы фронтенд мог отдать треки в существующий `PlayerState`, серверный DTO
`SmartTrack` использует `#[serde(flatten)] TrackView` + поля `match_score`,
`reasons`, `features`.

### 8.3. `POST /api/analysis/run`

```json
{
  "track_ids": [1, 2, 3],
  "force": false,
  "reason": "manual"
}
```

- `track_ids` пусто/нет → вся библиотека;
- `force=true` → сбрасывает `version=0`, `attempts=0`, `status='pending'` для
  выбранных треков (кроме `locked`);
- возвращает `202 + AnalysisJob`;
- если job уже идёт, возвращает текущий job и дописывает треки в pending.

### 8.4. `PATCH /api/tracks/:id/features`

```json
{
  "bpm": 128,
  "energy": 0.8,
  "valence": 0.6,
  "genre_family": "electronic",
  "mood_tags": ["party", "uplifting"],
  "activity_tags": ["workout"],
  "locked": true
}
```

Валидация диапазонов; `locked=true` защищает от перезаписи. UI: «Этот трек звучит
иначе» → правка. Это также лечит ошибки эвристик.

### 8.5. `mark_played`

Существующий `POST /api/tracks/:id/played` расширяется query-параметрами:

```
?playlist_id=12&smart_key=focus&source=smart
```

Сервер в `repo::history::mark_played`:

- вычисляет `local_hour`, `local_weekday`, `time_bucket` через `chrono::Local`;
- пишет `smart_key`, `source`;
- `listened_ms`/`completed` пока `NULL` (фаза 5 — отчёт о дослушивании).

---

## 9. Frontend

### 9.1. Маршруты

В `app/src/app.rs`:

```text
/smart              → SmartIndexPage (все пресеты + suggestion)
/smart/:key         → SmartPlaylistPage (сгенерированный список)
```

В шапку (`components/layout.rs`) добавляем пункт «Для вас» / «Умные» с иконкой.
Главная (`pages/home.rs`) получает секцию `SmartShelf` после «Недавних».

### 9.2. `SmartIndexPage`

- Заголовок «Умные плейлисты».
- Карточка «Сейчас»: suggestion по времени, кнопка Play, причина.
- Chips занятий: `Фокус`, `Тренировка`, `Дорога`, `Отдых`, `Вечеринка`, `Ночь`.
  Клик → переход на `/smart/:key` с сохранением выбора в localStorage.
- Сетка карточек пресетов: иконка, название, описание, число треков, Play.
- Прогресс анализа: `AnalysisProgress` (аналог `ImportProgress`), кнопки
  «Переанализировать», «Остановить».
- Если анализ не готов: баннер «Идёт анализ: 350 из 1000» и кнопка «Показать
  предварительные подборки».

### 9.3. `SmartPlaylistPage`

- Шапка: название, описание, бейджи контекста («Сейчас», «День», «Фокус»),
  `provisional`-баннер.
- Кнопки: Play, Shuffle, «Обновить», «Сохранить как плейлист», «Сменить занятие».
- Таблица треков:
  - `#`, обложка + название, артист, BPM, энергия (маленький бар), длительность;
  - клик по строке — играть с этой позиции;
  - иконка «?» → popover «Почему этот трек» со `reasons` и признаками;
  - меню трека — существующее (добавить в плейлист).
- Пустое состояние: «Пока мало данных — треки анализируются» + кнопка назад.
- Ошибка API: `PageError`.

Для проигрывания маппим `SmartTrack` в `TrackView` и вызываем
`player.play_context(tracks, index, true, QueueSource::Smart { key })`.

### 9.4. Состояние

`app/src/state.rs`:

```rust
pub enum QueueSource {
    Plain,
    Playlist(i64),
    Smart { key: String },
}
```

- `PlayerState` хранит `context_source`, а не только `context_playlist`;
- `play_context(..., source: QueueSource)`;
- `load_and_play` вызывает `api::mark_played(track_id, &source)`;
- существующие вызовы обновляются: альбом/артист/таблица → `QueueSource::Plain`,
  страница плейлиста → `QueueSource::Playlist(id)`.

`AnalysisStore`:

- подписка на SSE `analysis`;
- сигналы `status`, `job`, `last_error`;
- тост при завершении: «Анализ завершён: 980 треков, 20 пропущено»;
- `ImportStore` не ломаем: он остаётся отдельным.

`SmartStore` (опционально, если нужно разделить между Home и страницами):

- `index`, `selected_activity`, `current`, `loading`;
- методы `load_index()`, `load(key, refresh)`.

### 9.5. Главная

`SmartShelf`:

- 3–4 карточки: «Сейчас», «Фокус», «Тренировка», «Вечер»;
- обложка-плейсхолдер с иконкой (или первая обложка из ответа);
- Play запускает подборку;
- ссылка «Все умные плейлисты» → `/smart`.

Если библиотека пуста — секция не показывается.

### 9.6. Настройки

Добавить в существующее меню/диалог настроек (или на страницу `/tracks`):

- «Анализировать новые треки» (вкл/выкл);
- «Потоков анализа» (1–4, default 1);
- «Приостанавливать анализ при воспроизведении» (если реализуем сигнал от плеера);
- «Переанализировать библиотеку»;
- «Сбросить ручные правки признаков».

Настройки хранятся в существующей таблице `settings` с префиксом `analysis.`.

---

## 10. Файлы: что создать и что изменить

### 10.1. Новые файлы

```text
migrations/0004_track_analysis.sql
migrations/0005_analysis_jobs.sql
migrations/0006_listening_context.sql
migrations/0007_custom_smart_playlists.sql        # после MVP

model/src/analysis/mod.rs
model/src/analysis/decode.rs
model/src/analysis/dsp.rs
model/src/analysis/tempo.rs
model/src/analysis/key.rs
model/src/analysis/features.rs
model/src/analysis/genre.rs
model/src/analysis/classify.rs
model/src/analysis/manager.rs
model/src/analysis/event_bus.rs

model/src/repo/analysis.rs
model/src/repo/smart.rs
model/src/smart/mod.rs
model/src/smart/presets.rs
model/src/smart/score.rs
model/src/smart/diversity.rs
model/src/smart/context.rs

app/src/components/smart.rs
app/src/pages/smart.rs
```

### 10.2. Изменяемые файлы

```text
Cargo.toml                                  # workspace-зависимости
model/Cargo.toml                            # symphonia, rustfft, rubato, ebur128
model/src/lib.rs                            # pub mod analysis; pub mod smart;
model/src/models.rs                         # DTO анализа и умных плейлистов
model/src/repo/mod.rs                       # analysis, smart
model/src/repo/history.rs                   # локальный контекст, smart_key
model/src/importer/mod.rs                   # pending-строка, kick(), возврат id
model/src/importer/event_bus.rs             # при необходимости общий trait
server/src/app_state.rs                     # AnalysisManager
server/src/server_starter.rs                # создание анализа до импортёра
server/src/app_router/api_router.rs         # роуты, DTO, SSE
app/src/api.rs                              # клиентские DTO и вызовы
app/src/state.rs                            # QueueSource, AnalysisStore
app/src/app.rs                              # маршруты /smart
app/src/components/layout.rs                # пункт меню
app/src/components/mod.rs                   # pub mod smart;
app/src/pages/mod.rs                        # pub mod smart;
app/src/pages/home.rs                       # SmartShelf
app/src/pages/playlist.rs                   # QueueSource::Playlist
app/src/pages/album.rs                      # QueueSource::Plain
app/src/pages/artist.rs                     # QueueSource::Plain
app/src/components/table.rs                 # QueueSource::Plain
app/src/components/cards.rs                 # QueueSource
```

---

## 11. Этапы работ

### Фаза 0. Контракты и схема (1 день)

- [ ] Миграции `0004`–`0006`.
- [ ] DTO: `AnalysisJob`, `TrackFeatures`, `SmartPreset`, `SmartPlaylist`,
      `SmartTrack`, `SmartContext`.
- [ ] Пустые репозитории `analysis.rs`, `smart.rs`; компиляция.
- [ ] Тесты миграций: backfill создаёт `pending` для существующих треков.

**Готово, когда:** схема применяется на чистой и существующей БД, все треки имеют
строку `track_analysis`.

### Фаза 1. DSP и признаки (3–4 дня)

- [ ] `symphonia`-декодер: seek/фрагмент, downmix, ресемплинг.
- [ ] STFT, энергия, LUFS, спектральные признаки.
- [ ] Темп, хромаграмма, тональность.
- [ ] `valence`, `danceability`, `acousticness`, `instrumentalness`.
- [ ] Жанровые семьи, mood/activity tags.
- [ ] Синтетические тесты: клики 120 BPM, синус, аккорд, тишина.
- [ ] Замер скорости на 100 треках.

**Готово, когда:** на фикстурах BPM ±2, тональность стабильна, признаки в 0..1,
битые файлы не паникуют.

### Фаза 2. Фоновый анализ (2 дня)

- [ ] `AnalysisManager`, `claim_next`, ретраи, отмена.
- [ ] Сброс `running` при старте, backfill-job.
- [ ] Интеграция с импортом: pending-строка + `kick()`.
- [ ] SSE `analysis` + `AnalysisStore`.
- [ ] API `/analysis/status`, `/analysis/run`, `/analysis/jobs/:id`.
- [ ] Тест: импорт 3 файлов → job done → статусы корректны.

**Готово, когда:** после импорта анализ стартует автоматически, прогресс виден,
закрытие/открытие приложения продолжает очередь.

### Фаза 3. Движок подборок (2–3 дня)

- [ ] `TimeBucket`, `SmartContext`, пресеты.
- [ ] SQL-кандидаты с allowlisted-фильтрами.
- [ ] Скоринг, jitter, диверсификация.
- [ ] Холодный старт и ослабление фильтров.
- [ ] Сохранение как обычного плейлиста.
- [ ] Unit-тесты на синтетической БД.

**Готово, когда:** каждый пресет выдаёт непустой стабильный список на тестовой
библиотеке, `morning` и `night` заметно различаются по BPM/energy.

### Фаза 4. API и UI (2–3 дня)

- [ ] Роуты `/smart-playlists`, `/smart-playlists/:key`, `/save`.
- [ ] Клиентские DTO и методы в `app/src/api.rs`.
- [ ] `QueueSource` и `mark_played` с `smart_key`.
- [ ] `SmartIndexPage`, `SmartPlaylistPage`, `SmartShelf`.
- [ ] Объяснения «почему трек здесь», баннер provisional.
- [ ] Кнопки Play/Shuffle/Обновить/Сохранить.
- [ ] Адаптив, пустые состояния, ошибки.

**Готово, когда:** пользователь открывает `/smart`, играет подборку, видит
объяснения, сохраняет её как обычный плейлист.

### Фаза 5. История и обучение (2 дня)

- [ ] `mark_played` пишет локальный час/бакет/source/smart_key.
- [ ] `bucket_affinity` и `recent_penalty` реально влияют на выдачу.
- [ ] Suggestion по времени суток + правило выходных.
- [ ] Ручная правка признаков (`PATCH /tracks/:id/features`, `locked`).
- [ ] Переанализ по версии, «Переанализировать библиотеку».
- [ ] Опционально: отчёт `listened_ms/completed` из плеера.

**Готово, когда:** прослушивание утром повышает утренний приоритет трека;
повторный запуск не переанализирует `locked`; suggestion меняется с утром/ночью.

### Фаза 6. Кастомные умные плейлисты (2–3 дня, после MVP)

- [ ] Таблица `smart_playlists`, JSON-схема правил.
- [ ] Валидация правил в Rust.
- [ ] CRUD API + UI-конструктор.
- [ ] Предпросмотр и сохранение.
- [ ] Тесты на инъекции/некорректные диапазоны.

### Фаза 7. Полировка и приёмка (1–2 дня)

- [ ] Нагрузка: 5 000 треков, память, БД, отмена.
- [ ] Логи, graceful shutdown, сброс `running`.
- [ ] Проверка кодеков на Windows/Linux/macOS.
- [ ] Документация в `PLAN.md`/`README`.
- [ ] Ручной e2e-чеклист.

**Итого MVP:** ~10–13 рабочих дней. С кастомными правилами и ML-полировкой —
~15–18 дней.

---

## 12. Тестирование

### 12.1. Unit (model)

- `tempo`: синтетические клики 60/90/120/128/174 BPM; half/double-коррекция.
- `key`: аккорды C-dur, A-moll, хроматическая гамма.
- `features`: тишина → energy≈0; белый шум → высокая flatness; синус → низкая.
- `genre`: алиасы, русские теги, несколько жанров, `unknown`.
- `classify`: границы mood/activity.
- `score`: пустая история, холодный старт, `recent_penalty`, `max_per_artist`.
- `diversity`: нет двух одинаковых артистов подряд; при одном артисте список не
  обрывается.
- `context`: время 04:59/05:00/11:00/17:00/22:00, выходные.

### 12.2. Integration (model/server)

- Миграции на чистой и заполненной БД.
- Импорт 3 файлов → `track_analysis` pending → job done.
- `claim_next` не выдаёт одну строку двум воркерам (эмуляция).
- Ретраи: файл с ошибкой → `failed` после 3 попыток, job не падает.
- `skipped` для неподдерживаемого кодека.
- `POST /api/analysis/run` идемпотентен при активном job.
- `GET /api/smart-playlists/:key`: 200, корректные поля, `provisional`.
- `PATCH /features`: валидация, `locked` защищает от переанализа.
- `POST /save`: создаёт обычный плейлист с тем же порядком.
- SSE: приходит `event: analysis`.

### 12.3. Frontend

- Чистые функции: форматирование BPM/energy, построение reasons, маппинг
  `SmartTrack → TrackView`.
- Компонентные тесты (если появятся) — не обязательны для MVP; основная проверка
  ручная.

### 12.4. E2E (ручной чеклист)

1. Импортировать папку с 20 треками (mp3/flac/ogg/wav).
2. Дождаться `done`, проверить прогресс и тост.
3. Открыть `/smart`: suggestion соответствует времени.
4. Запустить «Утро», затем «Тренировка»: BPM/energy заметно отличаются.
5. Проверить объяснение трека.
6. Сохранить подборку как плейлист — треки на месте.
7. Прослушать 2–3 трека; перезагрузить приложение; история сохранилась.
8. Перезапустить приложение во время анализа — job продолжился.
9. Отменить анализ — job `canceled`, pending остались.
10. «Переанализировать библиотеку» — job стартует, `locked` не затронут.
11. Проверить пустую библиотеку и библиотеку без анализа.

### 12.5. Производительность

Цели:

- анализ одного трека (120-секундный фрагмент): ≤ 1.5–3 с на CPU ноутбука;
- 1 000 треков: 30–60 минут при 1 воркере (зависит от длины/кодека);
- генерация плейлиста на 10 000 треков: ≤ 150 мс p95;
- рост БД: < 3 МБ на 10 000 треков (без учёта истории);
- UI не блокируется, память анализа < 200 МБ на воркер.

Если цель по времени не достигается — уменьшить окно до 90 секунд, декодировать
только выбранные фрагменты через seek, увеличить число воркеров.

---

## 13. Риски и меры

| Риск | Мера |
|---|---|
| Эвристики настроения/инструментальности ошибаются | Показывать confidence, давать ручную правку, не прятать формулу, fallback по жанру. |
| CPU/батарея при анализе 5 000 треков | 1 воркер по умолчанию, фрагмент 120 с, `spawn_blocking`, пауза/отмена, настраиваемые воркеры. |
| Opus/WMA не декодируются symphonia | `skipped` с причиной; счётчик в UI; позже — опциональный транскодинг через ffmpeg. |
| Тяжёлый первый запуск после миграции | `INSERT ... SELECT` в миграции, фоновая очередь, не блокировать UI; показывать прогресс. |
| Слишком долгий анализ после импорта | Разрешить пользоваться metadata-fallback; не ждать анализ для открытия `/smart`. |
| Обратная связь зацикливается на популярных треках | Диверсификация, `recent_penalty`, novelty, exploration-доля, лимит на артиста. |
| Часовой пояс/перелёты | Хранить локальный контекст на момент прослушивания; suggestion считать по текущему `chrono::Local`. |
| SQL-инъекции в кастомных правилах | Только whitelisted-поля и bind-параметры; JSON валидируется до SQL. |
| Расхождение версий признаков | `ANALYSIS_VERSION`, фоновый переанализ, `locked` для ручных правок. |
| Приложение закрыли во время анализа | `running → pending` при старте, job пересоздаётся/подхватывается. |
| Дубликаты треков | Существующий `file_hash` + `ON CONFLICT`; анализ только для вставленных. |
| Огромная история прослушиваний | Индексы по `(time_bucket, track_id, played_at)`; при необходимости — материализованная `track_listen_stats`. |
| Лицензии | Только MIT/Apache-зависимости; без `bliss-audio` (GPL) и ffmpeg. |

---

## 14. Критерии приёмки

- [ ] Импорт автоматически ставит новые треки в очередь анализа.
- [ ] Существующая библиотека анализируется после обновления (backfill).
- [ ] Прогресс анализа виден, job можно отменить; после перезапуска он продолжается.
- [ ] Неподдерживаемые файлы помечаются `skipped` и не ломают job.
- [ ] У трека в БД есть BPM, тональность, energy, valence, danceability,
      acousticness, instrumentalness, жанровая семья, mood/activity tags.
- [ ] `/smart` показывает suggestion по времени суток и список пресетов.
- [ ] Каждый пресет генерирует стабильный список; «Обновить» меняет seed.
- [ ] Утро/фокус/тренировка/ночь заметно различаются по признакам.
- [ ] Пользователь видит, почему трек попал в подборку.
- [ ] Подборка играется существующим плеером; история пишется с `smart_key`.
- [ ] Можно сохранить подборку как обычный плейлист.
- [ ] При неготовом анализе работает metadata-fallback с пометкой `provisional`.
- [ ] Ручная правка признаков не затирается переанализом (`locked`).
- [ ] Все запросы локальные, сетевых вызовов нет.
- [ ] `cargo fmt`, `cargo clippy --workspace --all-targets -- -D warnings`,
      `cargo test --workspace` проходят.

---

## 15. Порядок PR

1. **PR 1 — schema + DTO.** Миграции, модели, пустые репозитории, тесты миграций.
2. **PR 2 — DSP.** Декодер, признаки, tempo/key, genre, синтетические тесты.
3. **PR 3 — analysis manager.** Очередь, воркеры, retries, import hook, SSE, API.
4. **PR 4 — smart engine.** Пресеты, SQL-кандидаты, скоринг, диверсификация, тесты.
5. **PR 5 — API + UI.** Роуты, страницы, карточки, плеер, `QueueSource`.
6. **PR 6 — history + learning.** Локальный контекст, bucket affinity, suggestion,
   ручные правки.
7. **PR 7 — optional custom rules / polish.** Конструктор, нагрузка, документация.

---

## 16. Открытые решения (рекомендации)

| Вопрос | Рекомендация |
|---|---|
| DSP или ML для mood? | Начать с DSP + жанровых prior; ML добавить позже как `ANALYSIS_VERSION=2`, не меняя API. |
| Нужен ли пользовательский конструктор в MVP? | Нет; сначала встроенные пресеты и сохранение в статический плейлист. |
| Учитывать ли пропуски/дослушивание сразу? | Достаточно `mark_played` + локального времени; `completed/skipped` — фаза 5. |
| Хранить ли сгенерированные треки? | Нет, генерировать на запрос; сохранять только по кнопке «Сохранить как плейлист». |
| Считать ли анализ при активном воспроизведении? | По умолчанию 1 воркер; пауза при воспроизведении — настройка, если появятся жалобы. |
