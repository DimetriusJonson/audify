# Code review — умные плейлисты и фоновый анализ

Проверялось: `model/` (движок подборок, анализ, репозитории), `server/` (контракты API),
`app/` (клиент). Часть находок подтверждена прогоном на синтетической БД
(`db::create_temp_pool`) — цифры ниже это фактический вывод прогона, а не вывод из чтения кода.

Уровень: **HIGH** — ломает фичу/данные, **MEDIUM** — заметный дефект поведения или
производительности, **LOW** — пограничный случай, контракт, расход ресурсов.

---

## HIGH

### 1. `FilterLevel::NoBpm` сдвигает все bind-параметры — уровень лестницы мёртв

`model/src/repo/smart.rs:73-76` добавляет условия `danceability` только для
`Strict`/`NoMood`, а `model/src/repo/smart.rs:157-158` биндит значения
`danceability` **всегда**. При `NoBpm` в SQL этих условий нет, поэтому каждый
последующий параметр уезжает на 4 позиции вперёд: `acousticness` получает
`danceability.min`, `loudness_max` — `bpm.min`, `min_play_count` — `energy.min` и
т. д. Лишние аргументы sqlx 0.9 молча игнорирует
(`sqlx-sqlite-0.9.1/src/arguments.rs`: цикл прерывается, когда `n > values.len()`),
ошибки нет.

Прогон (25 треков, все проанализированы, `analyze_all` из пробного теста):

```
morning:     Strict=0  NoBpm=0   NoMood=32
focus:       Strict=0  NoBpm=0   NoMood=0
workout:     Strict=32 NoBpm=0   NoMood=32
commute:     Strict=0  NoBpm=0   NoMood=32
evening:     Strict=0  NoBpm=0   NoMood=0
night:       Strict=0  NoBpm=0   NoMood=0
party:       Strict=32 NoBpm=0   NoMood=32
rainy_day:   Strict=0  NoBpm=0   NoMood=0
rediscover:  Strict=0  NoBpm=0   NoMood=0
discover:    Strict=32 NoBpm=32  NoMood=32
```

`NoBpm` обязан быть **менее** строгим, чем `Strict` (т. е. `⊇ Strict`), а он
возвращает 0 для любого пресета с непустым диапазоном. Единственный пресет без
диапазонов (`discover`) работает случайно. Последствия:

* лестница деградации (§7.8) в `model/src/smart/mod.rs:177-193` фактически
  пропускает средний уровень: как только `Strict` дал меньше `ctx.limit`,
  применяется `NoMood`, то есть одновременно снимаются BPM, energy, valence **и
  жанровые** фильтры — подборки получают треки, которые пресет не должен пускать;
* имя и док-комментарий уровня обещают «drop BPM», а снимается danceability.

Чинить: биндить danceability в том же `if level == Strict || level == NoMood`, и
в `NoBpm` действительно убирать BPM-условия (тогда и бинды BPM надо пропускать).

Тест, который это ловит: матрица «пресет × уровень» с инвариантом
`|Strict| ≤ |NoBpm| ≤ |NoMood|` и `NoBpm ⊇ Strict` по id.

### 2. Вес `feature_fit` никогда не применяется

`model/src/smart/presets.rs:66` объявляет `Weights::feature_fit`, комментарии
обещают «веса в сумме ≈ 1». В `model/src/smart/score.rs:123-128` score считается
как `feature_fit + w.personal*…`, то есть fit входит с весом 1.0 у **всех**
пресетов. Для `rediscover` (`feature_fit: 0.10`, `novelty: 0.50`) и `discover`
(`0.20`/`0.60`) это переворачивает смысл: скоринг определяют спектральные
признаки, а не новизна/ familiarность. Разница между `morning` и `night` в
ранжировании сводится к фильтрам, а не к весам.

Чинить: `w.feature_fit * feature_fit` и тест на то, что при одинаковых признаках
`rediscover` ставит unfamiliar-трек выше familiar.

### 3. `diversify` не ослабляет `max_per_artist` — подборка из одного трека

`model/src/smart/diversity.rs:54-58`: когда все артисты исчерпали кап, цикл делает
`break` вместо ослабления ограничения. Прогон: 1 артист × 25 проанализированных
треков, пресет `party` (`max_per_artist: 1`):

