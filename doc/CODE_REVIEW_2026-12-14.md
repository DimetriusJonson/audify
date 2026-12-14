# Code review №2 — перенос библиотеки, метаданные, плеер, релиз

Проверялось: изменения после предыдущего ревью (`8352611 Add code review document`,
2026-12-08) — 89 коммитов, 152 файла (+23 953 / −2 426). Базовая точка сравнения —
сам коммит `8352611`, HEAD — `f7907e1`, ветка `main`, рабочее дерево чистое.

Метод: чтение кода + прогон целевых проб на реальном роутере/БД (пробы удалены из
дерева после проверки, `git status` чистый). Общий прогон `cargo test --workspace`
зелёный.

Уровень: **HIGH** — ломает фичу/данные/безопасность, **MEDIUM** — заметный дефект
поведения, **LOW** — пограничный случай, контракт, расход ресурсов.

> Ссылки в старом `doc/CODE_REVIEW.md` на `model/src/...` устарели: после
> `a69ad64` серверный код живёт в `server/src/...`.

---

## HIGH

### 1. Host-guard обходится доменом, начинающимся с `127.0.0.1` / `localhost`

`server/src/app_router/guard.rs:38-43`:

```rust
host.starts_with("127.0.0.1")
    || host.starts_with("localhost")
    || host.starts_with("[::1]")
```

Проверяется префикс строки, а не хост целиком. Домен
`127.0.0.1.attacker.example` (или `localhost.attacker.example`) принадлежит
атакующему, но проходит проверку. Origin при этом тоже проходит: список
разрешённых начинается с самого `Host`-заголовка (`guard.rs:13-25`), поэтому
`Origin: http://127.0.0.1.attacker.example` совпадает с `http://{host}`.

То есть классический DNS-rebinding (домен атакующего резолвится в `127.0.0.1`)
даёт полный доступ к API: библиотека, настройки, запись ключа AcoustID,
управление файлами. Guard в такой конфигурации бесполезен.

Прогон (временный тест на `host_origin_guard`):

```
host 127.0.0.1.attacker.example, Origin тот же  → 200 OK (ожидалось 403)
```

Существующий `server/tests/guard.rs` проверяет только `evil.example.com` и
`192.168.1.10:3000`, поэтому регрессия не ловится.

Ожидаемо: разобрать `Host` на хост и порт (`http::uri::Authority`), сравнивать
хост целиком с `127.0.0.1`/`localhost`/`[::1]` (порт любой), и отдельно —
`Origin` по схеме+хосту+порту.

Тесты: `127.0.0.1.attacker.example`, `localhost.attacker.example`,
`127.0.0.1evil.example`, `[::1].attacker.example` → 403; плюс текущие
позитивные кейсы.

### 2. Импорт, запущенный во время переноса библиотеки, теряет файлы

Перенос проверяет занятость во все стороны (`server/src/library/mod.rs:174-193`:
импорт/анализ/идентификация/перенос), а обратной проверки нет:

* `ImportManager::start` — `server/src/importer/mod.rs:84-106`;
* `AnalysisManager::start` — `server/src/analysis/manager.rs:80-104`;
* `IdentificationManager::start` — `server/src/identification/manager.rs:181-218`.

Импорт пишет файлы в **текущий** корень (`importer/mod.rs:351-353`,
`dest_path` → `self.paths.media_dir()`), а перенос сканирует источник в фазе
`preparing` (`library/mod.rs:300`) и в конце при `delete_source = true` удаляет
старый корень (`cleanup_old_root`, `library/mod.rs:697-713`). Файл, импортированный
после скана:

1. не попадает в staging;
2. после `switch_library` оказывается в старом корне, вне библиотеки;
3. удаляется в `cleanup` — при этом строка в `tracks` уже есть и указывает на
   `media/...`, которого в новом корне нет.

