# План реализации эквалайзера

## Цель
- Добавить в плеер расширенный режим с 10-полосным эквалайзером в стиле Winamp.
- Кнопка-триггер в панели плеера переключает компактный/расширенный режим.
- В расширенном режиме доступны: вкл/выкл эквалайзера, пресеты, preamp, вертикальные ползунки полос.

## Точки интеграции
- `app/src/components/player.rs` — UI плеера (кнопка-триггер, блок эквалайзера, раскладка расширенного режима).
- `app/src/state.rs` — состояние плеера/аудио (`PlayerState`), создание audio-графа Web Audio API, применение настроек EQ, persistence.
- `app/src/components/icons.rs` — иконка триггера эквалайзера (например `IconEq`/`IconSliders`).
- `app/src/components/mod.rs` — экспорт нового модуля, если EQ вынесен отдельно.
- `style/tailwind.css` — стили вертикальных слайдеров и контейнера EQ.
- `Cargo.toml` (workspace, секция `web-sys.features`) — фичи Web Audio API.

## UX / поведение
- В нижней строке `PlayerPanel` добавить кнопку-триггер EQ (рядом с transport/volume).
- Клик по триггеру: `eq_expanded = !eq_expanded`; панель переключается в расширенный режим (увеличенная высота/ширина, виден блок EQ).
- Повторный клик скрывает блок EQ, но не сбрасывает настройки.
- В блоке EQ:
  - кнопка `EQ` (on/off) — включает/выключает применение усиления полос;
  - селект пресетов (`Flat`, `Rock`, `Pop`, `Jazz`, `Classical`, `Dance`, `Electronic`, `Hip-Hop`, `Metal`, `Acoustic`, `Bass Boost`, `Treble Boost`, `Vocal`, `Custom`);
  - вертикальный слайдер `Preamp` (-12..+12 dB);
  - 10 вертикальных слайдеров полос (-12..+12 dB) с подписями частот.
- Изменение любого слайдера при выбранном пресете переводит пресет в `Custom` (кроме выбора пресета из списка).
- При `eq_enabled = false` аудио проходит без усиления (эквивалент Flat/preamp 0), но выбранные значения сохраняются.

## Модель данных (frontend)
- Добавить константы полос (Winamp-подобный набор, Гц):
  - `const EQ_BANDS_HZ: [u32; 10] = [60, 170, 310, 600, 1000, 3000, 6000, 12000, 14000, 16000];`
- Диапазон усиления: `-12.0..=12.0` dB (шаг 0.5 или 1.0 dB в UI).
- Пресеты:
  - `struct EqPreset { id: &'static str, name: &'static str, gains_db: [f64; 10], preamp_db: f64 }`
  - `const EQ_PRESETS: &[EqPreset] = &[ ... ]` (в `state.rs` или отдельном `app/src/state/eq.rs`/`app/src/components/eq_presets.rs`; предпочтительно рядом с логикой EQ).
- Состояние в `PlayerState` (`app/src/state.rs`):
  - `pub eq_expanded: RwSignal<bool>`
  - `pub eq_enabled: RwSignal<bool>`
  - `pub eq_preset: RwSignal<String>` (`"flat"`, `"rock"`, ..., `"custom"`)
  - `pub eq_preamp_db: RwSignal<f64>`
  - `pub eq_gains_db: RwSignal<[f64; 10]>`
- Ключи localStorage:
  - `audify.player.eq.expanded`
  - `audify.player.eq.enabled`
  - `audify.player.eq.preset`
  - `audify.player.eq.preamp`
  - `audify.player.eq.bands` (JSON-массив из 10 чисел)
- Ключи settings API (mirror, как у volume/shuffle/repeat):
  - `player.eq.enabled`, `player.eq.preset`, `player.eq.preamp`, `player.eq.bands` (expanded можно оставить только local).

## Аудио-движок (Web Audio API)
- Текущая реализация использует только `HtmlAudioElement` (`ensure_audio` в `PlayerState`).
- Для EQ добавить граф (создаётся лениво один раз, вместе с audio element):
  - `AudioContext`
  - `MediaElementAudioSourceNode` (`create_media_element_source(&audio)`) — создать ровно 1 раз на элемент.
  - `GainNode` для preamp.
  - 10 `BiquadFilterNode` типа `Peaking` (`frequency = band Hz`, `Q ~ 1.0`, `gain = db`).
  - Цепочка: `source -> preamp -> f60 -> f170 -> ... -> f16k -> destination`.
