# План: нормализация громкости как в Spotify (ITU-R BS.1770 / EBU R128)

## Цель

Заменить текущую ReplayGain-подобную нормализацию (VLC-стиль) на двухэтапный пайплайн,
повторяющий Spotify Normal:

1. Полный проход по треку без загрузки PCM в RAM: измерить интегрированную громкость
   `LUFS-I` по BS.1770 и максимальный истинный пик `True Peak` (dBTP) по всем каналам.
2. При воспроизведении вычислить линейный gain и применить его к выходу:
   - цель по умолчанию: `−14.0 LUFS` (Spotify Normal);
   - потолок истинного пика: `−1.0 dBTP`;
   - громкий трек (`ΔG ≤ 0`) убавляется полностью;
   - тихий трек (`ΔG > 0`) поднимается не выше запаса до потолка:
     `min(ΔG, −1.0 − true_peak_dbtp)`;
   - для нормального режима достаточен линейный gain — компрессор/лимитер не должен
     окрашивать звук; лимитер нужен только для будущего режима Loud (`−11 LUFS`).

Существующая автоматическая привязка режима к контексту запуска сохраняется:
`Track` — по треку, `Album` — по альбому. Режим `Playlist` позже отменён:
`Playlist`/`Smart` нормализуются по каждому треку
(`doc/playlist-track-normalization-plan.md`).
Настройка включения/выключения, целевого уровня и preamp остаётся, но дефолтный целевой
уровень становится `−14 LUFS`.

Документ дополняет и заменяет в части расчёта и измерения
`doc/volume-normalization-plan.md` (там описан уже реализованный ReplayGain-подход).

---

## 1. Что именно меняется относительно текущей реализации

| Аспект | Сейчас | Должно стать |
|---|---|---|
| Окно анализа | до 120 с, пропуск ~17.5% интро (`ANALYZE_WINDOW_S`, `decode_fragment`) | весь трек от первого до последнего сэмпла |
| Каналы | моно-даунмикс | исходные каналы (для BS.1770 важны веса и стерео-корреляция) |
| Частота | ресемплинг в `22050 Hz` | исходная частота из кодека; без ресемплинга для LUFS/TP |
| Подготовка сигнала | `preprocess`: DC, фейды, обрезка тишины | нормализация измеряется по «сырому» сигналу, без фейдов и обрезки |
| Пик | `sample_peak_dbfs` = max \|sample\| по моно-фрагменту | `true_peak_dbtp` через `Mode::TRUE_PEAK` (оверсэмплинг) по всем каналам |
| Формула gain | peak-cap применяется и к отрицательному gain; лимитер всегда в графе | cap только для положительного буста; отрицательный gain применяется целиком; Normal — линейный gain без лимитера |
| Цель по умолчанию | `−18 LUFS` | `−14 LUFS` |
| Потолок буста | `sample_peak_dbfs`, `−1 dBFS` | `true_peak_dbtp`, `−1.0 dBTP` |
| Хранение | `track_analysis.loudness_lufs` (окно), `sample_peak_dbfs` (моно-пик) | новые поля `integrated_lufs`, `true_peak_dbtp`; старые поля остаются для умных подборок/совместимости |
| Версия анализа | `ANALYSIS_VERSION = 2` | `ANALYSIS_VERSION = 3`, весь каталог переанализируется в фоне |
| Альбом | `AVG(loudness_lufs)` по трекам | фаза 1: среднее `integrated_lufs` + max `true_peak_dbtp`; фаза 2: единый поток альбома |

### Важные ограничения текущего кода, которые нужно учесть

- `server/src/analysis/features.rs` считает `loudness_lufs` по **моно**-фрагменту после
  `preprocess` (фейды, DC, обрезка тишины) и использует его также для `energy` и умных
  подборок. Нельзя незаметно подменить это поле полным стерео-замером: изменятся
  фичи и фильтры умных подборок. Для нормализации вводятся отдельные поля.