Итог: «трек в библиотеке есть, файла нет», а сам файл безвозвратно удалён.
Анализ/идентификация в этой же гонке просто падают на `media_path_for` и жгут
ретраи.

Нужно: проверять `library::active_job` в трёх `start()` (как это делает перенос),
либо единый «busy»-мьютекс на уровне `AppState`, покрывающий все фоновые
операции.

Тесты: `POST /library/move` → пока задание в `copying`, `POST /imports` должен
вернуть `409`; и симметрично — `POST /library/move` во время импорта (сейчас
работает).

### 3. «Вернуть по умолчанию» не работает, если в `data_dir` остались `media/`/`covers/`

`server/src/library/mod.rs:414-434`:

```rust
// П.1: защита от гонки
for name in ["media", "covers"] {
    if target.join(name).exists() { return Err(target_not_empty); }
}

// П.2: возврат в data_dir — существующие media/covers уезжают в .audify-old-*
if target == self.paths.data_dir { /* переименование */ }
```

Проверка П.1 стоит **до** ветки П.2 и срабатывает первой, поэтому ветка
`.audify-old-*` недостижима для любого случая, ради которого она написана:
если `media`/`covers` есть — уже вернулась ошибка; если их нет — переименовывать
нечего.

`data_dir/media` существует почти всегда: `ensure_default_root` создаёт его при
старте (`server/src/config.rs:370-373`), а перенос с `delete_source = false`
оставляет его намеренно. UI вызывает эту операцию кнопкой «Вернуть по
умолчанию» (`app/src/components/library_settings.rs:110-118`,
`start_default_move(true, false)` → `POST /library/default`).

Прогон (перенос из кастомной папки в `lib` с `delete_source = true`, в
`data_dir` остался `media/` от более раннего переноса, затем
`POST /library/default`):

```
POST /library/default  → 202
GET  /library/moves/1  → phase = "failed", error = "в целевой папке уже есть media"
```

`validate_target` пропускает `data_dir` (там разрешены `library.db`, указатель,
логи), поэтому ошибка приходит уже из фазы `switching` — когда staging
скопирован, а старый корень ещё цел.

Отдельно стоит учесть вложенный случай: если пользователь выбрал
`data_dir/music` как корень, «Вернуть по умолчанию» отклоняется как
«вложенные папки» (`library/mod.rs:818-823`). Логика защитная, но UI-кнопка
«Вернуть по умолчанию» в этом состоянии всегда будет давать ошибку — стоит
либо разрешить этот конкретный переход, либо спрятать кнопку.

Тесты: перенос из `lib` в `data_dir` при существующем `data_dir/media` →
`done`, старые `media`/`covers` уехали в `.audify-old-*` и удалены в `cleanup`.

### 4. Возврат в `data_dir` через симлинк отклоняется как «посторонние файлы»

`validate_target` пропускает проверку посторонних файлов только при точном
строковом совпадении (`server/src/library/mod.rs:848`) с `paths.data_dir`:

```rust
if canonical != data_dir { /* отклонять media, library.db, ... */ }
```

`canonical` — результат `dunce::canonicalize` (`library/mod.rs:806`), а
`paths.data_dir` — исходная строка. Если `data_dir` содержит симлинк
(`AUDIFY_DATA_DIR` указывает на симлинк, `/home` → `/mnt/home`, переносимый
профиль, `~/.audify` через симлинк), сравнение всегда ложно, и возврат
отклоняется:

```
409 {"code":"target_not_empty",
     "message":"в папке есть посторонние файлы: library.db, library.db-shm, library.db-wal, library.json"}
```

Сравнение `target == self.paths.data_dir` в `run_phases` (`library/mod.rs:425`)
страдает от того же: `target` — уже канонизированный путь, `data_dir` — нет,
поэтому ветка `.audify-old-*` не сработала бы даже без проверки П.1.

