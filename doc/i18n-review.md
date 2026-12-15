# Ревью i18n-коммита `e2dd62a`: что осталось

Проверялся коммит `feat(i18n): полная локализация UI — ru/en, переключение на лету`
(41 файл, +2972/−694). Часть замечаний исправлена сразу (список ниже), остальные
описаны здесь — их правки меняют контракт с сервером, схему ключей или тестовую
инфраструктуру и потому вынесены в отдельную задачу.

Уровень: **HIGH** — видимый пользователю неверный язык в основной сценарии,
**MEDIUM** — заметный дефект или хрупкий контракт, **LOW** — пограничный случай,
чистка, сопровождение.

---

## Исправлено в этом же коммите

| Что | Где |
| --- | --- |
| Clippy-предупреждения, из-за которых падал CI-джоб `clippy` (`-D warnings`) | `app/src/app.rs`, `app/src/components/smart.rs`, `app/src/pages/playlist.rs`, `app/src/pages/settings.rs` |
| `EmptyState` рендерил `title`/`hint` один раз (`{(title)()}`), заголовки не переводились при смене языка | `app/src/components/ui.rs:82` |
| `ToggleRow`/`SliderRow` рендерили `label`/`hint` один раз | `app/src/components/metadata.rs:456`, `:475` |
| Шапка `/playlist/:id` не перерисовывалась на смену локали (не читался `i18n.get_locale()`, в отличие от album/artist/smart) | `app/src/pages/playlist.rs:63` |
| `activity_label` для неизвестного значения возвращал «Ночь» (подпись `sleep`), теперь значение проходит как есть; добавлен `wake_up` (пресет «Утро» отдаёт activity `wake_up`) | `app/src/components/smart.rs:53` |
| Чипы занятий на `/smart` дублировали match по ключам локали — заменены на общий `activity_label` | `app/src/pages/smart.rs:25` |
| `aria-label="Language"` был жёстко английским, в `<option>` показывались коды `ru`/`en` — теперь перевод из `common_language` и эндонимы («Русский» / «English») | `app/src/components/language_selector.rs:14-28` |

Проверено после правок: `cargo clippy --workspace --all-targets -- -D warnings`,
`cargo check -p app --target wasm32-unknown-unknown`, `cargo test -p app` (18 тестов),
паритет ключей `ru`/`en` (369/369, одинаковые плейсхолдеры, пустых значений нет).

---

## HIGH

### 1. Ошибки API показываются по-русски при английском интерфейсе

`app/src/api.rs:91-92`, `:125`, `:134`:

```rust
ApiError::Network(e) => write!(f, "сеть недоступна: {e}"),
ApiError::Server(code, msg) => write!(f, "ошибка {code}: {msg}"),
… map_err(|e| ApiError::Network(format!("некорректный JSON: {e:?}")))
```

`ApiError::message()` — это единственный текст, который попадает в тосты
(`toasts.error(err.message())`, 10+ мест: `menu.rs:319`, `create_playlist.rs:213`,
`smart.rs:399`, `metadata.rs:93/143/168/197/726/743/760/…`) и в `PageError`
(`pages/album.rs`, `artist.rs`, `playlist.rs`, `smart.rs`).

Русский при этом не только префикс клиента: `msg` — это `Problem.message` от
сервера, а сервер формирует его по-русски (`server/src/app_router/api_router.rs:217,
310, 325, 480-493`, `media_router.rs:44-109`, `server/src/error.rs`). То есть при
`en` пользователь видит «ошибка 400: поле: tempo_min».

Ожидаемо: клиент переводит только *свою* обёртку (`network_unavailable`,
`server_error` с кодом, `invalid_json`), а сервер отдаёт машиночитаемый `code`
(`error.rs` уже отдаёт `AppError::code()`), который клиент маппит в ключ локали;
свободный `message` остаётся диагностикой (лог/тултип), а не текстом тоста.

### 2. Причины подбора в умных плейлистах — русские строки с сервера

`app/src/pages/smart.rs:561` — попап «Почему этот трек» печатает
`smart.reasons` как есть:

```rust
{smart.reasons.iter().map(|r| view! { <li>{r.clone()}</li> }).collect_view()}
```

Строки собирает `server/src/smart/score.rs:74-79, 87, 103`:

```rust
"bpm" => format!("темп ~{:.0} BPM", …),
"energy" => "подходящая энергия", "valence" => "подходящее настроение",
"danceability" => "танцевальный ритм", "acousticness" => "акустическое звучание",
_ => "инструментальное",
… "высокая энергия", "часто слушаешь в это время"
```