- `server/src/analysis/decode.rs::decode_fragment` останавливает чтение, как только
  набрано 120 с. Для полного прохода его нужно расширить: чтение файла продолжается до
  конца, а фрагмент для DSP продолжает собираться только в окне.
- `ebur128` уже есть в workspace (`ebur128 = "0.1"`), `symphonia` уже `0.6` с нужными
  кодеками. **Новых зависимостей в Cargo.toml не требуется** (в примере из постановки
  указан Symphonia 0.5 — брать его не нужно, проект уже на 0.6).
- `true_peak(channel)` в `ebur128` возвращает линейную амплитуду; в dBTP переводить
  `20·log10(max_tp)` и хранить `None` для тишины (`max_tp <= 1e-12`), а не `−120` как
  настоящее значение.
- В Web Audio графе сейчас `norm_gain.gain().set_value(...)` без сглаживания — при
  смене трека/настроек возможен щелчок. Нужен короткий ramp.

---

## 2. Архитектура нового пайплайна

```
Файл
  │ symphonia, один streaming-проход по всем пакетам
  ├──► EbuR128(Mode::I | Mode::TRUE_PEAK), original rate/channels
  │       └─► add_frames_f32(interleaved packet chunk)
  │       └─► loudness_global() ──► integrated_lufs
  │       └─► max true_peak(ch) ──► true_peak_dbtp
  │
  └──► существующий DSP-фрагмент (mono, 22.05 kHz, окно 120 с)
          └─► features::extract(...) — bpm/key/energy/... + старый loudness_lufs
```

Анализ остаётся в фоновом `AnalysisManager` (`spawn_blocking`), результат пишется в
`track_analysis`. Плеер при старте трека берёт уже готовые `integrated_lufs` /
`true_peak_dbtp` из `TrackView` и пересчитывает линейный gain на клиенте — без
повторного декодирования и без сетевых запросов на каждый переход.

---

## 3. Анализ трека: полный проход и ebur128

### 3.1 Декодер

Файлы: `server/src/analysis/decode.rs`, `server/src/analysis/manager.rs`.

Ввести результат полного декодирования, например:

```rust
pub struct NormalizationMeasurement {
    pub integrated_lufs: Option<f64>,
    pub true_peak_dbtp: Option<f64>,
}

pub struct DecodedAnalysis {
    /// Существующий фрагмент для DSP-признаков (mono, 22.05 kHz, окно).
    pub fragment: DecodedAudio,
    pub normalization: NormalizationMeasurement,
}
```

Потоковая обработка в `decode_analysis(path)`:

1. Открыть файл, получить `sample_rate`, `channels`, `codec_params` как сейчас.
2. Создать `EbuR128::new(channels as u32, sample_rate, Mode::I | Mode::TRUE_PEAK)`.
   Если ebur128 не поддерживает формат/каналы — не валить весь анализ: записать
   `integrated_lufs = None`, `true_peak_dbtp = None` и продолжить DSP-часть.
3. В цикле `format.next_packet()` декодировать каждый пакет и приводить к
   interleaved `f32` (существующий `match` по `GenericAudioBufferRef` уже это делает).
4. **До** downmix/реесемплинга скормить пакет анализатору:
   `ebu.add_frames_f32(&interleaved)`. Пакет уже имеет длину `frames * channels`,
   поэтому память ограничена одним пакетом.
5. Параллельно, как сейчас, собирать mono-фрагмент для DSP: пропускать интро по
   `skip_frame_count`, ресемплировать в `DSP_RATE`, остановить накопление фрагмента
   после `ANALYZE_WINDOW_S`, но **продолжить** цикл demux/decode до конца файла ради
   LUFS/true peak.
6. После цикла:
   - `integrated_lufs = ebu.loudness_global().ok().filter(|v| v.is_finite() && *v > -69.5)`;
   - `max_tp = max over ch in 0..channels of ebu.true_peak(ch)` (ошибки канала
     игнорировать/считать неизвестными);
   - `true_peak_dbtp = (max_tp > 1e-12).then(|| 20.0 * max_tp.log10())`.