```
single artist / 25 analyzed → 1 tracks returned, total_candidates=25
```

Пользователь с библиотекой одного исполнителя (дискография, альбом-бокс) получает
плейлист из 1 трека, а на индексе карточка показывает `track_count=1` и
`available=false` (`model/src/smart/mod.rs:57`), то есть пресет выглядит
«недоступным». Тот же кап у `workout`. Двухпроходный fallback («сначала с капом,
потем добить до `limit` из оставшихся») нужен и в `diversify`, и в `select`.

Тест: одноартистная библиотека → `generate` возвращает `min(limit, candidates)`
треков; карточка `track_count` равна этому числу.

---

## MEDIUM

### 4. `pending` в статусе считает `locked`-строки, очередь — нет

`model/src/repo/analysis.rs:265` считает `status IN ('pending','running')` без
`locked = 0`, тогда как `backlog_count` (`:475-477`), `finish_if_drained`
(`:451-453`) и `claim_next` (`:35`) locked-строки исключают. Прогон:

```
locked pending row: status_counts.pending=1 backlog_count=0 finish_if_drained=true
```

UI (`/analysis/status`) показывает «1 в очереди» навсегда при статусе `idle`, а
`finish_if_drained` в тот же момент считает очередь пустой и закрывает job.
Чинить: `AND locked = 0` в SUM CASE и отдельный счётчик `locked` в DTO.

### 5. `index()` глотает ошибки пайплайна

`model/src/smart/mod.rs:54-55`: `select(...).await.unwrap_or_default()`. Любая
ошибка БД/SQL даёт `track_count=0, available=false, provisional=false` для всех
10 карточек, при этом `generate()` с тем же запросом вернёт 500. Это ровно тот
расхождение карточки и плейлиста, которое правил коммит `c5165a3`, только теперь
оно молчание. Нужно: `?` (или `warn!` + явный флаг), а не `unwrap_or_default()`.

### 6. Индекс страниц подборок выполняет весь пайплайн 10 раз без LIMIT

`model/src/smart/mod.rs:37-55` для каждого из 10 пресетов прогоняет `select()` →
до 3 запросов `candidates()` с `GROUP BY track_id` по всей `play_history`
(`model/src/repo/smart.rs:135-141`), а fallback-ветка
(`model/src/repo/smart.rs:191-220`) не имеет `LIMIT` и возвращает библиотеку
целиком. На 5 000 треков это десятки полных сканов на каждую загрузку страницы и
десятки тысяч строк в памяти. Для карточек нужен только `COUNT` (или COUNT с
капом) — отдельный лёгкий запрос, либо кэш результата на бакет/день.

### 7. `percussive_ratio` всегда возвращает 1.0

`model/src/analysis/features.rs:302-312`: `high = Σ max(v, p90)` ≥ `Σ v = total`,
значит `high/total ≥ 1` и `clamp(0,1)` даёт ровно 1.0 для любого входа. В
`acousticness` (`:116-119`) член `0.20 * (1.0 - percussiveness)` тождественно 0:
«ударность» не влияет на признак, а акустичность систематически завышена до 0.2
на ударных треках. Правильно: `Σ v для v ≥ p90 / total`.

### 8. `dynamic_range_db` из RMS-перцентилей завышен вдвое

`rms_percentiles` (`model/src/analysis/features.rs:315-332`) возвращает
**средние квадраты** (`sum/n` без `sqrt`). `:74` извлекает `rms_p95.sqrt()` —
корректно, а `:63` считает `log10(p95/p10) * 20`, трактуя отношение мощности как
отношение амплитуд → dB ×2. Срабатывает только когда ebur128 не дал LRA
(короткие фрагменты), но тогда в БД лежит неверный динамический диапазон.

### 9. `PUT /settings` — 204 парсится как JSON, и вызов мёртв

Сервер отвечает `StatusCode::NO_CONTENT` (`server/src/app_router/api_router.rs:491-497`),
а клиент `app/src/api.rs:655-660` зовёт `send_json::<serde_json::Value>` →
`resp.json::<Value>()` на пустом теле → `ApiError::Network("некорректный JSON")`.
Правильный помощник рядом уже есть — `send_json_no_content` (`app/src/api.rs:417-425`),
его используют `add_playlist_track` (`:542-546`) и `set_artist_cover` (`:492`).

