# План: preview-обложки при импорте

## Цель
- При импорте и любом добавлении обложки создавать уменьшенный preview.
- Отдавать preview по умолчанию для UI, чтобы снизить трафик и расход памяти при рендеринге.
- Сохранить оригинал обложки для полного просмотра/замены.

## Текущее состояние (точки изменений)
- Импорт: `model/src/importer/mod.rs` (`write_cover`, `store_cover`, `store_images`, `upsert_track`) сохраняет только оригинал в `covers/albums/...` и пишет `albums.cover_path`.
- Sidecar/embedded выбор: `model/src/importer/covers.rs` (`store_cover_bytes`, `pick_cover`).
- Идентификация: `model/src/identification/manager.rs` скачивает cover через CAA и пишет `albums.cover_path` через `covers::store_cover_bytes`.
- Ручная установка обложки артиста: `server/src/app_router/api_router.rs::set_artist_cover` пишет `covers/artists/...` и `artists.image_path`.
- Раздача: `server/src/app_router/media_router.rs::serve_cover/serve_image` читает и отдаёт исходный файл целиком.
- UI: `app/src/components/cover.rs` + `app/src/api.rs::cover_url` всегда грузят `/api/media/covers/{kind}/{id}`.
- Схема: `albums.cover_path`, `artists.image_path`, `playlists.cover_path`, `album_images.path` (`migrations/0001_init.sql`, `0003_album_images.sql`).

## План реализации

### 1. Формат и политика preview
- Добавить единый формат preview: JPEG или WebP, фиксированный лимит по длинной стороне `320px` (достаточно для карточек/списков, кратно типичным сеткам), `quality ~78`, без апскейла.
- Сохранять aspect ratio оригинала; не делать crop.
- Для альбомов/артистов хранить preview отдельным файлом рядом с оригиналом:
  - оригинал: `covers/albums/<hash>.<ext>` (как сейчас)
  - preview: `covers/albums/previews/<hash>.jpg` (или `.webp`, выбрать один формат и зафиксировать в коде).
- Для галереи альбома (`album_images`) в первом этапе не менять схему; обработать только cover-пути, используемые UI (`album/artist/playlist`).

### 2. Зависимости и утилита генерации
- `model/Cargo.toml`: добавить crate для декодирования/ресайза (`image` с минимальными features: jpeg/png/webp/bmp/gif/tiff + jpeg/webp encoder) либо `image` + `fast_image_resize` (если нужен контроль по памяти/скорости).
- Новый модуль `model/src/importer/cover_preview.rs` (или расширение `covers.rs`):
  - `fn generate_preview_bytes(input: &[u8], max_side: u32) -> Result<Vec<u8>, PreviewError>` (декод, resize, encode).
  - `fn preview_rel_for_cover(rel: &str) -> Option<String>` (детерминированное имя preview).
  - `fn store_cover_and_preview(covers_dir, kind_dir, name, ext, data) -> Result<StoredCover, ...>` возвращает `{ original_rel, preview_rel }`.
  - `fn remove_cover_files(data_dir, original_rel, preview_rel)` для безопасной очистки.

### 3. Миграция БД
- Новая миграция `migrations/0013_cover_previews.sql`:
  - `ALTER TABLE albums ADD COLUMN cover_preview_path TEXT;`
  - `ALTER TABLE artists ADD COLUMN image_preview_path TEXT;`
  - (опционально, только если понадобится отдельное хранение) `ALTER TABLE playlists ADD COLUMN cover_preview_path TEXT;` — не требуется, т.к. playlist cover вычисляется динамически.
  - Индексы не нужны (поля не участвуют в поиске/джойнах).
- Обновить модели `model/src/models.rs`:
  - `AlbumSummary`/`AlbumWithArtist`/`ArtistWithCounts`/DTO, где используется cover, добавить `cover_preview_path` / `image_preview_path` (serde default для совместимости).