7. Сбросить/не использовать анализатор при смене параметров потока; для обычных файлов
   параметры неизменны. Для экзотических многоканальных layout'ов либо поддержать
   порядок каналов symphonia → ebur128, либо считать нормализацию недоступной
   (каналы 1–2 обязательны).

Требования к корректности:

- Нельзя пропускать интро, обрезать тишину, применять фейды, DC-удаление, downmix или
  ресемплинг для `integrated_lufs`/`true_peak_dbtp` — иначе получаются не BS.1770 и не
  тот пик, который реально пойдёт в плеер.
- True Peak считается по исходной частоте дискретизации; повышение частоты только для
  DSP-фрагмента не должно влиять на TP.
- Если в файле нет звука/трек короче минимального окна gating — соответствующие поля
  `NULL`, плеер играет трек без изменения громкости.
- Память: PCM целиком не хранится; `fragment` остаётся ограничен окном 120 с в mono.

### 3.2 Интеграция в анализ и сохранение

- `server/src/analysis/features.rs`:
  - `Features` дополнить `integrated_lufs: Option<f64>` и `true_peak_dbtp: Option<f64>`
    (либо передавать `NormalizationMeasurement` отдельно в `manager::process`);
  - старые `loudness_lufs`/`sample_peak_dbfs` не удалять и не менять их формулу —
    они остаются для умных подборок и обратной совместимости. Поле
    `sample_peak_dbfs` помечается устаревшим для нормализации.
- `server/src/analysis/manager.rs`:
  - вызывать `decode::decode_analysis(&path)` вместо `decode_fragment`;
  - сохранять новые поля через расширенный `analysis::save_result`;
  - при ошибке только ebur128-части DSP-анализ всё равно сохраняется, новые поля
    остаются `NULL`.
- `server/src/repo/analysis.rs`:
  - в `save_result` добавить `integrated_lufs`, `true_peak_dbtp` в `UPDATE` и бинды;
    сигнатуру с большим числом аргументов можно заменить на структуру `NewAnalysis`,
    чтобы не плодить 25+ параметров;
  - `get_features` добавить новые поля;
  - валидировать конечность/диапазон значений перед записью.
- `server/src/analysis/mod.rs`: `ANALYSIS_VERSION = 3` — при старте/миграции все
  незаблокированные треки переанализируются. Новые поля у старых записей `NULL`,
  поэтому до завершения backfill старые окна не будут использоваться в новой формуле.

### 3.3 Миграция БД

Новый файл `migrations/0017_spotify_normalization.sql`:

```sql
-- Полный BS.1770 / Spotify Normal замер трека.
ALTER TABLE track_analysis ADD COLUMN integrated_lufs REAL;
ALTER TABLE track_analysis ADD COLUMN true_peak_dbtp REAL;
```

- `sample_peak_dbfs` и `loudness_lufs` остаются в таблице.
- Не заполнять новые колонки старыми значениями: у них другая методика измерения.
- Для `locked = 1` строки `claim_next`/`save_result` не переанализируются. Нужно
  решить отдельно: либо разрешить для locked-треков «нормализационный» проход без
  перезаписи ручных фич (отдельный update/флаг), либо явно задокументировать, что
  заблокированные треки не получат новую нормализацию до снятия блокировки. В плане
  предпочтителен первый вариант: новый `normalization_version`/отдельный save-путь,
  который обновляет только `integrated_lufs`/`true_peak_dbtp`.

---

## 4. Данные для плеера: TrackView и запросы

### 4.1 DTO

`model/src/models.rs` (`TrackView`), `server/src/models.rs` (`TRACK_VIEW_COLUMNS`),
`app/src/api.rs` (реэкспорт или явное зеркало):

Добавить в `TrackView`:

```rust
#[serde(default)]
pub integrated_lufs: Option<f64>,
#[serde(default)]
pub true_peak_dbtp: Option<f64>,
#[serde(default)]
pub album_integrated_lufs: Option<f64>,
#[serde(default)]
pub album_true_peak_dbtp: Option<f64>,
```