Прогон: `AppPaths::build_with_library(link, src)`, где `link` — симлинк на
`real`; перенос в `lib`, затем `POST /library/default` → 409.

Нужно: канонизировать `data_dir` один раз при построении `AppPaths` (или
сравнивать канонизированные значения). `build_status` уже сравнивает
канонизированные пути (`library/mod.rs:974-977`), так что бейдж «По
умолчанию» корректен — расходится только перенос.

Тесты: `build_with_library(symlink → real, …)` + возврат по умолчанию → 202 и
`real/media/...` на месте.

---

## MEDIUM

### 5. Аудио сжимается gzip, ответ теряет `Content-Length` и `Accept-Ranges`

`server/src/app_router/build_app_router.rs:52-55` ставит `CompressionLayer`
глобально, а `stream_track` (`server/src/app_router/media_router.rs:91-101`)
не отключает сжатие для 200-ответа. `tower-http` 0.7.1 по умолчанию пропускает
только `image/*`, SSE, gRPC и тела < 32 байт, а `CONTENT_RANGE` исключает
сжатие — значит 206 не сжимается, а полный ответ сжимается.

Прогон на роутере с `Accept-Encoding: gzip` (файл 4000 байт):

```
range=None              status=200 len=39  ce=Some("gzip") cl=None ar=None
range=bytes=0-99        status=206 len=100 ce=None          cl=100  ar=bytes
```

То есть на первый (полный) запрос трека браузер получает gzip-поток без
`Content-Length` и без `Accept-Ranges`. MP3/FLAC/OGG уже сжаты: CPU тратится
впустую, прогресс/размер не видны, а исчезнувший `Accept-Ranges` может
отключить последующие range-запросы у клиента, который на него полагается.
Стриминг должен идти как есть.

Прогон также подтвердил, что 206 не ломается — поэтому баг не проявляется,
пока плеер всегда шлёт `Range`.

Нужно: `CompressionLayer` с предикатом, который исключает
`/api/media/tracks/*` (или `audio/*`, `video/*`), либо маршрут без слоя.

Тесты: `GET /media/tracks/{id}` с `Accept-Encoding: gzip` → нет
`Content-Encoding`, `Content-Length == размер файла`; `Range` → 206 как сейчас.

### 6. `attach()` обходит проверки занятости и теряет `pending_cleanup`

`server/src/library/mod.rs:890-936` (роут — `api_router.rs:711-721`):

* нет проверки активного переноса/импорта — корень можно подменить посреди
  `copying`, а завершившийся перенос затем перезапишет указатель своим
  `to_path`, молча отменив подключение;
* нет `validate_target`: подключается та же папка, вложенная в текущую, или
  `current/media` — то, что перенос запрещает (`library/mod.rs:812-830`);
* указатель пишется через `LibraryPointer::new` (`config.rs:82-91`), который
  создаёт пустой `pending_cleanup`, — отложенная очистка старых корней после
  неудачного удаления теряется навсегда (файлы остаются на диске, UI их больше
  не покажет).

Тесты: `POST /library/attach` во время переноса → 409; attach на
`current.join("media")` → 400/409; attach при непустом `pending_cleanup` →
список сохраняется в `library.json`.

### 7. `build_status` не перепроверяет корень — «Повторить» не лечит недоступную библиотеку

`server/src/library/mod.rs:939-983` берёт `paths.library_root()` из кэша и
только читает `available`/`problem`. `GET /api/library` — единственное, что
делает кнопка «Повторить» (`app/src/components/library_settings.rs:92-95`,
`:157-159`). Если диск отмонтировали, а потом вернули, состояние остаётся
`unavailable: NotFound` до `attach`, нового переноса или перезапуска: треки
не играют, хотя файлы на месте.

Тесты: `AppPaths` с корнем в отсутствующей папке → `available=false`; создать
папку/маркер → `build_status` снова `available=true` (после исправления).

### 8. `recent()` обрезает каждый тип отдельно — один тип вытесняет остальные