Вызов пока ниоткуда не зовётся (`grep put_settings app/src` даёт только объявление),
потому что `PlayerState::persist` собирает map настроек и выбрасывает его — см. №19.

Контракт `reorder` согласован и проверен: сервер отдаёт 200 с `PlaylistDetail`
(`server/src/app_router/api_router.rs:404-410`), клиент читает JSON
(`app/src/api.rs:552-557`) — расхождения нет.

---

## LOW

Нумерация продолжается (1–9 выше): **10–18**.

10. `model/src/analysis/manager.rs:88-92` — при активном job `start()` добавляет
   треки в очередь, но не вызывает `kick()`: новые треки ждут до 60 с (poll в
   `wait()`, `:184-189`).
11. `model/src/analysis/manager.rs:112` — `cancel` сбрасывает все `running`-строки,
   включая те, что worker прямо сейчас декодирует; `save_result` не требует
   `status = 'running'` (`model/src/repo/analysis.rs:113`), поэтому worker допишет
   `done`, а `update_job` увеличит `processed` у уже `canceled` job → прогресс
   может превысить `total`. Трек может быть повторно заявлен другим воркером
   (двойная работа).
12. `model/src/analysis/manager.rs:169-170` — условие публикации
   `job.processed % 10 == 9` читает снапшот job **до** обработки трека, то есть
   считает не тот счётчик (публикация промахивается на один трек).
13. `model/src/analysis/decode.rs:44-49` vs `model/src/importer/mod.rs:24` —
   импорт принимает `opus`/`wma`, а `codec_is_unsupported` помечает их `skipped`:
   такие треки никогда не участвуют в подборках, и в UI это не объясняется.
14. `model/src/repo/smart.rs:254-262` — `save_playlist` не валидирует `track_ids`:
   несуществующий id даёт FK-ошибку (500) вместо 400; `INSERT OR IGNORE` молча
   съедал дубликаты, из-за чего позиции получаются с дырами.
15. `model/src/repo/history.rs:41-48` дублирует `TimeBucket::from_hour`
   (`model/src/smart/context.rs:17-24`). Два места правятся независимо, и
   рассинхрон молча ломает персонализацию (§7.1). Нужен один источник + тест на
   равенство бакетов. Время в `mark_played` берётся с **серверных** часов
   (`chrono::Local::now()`), локальный час клиента не передаётся: при сервере в
   другом TZ бакеты «Утро/День/Вечер/Ночь» смещаются относительно пользователя.
16. `model/src/smart/context.rs:67` — `limit.clamp(20, 200)`: `limit` из query
   (`server/src/app_router/api_router.rs`, `SmartGenerateQuery`) ниже 20
   игнорируется без объяснения; клиент не может собрать короткую подборку.
17. `model/src/analysis/features.rs:225-244` — `spectral_shape` делит на полное
   число кадров, хотя пустые кадры пропускаются (`if den > 1e-9`): flatness
   занижена на фрагментах с тишиной, centroid — тоже.
18. `model/src/analysis/tempo.rs`/`key.rs` не имеют тестов вообще (см. ниже), при
   том что `TempoEstimate.confidence` и `KeyEstimate.confidence` напрямую
   питают `danceability` и `valence`.

---

## Клиент (`app/`)

Находки этой секции сверены с кодом построчно; к каждой указан файл и строка.
Нумерация продолжается: **19–21 HIGH**, **22–29 MEDIUM**, **30–33 LOW**.

**HIGH**

### 19. Настройки плеера не доходят до сервера: `persist()` строит map и выбрасывает его

`app/src/state.rs:383-389` — после записи в localStorage собирается
`HashMap` с `player.volume`/`player.shuffle`/`player.repeat` и заканчивается
`let _ = map;`. Отправки нет. При этом `install()` их читает
(`app/src/state.rs:356-371`: `api::get_settings()` → `st.volume.set(...)`), то есть
чтение реализовано, а записи нет: строка в таблице `settings` не появляется
никогда, `PUT /api/settings` не вызывается, `api::put_settings` (`app/src/api.rs:655`)
мёртв. В одной вкладке баг не заметен (localStorage работает), но синхронизация
между браузером и Tauri-оболочкой и «настройки на сервере» не работают вовсе.

### 20. Ползунок перемотки передает промиле как миллисекунды

