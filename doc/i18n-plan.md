# План внедрения i18n (по образцу `~/workspace/dev-tools`)

## Цель
Подключить `leptos_i18n` для CSR Leptos 0.8 приложения, с локалями `ru`/`en`, переключателем языка и сохранением выбора.

## Референс (dev-tools)
- `Cargo.toml` (workspace): `leptos_i18n = { version = "0.6", default-features = false, features = ["csr"] }`, `leptos_i18n_macro = "0.2"`, `leptos_i18n_build = { version = "0.6", features = ["pretty_print"] }`.
- `app/build.rs`: `Config::new("en")?.add_locale("ru")?.parse_options(ParseOptions::default().interpolate_display(true))`; генерация модуля в `OUT_DIR/i18n`.
- `app/src/lib.rs`: `include!(concat!(env!("OUT_DIR"), "/i18n/mod.rs"));`.
- `app/src/app.rs`: `<I18nContextProvider>` оборачивает приложение; `use_i18n()` + `t!`/`t_display!` для строк.
- `app/locales/{en,ru}.json`: плоские ключи, интерполяция `{{ var }}`.
- `app/src/components/layout/language_selector.rs`: выбор локали, `localStorage("lang")` + язык браузера (`navigator.language`) как fallback.

## План изменений (audiofy)

### 1. Зависимости
- `Cargo.toml` (workspace `[workspace.dependencies]`): добавить
  - `leptos_i18n = { version = "0.6", default-features = false, features = ["csr"] }`
  - `leptos_i18n_macro = { version = "0.2" }`
  - `leptos_i18n_build = { version = "0.6", features = ["pretty_print"] }`
- `app/Cargo.toml`:
  - `[dependencies]`: `leptos_i18n.workspace = true`, `leptos_i18n_macro.workspace = true`
  - `[build-dependencies]`: `leptos_i18n_build.workspace = true`
- Гидратации нет, поэтому hydrate-фичи не подключать.

### 2. Локали и codegen
- Создать `app/locales/ru.json` и `app/locales/en.json` (плоская структура ключей).
- Добавить `app/build.rs` (по образцу dev-tools):
  - дефолтная локаль `ru` (текущий UI на русском), вторая — `en`;
  - `Config::new("ru")?.add_locale("en")?.parse_options(ParseOptions::default().interpolate_display(true))`;
  - генерация в `PathBuf::from(std::env::var_os("OUT_DIR").unwrap()).join("i18n")`;
  - `println!("cargo::rerun-if-changed=build.rs");`, `rerun_if_locales_changed()`.
- `app/src/lib.rs`: добавить `include!(concat!(env!("OUT_DIR"), "/i18n/mod.rs"));`.

### 3. Провайдер и bootstrap
- `app/src/app.rs`: импорт `use crate::i18n::*;`; обернуть содержимое `App` в `<I18nContextProvider>...</I18nContextProvider>` (чтобы все страницы/компоненты были внутри контекста).
- Начальная локаль при старте (эффект в корне/отдельном компоненте):
  1. значение `localStorage["lang"]` (через `gloo_storage::LocalStorage`, уже используется в `state.rs`);
  2. иначе язык браузера `web_sys::window().navigator().language()` (`ru*` => `ru`, иначе `en`);
  3. иначе `ru`.
- Применить через `i18n.set_locale(...)` и синхронизировать селектор. Логику вынести в небольшой хелпер (например, `app/src/components/language_selector.rs` + утилита чтения языка браузера).

### 4. Компонент переключателя языка
- Добавить `app/src/components/language_selector.rs` (аналог dev-tools, адаптированный под текущий UI без `SelectInput` из dev-tools):
  - выбор `ru`/`en` (`<select>`/компактная кнопка), стиль в духе шапки (`nav-ink`);
  - при смене: `set_locale` + `LocalStorage::set("lang", value)`.
- Экспортировать в `app/src/components/mod.rs`.
- Разместить в `app/src/components/layout.rs` (`Header`) рядом с настройками/переключателем темы; учесть компактность на mobile.

### 5. Извлечение строк (ключевые зоны)
- `app/src/app.rs`: `Title`, текст 404 / «На главную».
- `app/src/components/layout.rs`: placeholder поиска, «Импорт треков», «Проверка обновлений…» / «Проверить обновления», aria/title настроек и темы, подписи темы.
- `app/src/state.rs`: `ThemeMode::label`, `UiStyle::label`, `NormalizeMode::label`, сообщения ошибок воспроизведения/тостов (где это UI-текст).
- `app/src/components/update_banner.rs`: статусы («Скачивание…», «Установка…», «установлена», «Доступно обновление…»), кнопки («Установить обновление/Не сейчас/Перезапустить/Позже»); заметки релиза оставить через `state_notes()` (уже двуязычные), локализовать fallback-строки.
- `app/src/components/library_settings.rs`: все видимые строки, подписи фаз переноса, диалог подтверждения, ошибки/тосты.
- `app/src/pages/*.rs` и `app/src/components/{player,menu,smart,metadata,import,create_playlist,toast,ui,...}.rs`: заменить хардкод русских литералов на ключи (`t!`/`t_display!`/`t_string!` по контексту).
- Динамика — через интерполяцию (`{{name}}`, `{{count}}`, `{{version}}` и т.п.) вместо `format!` там, где это строка перевода.
- Служебные/не-UI строки (логи, внутренние идентификаторы, ключи localStorage, пути API) не переводить.

### 6. Именование ключей
- Плоские ключи с префиксом домена (совместимо со схемой dev-tools): `common_*`, `nav_*`, `home_*`, `library_*`, `settings_*`, `player_*`, `smart_*`, `update_*`, `import_*`, `playlist_*`, `album_*`, `artist_*`.
- `ru.json` заполнять фактическими текущими строками (без изменения смысла), `en.json` — эквивалентным переводом.
- Порядок работ: общие компоненты/шапка/апдейтер/настройки, затем страницы.

### 7. Особые случаи
- `format!` с числами/плюрализацией: для простых случаев — интерполяция; для русских/английских форм множественного числа проверить поддержку plural rules в `leptos_i18n 0.6`, иначе использовать явные ветки/отдельные ключи.
- Строки, формируемые вне реактивного view (например, в `state.rs`) но показываемые в UI: переносить форматирование в место рендера или передавать уже локализованный текст из контекста; для toast-ошибок локализовать в вызывающем view/обработчике, где доступен `use_i18n()`.
- Бренд `Audify` не переводить; локализовать только описательные заголовки/подписи.

### 8. Проверка
- `cargo check -p app --target wasm32-unknown-unknown` (или штатная сборка проекта) после codegen.
- Ручная проверка: автодетект языка браузера, переключение ru/en, сохранение в localStorage, корректный fallback, отсутствие пропущенных ключей (рассинхрон ключей между локалями должен ловиться на этапе сборки/codegen).
- Проверить desktop shell (Tauri) и web-сборку: строка языка должна читаться из одного `localStorage` в обоих режимах.
