# План: пер-трековая нормализация для плейлистов и общий сдвиг для альбомов

## Цель

Изменить автоматический выбор опорного уровня нормализации громкости:

- **Альбом** (`QueueSource::Album`) — общая поправка по среднему громкости альбома
  (`album_integrated_lufs`) и максимуму истинного пика альбома
  (`album_true_peak_dbtp`), чтобы не ломать переходы между песнями одного альбома.
- **Плейлист, умная подборка, случайный порядок, библиотека, артист, главная** —
  поправка **каждого трека отдельно** по его `integrated_lufs` и `true_peak_dbtp`
  (`Track gain`).
- Для разнородного плейлиста или перемешанной очереди это даёт каждому треку
  предсказуемый уровень `target − track.integrated_lufs`, а не одну общую поправку
  от среднего по очереди.
- Сервер, БД, миграции и формат `TrackView` не меняются: все нужные поля уже есть.

Это отменяет прежнюю семантику «Playlist = одна опорная точка на всю очередь» из
`doc/volume-normalization-plan.md` §10.3 и `doc/spotify-normalization-plan.md` §5.2.

---

## 1. Текущее состояние (что именно не соответствует)

Сейчас в `app/src/state.rs`:

- `NormalizeMode` имеет три варианта: `Track`, `Album`, `Playlist`.
- `effective_mode(QueueSource)`:
  - `Album(_)` → `Album`;
  - `Playlist(_) | Smart(_)` → `Playlist`;
  - `Plain | Artist(_) | Home` → `Track`.
- `queue_loudness_lufs(&original_queue)` считает среднее `integrated_lufs` по всей
  очереди.
- `reference_lufs(mode, track_lufs, album_lufs, queue_lufs)`:
  - `Track` → `track_lufs`;
  - `Album` → `album_lufs.or(queue_lufs).or(track_lufs)`;
  - `Playlist` → `queue_lufs.or(track_lufs)`.
- `push_normalization()` и `normalize_reference_lufs()` передают среднее очереди
  для режима `Playlist`, поэтому все треки одного плейлиста/умной подборки получают
  одинаковую коррекцию (например, постоянно `−4.8 дБ`).
- `NormalizationStatus` показывает `По плейлисту` через
  `settings_normalize_playlist`.

---

## 2. Целевое поведение

| Контекст запуска (`QueueSource`) | Режим | Опорный LUFS | Потолок true peak |
|---|---|---|---|
| `Album(_)` | `Album` | `album_integrated_lufs`, иначе `track.integrated_lufs` | `album_true_peak_dbtp`, иначе `track.true_peak_dbtp` |
| `Playlist(_)` | `Track` | `track.integrated_lufs` | `track.true_peak_dbtp` |
| `Smart(_)` | `Track` | `track.integrated_lufs` | `track.true_peak_dbtp` |
| `Plain` | `Track` | `track.integrated_lufs` | `track.true_peak_dbtp` |
| `Artist(_)` | `Track` | `track.integrated_lufs` | `track.true_peak_dbtp` |
| `Home` | `Track` | `track.integrated_lufs` | `track.true_peak_dbtp` |

Правила:

1. Формула громкости остаётся прежней (`spotify_gain_db`: `target − reference + preamp`,
   отрицательная коррекция применяется полностью, положительная ограничена
   `−1 dBTP` при включённой защите от клиппинга, fuse `±24 дБ`).
2. Режим по-прежнему выводится только из `QueueSource`, а не из настройки
   `player.normalize.mode`.
3. `Album` остаётся единственным режимом с общей поправкой; шафл очереди не меняет
   режим и опорный уровень.
4. Для плейлиста/умной подборки при отсутствии анализа у текущего трека коррекция не
   применяется к нему (нейтральный gain), но остальные треки корректируются по себе.
5. При смене трека в плейлисте gain и потолок true peak пересчитываются для нового
   трека; в альбоме — остаются общими для альбома.

---

## 3. Изменения в `app/src/state.rs`

### 3.1 Упростить `NormalizeMode`