Старые `loudness_lufs`, `sample_peak_dbfs`, `album_loudness_lufs` оставить для
совместимости API и умных подборок; новый фронтенд нормализации читает только новые
поля и не смешивает старые и новые измерения.

В `TRACK_VIEW_COLUMNS`:

```sql
(SELECT ta.integrated_lufs FROM track_analysis ta WHERE ta.track_id = t.id) AS integrated_lufs,
(SELECT ta3.true_peak_dbtp FROM track_analysis ta3 WHERE ta3.track_id = t.id) AS true_peak_dbtp,
(SELECT AVG(ta2.integrated_lufs) FROM track_analysis ta2
    JOIN tracks t2 ON t2.id = ta2.track_id
    WHERE t2.album_id = t.album_id AND ta2.integrated_lufs IS NOT NULL)
    AS album_integrated_lufs,
(SELECT MAX(ta4.true_peak_dbtp) FROM track_analysis ta4
    JOIN tracks t4 ON t4.id = ta4.track_id
    WHERE t4.album_id = t.album_id AND ta4.true_peak_dbtp IS NOT NULL)
    AS album_true_peak_dbtp
```

Важно: для альбома потолок берётся по максимальному true peak альбома, чтобы одна и
та же поправка применялась ко всем трекам без клиппинга отдельного громкого трека.

### 4.2 Затрагиваемые места

- `server/src/repo/smart.rs`: `Candidate` дополнить новыми полями (или получать их из
  `TRACK_VIEW_COLUMNS`), обновить `SELECT` и маппинг.
- `server/src/smart/mod.rs`, `score.rs`, `diversity.rs`: обновить конструкторы
  `TrackView`/`Candidate`.
- `server/tests/repos.rs`, `smart.rs`, `api_router.rs`: контрактные тесты на новые поля.
- `model/src/models.rs`: `TrackFeatures` дополнить новыми полями (для `/features` и
  UI-статуса).
- `app/src/api.rs`: если DTO во фронтенде не реэкспортируется автоматически, добавить
  поля с `#[serde(default)]`.

---

## 5. Расчёт gain

### 5.1 Формула

`app/src/state.rs`, чистые функции рядом с `db_to_linear`:

```rust
pub const NORMALIZE_TARGET_LUFS: f64 = -14.0;
pub const TRUE_PEAK_CEILING_DBTP: f64 = -1.0;
pub const GAIN_MAX_DB: f64 = 24.0;
pub const GAIN_MIN_DB: f64 = -24.0;

/// target — целевой LUFS; reference_lufs — опорный уровень режима
/// (трек / альбом / очередь); preamp_db — пользовательская поправка;
/// true_peak_dbtp — измеренный TP (None, если пик неизвестен/тишина).
pub fn spotify_gain_db(
    target_lufs: f64,
    reference_lufs: Option<f64>,
    preamp_db: f64,
    true_peak_dbtp: Option<f64>,
    avoid_clipping: bool,
) -> Option<f64> {
    let reference = reference_lufs.filter(|v| v.is_finite())?;
    let target = if target_lufs.is_finite() { target_lufs } else { NORMALIZE_TARGET_LUFS };
    let preamp = if preamp_db.is_finite() { preamp_db } else { 0.0 };

    let raw = target - reference + preamp;
    let gain = if raw > 0.0 {
        if avoid_clipping {
            let headroom = true_peak_dbtp
                .filter(|v| v.is_finite())
                .map(|tp| TRUE_PEAK_CEILING_DBTP - tp);
            match headroom {
                // Не знаем пик — не рискуем поднимать (безопасный дефолт).
                None => 0.0,
                // Нет запаса до потолка — не поднимаем (можно только убавлять).
                Some(h) => raw.min(h).max(0.0),
            }
        } else {
            raw
        }
    } else {
        // Громче цели — убавляем целиком, потолок пика не мешает.
        raw
    };

    Some(gain.clamp(GAIN_MIN_DB, GAIN_MAX_DB))
}
```