`server/src/repo/library.rs:111-213`: у каждого из четырёх запросов свой
`LIMIT ?` (строки `:121`, `:158`, `:178`, `:197`), слияние и `truncate(limit)`
— уже после (`:209-211`). При 100 недавних альбомах и пределе 20 в «Недавнем»
не остаётся ни артистов, ни плейлистов, ни умных подборок: они вытесняются,
хотя их прослушивания были вчера.

Кроме того, у артистов фильтр `ph.source = 'artist'`, а у альбомов —
`source IN ('album','library','home')`; прослушивание из плейлиста не делает
артиста «недавним», хотя трек принадлежит ему.

Нужно: один UNION-запрос с общим `LIMIT` (или per-kind лимит с гарантированной
квотой), затем добор.

Тесты: 30 прослушиваний альбомов + 1 прослушивание артиста при `limit=10` →
артист присутствует.

### 9. `Nothing` в задании идентификации считается «пропуском»

`server/src/repo/identification.rs:589-591`:

```rust
JobOutcome::Skipped | JobOutcome::Nothing => (0, 0, 0, 1, 0),
```

`Nothing` — это «трек уже полон», «строки трека больше нет» или «поля
заполнились, пока трек стоял в очереди» (`identification/manager.rs:430-464`),
а не «пропущен из-за настроек». Пара `skipped`/`processed` в
`identification_jobs` перестаёт означать «не смогли определить»: трек, у
которого всё уже на месте, попадает в ту же корзину, что `no_key`/`no_consent`.

Сейчас влияние ограничено: карточка прогресса читает `identification_status`
(`server/src/repo/identification.rs:377-412`), а не счётчики задания, поэтому
в UI видно только тост «Метаданные определены: …» (`app/src/state.rs:2349-2354`),
где `skipped` не выводится. Но история заданий (SSE-кадры, ответ
`POST /metadata/run`) уже врёт, и любая будущая статистика по ней будет
неверной.

Тесты: задание на трек с полными тегами → `skipped == 0`, `processed == 1`.

### 10. `finish_if_drained` глобально сбрасывает `running` и может отнять трек у воркера

`server/src/repo/identification.rs:620-641`: если `COUNT(pending|running) = 0`,
`UPDATE ... SET status='pending' WHERE status='running'` выполняется по всей
таблице. Гонка узкая, но реальная: между `COUNT` и `UPDATE` появляется новая
`pending`-строка (импорт в другом соединении, `queue_tracks`, `requeue_unavailable`
из `PUT /settings`) — её забирает `claim_next` другого воркера, и `UPDATE`
возвращает уже обрабатываемый трек в `pending`. Поздний `save_*` с
`WHERE status='running' AND attempts=?` после этого не срабатывает — результат
работы выбрасывается, трек обрабатывается повторно.

Тот же безусловный `UPDATE ... WHERE status='running'` есть в анализе
(`server/src/repo/analysis.rs:472-482`).

Тесты: два воркера, один трек; вставить `pending`-строку между `COUNT` и
`UPDATE` (хук/пауза) — трек не должен потерять `running`.

---

## LOW

### 11. `AnalysisManager::start` не будит воркеров при активном задании и пустом списке

`server/src/analysis/manager.rs:90-97`: при активном задании и
`track_ids.is_empty() && !force` пропускается и `queue_tracks`, и `kick()`.
Импорт после завершения вызывает `start("import", &[], false)`
(`server/src/importer/mod.rs:137-140`): если анализ уже идёт, новые треки
ждут до 60 с (`wait()`, `manager.rs:193-198`). То же в идентификации —
там `kick()` есть всегда (`identification/manager.rs:190-203`).

Тесты: активное задание анализа + одна новая строка в `track_analysis` →
`kick` освобождает воркер сразу (по `Notify`, без 60 с).

### 12. Запись настроек на каждый шаг ползунка

