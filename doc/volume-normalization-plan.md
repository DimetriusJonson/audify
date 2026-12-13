# План реализации нормализации громкости (ReplayGain, как в VLC)

## Цель
- Выравнивать громкость треков при воспроизведении: тихие — поднять, громкие — опустить,
  чтобы переключение между треками не требовало крутить ползунок.
- Пользователь задаёт в настройках **целевой уровень (коэффициент)** и **поправку (preamp)**;
  итоговая громкость трека считается от измеренной громкости самого трека.
- Поведение по мотивам VLC ReplayGain:
  - режим `Off | Track | Album`;
  - целевой уровень (в VLC это «Default gain», по умолчанию 89 dB SPL ≈ −18 LUFS);
  - preamp — пользовательский коэффициент в dB;
  - защита от клиппинга («Avoid clipping» / peak protection).
- Ничего не менять в очереди, `mark_played`, стриминге и обычном play/pause/seek.

## Как это работает

Измеренная громкость уже есть в БД: `track_analysis.loudness_lufs` считается фоновым
анализом через `ebur128` (`model/src/analysis/features.rs`, функция `loudness`).
Нормализация — это усиление на выходе плеера:

```
gain_db   = clamp(target_lufs - track_lufs + preamp_db, -GAIN_MAX_DB, +GAIN_MAX_DB)
norm_gain = 10^(gain_db / 20)
```

- `target_lufs` — целевой уровень, который выбирает пользователь (например −18 LUFS).
- `track_lufs` — интегрированная громкость трека из `track_analysis.loudness_lufs`.
- `preamp_db` — «коэффициент» из настроек: общая поправка ±12 dB на вкус.
- `GAIN_MAX_DB = 24` — предохранитель от экстремальных значений.
- Если `loudness_lufs` нет (трек ещё не проанализирован или кодек пропущен) — `gain_db = 0`,
  трек играет как раньше; в UI можно показать «нет данных анализа».
- Громкость ползунка пользователя (`<audio>.volume`) остаётся как есть и умножается поверх
  нормализации: `итог = volume × norm_gain`. Относительное выравнивание между треками
  сохраняется на любой громкости.

Защита от клиппинга:
- **MVP:** после `norm_gain` в графе стоит `DynamicsCompressorNode` в режиме лимитера
  (threshold ≈ −1 dBFS, knee 0, ratio 20, attack 3 ms, release 250 ms). При выключенной
  защите узел нейтрален (`ratio = 1`), граф не перестраивается.
- **Фаза 2 (точнее, как в VLC):** хранить измеренный пик трека и ограничивать буст
  `gain_db ≤ −1.0 − peak_dbfs`; лимитер остаётся страховкой.

## Текущее состояние и точки интеграции

| Что | Где |
|---|---|
| Громкость трека уже считается | `model/src/analysis/features.rs` (`loudness`, `Features.loudness_lufs`) |
| Хранится в БД | `migrations/0004_track_analysis.sql` (`loudness_lufs REAL`) |
| Ручки features | `GET /api/tracks/:id/features` → `TrackFeatures` (`model/src/models.rs`) |
| DTO трека для очереди | `model/src/models.rs` (`TrackView`, `TRACK_VIEW_COLUMNS`) |
| SQL выборки треков | `model/src/repo/library.rs`, `repo/playlists.rs`, `repo/smart.rs` |
| Кандидаты умных подборок | `model/src/repo/smart.rs` (`Candidate` уже содержит `loudness_lufs`) |
| DTO во фронтенде | `app/src/api.rs` (`TrackView`) |
| Аудио-граф и настройки плеера | `app/src/state.rs` (`PlayerState`) |
| Панель плеера | `app/src/components/player.rs` |
| Страница настроек | `app/src/pages/settings.rs`, `app/src/app.rs` (проброс стора) |
| Хранение настроек | таблица `settings` + `model/src/repo/settings.rs`, `GET/PUT /api/settings` |
| Прецедент по объёму работ | `doc/equalizer-plan.md` |

## 1. Отдать громкость трека во фронтенд

`TrackView` — единый DTO очереди, поэтому достаточно расширить его, а не делать запрос
к `/features` на каждый переход трека.

- `model/src/models.rs`:
  - в `TrackView` добавить `pub loudness_lufs: Option<f64>`;
  - в `TRACK_VIEW_COLUMNS` добавить коррелированный подзапрос (миграция не нужна —
    колонка уже есть):
    ```sql
    (SELECT ta.loudness_lufs FROM track_analysis ta
      WHERE ta.track_id = t.id AND ta.status = 'done') AS loudness_lufs
    ```
