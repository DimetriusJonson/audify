# План удаления интеграции с MusicBrainz

Дата: 2026-12-09  
Статус: план реализации

## 0. Исходное состояние после отката

Перед началом работ незакоммиченные изменения откачены. Базовая точка — коммит `8dd08e8` (`fix fingerprint`); рабочее дерево чистое, кроме этого файла плана.

Откачены следующие изменения, которые нельзя считать уже выполненными:

| Файл | Что было откачено | Учёт в плане |
|---|---|---|
| `model/src/identification/acoustid.rs` | разделение lookup на два POST (`meta=recordings` и `meta=releasegroups`), функция `combine`, тестовые фикстуры реальных ответов | **Нужно реализовать заново** в рамках плана: без этого AcoustID не отдаст альбом и release-group MBID в том виде, в котором их возвращает реальный API |
| `model/src/identification/manager.rs` | функция `merge_enriched` с сохранением AcoustID score, удаление дублирующего `.or_else(|| row.get("album_genre"))` | В текущем HEAD `merge_enriched` нет; inline-слияние MusicBrainz удаляется вместе с сервисом, поэтому отдельный фикс score не нужен. Исправление дублирующего genre — отдельная задача, не входит в удаление MusicBrainz |
| `model/src/identification/fingerprint.rs` | ограничение на 64 последовательные ошибки `next_packet`, чтобы воркер не завис | Не связано с MusicBrainz; после откката защита отсутствует, задачу нужно вести отдельно |
| `model/src/repo/identification.rs` | замена `updated_at = excluded.updated_at` на `updated_at = ?` в `enqueue` | Не связано с MusicBrainz; после откката исправление отсутствует, задачу нужно вести отдельно |

План ниже исходит из того, что этих изменений нет. В частности, AcoustID-клиент сейчас делает **один** POST с `meta=recordings+releasegroups` и ожидает `releasegroups` внутри `recordings[]`, что не соответствует рабочему ответу AcoustID. Это исправление включено в шаг 2.

Несвязанные с MusicBrainz откаченные исправления (fingerprint loop guard и `enqueue.updated_at`) в этот план не входят, чтобы не смешивать удаление сервиса с другими багфиксами. Их стоит оформить отдельными задачами.

## 1. Цель

Полностью убрать прямую интеграцию с API MusicBrainz (`musicbrainz.org/ws/2`) из конвейера определения метаданных.

После изменений:

- метаданные трека получаются только из **AcoustID**;
- обложки получаются только из **Cover Art Archive**;
- приложение не делает HTTP-запросов к MusicBrainz;
- MBID, которые AcoustID возвращает в своём ответе (`recording`, `release-group`, `artist`), можно хранить как идентификаторы происхождения данных и использовать `release-group MBID` для запроса обложки в Cover Art Archive;
- существующие данные и схема БД не теряются.

Ожидаемый результат: в коде не остаётся `MbClient`, выбора релиза MusicBrainz, кэша MusicBrainz, ссылок MusicBrainz в UI и упоминаний MusicBrainz как активного источника данных.

## 2. Что меняется по источникам

| Данные | Было | Станет |
|---|---|---|
| Название трека | AcoustID + MusicBrainz | AcoustID, `results[best].recordings[0].title` |
| Исполнитель | AcoustID + MusicBrainz | AcoustID, `results[best].recordings[0].artists[0].name` |
| Альбом | AcoustID + MusicBrainz | AcoustID, `results[best].releasegroups[0].title` |
| Артист альбома | MusicBrainz | AcoustID, `results[best].releasegroups[0].artists[0].name` + fallback на исполнителя трека |
| Год | MusicBrainz | в ответе AcoustID отсутствует — не определяется автоматически |
| Жанр | MusicBrainz | в ответе AcoustID отсутствует — не определяется автоматически |
| Номер трека | MusicBrainz | в ответе AcoustID отсутствует — не определяется автоматически |
| Номер диска | MusicBrainz | в ответе AcoustID отсутствует — не определяется автоматически |
| Обложка | Cover Art Archive по release MBID из MusicBrainz | Cover Art Archive по `releasegroups[0].id` из AcoustID |
| Совпадение / score | AcoustID | AcoustID, `results[best].score` |
| MBID трека | MusicBrainz recording MBID | AcoustID, `results[best].recordings[0].id` |
| MBID релиз-группы | MusicBrainz release-group | AcoustID, `results[best].releasegroups[0].id` |
| MBID артиста | MusicBrainz artist | AcoustID, `results[best].recordings[0].artists[0].id` |
| `release_mbid` | MusicBrainz release | в ответе AcoustID отсутствует; новые строки не заполняют, остаётся только в старых данных |

Важно: «не определяется автоматически» не означает удаление соответствующих полей из БД или кандидата. Существующие теги трека, импорт из файлов и ручное редактирование продолжают работать. Просто AcoustID больше не будет их заполнять вместо удалённого MusicBrainz.

## 3. Текущее состояние

### Основные файлы