### 4. Импорт: генерация preview на запись
- `model/src/importer/covers.rs`:
  - оставить `store_cover_bytes` для обратной совместимости/внутреннего reuse;
  - добавить вариант, который пишет оригинал + preview атомарно по смыслу (preview можно перегенерировать при отсутствии).
- `model/src/importer/mod.rs`:
  - в `store_cover`/`write_cover`/`store_images` возвращать/сохранять preview-путь.
  - в `upsert_track` принимать `cover_preview_rel` и писать в `albums.cover_preview_path`:
    - `INSERT ... cover_path, cover_preview_path ...`
    - `ON CONFLICT(artist_id, title) DO UPDATE SET cover_path = COALESCE(albums.cover_path, excluded.cover_path), cover_preview_path = COALESCE(albums.cover_preview_path, excluded.cover_preview_path)`.
- При race/duplicate track (когда вставка трека не произошла) не оставлять осиротевшие preview-файлы сверх текущей политики для оригиналов.

### 5. Идентификация (CAA): preview для скачанных обложек
- `model/src/identification/manager.rs` (место после успешного `fetch_cover`):
  - вместо только `store_cover_bytes` сохранять original+preview.
  - при `UPDATE albums SET cover_path = ? ...` также выставлять `cover_preview_path = ?`, но только если у альбома ещё нет preview/cover (сохранить текущую семантику "не затирать существующее").
- Ошибка генерации preview не должна ломать применение метаданных: логировать warning и оставить оригинал (fallback на оригинал в API).

### 6. Ручная загрузка/выбор обложки (сейчас артист, в будущем альбом)
- Текущий flow: `app/src/pages/artist.rs` открывает native file picker и вызывает `POST /api/artists/{id}/cover` (`server/src/app_router/api_router.rs::set_artist_cover`), сервер читает локальный путь, валидирует расширение, копирует bytes в `covers/artists/`, обновляет `artists.image_path`, удаляет старый файл.
- Что учесть при доработке:
  - Генерировать preview из тех же bytes в том же запросе (до/вместе с commit в БД), не отдельным фоновым проходом.
  - Сохранять обе сущности: original (`covers/artists/<hash>.<ext>`) и preview (`covers/artists/previews/<hash>.jpg`/webp).
  - Расширить repo-обновление: записывать и `image_path`, и `image_preview_path` одной операцией (`set_artist_image` -> `set_artist_cover_paths`/транзакция), чтобы не было состояния "original есть, preview_path не записан" без fallback.
  - При повторном выборе тех же bytes (тот же hash) не удалять файл и не ломать URL; можно переиспользовать существующие original/preview.
  - При замене удалять старый original и старый preview (оба пути из БД), но только после успешной записи нового состояния; не удалять, если новый путь совпадает со старым.
  - Валидация: оставить whitelist расширений (`IMAGE_EXTS`), добавить ограничение на размер входного файла/декодированных пикселей (защита от огромных PNG/BMP), возвращать понятную `invalid_input` ошибку.
  - Ошибка генерации preview: либо отклонять операцию целиком (предпочтительно, чтобы не накапливать "полуобложки"), либо сохранять original с `image_preview_path=NULL` и логировать warning; выбрать один вариант и применить одинаково для артиста/альбома/идентификации. Для ручного выбора лучше явная ошибка пользователю.
  - Кэш/invalidation на фронте: существующий `cover_v` nonce оставить (мгновенное обновление после выбора), но базовый URL должен указывать на preview; `cover_key` после refetch данных тоже должен меняться.
  - Ответ API можно оставить `204 No Content` (как сейчас), но фронт должен перезагружать detail/artist, чтобы получить новый `image_preview_path`/`image_path` для cache key.
  - Закладывать общий helper для album cover picker (если будет добавлен): та же схема `store_cover_and_preview(kind=album/artist)`, та же очистка старых файлов.