- `model/src/repo/smart.rs`:
  - из `candidates_sql` убрать `ta.loudness_lufs` из списка `SELECT` (он теперь приходит
    из `TRACK_VIEW_COLUMNS`), иначе в строке будет два одинаковых алиаса; фильтры
    `ta.loudness_lufs` в `WHERE` не трогать;
  - `Candidate` уже содержит `loudness_lufs` — маппинг не меняется.
- `model/src/smart/mod.rs` (`track_view`): `loudness_lufs: c.loudness_lufs`.
- `model/src/smart/score.rs`, `smart/diversity.rs`, тесты: обновить конструкторы
  `TrackView`/`Candidate` под новое поле.
- `app/src/api.rs`: в `TrackView` добавить
  ```rust
  #[serde(default)]
  pub loudness_lufs: Option<f64>,
  ```
- Опционально: индикатор «нет анализа» и ленивая постановка в очередь
  `POST /api/analysis/run` для треков без `loudness_lufs` (сейчас анализ и так
  запускается после импорта — `model/src/importer/mod.rs`).

Замечание по точности: `loudness_lufs` измеряется на окне до 120 с (skip ~17.5%,
`model/src/analysis/decode.rs`) после downmix в моно; для нормализации этого достаточно,
но для длинных/контрастных треков возможна погрешность.

## 2. Настройки

### Ключи

| localStorage | settings API | Значение |
|---|---|---|
| `audify.player.normalize.enabled` | `player.normalize.enabled` | `1`/`0` |
| `audify.player.normalize.mode` | `player.normalize.mode` | `track`/`album` (фаза 2) |
| `audify.player.normalize.target` | `player.normalize.target` | целевой уровень, LUFS |
| `audify.player.normalize.preamp` | `player.normalize.preamp` | коэффициент, dB |
| `audify.player.normalize.avoidClipping` | `player.normalize.avoid_clipping` | `1`/`0` |

### Значения по умолчанию и валидация

- `enabled = false` — фича выключена, поведение плеера не меняется.
- `target_lufs = -18.0` (аналог ReplayGain 89 dB), диапазон `-23.0..=-14.0`, шаг 0.5.
- `preamp_db = 0.0`, диапазон `-12.0..=12.0`, шаг 0.5.
- `avoid_clipping = true`.
- `GAIN_MAX_DB = 24.0`, `GAIN_MIN_DB = -24.0`.
- Парсить как EQ: отклонять `NaN`/`inf`, зажимать в диапазон.

### UI

Новая вкладка «Звук» на `/settings` (рядом с «Общая»/«Метаданные»):

- переключатель «Нормализация громкости»;
- селект режима: «По треку» (MVP), позже «По альбому»;
- слайдер «Целевой уровень», LUFS (`−23…−14`, подпись «тише ← → громче»);
- слайдер «Коэффициент (preamp)», dB (`−12…+12`);
- переключатель «Защита от клиппинга»;
- строка-статус: для текущего трека показать `track_lufs` и рассчитанный `gain_db`
  (или «нет данных анализа»).

Точки изменений:
- `app/src/pages/settings.rs`: добавить `SettingsTab::Audio`, вкладку в `TABS`,
  секцию `PlaybackSection` (новый файл `app/src/components/playback_settings.rs`,
  регистрация в `app/src/components/mod.rs`).
- `app/src/app.rs`: в `SettingsPageView` передать `player=s.player`; добавить поле
  в аргументы `SettingsPage`.
- Секция работает через методы `PlayerState` (см. ниже), а не напрямую через
  `api::put_settings`, чтобы граф и localStorage обновлялись мгновенно.
- Опционально в `PlayerPanel` рядом с EQ/громкостью: маленький индикатор/тумблер
  нормализации (тот же стиль активной кнопки, что у shuffle/repeat).

## 3. Состояние плеера

`app/src/state.rs`, `PlayerState`:

```rust
pub normalize_enabled: RwSignal<bool>,
pub normalize_mode: RwSignal<NormalizeMode>,   // Track | Album
pub normalize_target_lufs: RwSignal<f64>,
pub normalize_preamp_db: RwSignal<f64>,
pub normalize_avoid_clipping: RwSignal<bool>,
// Web Audio: добавляется к существующему графу EQ.
norm_gain: OnceLock<SendWrapper<web_sys::GainNode>>,
norm_limiter: OnceLock<SendWrapper<web_sys::DynamicsCompressorNode>>,
```