| Файл | Что содержит |
|---|---|
| `model/src/identification/musicbrainz.rs` | одновременно клиент MusicBrainz (`MbClient`, `enrich`, выбор релиза, жанры, номера) и клиент Cover Art Archive (`fetch_cover`) |
| `model/src/identification/acoustid.rs` | один POST с `meta=recordings+releasegroups`, `releasegroups` ожидаются внутри `recordings[]`, `album_artist` не заполняется |
| `model/src/identification/manager.rs` | поле `mb: Arc<MbClient>`, шаг обогащения MusicBrainz в `lookup` с inline-слиянием кандидата, скачивание обложки через `self.mb.fetch_cover` |
| `model/src/identification/cache.rs` | `musicbrainz_key` и кэш провайдера `musicbrainz` |
| `model/src/identification/providers.rs` | документация `LookupResult` и лимитов, упоминающая MusicBrainz |
| `model/src/identification/mod.rs` | `pub mod musicbrainz`, `USER_AGENT` с комментарием про MusicBrainz, описание конвейера |
| `model/src/models.rs` | `MetadataCandidate`, `IdentificationLinks` (ссылки MusicBrainz), комментарии |
| `model/src/repo/identification.rs` | запись MBID-полей, построение `IdentificationLinks` из `recording_mbid` / `release_mbid` / `release_group_mbid` |
| `app/src/api.rs` | DTO `MetadataCandidate`, `IdentificationLinks`, `TrackIdentification` |
| `app/src/components/metadata.rs` | текст настроек, упоминания MusicBrainz, ссылки в списке проверки и диалоге трека |
| `migrations/0007_track_identification.sql` | комментарии к `source` и MBID-колонкам |
| `doc/METADATA_IDENTIFICATION_PLAN.md`, `doc/PLAN.md` | документация с MusicBrainz как частью архитектуры |

### Зависимости

Отдельного Rust-крейта MusicBrainz в `Cargo.toml` нет: используется собственный `reqwest`-клиент. Удалять зависимости из `Cargo.toml` не требуется.

### Что делает AcoustID-клиент после откката

В текущем HEAD `model/src/identification/acoustid.rs`:

- делает один POST с `meta=recordings+releasegroups`;
- ожидает `releasegroups` внутри `recordings[]` (`AcoustIdRecording.releasegroups`);
- заполняет `title`, `artist`, `album`, `recording_mbid`, `release_group_mbid`, `artist_mbid`, `acoustid_id`, `score`;
- не заполняет `album_artist`;
- не разбирает `releasegroups[].type`;
- не имеет тестовых фикстур реальных двух ответов.

Рабочий пример ниже показывает, что AcoustID возвращает `recordings` и `releasegroups` **в разных ответах**, а не вкладывает релиз-группы в recording. Поэтому перед удалением MusicBrainz нужно привести клиент к реальному контракту: два POST + `combine`. Иначе после удаления MusicBrainz альбом, артист альбома и release-group MBID для обложки не будут получены.

Кроме того, `album_artist` в текущем коде всегда `None`. Если просто удалить MusicBrainz, текущая проверка в `manager::apply` не создаст альбом, потому что для вставки альбома требуются и `album`, и `album_artist`. Это исправляется в шаге 6.

### Проверенные ответы AcoustID (эталон)

Ниже — реальные ответы AcoustID для одного и того же отпечатка (сам `fingerprint` опущен), которые нужно использовать как эталон структуры и тестовых фикстур.

`meta=recordings`:

```json
{
  "results": [
    {
      "id": "b5d2637c-aab4-44df-ae18-e846c9af1a3d",
      "recordings": [
        {
          "artists": [
            {
              "id": "9aa69733-db92-44b2-b1dc-76cc68b462cc",
              "name": "Megaherz"
            }
          ],
          "duration": 274.6,
          "id": "0be4399f-d292-47c3-afbd-e1bfa3d4d356",
          "title": "Die Krone der Schöpfung: An ein Kind"
        }
      ],
      "score": 0.96640956
    }
  ],
  "status": "ok"
}
```

`meta=releasegroups`:

```json
{
  "results": [
    {
      "id": "b5d2637c-aab4-44df-ae18-e846c9af1a3d",
      "releasegroups": [
        {
          "artists": [
            {
              "id": "9aa69733-db92-44b2-b1dc-76cc68b462cc",
              "name": "Megaherz"
            }
          ],
          "id": "9c6b33b8-a76e-380b-ba42-f05789924846",
          "title": "Herzwerk",
          "type": "Album"
        }
      ],
      "score": 0.96640956
    }
  ],
  "status": "ok"
}
```

Выводы из примеров:

- название, исполнитель и recording MBID приходят в ответе `meta=recordings`;
- альбом, артист альбома, release-group MBID и тип релиз-группы приходят в ответе `meta=releasegroups`;
- `release_mbid`, год, жанр, номер трека и номер диска в ответах отсутствуют — их нельзя получить из AcoustID;
- `album_artist` можно взять из `releasegroups[0].artists[0].name`;
- `type` (`Album`, `EP`, `Single`, …) полезен для выбора релиз-группы, если AcoustID вернул несколько групп;
- обложку для нового результата нужно запрашивать в Cover Art Archive по `releasegroups[0].id`, то есть по release-group MBID;
- заголовок `User-Agent` из примеров (`Audiofy 0.1.0`) не влияет на разбор ответа: общий `USER_AGENT` уже задаётся на уровне `reqwest::Client`. Менять его не обязательно; при желании можно синхронизировать строку, но это не относится к удалению MusicBrainz.