`app/src/state.rs:1128-1136` (`set_volume`), `:1265-1274` (тембры),
`:1303-1316` — каждый вызов делает `persist()`, а он (`:902-953`) пишет
11+ ключей в `localStorage` и отправляет `PUT /api/settings` c 11 значениями.
Перетаскивание ползунка громкости — десятки запросов в секунду, каждый
`spawn_local` не отменяет предыдущий, порядок применения на сервере не
гарантирован. Ошибок нет (204 корректно игнорируется), но это заметный
мусор в сети и БД.

Нужно: дебаунс/«последнее значение побеждает» (например, по 300 мс).

### 13. `prev()` на пустом индексе делает `seek(0)`

`app/src/state.rs:1113-1126`: `Some(0) | None => self.seek(0)`. При `None`
трека нет, `seek` — no-op; поведение безвредно, но семантически это
«перемотать», а не «предыдущий трек». Кнопка «назад» на пустом плеере
выглядит «мёртвой».

### 14. `requeue_unavailable` не увеличивает `total` активного задания

`server/src/repo/identification.rs:764-776` вызывается из `PUT /settings`
(`api_router.rs:825-836`) без учёта активного задания: строки
`skipped(disabled|no_key|no_consent)` возвращаются в `pending`, но `total`
задания остаётся прежним. `processed` затем обгоняет `total` — контракт
`processed ≤ total` в `identification_jobs` (SSE-кадры, ответ
`POST /metadata/run`) перестаёт выполняться. В UI это не видно: карточка
прогресса читает `identification_status` (`repo/identification.rs:377-412`),
а `MetadataStore::jobs()` нигде не отображается, — поэтому дефект чисто
контрактный/наблюдаемостный.

Тесты: активное задание + `PUT /settings` со сменой ключа → `total`
пересчитывается, либо `processed`/`total` остаются согласованными.

### 15. Нет CI: тесты и clippy не запускаются

Единственный workflow — `.github/workflows/release.yml` (сборка релиза по
тегу). `cargo clippy --workspace --all-targets -- -D warnings` падает на
стилевых замечаниях в `app/src/components/metadata.rs`,
`app/src/components/update_banner.rs`, `app/src/state.rs`; тесты не
запускаются нигде. Для проекта со 200 тестами (`server` — 175, `app` — 18,
`model` — 7) это единственная страховка от регрессий вроде №1 и №3.

---

## Тесты: чего нет

Покрытие заметно выросло: в `server/tests/` появились интеграционные тесты
(`library_api.rs`, `media_router.rs`, `import.rs`, `repos.rs`, `smart.rs`,
`api_router.rs`, `guard.rs`), в `app/` — 18 тестов (17 в `state.rs` и один в
`equalizer.rs`), в `model` — 7. Ниже — пробелы, в которых уже найдены дефекты.