`NormalizeMode` — по образцу `RepeatMode` (`Track` по умолчанию, `Album` в фазе 2).

Методы (все вызывают `apply_normalization()` + `persist()`):

- `toggle_normalize_enabled()`;
- `set_normalize_target(lufs: f64)`;
- `set_normalize_preamp(db: f64)`;
- `set_normalize_avoid_clipping(on: bool)`;
- `set_normalize_mode(mode: NormalizeMode)` (фаза 2);
- `current_gain_db() -> Option<f64>` — для UI и применения;
- чистая функция `normalize_gain_db(target, track_lufs, preamp, peak)` — вынести рядом
  с `db_to_linear`, чтобы покрыть unit-тестами.

Персистентность:
- `PlayerState::new()`: читать localStorage с валидацией (как EQ);
- `PlayerState::install()`: применить значения из `GET /api/settings` поверх localStorage,
  затем `ensure_audio_graph()` + `apply_normalization()` (настройки приходят асинхронно,
  элемент и граф к этому моменту могут уже существовать);
- `persist()`: добавить ключи в обе карты (localStorage + `api::put_settings`).

## 4. Аудио-граф

Сейчас граф строится только при включённом EQ (`ensure_eq_graph`, `apply_eq`).
Нормализация должна работать независимо, поэтому:

- переименовать `ensure_eq_graph` → `ensure_audio_graph` и строить его, если
  `eq_enabled || normalize_enabled`; вызовы: `install`, `ensure_audio`,
  `toggle_eq_enabled`, `toggle_normalize_enabled`, `load_and_play`, `ended`/repeat;
- цепочка:
  ```
  source -> norm_gain -> norm_limiter -> eq_preamp -> biquad×10 -> destination
  ```
  При выключенном EQ `eq_preamp = 1.0`, полосы `0 dB`; при выключенной нормализации
  `norm_gain = 1.0`. Пересоздавать граф при переключении не нужно.
- новый `apply_normalization()`:
  - взять текущий трек (`self.current().get_untracked()`);
  - если включено и `loudness_lufs` есть — посчитать `gain_db` и выставить
    `norm_gain.gain().set_value(linear)`;
  - иначе `1.0`;
  - лимитер: при `avoid_clipping` — боевые параметры, иначе нейтральные
    (`threshold = 0`, `knee = 0`, `ratio = 1`).
- вызовы `apply_normalization()`:
  - после `audio.set_src(...)` в `load_and_play` (до `play()`), чтобы новый трек стартовал
    уже с нужным усилением;
  - после создания элемента в `ensure_audio`;
  - при изменении настроек/тумблера.
- Если Web Audio недоступен/не создался: нормализация просто не применяется
  (не ломать базовое воспроизведение). Опционально — для `gain_db < 0` можно
  применять ослабление через `audio.volume`, но это смешивается с пользовательской
  громкостью; в MVP не делаем.
- `<audio>.volume` не трогаем: он по-прежнему отвечает за громкость пользователя и mute.

Cargo: в `[workspace.dependencies].web-sys.features` добавить
`DynamicsCompressorNode` (остальные Web Audio фичи уже есть).

## 5. Режим «по альбому» (фаза 2)

- В `TrackView` добавить `album_loudness_lufs: Option<f64>` — коррелированный подзапрос:
  ```sql
  (SELECT AVG(ta2.loudness_lufs)
     FROM track_analysis ta2
     JOIN tracks t2 ON t2.id = ta2.track_id
    WHERE t2.album_id = t.album_id AND ta2.status = 'done'
      AND t.album_id IS NOT NULL) AS album_loudness_lufs
  ```
- В расчёте `track_lufs` выбирать `album_loudness_lufs` при `mode == Album`
  (fallback на трек, если альбомной нет).
- Подпись в UI: «По альбому (одинаковая поправка на весь альбом)».

## 6. Точная защита от клиппинга (фаза 2)

- Миграция `migrations/0016_track_peak.sql`:
  `ALTER TABLE track_analysis ADD COLUMN sample_peak_dbfs REAL;`
- `model/src/analysis/features.rs`: в `loudness()` добавить `Mode::SAMPLE_PEAK`,
  вернуть пик (`20·log10(sample_peak)`), положить в `Features.sample_peak_dbfs`
  (считать по `audio.samples` до `preprocess`, чтобы фейды не занижали пик).