Плюс `server/src/smart/mod.rs:93-103` отдаёт русские `title`/`reason`
(«Сейчас уместно: {preset}», «сценарий «{a}» и время суток», «Новинки»,
«пока без истории — начни со свежего»), а `SmartPreset.title/description` —
русские названия пресетов (`server/src/smart/presets.rs`).

Клиент компенсирует это только для *известных* ключей (`preset_title`,
`preset_description`, `suggestion_reason`), всё остальное падает в fallback и
остаётся русским. Плюс сам попап рендерится один раз при построении строки
таблицы, поэтому даже переведённые части не обновятся при смене языка.

Ожидаемо: сервер отдаёт структуру (`reason.kind = "bpm" | "energy" | …`,
`reason.value`), клиент рендерит её через ключи локали; для пресетов и
suggestion — только `key`, без готовых `title`/`description` в ответе (или с
ними как fallback для неизвестных ключей).

### 3. `suggestion_reason` распознаёт смысл по русскому тексту

`app/src/components/smart.rs:71-84`:

```rust
if let Some(rest) = reason.strip_prefix("сценарий «") && let Some(activity) = rest.split('»').next() { … }
if reason == "время суток и твоя история" { … }
if reason == "пока без истории — начни со свежего" { … }
```

Любое изменение формулировки на сервере (или добавление третьего варианта)
молча ломает локализацию: строка просто пройдёт как есть, по-русски. Это тот же
корень, что и п.2, но отдельный риск: здесь сравнение идёт по *всему* тексту,
включая кавычки-ёлочки и тире.

---

## MEDIUM

### 4. `mood_tags` и `genre_family` в попапе — сырые значения таксономии

`app/src/pages/smart.rs:564-569` печатает `smart.features.mood_tags`
(`calm`, `happy`, `melancholic`, `sad`, `aggressive`, `dark`, `uplifting`,
`romantic`, `focused`, `party` — `server/src/analysis/classify.rs:18-50`) и
`genre_family` (`rock`, `hiphop`, `electronic`, …) как есть. Это идентификаторы,
а не подписи: в UI они выглядят как машинные коды, а при появлении нового тега
на сервере локализовать его будет нечем. Нужен маппинг `tag -> ключ локали`
(с fallback на сам тег) или человекочитаемые подписи в API.

### 5. Эквалайзер: «Custom», «EQ», «PRE» и названия пресетов — не переводятся

`app/src/components/equalizer.rs`:

- `:76` — `<option>` «Custom» (`EQ_CUSTOM_ID`);
- `:67` — `{p.name}` из `EQ_PRESETS` (`app/src/state.rs:390-465`: «Flat», «Rock»,
  «Bass Boost», …) — английские названия в обоих языках;
- `:53` — бейдж «EQ»; `:126` — подпись «PRE» (сокращение preamp);
- `:122` — `aria-label="Preamp"` жёстко английский.

Остальной панели локализация сделана (`eq_onoff`, `eq_preset`, `eq_band`,
`eq_reset`), поэтому эти пять мест выбиваются. Для `aria-label` нужен ключ
(например `eq_preamp`), для «Custom» — `eq_custom`; названия пресетов
осмысленно оставить английскими (как в Winamp), но это стоит зафиксировать.

### 6. `update_store::state_notes` не подписан на локаль

`app/src/update_store.rs:44`:

```rust
let current = i18n.get_locale_untracked().to_string();
```

Вызывается из `move || state_notes(&state.get(), i18n)`
(`app/src/components/update_banner.rs:70`). Подписка есть только на состояние
обновления, поэтому release notes остаются на языке, активном при монтировании,
до следующего изменения состояния. Нужен `get_locale()` вместо
`get_locale_untracked()` (или явное чтение локали рядом с вызовом).

### 7. Строки вне фронтенда: SSR-шелл и нативная оболочка

- `server/src/app_router/index_router.rs:58` — `<p>«Загрузка…»</p>` в SSR-разметке:
  локаль на этом этапе неизвестна (CSR-пролог до гидратации), поэтому текст
  всегда русский. Как минимум стоит заменить на нейтральное/безъязычное
  (спиннер, «Audify») или на две строки и прятать лишнюю по `lang`.
- `src-tauri/src/lib.rs:24` — заголовок диалога выбора папки «Выберите папку с
  музыкой»; `:79-80` — пункты трея «Показать Audify» / «Выход». Нативная часть
  i18n не имеет вовсе: язык берётся из локали фронтенда только если его туда
  прокинуть (команда/событие), сейчас — всегда русский.