После откката тестовых констант `RECORDINGS` и `RELEASEGROUPS` в `acoustid.rs` нет. Их нужно добавить из примеров выше и использовать как основу для тестов `combine`.

## 4. Целевая архитектура

```text
Файл
  -> Chromaprint fingerprint
  -> AcoustID lookup (2 POST: meta=recordings, meta=releasegroups)
  -> MetadataCandidate (title, artist, album, album_artist, MBID, score)
  -> если не хватает обложки:
       Cover Art Archive
         /release-group/{release_group_mbid}/front-500
         (для старых строк — /release/{release_mbid}/front-500, если он уже сохранён)
  -> merge/apply в БД
  -> запись тегов в файл
```

Сетевые обращения разрешены только к:

- `https://api.acoustid.org/v2/lookup`;
- `https://coverartarchive.org`.

Запросы к `https://musicbrainz.org/ws/2` должны отсутствовать.

## 5. Ключевые решения

1. **Сначала восстановить рабочий контракт AcoustID.**  
   После откката клиент делает один POST с `meta=recordings+releasegroups` и ждёт `releasegroups` внутри `recordings[]`. Рабочий ответ AcoustID устроен иначе: два отдельных POST и два отдельных массива. Без шага 2 удаление MusicBrainz оставит без альбома и release-group MBID для обложки.

2. **Разделить `musicbrainz.rs` на два независимых клиента.**  
   Cover Art Archive не является MusicBrainz API, поэтому его код переносится в новый `model/src/identification/coverart.rs`, а MusicBrainz-часть удаляется.

3. **Не удалять колонки БД в первой итерации.**  
   `recording_mbid`, `release_mbid`, `release_group_mbid`, `artist_mbid` остаются в схеме:
   - `release_group_mbid` нужен для Cover Art Archive;
   - остальные полезны как исторические/диагностические данные и не мешают работе;
   - удаление колонок — отдельная потенциально рискованная миграция, её не смешиваем с удалением сервиса.

4. **`release_mbid` больше не заполняется новыми результатами.**  
   Старые строки могут содержать `release_mbid`, и `fetch_cover` может использовать его как fallback для Cover Art Archive. Это не запрос к MusicBrainz.

5. **Добавить `album_artist` из AcoustID и fallback.**  
   AcoustID отдаёт артистов релиз-группы. Нужно разобрать `releasegroups[].artists`, заполнить `album_artist` и при нескольких группах предпочитать `type = "Album"`. В `apply` дополнительно разрешить создание альбома, если `album_artist` нет: использовать исполнителя трека или текущее имя артиста.

6. **Обновить `IDENTIFICATION_VERSION` с 1 на 2.**  
   Это соответствует комментарию в `mod.rs`: версия поднимается при изменении правил слияния/источников. Старые строки будут переоценены; благодаря сохранённым отпечаткам и кэшу AcoustID массового повторного декодирования файлов не будет.

7. **Удалить UI-ссылки MusicBrainz.**  
   `IdentificationLinks` создаёт ссылки на `musicbrainz.org`, поэтому тип и поле `links` удаляются из модели, API и UI. MBID внутри кандидата при этом сохраняются.

## 6. Пошаговый план реализации

### Шаг 0. Подготовка

- Создать отдельную ветку от коммита `8dd08e8` (после откката незакоммиченных изменений).
- Убедиться, что рабочее дерево чистое, кроме `doc/MUSICBRAINZ_REMOVAL_PLAN.md`: `git status --short`.
- Зафиксировать базовое состояние: `cargo check --workspace`, `cargo test -p model`.
- Убедиться, что в тестовой библиотеке есть треки:
  - без метаданных;
  - с обложкой;
  - без обложки;
  - с уже заполненными тегами.

### Шаг 1. Вынести Cover Art Archive в отдельный модуль

Создать `model/src/identification/coverart.rs`.

Перенести из `musicbrainz.rs`:

- `CAA_BASE`;
- `CAA_MAX_BYTES`;
- `CAA_INTERVAL_MS`;
- структуру клиента: `CoverArtArchiveClient` с `http` и `limiter`;
- `new(http)`;
- `fetch_cover(release_mbid: Option<&str>, rg_mbid: Option<&str>)`;
- `cover_url(...)`, если он нужен для тестов;
- проверки: 404 не ошибка, MIME только `image/jpeg` / `image/png` / `image/webp`, лимит 5 МБ, проверка заголовка через `imagesize`.

Сигнатуру `fetch_cover` можно оставить двухаргументной для совместимости со старыми строками:

```rust
pub struct CoverArtArchiveClient {
    http: reqwest::Client,
    limiter: RateLimiter,
}

impl CoverArtArchiveClient {
    pub fn new(http: reqwest::Client) -> Self { /* ... */ }

    pub async fn fetch_cover(
        &self,
        release_mbid: Option<&str>,
        release_group_mbid: Option<&str>,
    ) -> Result<Option<Vec<u8>>, ProviderError> { /* ... */ }
}
```