- Хранить узлы в `PlayerState` (не в signals):
  - `audio_ctx: OnceLock<SendWrapper<web_sys::AudioContext>>`
  - `eq_source: OnceLock<SendWrapper<web_sys::MediaElementAudioSourceNode>>`
  - `eq_preamp: OnceLock<SendWrapper<web_sys::GainNode>>`
  - `eq_filters: OnceLock<SendWrapper<Vec<web_sys::BiquadFilterNode>>>`
- Инициализация графа:
  - вызывать из `ensure_audio()` после создания/сохранения `HtmlAudioElement` (или отдельный `ensure_eq_graph()` с guard).
  - обернуть создание в безопасный путь: при ошибке (нет Web Audio API) плеер продолжает работать как сейчас.
- Применение параметров:
  - `fn apply_eq(&self)` читает `eq_enabled/preamp/bands` и выставляет:
    - enabled: `preamp.gain = db_to_linear(preamp_db)`, `filter.gain = band_db`;
    - disabled: `preamp.gain = 1.0`, все `filter.gain = 0.0`.
  - `db_to_linear(db) = 10f64.powf(db / 20.0)`.
  - Обновлять `AudioParam` через `set_value()`/`set_value_at_time` (достаточно `set_value`).
- Resume контекста:
  - перед `audio.play()`/в `play_promise_with` при старте воспроизведения вызывать `audio_ctx.resume()` при состоянии `suspended` (жест autoplay-policy).
  - ошибку resume игнорировать неблокирующе (play уже обрабатывается текущей логикой).
- Ограничение: не создавать новый `MediaElementAudioSourceNode` для того же `<audio>`; граф создаётся единожды.

## Изменения UI (компоненты)
- `PlayerPanel` (`app/src/components/player.rs`):
  - добавить состояние/кнопку-триггер `EQ` (иконка + активный стиль при `eq_expanded`).
  - при `eq_expanded == true` рендерить `<EqualizerPanel player=... />` под блоком управления.
  - при расширении увеличить ширину панели (например `w-[min(96vw,760px)]`, в компактном режиме оставить текущую).
- Новый компонент (рекомендуется): `app/src/components/equalizer.rs`
  - `pub fn EqualizerPanel(player: Arc<PlayerState>) -> impl IntoView`
  - верхняя строка: заголовок/статус, toggle `Вкл/Выкл`, select пресета, кнопка `Сброс` (Flat).
  - тело: preamp + 10 band sliders.
  - использовать существующий паттерн `Arc<PlayerState>` как в player-компонентах.
- Альтернатива (если не выносить файл): секция в `player.rs` с подкомпонентами `EqBandSlider`, `EqPreampSlider`. Предпочтительно вынести в `equalizer.rs` для читаемости.
- `app/src/components/icons.rs`:
  - добавить `IconEq` (SVG, стиль как у текущих иконок: `fill="currentColor"`, `viewBox="0 0 24 24"`).
- `app/src/components/mod.rs`:
  - добавить `pub mod equalizer;` (если вынесен).

## Верстка/стили
- `style/tailwind.css`:
  - добавить стиль вертикального range (вариант, совместимый с текущим `audify-range`):
    - `.audify-range-vertical { writing-mode: vertical-lr; direction: rtl; appearance: none; width: 28px; height: 160px; background: transparent; }`
    - thumb/track стили переиспользовать от `.audify-range` (webkit + moz), либо отдельные правила для vertical.
  - контейнер EQ: сетка `grid`/`flex` с равномерными колонками, подписи частот снизу, значения dB сверху (опционально).
- Подписи частот: `60`, `170`, `310`, `600`, `1K`, `3K`, `6K`, `12K`, `14K`, `16K`.
- Визуальный активный режим триггера: тот же паттерн, что у shuffle/repeat (`bg-primary text-primary-ink`).