Удалить вариант `Playlist` и оставить два режима:

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum NormalizeMode {
    /// Трек корректируется по собственному `integrated_lufs` / `true_peak_dbtp`.
    #[default]
    Track,
    /// Все треки альбома получают общую поправку по среднему альбома.
    Album,
}
```

Обновить:

- `normalize_label`: только `Track` и `Album`; удалить ветку с
  `settings_normalize_playlist`.
- `effective_mode`:

```rust
pub fn effective_mode(source: &QueueSource) -> NormalizeMode {
    match source {
        QueueSource::Album(_) => NormalizeMode::Album,
        QueueSource::Playlist(_)
        | QueueSource::Smart(_)
        | QueueSource::Plain
        | QueueSource::Artist(_)
        | QueueSource::Home => NormalizeMode::Track,
    }
}
```

### 3.2 Удалить среднее очереди

- Удалить `queue_loudness_lufs` — после изменения режимов у функции не остаётся
  потребителей; держать мёртвый код и вводить в заблуждение не нужно.
- Упростить `reference_lufs`:

```rust
/// Опорный уровень: Album — среднее альбома с fallback на сам трек,
/// Track — собственный уровень трека.
pub fn reference_lufs(
    mode: NormalizeMode,
    track_lufs: Option<f64>,
    album_lufs: Option<f64>,
) -> Option<f64> {
    match mode {
        NormalizeMode::Track => track_lufs,
        NormalizeMode::Album => album_lufs.or(track_lufs),
    }
}
```

Убедиться, что значения `None`/`NaN`/`inf` по-прежнему отсеиваются: `reference_lufs`
возвращает вход, а `spotify_gain_db` фильтрует нефинитные значения.

### 3.3 Обновить `normalize_reference_lufs`

В `PlayerState::normalize_reference_lufs`:

- убрать чтение `self.original_queue.get()` и вызов `queue_loudness_lufs`;
- вызывать `reference_lufs(mode, track_lufs, album_lufs)`.

Это также убирает лишнюю реактивную зависимость строки статуса от `original_queue`.

### 3.4 Обновить `normalize_true_peak_dbtp`

Оставить выбор потолка по режиму:

```rust
match self.normalize_effective_mode() {
    NormalizeMode::Album => t.album_true_peak_dbtp.or(t.true_peak_dbtp),
    NormalizeMode::Track => t.true_peak_dbtp,
}
```

Для плейлистов/умных подборок/библиотеки всегда используется `track.true_peak_dbtp`.

### 3.5 Обновить `push_normalization`

- Удалить вычисление `queue_lufs` и передачу его в `reference_lufs`.
- Оставить единый выбор `(lufs, peak)` по двум режимам:

```rust
let (lufs, peak) = match mode {
    NormalizeMode::Album => (
        reference_lufs(mode, track.integrated_lufs, track.album_integrated_lufs),
        track.album_true_peak_dbtp.or(track.true_peak_dbtp),
    ),
    NormalizeMode::Track => (track.integrated_lufs, track.true_peak_dbtp),
};
let gain_db = spotify_gain_db(
    self.normalize_target_lufs.get_untracked(),
    lufs,
    self.normalize_preamp_db.get_untracked(),
    if avoid_clipping { peak } else { None },
    avoid_clipping,
);
```

- Логика `norm_gain_db`, `set_norm_gain`, `db_to_linear`, сглаживания и
  `apply_normalization_immediate()` не меняется.

### 3.6 Обновить эффект в `install`

В `Effect::new` для пересчёта нормализации остаются зависимости от:

- `st.current().get()` — смена текущего трека;
- `st.context_source.get()` — смена контекста (альбом ↔ трек).

Чтение `st.original_queue.get()` для нормализации больше не нужно и удаляется.
`original_queue` остаётся в состоянии для shuffle/повторного включения шафла.

### 3.7 Комментарии и документация в коде

Обновить комментарии, которые сейчас описывают очередь как опорный уровень:

- doc-комментарии `NormalizeMode`, `reference_lufs`, `PlayerState::normalize_reference_lufs`,
  `normalize_true_peak_dbtp`, `push_normalization`;
- комментарий в `install` про «playlist launch corrects towards the queue mean».

---

## 4. UI и локализация

### 4.1 `app/src/components/playback_settings.rs`

Логика компонента не меняется: он уже читает `normalize_effective_mode()`,
`normalize_reference_lufs()`, `normalize_true_peak_dbtp()` и `norm_gain_db`.
После упрощения `NormalizeMode` статус для плейлиста автоматически покажет
`По треку: опорный уровень <LUFS трека> ...`.

### 4.2 `app/locales/ru.json` и `app/locales/en.json`

- Удалить ключ `settings_normalize_playlist` из обоих файлов (он больше не
  используется).
- Обновить `settings_normalize_auto_hint`:
  - ru: «Режим выбирается автоматически: для альбома — общая поправка по альбому,
    для остального (плейлисты, умные подборки, библиотека) — по каждому треку.»
  - en: «The mode is picked automatically: an album gets one shared album-wide
    correction, everything else (playlists, smart playlists, library) is normalized
    per track.»
- `settings_normalize_track` / `settings_normalize_album` оставить.
- Проверить parity-тест ключей/плейсхолдеров в `app/src/lib.rs`.

---

## 5. Документация

Добавить пометку о новом поведении/ссылку на этот план:

- `doc/spotify-normalization-plan.md` §5.2 — заменить описание
  `Playlist`/`Smart` на пер-трековый `Track` gain и убрать упоминание среднего
  очереди из fallback альбома.
- `doc/volume-normalization-plan.md` §10.3 — отметить, что семантика Playlist
  изменена: плейлист/умная подборка теперь нормализуются по каждому треку.
- Этот файл `doc/playlist-track-normalization-plan.md` — источник истины для
  изменения.

---

## 6. Тесты (`app/src/state.rs`, модуль `normalize_tests`)

Обновить/добавить юнит-тесты без DOM:

1. **`effective_mode_follows_the_launch_context`**
   - `QueueSource::Album(7)` → `NormalizeMode::Album`;
   - `Playlist(7)`, `Smart(...)`, `Plain`, `Artist(7)`, `Home`, `default()` →
     `NormalizeMode::Track`.
2. **Удалить тест `queue_loudness_averages_only_the_measured_tracks`** вместе с
   функцией `queue_loudness_lufs` (или заменить на тест, что плейлист не усредняет
   очередь).
3. **`album_mode_targets_the_album_mean_with_fallbacks`**
   - `Album`: есть альбомный LUFS → он;
   - альбомного нет → `track_lufs`;
   - обоих нет → `None`;
   - `Track`: всегда только `track_lufs`, альбомный игнорируется.
4. **`playlist_tracks_use_their_own_loudness`**
   - два трека с разными `integrated_lufs` дают разные `spotify_gain_db` при
     `NormalizeMode::Track`;
   - отсутствие анализа у одного трека даёт `None`/нейтральный gain, не влияя на
     второй.
5. **`album_uses_shared_gain_and_track_uses_own_gain`**
   - в альбоме тихий и громкий трек получают одинаковую коррекцию от
     `album_integrated_lufs`;
   - в плейлисте/трековом режиме каждый получает коррекцию от своего
     `integrated_lufs`.
6. **True peak cap**:
   - `Track` (в т.ч. для плейлиста) ограничивает буст `track.true_peak_dbtp`;
   - `Album` ограничивает буст `album_true_peak_dbtp` с fallback на
     `track.true_peak_dbtp`.
7. **`reference_feeds_the_gain_formula`**: обновить под новую сигнатуру
   `reference_lufs(mode, track, album)`.

---

## 7. Проверки и приёмка

Автоматические проверки:

```bash
cargo test -p app
cargo test -p app --lib locale_files_have_key_and_placeholder_parity
cargo check -p app --target wasm32-unknown-unknown
cargo fmt --check
cargo clippy -p app --all-targets
```

(Если `cargo test -p app` на хосте требует wasm/фичи — прогнать те же тесты той же
командой, которой их запускает CI/проект; ключевое — компиляция wasm и прохождение
юнит-тестов `normalize_tests` и parity локалей.)

Ручная проверка:

1. Запустить умную подборку/плейлист с разнородными треками: у каждого трека в
   статусе `По треку`, коррекция и опорный LUFS меняются при переходе между
   треками; тихий трек получает плюс, громкий — минус, громкость выровнена.
2. Запустить альбом: у всех треков статус `По альбому`, опорный LUFS и коррекция
   одинаковые (пока не изменился альбом), переходы между песнями не «прыгают».
3. Включить shuffle в плейлисте: коррекция каждого трека остаётся его собственной.
4. Запустить shuffle в альбоме: режим остаётся `Album`, общая поправка сохраняется.
5. Трек без анализа в плейлисте: статус «нет данных», играет без коррекции; переход
   на следующий проанализированный трек снова даёт его собственную коррекцию.
6. Трек без `album_integrated_lufs` в альбомном режиме: fallback на собственный
   `integrated_lufs` трека; потолок — `album_true_peak_dbtp` или его
   `true_peak_dbtp`.
7. Проверить переключение ru/en: нетmissing-ключей/ошибок i18n, подсказка про
   режимы соответствует новому поведению.

---

## 8. Вне рамок задачи

- Серверный анализ, миграции, `TrackView`, `TRACK_VIEW_COLUMNS`, SQL-агрегаты
  альбома и умные подборки не меняются.
- Поведение сохранённого пользовательского `player.normalize.target` (например,
  старого значения `−18` после обновления) не меняется; это отдельная задача
  миграции дефолта.
- Режимы Quiet/Loud и точный album-анализ единым потоком (фаза 2 из
  `doc/spotify-normalization-plan.md`) в этот план не входят.
- Ручной селект режима в настройках не возвращается.