Ключевые отличия от текущей `normalize_gain_db`:

- отрицательный `ΔG` больше не проходит через `min(−1 − peak)`;
- cap буста применяется только при `raw > 0` и при включённой защите;
- при неизвестном True Peak буст не применяется (безопаснее, чем использовать старый
  моно-пик);
- `preamp_db` входит в `raw`, то есть может как увеличить, так и уменьшить коррекцию;
  положительный preamp тоже ограничивается потолком;
- результат всегда конечный и зажат в `±24 dB`.

### 5.2 Опорный уровень по контексту

- `Track`: `track.integrated_lufs`, потолок — `track.true_peak_dbtp`.
- `Album`:
  - фаза 1: `reference = album_integrated_lufs` (среднее по проанализированным трекам),
    потолок — `album_true_peak_dbtp` (максимум по альбому), чтобы поправка была
    одинаковой для всего альбома;
  - fallback: `album_integrated_lufs` → трек; потолок соответственно
    `album_true_peak_dbtp` → `track.true_peak_dbtp`;
  - фаза 2: точный замер альбома единым потоком (см. §8).
- `Playlist`/`Smart`: как `Track` — `track.integrated_lufs` и потолок
  `track.true_peak_dbtp` каждого трека (изменение описано в
  `doc/playlist-track-normalization-plan.md`; усреднение по очереди отменено).

Расчёт ведётся только по полю `integrated_lufs`; старые тесты и
`TrackView`-конструкторы обновлены. Если в очереди есть и новые, и старые данные,
учитывать только `integrated_lufs` (старое окно в новую формулу не подмешивать).

### 5.3 Настройки и UI

Файлы: `app/src/state.rs`, `app/src/components/playback_settings.rs`,
`app/locales/ru.json`, `app/locales/en.json`.

- `NORMALIZE_TARGET_LUFS` по умолчанию `−14.0`; диапазон слайдера оставить
  `−23.0..=−14.0` (Normal — верхняя граница). Для уже сохранённых пользовательских
  значений правило простое: сохранённое значение не перетирать, новый дефолт — только
  для новых установок; при необходимости одноразово мигрировать старый дефолт −18.
- `NORMALIZE_PREAMP_MIN/MAX` и ключи localStorage/settings не менять:
  `player.normalize.enabled`, `player.normalize.target`, `player.normalize.preamp`,
  `player.normalize.avoid_clipping`. Ключ `player.normalize.mode` по-прежнему
  игнорируется (режим выводится из `QueueSource`).
- Тексты:
  - заменить «ReplayGain в VLC» на Spotify-style BS.1770 / EBU R128;
  - подсказку лимитера/защиты переписать: потолок `−1 dBTP` по истинному пику, а не
    `−1 dBFS`/лимитер;
  - статус: показывать режим, опорный LUFS, TP и gain; добавить ключи
    `settings_normalize_true_peak` / обновить `settings_normalize_status`;
  - синхронизировать ru/en (в репозитории есть parity-тесты локалей).
- Режимы Quiet (`−19 LUFS`) и Loud (`−11 LUFS`) — отдельная фаза: Quiet сводится к
  пресету target, Loud требует lookahead-лимитер и не должен маскироваться под
  Normal.

---

## 6. Применение в плеере

Файл: `app/src/state.rs` (`apply_normalization`, `build_graph`, `load_and_play`).

- `apply_normalization()`:
  - берёт текущий трек и `reference_lufs` по новым полям;
  - вызывает `spotify_gain_db(...)`;
  - при включённой нормализации выставляет `norm_gain.gain()` в `db_to_linear(gain)`;
  - `norm_limiter` в Normal остаётся нейтральным (`ratio = 1`, `threshold = 0`):
    линейный gain с true-peak cap не требует компрессии. Если оставлять лимитер как
    страховку для legacy/custom (`avoid_clipping = false` или будущий Loud), включать
    его только в этих режимах.
  - обновляет `norm_gain_db`.