`app/src/components/player.rs:199-214`: `min="0" max="1000"`, `prop:value` считается
как доля трека × 1000, а `on:input` (`:186-192`) отдаёт сырое значение в
`player.seek(value as u64)` (`app/src/state.rs:605-610` ждёт миллисекунды:
`audio.set_current_time(ms / 1000.0)`). Результат: любой жест ползунка ставит
0…1 с — середина четырёхминутного трека даёт 0.5 с. Соседний `VolumeControl`
делит на 100 (`app/src/components/player.rs:287`), так что это пропущенное
преобразование, а не соглашение. Правильно: `player.seek(value as u64 * duration / 1000)`.

### 21. «Случайно» на альбоме/артисте/плейлисте играет в прямом порядке

`play_context` (`app/src/state.rs:457-476`) устанавливает `queue = tracks` и не
учитывает сигнал `shuffle`. Обработчики «Случайно» делают `play_context(...)` +
`toggle_shuffle()` (`app/src/pages/album.rs:72-78`, `app/src/pages/artist.rs:76-79`,
`app/src/pages/playlist.rs:82-85`). Если shuffle уже включён (он сохраняется в
localStorage, `app/src/state.rs:276`, и читается из `settings`, см. №19), клик
**выключает** перемешивание и играет список в исходном порядке — то есть для
пользователя с постоянно включённым shuffle кнопка «Случайно» всегда делает
обратное. Обратный случай тоже неверен: включённый shuffle при `play_context`
даёт горящую кнопку при неперемешанной очереди. Нужен один источник правды:
`play_context` должен сам
перемешивать при `shuffle == true`, а страница — только выставлять флаг.

**MEDIUM**

### 22. Прослушивание засчитывается до воспроизведения, ошибок элемента нет

`load_and_play` (`app/src/state.rs:630-659`) отправляет `mark_played` до
`audio.play()` и помечает трек в `reported`, поэтому трек засчитан даже если
play() отклонён (блокировка autoplay браузером, 404/ошибка декодирования в
`/api/media/tracks/{id}`). `play_promise` (`app/src/state.rs:719-727`) молча
глотит отказ, а `ensure_audio` (`:662-715`) вешает только `ended`/`play`/`pause`/
`loadedmetadata` — слушателя `error` нет. Последствия: панель открыта, `is_playing`
false, очередь не переходит к следующему треку, toast'а нет, а в `play_history`
легкая строка с `source`/`time_bucket`, на которые опирается персонализация
(§7.1). К тому же `reported` (`:267`, `:637`) делает повторное прослушивание в
той же сессии невидимым для `play_count`, на который опирается `rediscover`
(`doc/SMART_PLAYLISTS_PLAN.md:585`).

### 23. Выбранное занятие не попадает ни в индекс, ни в запуск с карточек

Значение лежит в localStorage (`app/src/pages/smart.rs:33-38`), читается только на
странице подборки (`:228`), а все остальные вызовы передают `None`:
`smart_index(None)` в `app/src/pages/smart.rs:58` и `app/src/pages/home.rs:22`,
`play_smart(..., None)` в `app/src/components/smart.rs:290`,
`app/src/pages/smart.rs:154`, `app/src/pages/home.rs:66`. То есть «рекомендация»,
счётчики `track_count` и `available` на карточках не персонализированы, а «Играть»
с карточки генерирует подборку **не** того занятия, которое показано на странице
`/smart/{key}`. Кроме того `store_activity` вызывается только с чипов на `/smart`
(`app/src/pages/smart.rs:101`), так что с главной занятия вообще не выбираются.

### 24. Клик по строке подборки приписывает прослушивание предыдущей очереди

`app/src/pages/smart.rs:465-473`: `on_click` берёт `player.context_source()
.get_untracked()` вместо `QueueSource::Smart(key)`. Если перед открытием страницы
играл плейлист (или альбом), все клики по строкам умной подборки пишут в
`play_history` `source=playlist` и чужой `playlist_id`, а `smart_key` теряется
(`app/src/api.rs:568-590`, `model/src/repo/history.rs:50-65`). Компонент знает
нужный key — его надо передавать, а не читать из состояния.

### 25. Два незакрытых `EventSource` на один и тот же `/api/events`