### 8. Ключи локали, которые никто не использует (18)

Проверено поиском по `app/src/**/*.rs` (совпадения вида `common_no_tracks`,
`common_create_playlist`, `settings_theme_light` — это другие ключи):

`artist_delete_msg`, `common_create`, `common_delete`, `common_no`, `common_ok`,
`common_other_actions`, `common_yes`, `eq_toggle_hint`, `menu_confirm_delete_text`,
`menu_confirm_delete_yes`, `menu_remove_from_library`, `metadata_field_no`,
`nav_smart_playlists`, `player_playpause_title`, `playlist_name_label`,
`settings_theme`, `smart_reanalyze_started`, `tracks_albums_count`.

Часть из них — следы старого текста, часть — заготовки под неперенесённые
подписи. Мёртвые ключи в двух файлах надо либо удалить, либо использовать.
Отдельно: `tracks_albums_count` — единственный ключ с одинаковым текстом в
`ru` и `en`, то есть по нему не видно, переведён он или забыт.

---

## LOW

### 9. Паритет ключей `ru`/`en` ничем не проверяется

Сейчас 369/369 и одинаковые плейсхолдеры — но это заслуга ручной сверки. Если
ключ добавить только в `en`, `leptos_i18n` печатает warning в `build.rs`
(`Key "…" is present in locale "en" but not in default locale, it is ignored`),
а сборка проходит. Предложение: тест в `app/` (или проверка в `build.rs`),
сравнивающий наборы ключей и наборы `{{ … }}`-плейсхолдеров в обоих файлах —
тогда расхождение ломает CI, а не доезжает до пользователя.

### 10. Нет тестов на локализацию и на хелперы

Покрытие i18n сейчас нулевое: 18 тестов в `app/` — это эквалайзер и состояние
плеера (`app/src/components/equalizer.rs`, `app/src/state.rs`). Не покрыто:

- `plural_form` / `count_tracks` / `count_albums` (`app/src/lib.rs:21-52`) —
  русские формы (0, 1, 2-4, 5-20, 21, 111) и английские (1/other);
- `t_string!`-хелперы с match по ключу: `preset_title`, `preset_description`,
  `activity_label`, `suggestion_reason`, `status_label`, `field_label`,
  `theme_label`, `style_label`, `normalize_label` — в первую очередь fallback
  на неизвестное значение (после правки `activity_label` это уже не «Ночь»);
- реактивность: смена локали перерисовывает уже смонтированные подписи
  (регрессия ровно того класса, что поймана в `EmptyState`/`ToggleRow`).

Для последнего нужен браузерный тест (`wasm-bindgen-test` + `csr`): смонтировать
компонент, переключить локаль, проверить текст. Без него подобные ошибки ловятся
только глазами.

### 11. Дублирование: `repeat_label` мёртв

`app/src/components/table.rs:256-262` — `pub fn repeat_label(mode, i18n)`,
который никто не вызывает: в плеере та же match продублирована инлайном
(`app/src/components/player.rs:386-390`). `pub` в библиотечном крейте не даёт
`dead_code`, поэтому дубль не виден ни clippy, ни ревью. Оставить одну
реализацию.

### 12. Мелочи, которые стоит знать (не баги)

- `<Title text="Audify"/>` (`app/src/app.rs:107`) статичен — это имя приложения,
  переводить не нужно.
- `BPM` (`pages/smart.rs:462, 509`) и `LUFS` (`components/playback_settings.rs:77,
  161`) оставлены как технические единицы — осознанно.
- `format_duration` (`api.rs:532`) — `mm:ss`, локаль-нейтрально; полноценное
  `Intl.DateTimeFormat` понадобится только при выводе дат.
- Тост фиксирует текст в момент показа (`ToastStore::push` принимает `String`):
  уже висящие тосты при смене языка не переведутся. Приемлемо, но если нужно —
  хранить ключ + параметры вместо готовой строки.
- `t_string!` требует литеральный ключ, поэтому динамические подписи идут через
  match-хелперы (`preset_title`, `activity_label`, `status_label`, …). Это
  осознанный паттерн, а не обход — при добавлении ключа не забывайте про
  соответствующую ветку.
- Смена языка не пересоздаёт `ActionsMenu`/`DetailHeader` сами по себе: текст
  приходит пропом `confirm_message: String` и обновляется только потому, что
  родительская страница перерисовывается на смену локали (см. п. `get_locale()`
  в album/artist/playlist/smart). Новые страницы должны повторять этот приём.