- Сглаживание:
  - для изменения gain на лету (`set_normalize_target/preamp`, переключение трека при
    уже играющем аудио) использовать `gain.cancel_scheduled_values(...)`,
    `set_value_at_time(current, now)` + `linear_ramp_to_value_at_time(target, now + 0.02)`
    (или `set_target_at_time` с короткой постоянной), чтобы не было щелчка;
  - для первого запуска/перед `audio.play()` в `load_and_play` gain должен быть
    выставлен **до** старта воспроизведения (резко или с очень коротким ramp, но
    стартовые сэмплы уже с нужным коэффициентом);
  - при паузе/перезапуске/`ended` повторно применять gain как сейчас.
- Цепочка остаётся:
  `source -> norm_gain -> norm_limiter(neutral) -> eq_preamp -> biquad×10 -> destination`.
  Не создавать отдельный Web Audio граф и не трогать `audio.volume`;
  `итог = volume_пользователя × norm_gain`.
- Если Web Audio недоступен или анализа нет — поведение не ломается, трек играет без
  нормализации, UI показывает «нет данных анализа».
- В `apply_normalization` убрать `clamp(-1.0, 1.0)` на уровне JS: в Web Audio сигнал
  float, а потолок уже обеспечен расчётом gain; жёсткий clamp не нужен и может давать
  лишние искажения до финального выхода. Для Loud-лимитера добавить отдельный
  lookahead-буфер/узел в будущей задаче.

---

## 7. Файлы и объём изменений

| Файл / слой | Изменение |
|---|---|
| `migrations/0017_spotify_normalization.sql` | новые колонки `integrated_lufs`, `true_peak_dbtp` |
| `server/src/analysis/decode.rs` | streaming-декодирование всего файла, `EbuR128` `I | TRUE_PEAK`, сбор DSP-фрагмента в том же проходе |
| `server/src/analysis/features.rs` | новые поля `Features`, сохранение старых фич без изменений |
| `server/src/analysis/manager.rs` | вызов нового декодера, сохранение новых полей |
| `server/src/analysis/mod.rs` | `ANALYSIS_VERSION = 3` |
| `server/src/repo/analysis.rs` | `save_result`, `get_features`, маппинг новых колонок |
| `model/src/models.rs` | поля `TrackView`, `TrackFeatures` |
| `server/src/models.rs` | `TRACK_VIEW_COLUMNS`: `integrated_lufs`, `true_peak_dbtp`, album-агрегаты |
| `server/src/repo/smart.rs`, `server/src/smart/*` | новые поля `Candidate`/`TrackView` |
| `app/src/state.rs` | новые константы, `spotify_gain_db`, `reference_lufs` по новым полям, `apply_normalization`, ramp gain |
| `app/src/components/playback_settings.rs` | тексты/статус (LUFS, dBTP, gain), дефолт −14 |
| `app/locales/ru.json`, `app/locales/en.json` | обновлённые подсказки и статус |
| `server/tests/*`, тесты `app/src/state.rs` | контрактные и юнит-тесты |

---

## 8. Фаза 2: альбом единым потоком и режим Loud

Эти пункты не блокируют основной Spotify Normal для трека/плейлиста, но нужны для
полного совпадения с описанием альбомного режима и будущего Loud.

### 8.1 Точный альбомный замер

Среднее `integrated_lufs` треков не равно интегрированной громкости альбома как
единого потока (из-за gating и разной длительности). Для точного совпадения:

1. Миграция `0018_album_analysis.sql`:
   ```sql
   CREATE TABLE album_analysis (
       album_id       INTEGER PRIMARY KEY REFERENCES albums(id) ON DELETE CASCADE,
       version        INTEGER NOT NULL DEFAULT 0,
       status         TEXT NOT NULL DEFAULT 'pending',
       integrated_lufs REAL,
       true_peak_dbtp REAL,
       analyzed_at    TEXT,
       updated_at     TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
   );
   ```