Порядок запросов:

1. `/release/{release_mbid}/front-500` — только если `release_mbid` есть (старые данные);
2. `/release-group/{release_group_mbid}/front-500` — основной путь для новых данных.

Лимит: 1000 мс между запросами к Cover Art Archive.

Добавить в `mod.rs`:

```rust
pub mod coverart;
```

### Шаг 2. Привести AcoustID к реальному контракту (после откката)

Это обязательный шаг: без него после удаления MusicBrainz не будут получены альбом, артист альбома и release-group MBID для обложки.

В `model/src/identification/acoustid.rs`:

1. Перенести `releasegroups` из `AcoustIdRecording` в `AcoustIdResult`:

```rust
#[derive(Debug, Deserialize)]
struct AcoustIdResult {
    id: String,
    #[serde(default)]
    score: f64,
    #[serde(default)]
    recordings: Vec<AcoustIdRecording>,
    #[serde(default)]
    releasegroups: Vec<AcoustIdReleaseGroup>,
}

#[derive(Debug, Deserialize)]
struct AcoustIdRecording {
    id: String,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    artists: Vec<AcoustIdArtist>,
}
```

2. Выделить один POST в `post_meta(key, req, meta)`, чтобы логирование и обработка ошибок не дублировались.

3. `lookup` должен делать два запроса и объединять ответы:

```rust
let recordings = self.post_meta(key, req, "recordings").await?;
let releasegroups = self.post_meta(key, req, "releasegroups").await?;
Ok(combine(&recordings, &releasegroups))
```

4. Добавить `combine`, который берёт лучший результат из `recordings` и находит release-group в ответе `releasegroups` по тому же `id`:

```rust
fn combine(
    recordings: &AcoustIdResponse,
    releasegroups: &AcoustIdResponse,
) -> Option<LookupResult> {
    let best = recordings.results.iter().max_by(|a, b| a.score.total_cmp(&b.score))?;
    let rec = best.recordings.first()?;
    let group = releasegroups
        .results
        .iter()
        .find(|r| r.id == best.id)
        .and_then(|r| r.releasegroups.first());
    let artist = rec.artists.first();

    Some(LookupResult {
        candidate: MetadataCandidate {
            title: rec.title.clone().filter(|s| !s.trim().is_empty()),
            artist: artist.and_then(|a| a.name.clone()).filter(|s| !s.trim().is_empty()),
            album: group.and_then(|g| g.title.clone()).filter(|s| !s.trim().is_empty()),
            // album_artist добавляется в шаге 6.
            album_artist: None,
            year: None,
            genre: None,
            track_no: None,
            disc_no: None,
            acoustid_id: Some(best.id.clone()),
            recording_mbid: Some(rec.id.clone()),
            release_mbid: None,
            release_group_mbid: group.and_then(|g| g.id.clone()),
            artist_mbid: artist.and_then(|a| a.id.clone()),
            cover_available: false,
        },
        acoustid_id: Some(best.id.clone()),
        score: Some(best.score),
        source: "acoustid".to_string(),
        cover_available: false,
    })
}
```

5. Добавить в тесты фикстуры `RECORDINGS` и `RELEASEGROUPS` из раздела 3 и проверить:
   - `score == Some(0.96640956)`;
   - `acoustid_id == "b5d2637c-aab4-44df-ae18-e846c9af1a3d"`;
   - `recording_mbid == "0be4399f-d292-47c3-afbd-e1bfa3d4d356"`;
   - `release_group_mbid == "9c6b33b8-a76e-380b-ba42-f05789924846"`;
   - `title`, `artist`, `album` соответствуют примерам;
   - `release_mbid`, `year`, `genre`, `track_no`, `disc_no` равны `None`.

Примечание: в шаге 6 `releasegroups.first()` заменяется на выбор с приоритетом `type = "Album"` и добавляется `album_artist`.

### Шаг 3. Удалить MusicBrainz-клиент

В `model/src/identification/musicbrainz.rs`:

- удалить весь файл после переноса Cover Art Archive;
- удалить `MB_BASE`, `MbClient`, `enrich`, `build_candidate`, выбор релиза, жанры, `year_from_date`, `track_positions`, `release_score`, `pick_release` и связанные структуры `MBRecording`, `MBRelease`, `MBArtistCredit`, `MBReleaseGroup`, `MBMedia`, `MBTrack`, `MBGenre`, `MBTag`;
- удалить тесты выбора релиза MusicBrainz.

В `model/src/identification/mod.rs`:

- удалить `pub mod musicbrainz;`;
- обновить doc-комментарий модуля: вместо `AcoustID → MusicBrainz → Cover Art Archive` написать `AcoustID → Cover Art Archive`;
- обновить комментарий к `USER_AGENT`: он больше не «для MusicBrainz», а общий User-Agent HTTP-клиента (Cover Art Archive ожидает осмысленный контакт).

В `model/src/identification/manager.rs`:

- удалить импорт `musicbrainz::MbClient`;
- удалить поле `mb: Arc<MbClient>`;
- удалить инициализацию `mb` в `new`;
- удалить клонирование `mb` в `Clone`;
- удалить `mb` из структуры, создаваемой в `spawn_workers`.

### Шаг 4. Упростить `lookup` до AcoustID

В `manager.rs` метод `lookup` должен:

1. Проверить кэш AcoustID по `cache::acoustid_key`.
2. При промахе вызвать `self.acoustid.lookup(...)` и сохранить результат в кэш провайдера `acoustid`.
3. Не делать шаг MusicBrainz.
4. Выставить `cover_available` для Cover Art Archive:

```rust
if let Some(r) = result.as_mut() {
    if request.missing.contains(&MissingField::Cover) && settings.download_covers {
        r.cover_available = r.candidate.release_group_mbid.is_some()
            || r.candidate.release_mbid.is_some();
    }
}
Ok(result)
```

Удалить:

- блок `// 2. MusicBrainz enrichment`;
- inline-слияние MusicBrainz-кандидата с AcoustID-результатом (в HEAD после откката это делается прямо в `lookup`, без отдельной `merge_enriched`);
- `cache::musicbrainz_key`;
- вызов `self.mb.enrich`;
- кэширование провайдера `musicbrainz`;
- `merge_enriched`, если он к моменту реализации уже будет восстановлен отдельным коммитом;
- импорт `LookupResult` из manager, если он больше не нужен для слияния (проверить по компилятору).

После удаления inline-слияния AcoustID score больше не теряется: `decide` получает `Some(best.score)` напрямую из AcoustID. Отдельный фикс `merge_enriched`, который был в откаченных изменениях, не нужен.

Обновить комментарии:

- `// Providers: AcoustID → MusicBrainz (cached).` → `// Providers: AcoustID (cached).`;
- doc-комментарий `lookup`;
- `empty_result()` — источник `acoustid` оставить;
- `providers.rs`: `source` — `acoustid|manual`, `score` — всегда AcoustID score, лимиты — AcoustID 400 мс, CAA 1000 мс.

### Шаг 5. Использовать Cover Art Archive в `apply`

В `manager.rs`:

- заменить `self.mb.fetch_cover(...)` на `self.cover_art.fetch_cover(...)`;
- добавить поле `cover_art: Arc<CoverArtArchiveClient>` и инициализировать его тем же `reqwest::Client`;
- обновить `Clone` и `spawn_workers`.

Вызов остаётся в блоке применения обложки:

```rust
self.cover_art
    .fetch_cover(
        candidate.release_mbid.as_deref(),
        candidate.release_group_mbid.as_deref(),
    )
    .await
```

Комментарии про «CAA cover» и «plan §7.4» можно сохранить, ссылки на MusicBrainz — убрать.

### Шаг 6. Исправить применение альбома без `album_artist`

Это обязательный шаг: после удаления MusicBrainz `album_artist` не будет приходить из обогащения.

#### 6.1. Разобрать артистов и тип релиз-группы в AcoustID

В `acoustid.rs`:

- добавить в `AcoustIdReleaseGroup` поля:

```rust
#[serde(default)]
artists: Vec<AcoustIdArtist>,
#[serde(default, rename = "type")]
kind: Option<String>,
```

- в `combine` выбирать релиз-группу и заполнять поля:

```rust
let group = releasegroups
    .results
    .iter()
    .find(|r| r.id == best.id)
    .and_then(|r| pick_release_group(&r.releasegroups));

album_artist: group
    .and_then(|g| g.artists.first())
    .and_then(|a| a.name.clone())
    .filter(|s| !s.trim().is_empty()),
```

- добавить небольшой приоритет типа при нескольких релиз-группах:

```rust
fn pick_release_group(groups: &[AcoustIdReleaseGroup]) -> Option<&AcoustIdReleaseGroup> {
    groups.iter().min_by_key(|g| match g.kind.as_deref() {
        Some("Album") => 0,
        Some("EP") => 1,
        Some("Single") => 2,
        _ => 3,
    })
}
```

Если AcoustID вернул одну группу (как в рабочем примере с `type: "Album"`), выбирается она. Если групп несколько, `Album` предпочтительнее `EP` и `Single`; при отсутствии типа сохраняется порядок ответа.

- добавить тесты:
  - `releasegroups[].artists[].name` попадает в `candidate.album_artist`;
  - при нескольких группах выбирается `type: "Album"`;
  - `album_artist` остаётся `None`, если `artists` отсутствует.

Если AcoustID не вернул артиста релиз-группы, `album_artist` остаётся `None` и срабатывает fallback из шага 6.2.

#### 6.2. Разрешить создание альбома с fallback-артистом

В `manager::apply` сейчас альбом создаётся только при наличии и `album`, и `album_artist`:

```rust
if let (Some(title), Some(album_artist)) = (&candidate.album, &candidate.album_artist) {
```

Нужно заменить на выбор имени артиста альбома:

1. `candidate.album_artist`;
2. `candidate.artist`;
3. текущий артист трека (`existing.artist`).

Пример:

```rust
let album_artist = candidate
    .album_artist
    .as_deref()
    .or(candidate.artist.as_deref())
    .or(existing.artist.as_deref());

if let (Some(title), Some(album_artist)) = (&candidate.album, album_artist) {
    // INSERT INTO artists ... ON CONFLICT ...
    // INSERT INTO albums ...
}
```

Это гарантирует, что AcoustID-альбом применяется, даже если в ответе AcoustID нет отдельного артиста релиз-группы.

#### 6.3. Запись тегов

В `write_back_tags` при применении альбома:

```rust
write.album = candidate.album.clone();
write.album_artist = candidate
    .album_artist
    .clone()
    .or_else(|| candidate.artist.clone());
```

Иначе в файл попадёт альбом без album artist.

### Шаг 7. Удалить кэш MusicBrainz

В `cache.rs`:

- удалить `musicbrainz_key`;
- обновить doc-комментарии, оставив только AcoustID-кэш.

В `manager.rs` больше не должно быть обращений к `cache::get`/`cache::put` с провайдером `"musicbrainz"`.

Старые строки `metadata_cache` с `provider = 'musicbrainz'` перестают читаться. Их нужно удалить миграцией (см. шаг 8).

### Шаг 8. Миграция и версия идентификации

Создать `migrations/0011_remove_musicbrainz.sql`:

```sql
-- Кэш MusicBrainz больше не используется: провайдер удалён из приложения.
DELETE FROM metadata_cache WHERE provider = 'musicbrainz';
```

Не удалять колонки `recording_mbid`, `release_mbid`, `release_group_mbid`, `artist_mbid`:
- `release_group_mbid` используется Cover Art Archive;
- `release_mbid` может быть использован для CAA-обложки старых строк;
- остальные сохраняют историю и не влияют на работу.

При желании в этой же миграции можно обновить только комментарии (если проект допускает изменение исторических файлов миграций; безопаснее не трогать `0007` и ограничиться новой миграцией).

В `model/src/identification/mod.rs`:

```rust
pub const IDENTIFICATION_VERSION: i64 = 2;
```

Следствия:

- `reset_versions` при старте вернёт строки версии 1 в очередь;
- отпечатки уже сохранены, повторное декодирование файлов не потребуется;
- ответы AcoustID могут быть взяты из кэша, если не истекли;
- старые строки с `source = 'musicbrainz'` не удаляются, но новые результаты будут иметь `source = 'acoustid'` или `'manual'`.

Если массовая переоценка нежелательна, версию можно не поднимать. Рекомендуемый вариант — поднять, так как меняется источник и правила заполнения полей.

### Шаг 9. Удалить ссылки MusicBrainz из модели, API и UI

#### 9.1. Модель

В `model/src/models.rs`:

- удалить `IdentificationLinks`;
- удалить поле `links` из `TrackIdentification`;
- обновить комментарий к `MetadataCandidate`: «кандидат, найденный AcoustID»;
- уточнить комментарии к MBID-полям:
  - `recording_mbid`, `release_group_mbid`, `artist_mbid` приходят из AcoustID;
  - `release_mbid` — устаревшее поле, новыми результатами не заполняется;
- обновить комментарий к `cover_available`: обложка доступна в Cover Art Archive.

`recording_mbid`, `release_mbid`, `release_group_mbid`, `artist_mbid` в `MetadataCandidate` оставить: это данные AcoustID/исторические данные, они не создают сетевых запросов к MusicBrainz.

#### 9.2. Репозиторий

В `model/src/repo/identification.rs`:

- удалить построение `links` в `get_identification`;
- удалить построение `links` в `review_list`;
- убрать из `SELECT` поля `recording_mbid`, `release_mbid`, `release_group_mbid`, если они больше не нужны для ответа API;
- оставить запись этих колонок в `save_result` и `apply`, если решено сохранять историю (рекомендуется оставить);
- добавить комментарий, что MBID-колонки — исторические/диагностические.

#### 9.3. API приложения

В `app/src/api.rs`:

- удалить `IdentificationLinks`;
- удалить поле `links` из `TrackIdentification`;
- в `MetadataCandidate` достаточно оставить поля, которые реально отображаются: `title`, `artist`, `album`, `album_artist`, `year`, `genre`, `track_no`, `disc_no`, `acoustid_id`, `cover_available`. MBID-поля в клиентском DTO не нужны, если UI их не показывает.

#### 9.4. UI

В `app/src/components/metadata.rs`:

- строка 233: заменить «через AcoustID и MusicBrainz» на «через AcoustID; обложки — из Cover Art Archive»;
- строка 246: hint согласия — «Согласие на запросы к AcoustID и Cover Art Archive»;
- строки 425–430: оставить ссылки только на AcoustID и Cover Art Archive, убрать `musicbrainz.org`;
- строки 784–788: удалить блок ссылки `row.links.recording`;
- строки 976–980: удалить блок «Открыть в MusicBrainz»;
- проверить, что после удаления `links` нет обращений к `row.links`.

В `candidate_block` можно оставить строки года, жанра, номера трека и диска: они просто не будут отображаться, пока поля `None`. Если нужен более чистый UI под новый источник, их можно скрыть, но это не обязательно для удаления MusicBrainz.