## Логика состояния и обработчики
- `PlayerState::new()`:
  - читать EQ-настройки из LocalStorage (дефолты: expanded=false, enabled=false, preset=`flat`, preamp=0, gains=[0;10]).
  - валидировать диапазоны и длину массива bands.
- `PlayerState::install()`:
  - после загрузки settings с сервера применить EQ settings (если есть) и вызвать `apply_eq()`.
- Новые методы `PlayerState`:
  - `toggle_eq_expanded()` — переключает режим панели (persist local).
  - `toggle_eq_enabled()` — включает/выключает EQ, применяет граф, persist.
  - `set_eq_preset(id: &str)` — выставляет preset gains/preamp, preset id, применяет граф, persist.
  - `set_eq_band(index: usize, db: f64)` — обновляет одну полосу, ставит preset=`custom`, применяет граф, persist.
  - `set_eq_preamp(db: f64)` — обновляет preamp, ставит preset=`custom`, применяет граф, persist.
  - `reset_eq()` — пресет Flat.
- `persist()` расширить сохранением EQ-полей (localStorage + settings map).
- Не ломать существующее поведение: старые ключи volume/shuffle/repeat остаются без изменений.

## Зависимости / Cargo
- В `Cargo.toml` (workspace `[workspace.dependencies].web-sys.features`) добавить:
  - `AudioContext`
  - `AudioContextState`
  - `AudioNode`
  - `AudioParam`
  - `AudioDestinationNode`
  - `MediaElementAudioSourceNode`
  - `BiquadFilterNode`
  - `BiquadFilterType`
  - `GainNode`
  - `BaseAudioContext` (если потребуется для типизации/методов)
- Проверить, что `app/Cargo.toml` использует workspace `web-sys` (уже используется).
- Новые Rust crates не требуются.

## Порядок реализации
1. Добавить web-sys фичи для Web Audio API в workspace `Cargo.toml`.
2. В `app/src/state.rs` добавить модель EQ (константы полос/пресетов, поля состояния, defaults, load/persist).
3. В `app/src/state.rs` добавить создание/хранение audio-графа и `apply_eq()`/`ensure_eq_graph()`; вызывать `apply_eq()` при инициализации и изменениях.
4. Добавить `resume()` AudioContext в путь запуска воспроизведения (совместимо с текущим `play_promise_with`).
5. Добавить иконку EQ в `app/src/components/icons.rs`.
6. Создать `app/src/components/equalizer.rs` (или секцию в `player.rs`) с UI: on/off, preset select, preamp, 10 вертикальных полос.
7. Встроить триггер и расширенный режим в `PlayerPanel` (`app/src/components/player.rs`), подключить модуль в `mod.rs`.
8. Добавить/уточнить CSS для vertical range и компоновки EQ в `style/tailwind.css`.
9. Прогнать сборку frontend/app (`cargo check -p app --target wasm32-unknown-unknown` или проектную команду сборки) и ручную проверку в браузере.

## Тестирование / критерии приёмки
- Кнопка EQ отображается в плеере и переключает расширенный режим без перезагрузки.
- В расширенном режиме видны preamp и 10 вертикальных полос с подписями частот.
- Перемещение полос меняет звучание в реальном времени (при включённом EQ).
- Переключение пресетов выставляет предопределённые значения; ручная правка переводит в `Custom`.
- On/Off отключает влияние EQ, но сохраняет положения слайдеров.
- Настройки EQ сохраняются после перезагрузки страницы (localStorage) и подхватываются из settings mirror.
- Обычное воспроизведение (play/pause/next/prev/seek/volume/shuffle/repeat) не регрессирует.
- При отсутствии/ошибке Web Audio API базовое воспроизведение продолжает работать.

## Риски и примечания
- `MediaElementAudioSourceNode` можно создать только один раз для элемента: обязателен OnceLock-guard.
- Браузер может блокировать `AudioContext` до жеста пользователя: нужен `resume()` в пользовательском сценарии playback.
- Вертикальный `input[type=range]` по-разному ведёт себя в браузерах; нужна проверка Chrome/Firefox/WebView (Tauri).
- Для Winamp-похожего UX можно позже добавить второй набор пресетов и сохранение пользовательских пресетов, но это вне минимального объёма текущей задачи.