2. Фоновый album-анализ (в `AnalysisManager` после готовности всех треков альбома или
   отдельной очередью): декодировать треки альбома в порядке `disc_no, track_no, id`
   и подавать в один `EbuR128` подряд, без сброса между треками.
3. Привести все треки альбома к общему формату для одного анализатора (например,
   стерео 48 кГц; для >2 каналов — явно определить политику downmix) либо считать
   album-анализ доступным только для совместимых форматов с fallback на среднее.
   `true_peak_dbtp` альбома брать как максимум нативных `true_peak_dbtp` треков
   (ресемплинг не должен занижать пик).
4. В `TrackView`/SQL отдавать `album_analysis.integrated_lufs` и
   `album_analysis.true_peak_dbtp`; среднее по трекам оставить fallback'ом, пока
   альбомный замер не готов.
5. Одна поправка применяется ко всем трекам альбома; при бусте потолок — общий
   максимум TP альбома, чтобы не менять относительную динамику между треками.

### 8.2 Loud (`−11 LUFS`)

- Отдельный профиль, target `−11 LUFS`, с lookahead-лимитером после gain-узла
  (порог `−1 dBTP`, lookahead ~5–10 мс, release 50–200 мс), поскольку линейного
  запаса для громкого буста может не хватать.
- В `DynamicsCompressorNode` Web Audio нет настоящего lookahead; для точного Loud
  нужен собственный AudioWorklet/буфер или осознанное ограничение качества.
- В этот план реализации не входит; интерфейс `spotify_gain_db` и константы
  проектируются так, чтобы профиль можно было добавить позже.

---

## 9. Порядок реализации

1. **Миграция и модель**: `0017`, новые поля в `TrackView`/`TrackFeatures`/
   `TRACK_VIEW_COLUMNS`, обновить конструкторы и SQL умных подборок; прогнать
   `cargo test -p model`/`-p server`.
2. **Анализ**: переписать `decode.rs` на streaming полного прохода с ebur128
   `Mode::I | Mode::TRUE_PEAK`; сохранить DSP-фрагмент и старые фичи без регрессий;
   пробросить поля через `features`/`manager`/`save_result`; поднять
   `ANALYSIS_VERSION` до 3.
3. **Контракты**: обновить `server/tests/{repos,smart,api_router}.rs` и тесты
   features/decode; проверить, что `GET /api/tracks` отдаёт новые поля и альбомные
   агрегаты.
4. **Клиентский расчёт**: константы `−14/−1 dBTP`, `spotify_gain_db`, переход
   `reference_lufs` на `integrated_lufs` и `true_peak_dbtp`;
   удалить использование `sample_peak_dbfs` из нормализации.
5. **Плеер**: `apply_normalization` с новыми полями, нейтральный лимитер в Normal,
   плавный ramp gain, проверка применения до `play()`.
6. **UI/i18n**: дефолт `−14 LUFS`, тексты про BS.1770/dBTP, статус с TP и gain,
   обновить локали и parity-тесты.
7. **Проверки**: `cargo test -p model`, `cargo test -p server`,
   `cargo test -p app`, `cargo check -p app --target wasm32-unknown-unknown`.
8. **Фаза 2 (опционально/после приёмки нормализации)**: `album_analysis` и точный
   альбомный поток; затем Loud с lookahead-лимитером.

---

## 10. Тестирование и критерии приёмки

### Автотесты

- `app/src/state.rs` (чистые функции):
  - громкий трек: `raw < 0` → gain применяется целиком, даже если TP выше потолка;
  - тихий трек без ограничений: `raw > 0`, headroom больше → `gain = raw`;
  - тихий трек с близким пиком: `gain = min(raw, −1 − TP)`;
  - тихий трек с TP выше `−1 dBTP`: буст `0`, без отрицательного gain;
  - `true_peak_dbtp = None` при включённой защите → буст `0`;
  - preamp положительный/отрицательный, cap после preamp, `avoid_clipping = false`;
  - `NaN`/`inf`/отсутствие `integrated_lufs` → `None`, без паники;
  - границы `±24 dB`, отсутствие `NaN`.