### Шаг 10. Обновить документацию и комментарии

В `doc/METADATA_IDENTIFICATION_PLAN.md`:

- заменить архитектуру `AcoustID → MusicBrainz → Cover Art Archive` на `AcoustID → Cover Art Archive`;
- удалить MusicBrainz API из списка источников и примеров;
- переписать разделы:
  - `7.3 MusicBrainz` — удалить;
  - `7.4 Cover Art Archive` — оставить, указать `release-group` как основной путь;
  - `7.5 rate limits` — AcoustID 400 мс, CAA 1000 мс;
  - описание полей — убрать год/жанр/номер трека/диска из автоматически получаемых;
  - описание `links` в API — удалить;
  - схему модулей — `coverart.rs` вместо `musicbrainz.rs`;
  - чек-лист — убрать пункт «MusicBrainz client»;
  - риски — добавить, что AcoustID не даёт год/жанр/номера.
- обновить `source` в примерах схемы: `acoustid|manual`, с оговоркой про исторические `musicbrainz`.

В `doc/PLAN.md`:

- строка 23: онлайн-обогащение через AcoustID + Cover Art Archive;
- строка 269: поиск обложки по release-group MBID из AcoustID;
- строка 480: чек-лист «Онлайн-обложки (Cover Art Archive)».

В `migrations/0007_track_identification.sql` комментарии можно не менять: это применённая историческая миграция. Актуальное состояние описывается новой миграцией и документацией.

### Шаг 11. Проверка и тесты

#### Автоматические проверки

```bash
cargo check --workspace
cargo test -p model
cargo test --workspace
```

Добавить/обновить тесты:

- `acoustid.rs`: на фикстурах `RECORDINGS` / `RELEASEGROUPS`, добавленных в шаге 2 из рабочих ответов, проверить:
  - `candidate.title == "Die Krone der Schöpfung: An ein Kind"`;
  - `candidate.artist == "Megaherz"`;
  - `candidate.album == "Herzwerk"`;
  - `candidate.album_artist == "Megaherz"`;
  - `candidate.recording_mbid == "0be4399f-d292-47c3-afbd-e1bfa3d4d356"`;
  - `candidate.release_group_mbid == "9c6b33b8-a76e-380b-ba42-f05789924846"`;
  - `candidate.artist_mbid == "9aa69733-db92-44b2-b1dc-76cc68b462cc"`;
  - `candidate.acoustid_id == "b5d2637c-aab4-44df-ae18-e846c9af1a3d"`;
  - `score == Some(0.96640956)`;
  - `release_mbid`, `year`, `genre`, `track_no`, `disc_no` равны `None`;
- `acoustid.rs`: отсутствие артистов релиз-группы не ломает результат;
- `acoustid.rs`: при нескольких релиз-группах выбирается `type: "Album"`;
- `acoustid.rs`: `combine` берёт релиз-группу из результата с тем же `id`, что и лучший recording-результат;
- `coverart.rs`: `cover_url` выбирает release MBID, затем release-group MBID;
- `coverart.rs`: при отсутствии обоих MBID возвращается `None`;
- `merge.rs`: без изменений, но проверить, что альбом без `album_artist` применяется через fallback (тест на уровне `apply` сложен из-за БД; минимум — тест `applicable_fields` + ручная проверка);
- существующие тесты AcoustID должны проходить без MusicBrainz.

Полезно также проверить, что в ответе AcoustID не появляются поля, которых там нет: тест на `year == None`, `genre == None`, `release_mbid == None` защищает от случайного возврата MusicBrainz-обогащения в будущем.

#### Проверка отсутствия MusicBrainz API

После изменений выполнить:

```bash
rg -n "musicbrainz\.org/ws|MB_BASE|MbClient|musicbrainz_key|provider = 'musicbrainz'|musicbrainz_rs" \
  model server app migrations Cargo.toml
```

Ожидаемо: совпадений в рабочем коде нет. Допустимы:

- исторические комментарии в старых миграциях;
- документация, где явно описано, что MusicBrainz удалён;
- тестовые фикстуры старых данных, если они нужны для обратной совместимости.

#### Ручной сценарий

1. Указать ключ AcoustID в настройках.
2. Добавить трек без тегов.
3. Запустить определение метаданных.
4. Проверить, что заполнились название, исполнитель, альбом, артист альбома (если AcoustID его отдал) и обложка.
5. Проверить, что обложка скачана с `coverartarchive.org`, а в логах нет запросов к `musicbrainz.org`.
6. Открыть список проверки и диалог трека: ссылок MusicBrainz быть не должно.
7. Проверить трек, у которого уже есть обложка: повторная загрузка не должна происходить.
8. Проверить старую строку с `release_mbid` и без `release_group_mbid`: обложка при необходимости должна подтягиваться через Cover Art Archive по release MBID.
9. Проверить трек, у которого AcoustID не нашёл совпадений: статус `no_match`, приложение работает без ошибок.
10. Перезапустить приложение: очередь, статусы и кэш не ломаются.

## 7. Чек-лист изменений по файлам