| Модуль | Что тестировать | Ловит |
|---|---|---|
| `server/src/app_router/guard.rs` | суффиксные хосты (`127.0.0.1.x`, `localhost.x`, `[::1].x`) → 403; `Origin` с чужим портом | №1 |
| `server/src/importer/mod.rs`, `analysis/manager.rs`, `identification/manager.rs` | `start*` при активном переносе → 409; перенос при активном импорте → 409 | №2 |
| `server/src/library/mod.rs` | возврат в `data_dir` с остатками `media/`; симлинк на `data_dir`; вложенный/тот же target для `attach`; `pending_cleanup` переживает `attach` | №3, №4, №6 |
| `server/src/library/mod.rs` | `recover()`: указатель записан → `done` + очистка; не записан → `restore_partial_renames` возвращает `.audify-old-*` и удаляет staging | — |
| `server/src/app_router/media_router.rs` | `Accept-Encoding: gzip` → без `Content-Encoding`, `Content-Length` и `Accept-Ranges` на месте; 206 не сжимается | №5 |
| `server/src/library/mod.rs` (`build_status`) | `available=false` → создать корень/маркер → `available=true` | №7 |
| `server/src/repo/library.rs` (`recent`) | 30 альбомов + 1 артист, `limit=10` → артист в выдаче; прослушивание из плейлиста учитывается у артиста/альбома | №8 |
| `server/src/identification/manager.rs` | полный проход воркера: `total/processed/skipped/ident`, `Nothing` не считается `skipped`, отмена посреди трека, `finish_if_drained` при двух воркерах | №9, №10 |
| `server/src/repo/identification.rs` | `queue_tracks` (force/no_match/failed/locked), `reset_versions`, `requeue_unavailable` при активном задании | №14 |
| `app/src/state.rs` | `prev`/`next` при `index=None`, все три `RepeatMode`; дебаунс `persist` (после исправления) | №12, №13 |
| `src-tauri/src/update.rs` | `install_update` при смене версии/отсутствии обновления (нужен Tauri-рантайм или вынос проверки в чистую функцию) | — |
| `.github/scripts/*.py` | `platform_of`/`localised_notes`/сборка манифеста; `verify_release` на неполном наборе ассетов; парсинг `release-notes.json` | — |

Порядок: №1 → №2 → №3/№4 → №5 → остальное.

---

## Проверено и OK

* `latest.json` v0.1.4 содержит все ключи, которые ищет плагин:
  `darwin-{aarch64,x86_64}`, `linux-x86_64` (+`-appimage`, `-deb`, `-rpm`),
  `windows-x86_64` (+`-nsis`, `-msi`); `platform_of` в
  `.github/scripts/updater_manifest.py` матчит фактические имена ассетов.
* `src-tauri/src/update.rs:32-64` повторно сверяет версию перед установкой
  (`:46-52`); `restart_app` на Windows не вызывается (установщик сам
  перезапускает).
* Манифест пишется одним `publish`-джобом (`release.yml:107-190`), сборки
  не перезаписывают `latest.json` друг друга.
* `build_fts_query` (`server/src/repo/library.rs`) нейтрализует кавычки,
  `*`, `%` и операторы; проверено на `sqlite3`: префиксы и кириллица
  работают, инъекции нет. `sqlsafe::safe` + bind-параметры — то же.
* `Range`-обработка: 206 с корректным `Content-Range`, 416 за концом файла,
  path-traversal отсекается `resolve_rel`/`media_path_for` (тесты
  `server/tests/media_router.rs`).
* `queued → preparing → copying → verifying → switching → cleanup` с
  проверкой свободного места с запасом 5 % (`library/mod.rs:304-315`),
  маркером в staging и записью указателя атомарно после успешных `rename`
  (`:447-451`); отмена возможна только до `switching` (`:216-229`).
* `attach` не копирует файлы, проверяет маркер и `library_id`, считает
  отсутствующие треки/обложки и требует `force` при конфликте
  (`library/mod.rs:890-936`).
* Каскады `ON DELETE CASCADE` покрывают `track_analysis`,
  `track_identification`, `play_history`, `playlist_tracks` — удаление трека
  не оставляет сирот.
* `mark_played` — одна транзакция, 404 на отсутствующий трек, локальное время
  слушателя сохраняется.
* `CompressionLayer` корректно не трогает `image/*` (обложки) и SSE.
* Настройки плеера: 204 от `PUT /settings` обрабатывается как «нет тела»,
  маскированный ключ AcoustID не перезаписывается (`api_router.rs:790-812`).

---

## Итог

Критично к выпуску: **№1** (обходится защита от DNS-rebinding), **№2**
(потеря импортированных файлов при гонке с переносом), **№3/№4** (кнопка
«Вернуть по умолчанию» не работает в типовых сценариях). Затем **№5**
(сжатие аудио) и **№6–№8**. Остальное — качество и наблюдаемость.