`app/src/state.rs:789` (`ImportStore::connect`) и `:944` (`AnalysisStore::connect`)
создают по соединению; `close()` не вызывается ни в одном из них (`OnceLock`,
единственная проверка — «уже подключены»). Сервер отдаёт обе категории кадров в
одном потоке (`server/src/app_router/api_router.rs:448-476`, имена `import` и
`analysis`), поэтому второе соединение избыточно: каждый подписчик занимает по
receiver на оба broadcast-канала, а браузер держит два открытых соединения к
origin (лимит HTTP/1.1 — 6, и их же занимают потоки `/api/media/...`). Хватает
одного источника с двумя `add_event_listener_with_callback`.

### 26. Позиционный тикер работает на ~1000 Гц вместо обещанных 4 Гц

`app/src/state.rs:318-323` зовёт `window.set_interval_with_callback(cb)` — это
`setInterval(callback)` **без** timeout, то есть по спецификации 1 мс
(web-sys 0.3.106, `gen_Window.rs:3181`). Комментарий обещает «4 Hz». Каждый тик
пишет в `position_ms` (`RwSignal::set` не сравнивает старое значение), что
перезапускает замыкания seekbar'а и тайм-кодов (`app/src/components/player.rs:197`,
`:210`, `:216`) тысячу раз в секунду. Нужно
`set_interval_with_callback_and_timeout_and_arguments_0(cb, 250)`.

### 27. Сетевая ошибка в библиотеке превращается в «Библиотека пуста»

`app/src/pages/library.rs:38`: `Err(_) => set_tracks.set(Some(Vec::new()))` — при
500/404/offline страница показывает `EmptyState` «Библиотека пуста. Импортируйте
музыкальные файлы» (`:48-55`) вместо ошибки. На главной
(`app/src/pages/home.rs:89-102`) состояния ошибки нет вовсе: три `if let Ok(list)`
— секции остаются бесконечными spinner'ами без объяснения. В остальных страницах
та же схема есть (`error`-сигнал + `PageError`, например
`app/src/pages/smart.rs:52-66`), здесь она потеряна.

### 28. `is_on_decks` для альбома/артиста смотрит только на текущий трек

`app/src/components/cards.rs:33-42`: признак «на деках» — `current.artist_id ==
artist_id` / `current.album_id == Some(album_id)`, без сравнения с очередью. Во
время воспроизведения любого трека артиста карточка **каждого** его альбома
подсвечивается и показывает Pause (`:76-78`, `:51-53`), а клик по ней не играет
этот альбом, а ставит на паузу чужую очередь. Правильно сравнивать с
`queue`/`context_source`, как это уже сделано для плейлистов (`:41-42`).

### 29. `current()` создаёт новый `Memo` на каждый вызов

`app/src/state.rs:444-451` возвращает `Memo::new(...)` вместо хранимого поля. Его
зовут в каждом компоненте — `app/src/components/cards.rs:27`,
`app/src/components/player.rs:81`, `app/src/components/table.rs:78`,
`app/src/pages/mod.rs:158`, `app/src/pages/playlist.rs:344`,
`app/src/pages/smart.rs:461` — и внутри `load_and_play` (`:631`). Каждая копия —
отдельная подписка на `queue` и `index` и отдельный узел в owner-скоупе: сет
карточек держит десятки memo, которые пересоздаются при каждой перерисовке
списка. Достаточно одного memo, созданного в `new()`/`install()`. Рядом та же
расходная привычка: каждая строка таблицы получает `all: Vec<TrackView>`
(`app/src/components/table.rs:35`, `app/src/pages/smart.rs:337`) — клон всей
очереди на строку, то есть список из 200 треков хранит 40 000 клонов.

**LOW**

### 30. Удаление альбома отправляет `history.back()`

`app/src/pages/album.rs:24-31`: если страница открыта напрямую или по ссылке,
`back()` уходит из приложения (на предыдущий сайт или `about:blank`) вместо
`/library`. Нужен `use_navigate("/library")`.

### 31. Enter в поиске теряет запрос

`app/src/components/layout.rs:171-176`: `go_first()` читает
`results.get_untracked()` (`:134`), который ещё `None`, пока debounce 250 мс
(`:112-127`) не истёк, — Enter ничего не делает, а `close()` (`:153-157`) сразу
обнуляет поле. Плюс Enter ведёт на страницу альбома/артиста (`go_to_track`,
`:196-201`), а не начинает воспроизведение найденного трека.