| Файл | Действие |
|---|---|
| `model/src/identification/coverart.rs` | создать: CAA-клиент, `fetch_cover`, `cover_url`, константы, тесты |
| `model/src/identification/musicbrainz.rs` | удалить |
| `model/src/identification/mod.rs` | убрать `musicbrainz`, добавить `coverart`, обновить doc и `USER_AGENT`, поднять `IDENTIFICATION_VERSION` |
| `model/src/identification/manager.rs` | удалить `mb`, шаг enrichment и inline-слияние MB-кандидата; добавить `cover_art`; упростить `lookup`; обновить `apply` и `write_back_tags`; добавить fallback album artist |
| `model/src/identification/acoustid.rs` | два POST (`recordings`, `releasegroups`) + `combine`; разобрать `releasegroups[].artists` и `releasegroups[].type`; заполнить `album_artist`; выбирать `Album`; добавить фикстуры и тесты по рабочему ответу |
| `model/src/identification/cache.rs` | удалить `musicbrainz_key` |
| `model/src/identification/providers.rs` | обновить комментарии про source/score/лимиты |
| `model/src/models.rs` | удалить `IdentificationLinks` и `links`, обновить комментарии к кандидату |
| `model/src/repo/identification.rs` | убрать `links` и лишние MBID из ответов; сохранить запись MBID при необходимости |
| `app/src/api.rs` | удалить `IdentificationLinks`, поле `links`; оставить нужные поля кандидата |
| `app/src/components/metadata.rs` | удалить ссылки и упоминания MusicBrainz, обновить тексты |
| `migrations/0011_remove_musicbrainz.sql` | создать очистку кэша `provider = 'musicbrainz'` |
| `doc/METADATA_IDENTIFICATION_PLAN.md` | переписать архитектуру и разделы про источники |
| `doc/PLAN.md` | обновить описание онлайн-метаданных и чек-лист |

## 8. Риски и меры

| Риск | Мера |
|---|---|
| Альбом перестанет применяться, потому что из MusicBrainz приходил `album_artist` | Разобрать `releasegroups[].artists` в AcoustID и добавить fallback на исполнителя трека/текущего артиста |
| AcoustID не отдаёт год, жанр, номер трека и диска | Явно задокументировать; оставить эти поля для ручного заполнения и существующих тегов |
| Новые треки не получат `release_mbid`, а старый код обложки ожидал его | Основной путь CAA — по `release_group_mbid`; `release_mbid` использовать только как fallback для старых строк |
| Поднятие `IDENTIFICATION_VERSION` вызовет массовую переоценку | Отпечатки уже сохранены; AcoustID-ответы кэшируются; при необходимости версию можно не поднимать |
| Старые строки имеют `source = 'musicbrainz'` | Не перезаписывать исторические данные; новые результаты будут `acoustid`/`manual`; UI не показывает `source` как активный сервис |
| Старые строки `metadata_cache` с MusicBrainz останутся | Удалить миграцией `0011` |
| Ссылки MusicBrainz останутся в UI | Удалить `IdentificationLinks`, поле `links` и все обращения в `metadata.rs`; проверить `rg "MusicBrainz"` |
| Случайный прямой запрос к MusicBrainz останется | Финальная проверка `rg "musicbrainz\\.org/ws|MB_BASE|MbClient"` |

## 9. Критерии готовности

- [ ] В коде нет `MbClient`, `MB_BASE`, `musicbrainz_key`, inline-слияния MB-кандидата и шага enrichment.
- [ ] Нет HTTP-запросов к `musicbrainz.org/ws/2`.
- [ ] AcoustID lookup делает два POST: `meta=recordings` и `meta=releasegroups`, результаты объединяются через `combine`.
- [ ] Метаданные трека заполняются из AcoustID: title, artist, album, album_artist (если есть), MBID, score.
- [ ] Обложка скачивается из Cover Art Archive по `release_group_mbid` (и по `release_mbid` для старых строк).
- [ ] Создание альбома работает без отдельного `album_artist` (fallback).
- [ ] В настройках, списке проверки и диалоге трека нет ссылок и упоминаний MusicBrainz.
- [ ] `metadata_cache` очищен от записей MusicBrainz миграцией.
- [ ] `cargo check --workspace` и `cargo test` проходят.
- [ ] Старая библиотека открывается без потери данных; исторические MBID-поля не ломают API.
- [ ] Документация описывает только AcoustID и Cover Art Archive.

## 10. Что не входит в эту задачу

- Удаление MBID-колонок из `track_identification` и сжатие схемы БД.
- Удаление полей `year`, `genre`, `track_no`, `disc_no`, `album_artist` из кандидата и DTO: они остаются для существующих данных и возможного ручного заполнения.
- Добавление новых источников метаданных.
- Изменение логики согласия, ключа AcoustID, порогов score и записи тегов.
- Переписывание исторической документации, где MusicBrainz упоминается как прошлое состояние проекта; актуальные планы и архитектура должны быть обновлены.
- Возврат откаченных несвязанных исправлений: защита `next_packet` от бесконечного цикла в `fingerprint.rs` и `updated_at = ?` в `repo::identification::enqueue`. Их нужно оформить отдельными задачами.