- Пробросить поле через `save_result` (`model/src/repo/analysis.rs`),
  `TrackFeatures`, `model/src/analysis/manager.rs`; поднять `ANALYSIS_VERSION`.
- В расчёте: при `avoid_clipping` и известном пике
  `gain_db = min(gain_db, -1.0 - peak_dbfs)`.
- Пока пика нет (старые строки) — работает лимитер из MVP.
- Ограничение: анализ идёт по моно-даунмиксу, поэтому пик приблизительный
  (безопасный запас 1–3 dB); лимитер остаётся финальной страховкой.

## 7. Порядок реализации

1. `model`: добавить `loudness_lufs` в `TrackView`/`TRACK_VIEW_COLUMNS`, поправить
   `smart`-запрос и конструкторы; прогнать тесты `model`.
2. `app/src/api.rs`: поле в `TrackView` (`serde(default)`).
3. `app/src/state.rs`: `NormalizeMode`, поля, `new()`/`install()`/`persist()`,
   чистая функция расчёта `gain_db`.
4. `app/src/state.rs`: переименовать/расширить граф (`norm_gain`, `norm_limiter`),
   `apply_normalization()`, вызовы из `load_and_play`/`ensure_audio`/тумблеров.
5. `Cargo.toml`: web-sys feature `DynamicsCompressorNode`.
6. UI настроек: вкладка «Звук» + `PlaybackSection`, проброс `player` из `app.rs`.
7. (Опционально) индикатор в `PlayerPanel`.
8. Фаза 2: album mode, `sample_peak_dbfs` + миграция + версия анализа.

## 8. Тестирование и критерии приёмки

Автотесты:
- unit-тесты `normalize_gain_db`: тихий/громкий трек, `None`, клиппинг preamp,
  границы `±24 dB`, отсутствие `NaN`;
- `model/tests/repos.rs` или `model/tests/analysis.rs`: `TrackView` из
  `library::tracks`/`playlist`/`album` содержит `loudness_lufs` после записи
  `track_analysis` со статусом `done`;
- `model/tests/smart.rs`: трек из умной подборки несёт `loudness_lufs`;
- `server/tests/api_router.rs`: `GET /api/tracks` отдаёт поле (проверка контракта);
- сборка wasm: `cargo check -p app --target wasm32-unknown-unknown`.

Ручная проверка:
- нормализация выключена → звук и поведение не отличаются от текущих;
- включение на треке с `loudness_lufs` меняет громкость без перезапуска;
- переход между тихим и громким треком даёт сопоставимую громкость;
- preamp двигает общий уровень вверх/вниз, target — базу;
- «защита от клиппинга» убирает искажения на громких бустах;
- трек без анализа играет без изменений, UI показывает «нет данных»;
- настройки переживают перезагрузку (localStorage + `settings`);
- EQ и нормализация работают одновременно (граф общий, значения не конфликтуют);
- play/pause/next/prev/seek/volume/shuffle/repeat не регрессируют.

## 9. Риски и примечания

- `MediaElementAudioSourceNode` создаётся один раз на элемент — граф должен строиться
  лениво и с guard (`OnceLock`), как сейчас у EQ.
- `AudioContext` может быть suspended до жеста — `resume_audio_ctx()` уже вызывается
  перед воспроизведением; его не убирать.
- Звук идёт через Web Audio только когда включён EQ или нормализация. Если оба выключены,
  `<audio>` играет напрямую — это надо сохранить.
- `loudness_lufs` считается по 120-секундному окну с пропуском интро; для треков с
  длинной тишиной/резкой динамикой возможна неточность. Это приемлемо для ReplayGain-
  подобного выравнивания; точный замер всего файла — отдельная задача.
- Моно-даунмикс занижает/искажает пик стерео; отсюда запас и лимитер.
- Кодеки, помеченные `skipped` (`opus`, `wma`, …), остаются без нормализации.
- Коррелированный подзапрос в `TRACK_VIEW_COLUMNS` добавляет работу к каждой выборке
  треков; для локальной SQLite-библиотеки это незначительно, но стоит проверить
  на большой библиотеке.
- Не путать «коэффициент» и «целевой уровень» в UI: целевой уровень задаёт базу
  нормализации, preamp — общий сдвиг (аналог громкости, но в тракте нормализации).