### 7. API/раздача обложек
- `server/src/app_router/media_router.rs`:
  - `serve_cover` принимать query `size=preview|full` (по умолчанию `preview` для экономии трафика).
  - для `album`/`artist` брать preview-путь из БД; при `full` или отсутствии preview fallback на оригинал.
  - для `playlist` использовать текущую логику выбора cover-источника, но резолвить preview исходного альбома/артиста.
  - `serve_image` оставить общим; ETag/304 уже есть.
  - добавить `Cache-Control` безопасный для immutable content-addressed файлов (`private, max-age=31536000, immutable` можно для `?v=` версий) или оставить `no-cache` + ETag, но отдельно оценить; минимально сохранить корректную инвалидцию.
- `server/src/app_router/build_app_router.rs`: маршрут остаётся тем же.
- Repo-запросы (`model/src/repo/library.rs` и др.): выбирать `cover_preview_path`/`image_preview_path` в DTO/запросах, нужных для резолва.

### 8. Frontend: запрашивать preview
- `app/src/api.rs`: изменить `cover_url(kind, id)` на поддержку размера, напр. `cover_url(kind, id, size)` или `cover_preview_url`/`cover_full_url`.
- `app/src/components/cover.rs`:
  - по умолчанию грузить preview (`?size=preview`).
  - `cover_key`/`cover_v` включать в URL как сейчас для busting.
  - (опционально следующим шагом) для крупного просмотра/редактора добавить `full` вариант; для текущих карточек/хедеров достаточно preview.
- Проверить все места использования (`app/src/pages/artist.rs`, `album.rs`, `mod.rs`, `components/create_playlist.rs`).

### 9. Backfill существующих обложек
- Одноразовый backfill при старте (фоновой задачей) или отдельная maintenance-команда:
  - выбрать альбомы с `cover_path IS NOT NULL AND cover_preview_path IS NULL`.
  - выбрать артистов с `image_path IS NOT NULL AND image_preview_path IS NULL`.
  - для каждого файла сгенерировать preview, записать preview-путь в БД.
  - пропускать битые/отсутствующие файлы с warning, не блокируя старт.
- Сделать идемпотентным: повторный запуск не пересоздаёт существующие preview.

### 10. Очистка и консистентность
- При удалении альбома/артиста (`repo::library` delete-функции, которые возвращают файлы к удалению) возвращать и preview-пути.
- При ручной замене cover (артист/альбом): читать старые `*_path` и `*_preview_path`, писать новые пути одной DB-операцией, затем удалять старые файлы best-effort; если пути совпали (тот же hash/bytes) — не удалять.
- Не удалять preview/original, пока новый путь не сохранён в БД (иначе при ошибке БД потеряем рабочую обложку).
- Для идентификации/импорта при upsert не затирать существующий cover без явного правила; если cover уже есть, preview не должен подменять его на неожиданный вариант.
- `media_path_for` уже защищает от path traversal — использовать его и для preview-путей.

### 11. Тесты
- `model/src/importer/cover_preview.rs`: unit-тесты на генерацию (уменьшение размера, отсутствие апскейла, корректный формат, детерминированный preview path).
- `model/src/importer/covers.rs`/`importer/mod.rs`: тест, что импорт sidecar/front cover создаёт preview-файл и заполняет `cover_preview_path`.
- `model/src/identification/*`: тест на применение cover с preview (можно на уровне функции сохранения/merge, без реального HTTP).
- `server/src/app_router/media_router.rs`: тест/проверка выбора preview/full и fallback при отсутствии preview.
- Регрессия: существующие пути без preview продолжают отдаваться (fallback на original).

### 12. Риски и проверки
- Риск роста CPU при импорте: ресайз делать один раз на файл; ограничить максимальный размер входа (уже есть лимит CAA 5MB, для локальных файлов — защитный лимит/быстрый decode).
- Риск несовместимого формата: фиксировать выходной формат и content-type.
- Риск "битый preview, оригинал есть": API должен fallback на original.
- Проверка после реализации:
  - импорт папки с embedded/front cover создаёт `covers/*/previews/*`;
  - в БД заполнены `cover_preview_path`/`image_preview_path`;
  - Network в UI запрашивает `?size=preview` и получает заметно меньшие ответы;
  - при удалении/замене обложки preview не остаётся осиротевшим.