- `server/src/analysis/features.rs` / отдельный модуль:
  - тишина → `integrated_lufs = None`, `true_peak_dbtp = None`;
  - синус известной амплитуды/частоты → ожидаемый LUFS в допуске и TP ≥ sample peak;
  - stereo-сигнал с разными каналами → учитываются все каналы, TP — максимум;
  - true peak на сигнале с межсэмпловым пиком выше sample peak;
  - длинный файл: громкость хвоста после 120 с учитывается в `integrated_lufs`, но не
    раздувает память (проверка streaming-подхода).
- `model`/`server`:
  - `TrackView` из всех выборок (library, playlist, smart) содержит новые поля;
  - `album_integrated_lufs` — среднее `integrated_lufs`, `album_true_peak_dbtp` —
    максимум TP, `NULL` при отсутствии анализа;
  - `GET /api/tracks` и `/features` отдают новые поля;
  - старые поля `loudness_lufs`/`sample_peak_dbfs` не изменили контракт.
- Сборка wasm и parity-тесты локалей.

### Ручная приёмка

- Включение нормализации на треке с готовым анализом: тихий трек поднимается до
  `−14 LUFS` или упирается в `−1 dBTP`; громкий опускается до `−14 LUFS`; переключение
  между громким и тихим звучит ровно, без щелчков.
- Трек с true peak выше `−1 dBTP` и тихий по LUFS не получает буст (не клиппует).
- Выключенная нормализация и треки без нового анализа звучат как раньше.
- `Album` даёт одну опорную поправку на альбом; `Playlist`/`Smart` — поправку каждого
  трека; смена контекста пересчитывает gain; шафл не меняет опорный уровень.
- EQ и нормализация работают одновременно; лимитер в Normal не срабатывает и не
  меняет звук.
- Настройки переживают перезапуск; цель по умолчанию — `−14 LUFS`; статус показывает
  LUFS/TP/gain.
- После обновления фоновый переанализ (version 3) заполняет новые поля; до его
  окончания UI показывает отсутствие данных, а не использует старый моно-пик.

---

## 11. Риски и открытые вопросы

- **Стоимость полного анализа**: один полный проход декодирования + true peak
  оверсэмплинг дороже текущих 120 с; на больших библиотеках backfill идёт долго.
  Анализ остаётся фоновым и streaming, без роста RAM; при необходимости — ограничить
  параллелизм воркеров/прогресс в существующем `analysis_jobs`.
- **True Peak и ресемплинг**: TP должен считаться до любого ресемплинга/DSP; для
  экзотических кодеков/каналов возможны расхождения с эталонным ebur128.
- **Многоканальные файлы**: порядок каналов symphonia может не совпадать с ожидаемым
  ebur128; для начала поддержать mono/stereo, для остальных — безопасный `NULL`.
- **Заблокированные треки**: `locked = 1` исключает строку из переанализа; нужен
  отдельный путь обновления нормализации или явная деградация.
- **Альбомный режим**: фаза 1 использует среднее, а не единый поток; точный замер
  требует повторного декодирования всего альбома и общего формата. Это осознанный
  компромисс до фазы 2.
- **Плейлисты**: опора на собственный `integrated_lufs` трека (см.
  `doc/playlist-track-normalization-plan.md`); для разнородных подборок переходы между
  треками могут «прыгать» — это цена предсказуемого уровня `−14 LUFS`.
- **Совместимость API**: новые поля добавляются рядом со старыми; старые клиенты и
  умные подборки продолжают работать. Удалять `sample_peak_dbfs` можно только после
  отдельного релиза/миграции.
- **Настройки**: пользователь может вручную выключить защиту от клиппинга или
  выставить preamp, получив не-Spotify поведение; это допустимая явная настройка, но
  дефолты (`−14 LUFS`, `−1 dBTP`, защита включена) должны соответствовать Normal.