### 32. Тема затирает все классы на `<html>`

`app/src/state.rs:95`: `html.set_class_name(if dark { "dark" } else { "" })`
записывает **весь** атрибут `class`. Сейчас shell отдаёт `<html lang="ru">` без
классов (`server/src/app_router/index_router.rs:38`), поэтому дефект невиден, но
любой класс, добавленный сервером или скриптом, исчезает после первого
переключения темы. Нужен `classList().add/remove("dark")`.

### 33. `QueueSource` не различает альбом, артиста и главную

`app/src/state.rs:192-212` — варианты только `Plain`/`Playlist`/`Smart`,
`source()` отдаёт `library|playlist|smart`. План обещает шесть значений
(`doc/SMART_PLAYLISTS_PLAN.md:226`: `album|artist|playlist|smart|library|home`), и
все прогоны со страниц альбома/артиста и с карточек пишутся в `play_history` как
`library` (`app/src/pages/album.rs:65`, `app/src/pages/artist.rs:68`,
`app/src/components/cards.rs:59,62`), поэтому персональный вес и «источник
прослушивания» собираются неполно.

---

## Тесты: чего нет

Фактическое покрытие (`grep -rn '#\[test\]\|#\[tokio::test\]'`): **25 тестов, все
в `model`** — `model/tests/import.rs` (10), `model/tests/repos.rs` (7),
`model/src/sanitize.rs` (6), `model/src/importer/covers.rs` (6),
`model/src/smart/diversity.rs` (1), `model/src/analysis/genre.rs` (1),
`model/tests/analysis.rs` (1). В `server/`, `app/`, `src-tauri/` — ноль.
В `doc/SMART_PLAYLISTS_PLAN.md` все пункты «тесты» остаются unchecked.

В `app/` нет ни тестов, ни инфраструктуры: `wasm-bindgen-test` не объявлен в
`app/Cargo.toml`, `#[cfg(test)]` во всём workspace встречается только в `model/`.
Поэтому клиентские регрессии (№20–№24) пока нечем ловить: сначала вынести чистую
логику (перемешивание очереди, преобразование перемотки, `QueueSource`) в
обычные функции, затем добавить `wasm-bindgen-test` для DOM-обработчиков.

Модули без единого теста, где лежат найденные баги:

| Модуль | Что тестировать | Ловит находку |
|---|---|---|
| `model/src/repo/smart.rs` | матрица «пресет × `FilterLevel`»: инвариант `Strict ⊆ NoBpm ⊆ NoMood`; `fallback_candidates` respects duration filter | №1 |
| `model/src/smart/score.rs` | `score_one` на фиксированном контексте: fit, personal, bucket, novelty, recent_penalty; детерминированность `jitter(seed,id)`; стабильность при одинаковом `seed` | №2 |
| `model/src/smart/presets.rs` | `Range::fit` (внутри/снаружи/оба берега/`span`), `Range::contains`, `by_key` | №2 |
| `model/src/smart/context.rs` | `TimeBucket::from_hour` границы (4/5, 10/11, 16/17, 21/22), `default_seed` стабильна за день и меняется на следующий, clamp `limit` | №15, №16 |
| `model/src/smart/mod.rs` | `select()`/`generate()` на синтетической БД: каждый пресет непустой и стабилен; `index().presets[i].track_count == generate().tracks.len()`; provisional при `analyzed < 20`; одноартистная библиотека | №3, №5 |
| `model/src/repo/analysis.rs` | `status_counts` vs `backlog_count` vs `claim_next` на наборе {done, pending, pending+locked, failed, skipped}; `claim_next` не выдаёт один трек двум воркерам; ретраи `save_failed` (1 мин → 10 мин → 1 ч → terminal); `queue_tracks(force)` | №4 |
| `model/src/analysis/manager.rs` | `start` → job done; `cancel` не оставляет `pending` и не растит `processed > total`; `resume` после «убийства» возвращает `running` в `pending` и создаёт backfill | №10, №11, №12 |
| `model/src/analysis/features.rs` | синтетика из плана §Фаза 1: клики 120 BPM (BPM ±2), синус, аккорд (мажор/минор), тишина; отдельно `percussive_ratio` и `rms_percentiles` | №7, №8, №17 |
| `model/src/analysis/dsp.rs`, `tempo.rs`, `key.rs` | STFT на известном сигнале (пик в нужном бине), flux-пики на кликах, chroma на аккорде C-dur | №18 |
| `model/src/repo/history.rs` | `mark_played` пишет `time_bucket`, равный `TimeBucket::from_hour(local_hour)`; `smart_key`/`source` сохраняются | №15 |
| `server/src/app_router/api_router.rs` | round-trip каждого роута с проверкой кода и тела (особенно 204-ответы) | №9 |
| `server/src/app_router/media_router.rs` | `Range`: 206 с корректными `Content-Range`, 416 за концом файла, отсутствие path-traversal | — |
| `server/src/app_router/guard.rs` | `Host` не-loopback → 403, `Origin` не из списка → 403, `127.0.0.1:<порт>` проходит | — |
| `app/src/state.rs` (нужен харнес: в `app/Cargo.toml` нет `wasm-bindgen-test`, а логика привязана к DOM — перемешивание, очередь и перемотку стоит вынести в чистые функции) | `shuffle_queue` (перемешивание, сохранение текущего трека, восстановление `original_queue`); `next`/`prev` при трёх `RepeatMode`; `QueueSource.source()`/`playlist_id()`/`smart_key()`; дедупликация `mark_played` | №21, №22, №33 |
| `app/src/components/player.rs` (Seekbar) | значение ползунка → миллисекунды: 500 при `duration=240 000` даёт 120 000 мс, 0 → 0, 1000 → конец | №20 |
| `app/src/api.rs` | таблица «эндпоинт → ожидаемый код»: каждый вызов сверяется с роутером сервера, отдельный случай 204 vs JSON | №9 |
| `app/src/pages/smart.rs` + `app/src/components/smart.rs` | activity из localStorage попадает в каждый `smart_index`/`smart_generate`/`play_smart`; источник строки подборки = `QueueSource::Smart(key)` | №23, №24 |

Порядок добавления (сначала то, что регрессии найденных багов): №1 → №3 → №4 →
№5 → №7 → контракты API (№9) → DSP-синтетика → клиент (№20 → №21 → №23).

---

## Что проверено и OK

* `build_fts_query` (`model/src/repo/library.rs:16-21`) экранирует кавычки;
  `sqlsafe::safe` + bind-параметры в `repo/smart.rs` — SQL-инъекции через
  пресеты/жанры нет (все списки `&'static`).
* `crate::sqlsafe` корректно пропускает только построенные из констант SQL.
* `mark_played` — транзакция, 404 на отсутствующий трек.
* `guard.rs` закрывает DNS-rebinding; `media_router.rs` держит path-traversal
  через `media_path_for`.
* Ретраи `save_failed` и `reset_running` при старте логически верны.

Клиент:

* Контракт кодов там, где он соблюдён: `send_json_no_content` используется для
  204-ответов (`app/src/api.rs:492`, `:545`), `reorder` читает JSON, который
  сервер и отдаёт (`server/src/app_router/api_router.rs:404-410`).
* Громкость ползунка пересчитана правильно (`app/src/components/player.rs:287`) —
  именно это подчёркивает пропущенный пересчёт в перемотке (№20).
* `ensure_audio` создаёт элемент один раз и вешает слушатели до записи в state,
  поэтому `apply_volume` не играет на дефолтной громкости
  (`app/src/state.rs:710-714`).
* Имена SSE-событий на клиенте (`"import"` — `app/src/state.rs:853`,
  `"analysis"` — `:1010`) совпадают с именами сервера
  (`server/src/app_router/api_router.rs:457`, `:467`); кадры матчатся по `id`,
  а список задач ограничен десятью (`:829`, `:966`).
* Выключение shuffle возвращает `original_queue` и находит позицию текущего
  трека по id (`app/src/state.rs:586-592`), т. е. порядок не теряется.
* `PlayPauseButton` проверяет принадлежность текущего трека контексту
  (`app/src/pages/mod.rs:155-160`) — схема, которой не хватает карточкам (№28).
* Поиск отбрасывает устаревшие ответы до их применения
  (`app/src/components/layout.rs:119-122`), и `is_on_decks`/`is_current`
  корректны для плейлистов (`app/src/components/cards.rs:41-42`).
