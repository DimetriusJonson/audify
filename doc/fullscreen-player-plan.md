# План: полноэкранный плеер (модальное окно)

## Цель

Добавить в панель плеера кнопку «Во весь экран» рядом с кнопкой эквалайзера.
По нажатию открывается модальное окно, растянутое на весь viewport, с
глассморфизм-фоном. Внутри:

- переключатели вкладок «О треке» / «Очередь» с подсветкой активной вкладки
  фоном `primary`;
- вкладка «О треке»: крупная обложка текущего трека и панель плеера под ней;
- вкладка «Очередь»: то же содержимое плюс таблица очереди справа;
- обложка в 2 раза больше preview-обложки на страницах альбома/артиста;
- панель плеера — расширенная версия без hover-эффекта, растянутая по ширине
  обложки;
- кнопка «X» в правом верхнем углу;
- полупрозрачный размытый фон окна (glassmorphism).

Не входит в задачу: нативный Fullscreen API браузера/окна, перетаскивание
панели, изменение порядка очереди, сохранение открытого состояния между
перезапусками.

---

## 1. Текущие точки интеграции

| Файл | Что используется / что менять |
|---|---|
| `app/src/components/player.rs` | `PlayerPanel`, `Seekbar`, `ShuffleToggle`, `RepeatToggle`, `VolumeControl`, `NormalizeToggle`, `EqToggle`, `TrackBadge`. Вынести общие контролы в `PlayerControls`, добавить `FullscreenToggle`. |
| `app/src/components/equalizer.rs` | `EqualizerPanel` — остаётся как есть, рендерится внутри общих контролов при `eq_expanded`. |
| `app/src/state.rs` | `PlayerState`: `queue`, `index`, `current()`, `context_source`, `is_playing`, `eq_expanded`, `panel_visible`; глобальный keydown в `install()`; `close_panel()`, `load_and_play()`. Добавить состояние полноэкранного режима, методы открытия/закрытия и переход по индексу очереди. |
| `app/src/components/cover.rs` | `Cover` — fallback на инициалы, публичный `cover_url`/`cover_full_url` через `api`. Добавить выбор размера запроса (`Preview`/`Full`). |
| `app/src/components/table.rs` | `clicked_link()` — публичный helper для игнорирования клика по ссылке в строке; паттерн строки с play/pause. Переиспользовать логику ссылок и кликов. |
| `app/src/components/icons.rs` | `IconEq`, `IconClose`, `IconMusic`, `IconPlay`, `IconPause`. Добавить `IconFullscreen`. |
| `app/src/pages/mod.rs` | `DetailHeader` — preview-обложка `h-40 w-40 sm:h-52 sm:w-52` (160px/208px). Ориентир для размера 2×. |
| `app/src/app.rs` | `AppShell`: рядом с `<PlayerPanel>` смонтировать `<FullscreenPlayer>`. |
| `app/src/components/mod.rs` | Добавить `pub mod fullscreen;`. |
| `app/src/api.rs` | `track_media_url`, `format_duration`, `cover_url`, `cover_full_url`. Новых API-запросов не требуется. |
| `app/locales/ru.json`, `app/locales/en.json` | Новые ключи локализации; тест `locale_files_have_key_and_placeholder_parity` требует совпадения ключей. |
| `style/tailwind.css` | `.player-sound-row`, `.group:hover`, `.fade-in`, `.row-active`, палитра тем/стилей. Добавить glassmorphism-переменные, классы модалки, `.player-sound-row-open`. |
| `model/src/models.rs` | `TrackView`: есть `album_id`, `album_title`, `artist_id`, `artist_name`, `duration_ms`, `title`; `cover_path`/`cover_key` отсутствуют. Модель менять не обязательно. |

---

## 2. UX и поведение

### 2.1. Кнопка в панели плеера

- В правой группе строки звука (`.player-sound-row`) рядом с `EqToggle`
  добавить `FullscreenToggle`: круглая кнопка `h-9 w-9`, иконка
  `IconFullscreen`, tooltip/aria-label «Во весь экран».
- Стиль как у неактивной `EqToggle`:
  `text-ink-muted hover:bg-surface-alt hover:text-ink`; нажатие вызывает
  `player.open_fullscreen()`.
- В полном экране кнопку полноэкранного режима не дублировать
  (`show_fullscreen_button=false`), закрытие — через «X» и `Escape`.
- В плавающей панели кнопка, как и остальные элементы строки звука, появляется
  при наведении (существующее поведение `.player-sound-row`).

### 2.2. Открытие/закрытие

- `FullscreenPlayer` рендерит модалку только при
  `player.fullscreen_open == true`: при закрытом состоянии обложка не
  запрашивается, DOM очереди не строится.
- Модалка — `position: fixed; inset: 0; z-index: 70` (выше шапки `z-40`,
  панели плеера `z-50`, lightbox `z-60`). Закрытие:
  - кнопка «X» в правом верхнем углу;
  - клавиша `Escape`;
  - `PlayerState::close_panel()` (закрытие плавающей панели) также закрывает
    полноэкранный режим.
- При закрытии модалки воспроизведение **не останавливается** (в отличие от
  `close_panel`).
- `Escape` обрабатывать в глобальном keydown до проверки `in_field`: иначе
  после фокуса на range-слайдере/селекте эквалайзера `Escape` перестанет
  закрывать окно.
- Открытое состояние не сохранять в `localStorage`/`settings`: при старте
  приложения оно всегда `false`.

### 2.3. Вкладки

- Две кнопки в glass-контейнере (`role="tablist"`):
  - «О треке» (`FullscreenTab::About`, по умолчанию);
  - «Очередь» (`FullscreenTab::Queue`).
- Активная кнопка: фон `bg-primary`, текст `text-primary-ink`; неактивная:
  `text-ink-muted`, hover `bg-surface-alt`/`text-ink`. Текущая вкладка
  помечается `aria-selected="true"`.
- «О треке»: в центре колонка `обложка → название/артист → панель плеера`.
- «Очередь»: та же центральная колонка остаётся, справа **дополнительно**
  появляется панель очереди. Контент не заменяется.
- При повторном открытии модалки активная вкладка сбрасывается на «О треке»
  (локальное состояние компонента, монтируемого заново).

### 2.4. Обложка

- Источник тот же, что у альбома: `kind = "album"`, `id = track.album_id`,
  `name = track.album_title`.
- Если `album_id == None` (осиротевший трек) — fallback на обложку артиста:
  `kind = "artist"`, `id = track.artist_id`, `name = track.artist_name`.
  Если и её нет — штатный placeholder `Cover` с инициалами.
- Если текущего трека нет — квадратный placeholder с `IconMusic` и `—`,
  контролы плеера всё равно доступны.
- Размер: ровно 2× от preview на странице альбома:
  - mobile: `h-40 w-40` → `20rem` (320px = 2 × 160px);
  - `sm+`: `h-52 w-52` → `26rem` (416px = 2 × 208px);
  - ограничение по viewport: `w-[min(20rem,80vw,50vh)] sm:w-[min(26rem,80vw,55vh)]`.
- Так как серверный `size=preview` — это JPEG до 320px, для 416px использовать
  `CoverSize::Full` (`?size=full`, оригинал). Компонент `Cover` монтируется
  только при открытом полноэкранном режиме, поэтому лишней загрузки нет.
- Обложка в полном экране не открывает lightbox (`zoomable=false`), чтобы не
  конфликтовать по z-index с модалкой.

### 2.5. Панель плеера в полном экране

- Под обложкой — та же панель, что у плавающего плеера, но в расширенном
  режиме:
  - seekbar;
  - управление: shuffle / prev / play-pause / next / repeat;
  - строка звука (громкость, mute, normalize, EQ) **всегда видима**;
  - блок эквалайзера, если `player.eq_expanded == true` (как в плавающей
    панели);
  - кнопка полноэкранного режима скрыта.
- Hover-эффект отключён: строка звука не схлопывается через
  `.group:hover .player-sound-row`, а всегда в состоянии
  `grid-template-rows: 1fr; opacity: 1` (класс `.player-sound-row-open`).
- Ширина панели равна ширине обложки: обёртка колонки задаёт ширину, `Cover` и
  `PlayerControls` занимают `w-full`; seekbar тянется на всю ширину.
- Название и артист текущего трека — под обложкой (ссылки, как в `TrackBadge`:
  трек ведёт на альбом при наличии `album_id`, артист — на `/artists/{id}`).
  Это часть «панели плеера»; при клике по ссылке модалка закрывается, чтобы
  пользователь увидел открывшуюся страницу.
- Высота колонки может превышать экран (например, при раскрытом эквалайзере):
  основной контейнер модалки скроллится, очередь скроллится независимо.

### 2.6. Очередь

- Панель справа на широких экранах; на узких (`< lg`) — под центральной
  колонкой на всю доступную ширину.
- Таблица без видимых заголовков столбцов. Для доступности можно оставить
  `caption`/`thead` с классом `sr-only`, но визуально заголовков нет.
- Колонки:
  1. **Номер** — позиция в текущей очереди (`index + 1`), а не `track_no`.
  2. **Трек** — название ссылкой (на альбом, если `album_id` есть; иначе
     текст) и под ним имя артиста ссылкой на `/artists/{artist_id}`.
  3. **Длительность** — `api::format_duration(track.duration_ms)`,
     `tabular-nums`, выравнивание по правому краю.
- Ширины: номер `w-9`, длительность `w-14`, центральная колонка
  `min-w-0` с `truncate` для названия и артиста.
- Текущий трек подсвечивается классом `row-active` (акцентная полоса слева +
  фон); номер можно выделить `text-primary`.
- Клик по строке:
  - по ссылке — переход по ссылке (router) + закрытие модалки; строка не должна
    перехватывать клик (`clicked_link(&e)`);
  - по текущей строке — `player.toggle_play()`;
  - по другой строке — `player.play_queue_index(i)`.
- Очередь отображает фактический порядок воспроизведения
  (`player.queue.get()`), поэтому shuffle сразу виден в таблице; при смене
  трека/очереди таблица и подсветка обновляются реактивно.
- Пустая очередь — сообщение `common_no_tracks` по центру панели.
- Панель очереди скроллится: `overflow-y-auto`, `overscroll-contain`,
  `max-h-full`; на мобильном — ограничение высоты.

### 2.7. Кнопка «X»

- В правом верхнем углу модалки, круглая glass-кнопка с `IconClose`.
- `title`/`aria-label` — `common_close` или отдельный ключ
  «Закрыть полноэкранный режим».

---

## 3. Состояние и логика (`app/src/state.rs`)

### 3.1. Новое поле и методы

```rust
pub struct PlayerState {
    // ...
    pub fullscreen_open: RwSignal<bool>,
}

// PlayerState::new()
fullscreen_open: RwSignal::new(false),

impl PlayerState {
    pub fn open_fullscreen(&self) {
        self.fullscreen_open.set(true);
    }

    pub fn close_fullscreen(&self) {
        self.fullscreen_open.set(false);
    }

    /// Переход к конкретной позиции очереди (клик по строке таблицы).
    pub fn play_queue_index(&self, index: usize) {
        if index >= self.queue.get_untracked().len() {
            return;
        }
        self.index.set(Some(index));
        self.load_and_play();
    }
}
```

- `load_and_play()` уже выставляет `panel_visible = true`, загружает текущий
  трек, применяет нормализацию и запускает воспроизведение — дублировать
  логику не нужно.
- `play_queue_index` не меняет `original_queue` и не перемешивает очередь:
  пользователь кликнул по конкретной позиции уже сформированного порядка.
- `close_panel()` дополнительно вызывает `self.close_fullscreen()`.

### 3.2. Клавиатура

В `install()` в существующем `keydown`-обработчике:

```rust
let key = e.key();
if key == "Escape" && st.fullscreen_open.get_untracked() {
    e.prevent_default();
    st.close_fullscreen();
    return;
}
let in_field = /* существующая проверка INPUT/TEXTAREA/SELECT */;
if in_field {
    return;
}
match key.as_str() {
    " " => { /* как сейчас */ }
    "ArrowLeft" => st.seek_by(-5_000),
    "ArrowRight" => st.seek_by(5_000),
    _ => {}
}
```

- Проверка `Escape` стоит до `in_field`, чтобы закрывать окно даже при фокусе
  на слайдере.
- `Space`/стрелки сохраняют текущее поведение.

---

## 4. Компоненты и рефакторинг плеера

### 4.1. `app/src/components/player.rs`

Вынести общую часть плавающей панели в публичный компонент:

```rust
#[component]
pub fn PlayerControls(
    player: Arc<PlayerState>,
    #[prop(optional)] always_expanded: bool,
    #[prop(optional)] show_fullscreen_button: bool,
) -> impl IntoView
```

Состав `PlayerControls`:

- `<Seekbar player=... />`;
- строка транспорта (`ShuffleToggle`, prev, play/pause, next, `RepeatToggle`);
- строка звука (`VolumeControl`, `NormalizeToggle`, `EqToggle`,
  условный `FullscreenToggle`);
- условный `<EqualizerPanel>` при `eq_expanded.get()`.

Корневой элемент — `<div class="w-full">`, чтобы ширина задавалась родителем.

Класс строки звука:

```rust
let sound_row_class = if always_expanded {
    "player-sound-row player-sound-row-open mt-2"
} else {
    "player-sound-row mt-2"
};
```

`PlayerPanel` после рефакторинга:

- сохраняет drag-handle, `TrackBadge` и кнопку закрытия панели;
- рендерит
  `<PlayerControls player=player.clone() show_fullscreen_button=true />`;
- сохраняет текущую логику ширины (`380px` / `760px` при `eq_expanded`).

`FullscreenToggle` — приватный компонент в `player.rs` (или рядом с другими
тогглами):

```rust
#[component]
fn FullscreenToggle(player: Arc<PlayerState>) -> impl IntoView {
    let i18n = use_i18n();
    view! {
        <button
            class="inline-flex h-9 w-9 items-center justify-center rounded-full text-ink-muted transition-colors hover:bg-surface-alt hover:text-ink"
            title=move || t_string!(i18n, player_fullscreen).to_string()
            aria-label=move || t_string!(i18n, player_fullscreen).to_string()
            on:click=move |_| player.open_fullscreen()
        >
            <IconFullscreen class="h-4 w-4"/>
        </button>
    }
}
```

### 4.2. `app/src/components/fullscreen.rs` (новый файл)

Компоненты:

- `pub fn FullscreenPlayer(player: Arc<PlayerState>) -> impl IntoView` —
  гейт по `player.fullscreen_open`:

```rust
move || {
    player.fullscreen_open.get().then(|| view! {
        <FullscreenModal player=player.clone() />
    })
}
```

- `fn FullscreenModal(player: Arc<PlayerState>) -> impl IntoView` — локальное
  состояние вкладки (`RwSignal<FullscreenTab>`), разметка оверлея.
- `fn FullscreenTabs(tab: RwSignal<FullscreenTab>) -> impl IntoView` — две
  кнопки-вкладки.
- `fn TrackHeading` / переиспользование ссылок — название и артист под
  обложкой.
- `fn QueuePanel(player: Arc<PlayerState>, on_close: Callback<()>) -> impl IntoView`
  — таблица очереди.
- `fn QueueRow(...)` — строка таблицы (при необходимости).

Локальный enum:

```rust
#[derive(Clone, Copy, PartialEq, Eq)]
enum FullscreenTab {
    About,
    Queue,
}
```

`FullscreenModal` монтируется через `.then(...)` и размонтируется при закрытии,
поэтому вкладка автоматически сбрасывается на `About`.

Каркас разметки:

```rust
<div
    class="fullscreen-overlay"
    role="dialog"
    aria-modal="true"
    aria-label=move || t_string!(i18n, player_fullscreen_dialog).to_string()
>
    <div class="flex shrink-0 items-center justify-between gap-4 p-5 sm:p-6">
        <FullscreenTabs tab=tab />
        <button class="fullscreen-close ..." on:click=move |_| player.close_fullscreen()>
            <IconClose class="h-5 w-5"/>
        </button>
    </div>

    <div class="min-h-0 flex-1 overflow-y-auto overscroll-contain px-5 pb-6 sm:px-6">
        <div class="mx-auto grid h-full max-w-7xl grid-cols-1 items-center gap-8 lg:grid-cols-[minmax(0,1fr)_minmax(0,26rem)_minmax(0,1fr)]">
            // Центральная колонка всегда вторая на lg, чтобы обложка оставалась
            // по центру viewport при открытой очереди.
            <div class="mx-auto flex w-[min(20rem,80vw,50vh)] flex-col items-stretch gap-4 sm:w-[min(26rem,80vw,55vh)] lg:col-start-2 lg:w-full">
                {cover_view}
                {track_heading}
                <PlayerControls
                    player=player.clone()
                    always_expanded=true
                    show_fullscreen_button=false
                />
            </div>

            {move || (tab.get() == FullscreenTab::Queue).then(|| view! {
                <aside class="glass-panel min-h-0 max-h-[70vh] w-full overflow-hidden rounded-2xl lg:col-start-3 lg:max-h-full lg:justify-self-end">
                    <QueuePanel player=player.clone() on_close=... />
                </aside>
            })}
        </div>
    </div>
</div>
```

- На `lg` центральная колонка явно занимает вторую колонку, поэтому обложка
  остаётся по центру экрана, а очередь занимает правую колонку.
- На узких экранах сетка становится одноколоночной: обложка/плеер сверху,
  очередь под ними.
- `PlayerControls` в полноэкранном режиме не содержит drag-handle/кнопки
  закрытия плавающей панели; закрытие — только «X»/`Escape`.

### 4.3. `app/src/app.rs`

В `AppShell` внутри `<Router>` после `<PlayerPanel>`:

```rust
<FullscreenPlayer player=player.clone() />
```

Модалка рендерится через `fixed`, поэтому место в дереве не влияет на
позиционирование; размещение рядом с плеером сохраняет единый владелец
`Arc<PlayerState>`.

### 4.4. `app/src/components/mod.rs`

```rust
pub mod fullscreen;
```

---

## 5. Обложка: `CoverSize` в `app/src/components/cover.rs`

Добавить enum и проп:

```rust
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum CoverSize {
    #[default]
    Preview,
    Full,
}

#[component]
pub fn Cover(
    // ...существующие пропы...
    #[prop(optional)] size: CoverSize,
) -> impl IntoView
```

- `Preview` — текущее поведение: `cover_url(kind, id)`.
- `Full` — `cover_full_url(kind, id)` (добавляет `?size=full`).
- Cache-busting:
  - для `Preview` URL без query → `?v=...`;
  - для `Full` URL уже содержит `?size=full` → `&v=...`.
  Для этого вынести сборку URL в небольшой helper, чтобы не дублировать
  `?`/`&` в `Cover` и lightbox.
- `Full` использовать только в полноэкранной обложке; все существующие вызовы
  `Cover` остаются с дефолтным `Preview`.
- В `FullscreenModal`:

```rust
let cover = move || match current.get() {
    Some(track) => {
        let (kind, id, name) = match track.album_id {
            Some(album_id) => (
                "album",
                album_id,
                track.album_title.clone().unwrap_or_else(|| track.title.clone()),
            ),
            None => ("artist", track.artist_id, track.artist_name.clone()),
        };
        view! {
            <Cover
                kind=kind
                id=id
                name=name
                class="w-full"
                size=CoverSize::Full
                zoomable=false
            />
        }
        .into_any()
    }
    None => view! { /* квадратный placeholder с IconMusic */ }.into_any(),
};
```

- `TrackView` не содержит `cover_path`/`cover_key`; при замене обложки в рамках
  одной сессии возможен stale cache. Это не блокирует задачу. При
  необходимости отдельным шагом добавить `album_cover_key` в `TrackView` и
  передавать его в `cover_key`.
- Серверный `?size=full` уже поддерживается (`serve_cover` в
  `server/src/app_router/media_router.rs`), новых endpoint-ов не требуется.

---

## 6. Очередь: детали таблицы

Компонент `QueuePanel` читает `player.queue` и `player.index`.

```rust
let queue = player.queue;
let index = player.index;
let current = player.current(); // если нужен id/заголовок
```

Внутри реактивного блока:

```rust
move || {
    let tracks = queue.get();
    if tracks.is_empty() {
        return view! {
            <p class="py-16 text-center text-sm text-ink-muted">
                {t_string!(i18n, common_no_tracks)}
            </p>
        }.into_any();
    }

    view! {
        <div class="h-full min-h-0 overflow-y-auto overscroll-contain">
            <table class="w-full table-fixed border-collapse text-sm">
                <caption class="sr-only">{t_string!(i18n, player_fullscreen_queue)}</caption>
                <thead class="sr-only">
                    <tr>
                        <th scope="col">"#"</th>
                        <th scope="col">{t_string!(i18n, column_track)}</th>
                        <th scope="col">{t_string!(i18n, table_duration)}</th>
                    </tr>
                </thead>
                <tbody>
                    {tracks.into_iter().enumerate().map(|(i, track)| {
                        view! { <QueueRow ... index=i track=track /> }
                    }).collect_view()}
                </tbody>
            </table>
        </div>
    }.into_any()
}
```

Требования к строке:

- `<colgroup>`: номер `w-9`, название/артист без фиксированной ширины,
  длительность `w-14`.
- Ячейка номера:

```rust
<td class="w-9 py-2 pr-2 text-right text-xs tabular-nums text-ink-muted">
    {(index + 1).to_string()}
</td>
```

- Ячейка трека:

```rust
<td class="min-w-0 py-2">
    <div class="truncate text-sm font-medium text-ink">
        {match track.album_id {
            Some(album_id) => view! {
                <A
                    href=format!("/albums/{album_id}")
                    attr:class="hover:text-primary hover:underline"
                    on:click=move |_| on_close.run(())
                >
                    {track.title.clone()}
                </A>
            }.into_any(),
            None => view! { <span>{track.title.clone()}</span> }.into_any(),
        }}
    </div>
    <div class="truncate text-xs text-ink-muted">
        <A
            href=format!("/artists/{}", track.artist_id)
            attr:class="hover:text-primary hover:underline"
            on:click=move |_| on_close.run(())
        >
            {track.artist_name.clone()}
        </A>
    </div>
</td>
```

- Ячейка длительности:

```rust
<td class="w-14 py-2 pl-3 text-right text-xs tabular-nums text-ink-muted">
    {api::format_duration(track.duration_ms)}
</td>
```

- Класс строки:

```rust
let is_current = move || index.get() == Some(i);
let row_class = move || {
    if is_current() {
        "row-active cursor-pointer"
    } else {
        "cursor-pointer border-t border-line-soft hover:bg-row-hover"
    }
};
```

- Обработчик клика:

```rust
on:click=move |e: web_sys::MouseEvent| {
    if clicked_link(&e) {
        return;
    }
    if player.index.get_untracked() == Some(i) {
        player.toggle_play();
    } else {
        player.play_queue_index(i);
    }
}
```

- Ссылки должны иметь `on:click`, закрывающий модалку, но не
  `stop_propagation()`: навигацию выполняет router. Проверка `clicked_link`
  в строке не даёт клику по ссылке запустить воспроизведение.
- `QueuePanel` не зависит от `context_source`: показывается именно текущая
  очередь воспроизведения.

---

## 7. Стили и glassmorphism (`style/tailwind.css`)

### 7.1. Переменные темы

В `:root`:

```css
--glass-bg: rgb(255 255 255 / 0.58);
--glass-panel-bg: rgb(255 255 255 / 0.34);
--glass-border: rgb(255 255 255 / 0.55);
--glass-shadow: 0 32px 90px -36px rgb(17 24 39 / 0.6);
```

В `html.dark, html[data-theme="dark"]`:

```css
--glass-bg: rgb(24 24 24 / 0.58);
--glass-panel-bg: rgb(30 30 30 / 0.42);
--glass-border: rgb(255 255 255 / 0.12);
--glass-shadow: 0 32px 90px -30px rgb(0 0 0 / 0.9);
```

Для `data-style="neutral"` отдельные значения не обязательны: акцент для
декоративных бликов берётся из `var(--accent)`, а поверхности — из общих
`--panel-bg`.

### 7.2. Оверлей и внутренние панели

```css
.fullscreen-overlay {
  position: fixed;
  inset: 0;
  z-index: 70;
  display: flex;
  flex-direction: column;
  background:
    radial-gradient(
      60rem 40rem at 12% 8%,
      color-mix(in srgb, var(--accent) 18%, transparent),
      transparent 60%
    ),
    radial-gradient(
      50rem 36rem at 88% 92%,
      color-mix(in srgb, var(--accent) 12%, transparent),
      transparent 60%
    ),
    var(--glass-bg);
  -webkit-backdrop-filter: blur(28px) saturate(150%);
  backdrop-filter: blur(28px) saturate(150%);
  box-shadow: inset 0 0 0 1px var(--glass-border);
  animation: fade-in 180ms ease-out;
  overscroll-behavior: contain;
}

.glass-panel {
  background: var(--glass-panel-bg);
  -webkit-backdrop-filter: blur(18px) saturate(140%);
  backdrop-filter: blur(18px) saturate(140%);
  box-shadow: inset 0 0 0 1px var(--glass-border), var(--glass-shadow);
}

.fullscreen-close {
  display: inline-flex;
  height: 2.5rem;
  width: 2.5rem;
  align-items: center;
  justify-content: center;
  border-radius: 9999px;
  color: var(--text);
  background: var(--glass-panel-bg);
  -webkit-backdrop-filter: blur(18px) saturate(140%);
  backdrop-filter: blur(18px) saturate(140%);
  box-shadow: inset 0 0 0 1px var(--glass-border), var(--glass-shadow);
  transition: background-color 150ms ease, color 150ms ease;
}

.fullscreen-close:hover {
  background: var(--panel-bg-alt-hover);
}
```

- Fallback для окружений без `backdrop-filter` (в т.ч. старые WebKitGTK):

```css
@supports not ((backdrop-filter: blur(1px)) or (-webkit-backdrop-filter: blur(1px))) {
  .fullscreen-overlay {
    background: var(--panel-bg);
  }

  .glass-panel,
  .fullscreen-close {
    background: var(--panel-bg-alt);
  }
}
```

  Непрозрачный fallback должен сохранять читаемость текста.

- Вкладки могут использовать класс `glass-panel`/`rounded-full` и утилиты
  Tailwind для активного состояния; активный фон — строго `bg-primary`,
  активный текст — `text-primary-ink`.
- `prefers-reduced-motion: reduce`: отключить `animation` у
  `.fullscreen-overlay` (анимация не критична для поведения).

### 7.3. Всегда раскрытая строка звука

```css
.player-sound-row-open {
  grid-template-rows: 1fr;
  opacity: 1;
}
```

- Класс добавляется вместе с `.player-sound-row`; `overflow-hidden` на
  внутреннем wrapper остаётся.
- Контейнер модалки не должен иметь класс `group`, иначе hover-правило
  `.group:hover .player-sound-row` может конфликтовать; в полном экране
  используется `.player-sound-row-open`, состояние не зависит от наведения.

### 7.4. Z-index

| Элемент | z-index |
|---|---|
| шапка | 40 |
| плавающая панель плеера | 50 |
| lightbox / существующие диалоги | 60 |
| полноэкранный плеер | 70 |
| тосты (`ToastHost`) | поднять с 60 до 80 |

Поднять `ToastHost` до `z-[80]`, чтобы ошибки воспроизведения/нормализации
были видны поверх полноэкранной модалки.

---

## 8. Иконка и локализация

### 8.1. `app/src/components/icons.rs`

Добавить `IconFullscreen` в стиле остальных иконок (24×24, `currentColor`,
stroke 2, rounded):

```rust
#[component]
pub fn IconFullscreen(class: &'static str) -> impl IntoView {
    view! {
        <svg class=class viewBox="0 0 24 24" fill="none" stroke="currentColor"
             stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
            <path d="M8 3H5a2 2 0 0 0-2 2v3"/>
            <path d="M16 3h3a2 2 0 0 1 2 2v3"/>
            <path d="M21 16v3a2 2 0 0 1-2 2h-3"/>
            <path d="M3 16v3a2 2 0 0 0 2 2h3"/>
        </svg>
    }
}
```

### 8.2. Ключи локализации

Добавить в `app/locales/ru.json`:

```json
"player_fullscreen": "Во весь экран",
"player_fullscreen_dialog": "Полноэкранный плеер",
"player_fullscreen_about": "О треке",
"player_fullscreen_queue": "Очередь"
```

В `app/locales/en.json` — те же ключи:

```json
"player_fullscreen": "Fullscreen",
"player_fullscreen_dialog": "Fullscreen player",
"player_fullscreen_about": "About track",
"player_fullscreen_queue": "Queue"
```

- Ключи разместить рядом с существующими `player_*`.
- Для «X» использовать существующий `common_close`.
- Для пустой очереди — `common_no_tracks`.
- Для длительности в скрытом `thead` — `table_duration`; для скрытого
  названия трека можно использовать `table_title`.
- Тест `locale_files_have_key_and_placeholder_parity` должен проходить без
  изменений.

---

## 9. Порядок реализации

1. **Состояние** (`app/src/state.rs`): добавить `fullscreen_open`, методы
   `open_fullscreen`/`close_fullscreen`/`play_queue_index`, закрытие модалки в
   `close_panel`, обработка `Escape` в keydown до `in_field`.
2. **Иконка и i18n**: `IconFullscreen`; ключи в `ru.json` и `en.json`.
3. **Обложка**: `CoverSize` и проп `size` в `Cover`, корректный cache-busting
   для `?size=full`.
4. **Рефакторинг плеера**: вынести `PlayerControls`, добавить
   `FullscreenToggle` после `EqToggle`, подключить в `PlayerPanel`.
5. **Полноэкранный компонент**: новый `app/src/components/fullscreen.rs` с
   `FullscreenPlayer`/`FullscreenModal`, вкладками, обложкой, заголовком трека,
   `PlayerControls` и `QueuePanel`; подключить модуль в `mod.rs` и компонент в
   `app.rs`.
6. **Стили**: glass-переменные, `.fullscreen-overlay`, `.glass-panel`,
   `.fullscreen-close`, `.player-sound-row-open`, fallback и z-index тостов.
7. **Проверка**: сборка, тесты, ручные сценарии из раздела 10.

---

## 10. Тестирование и проверка

### Автоматические проверки

- `cargo test -p app` — в том числе `locale_files_have_key_and_placeholder_parity`.
- `cargo check -p app --target wasm32-unknown-unknown` (или штатная сборка
  `cargo leptos build` / `just tauri-dev-linux`).
- Проверить, что существующие тесты `state.rs` не затронуты.

### Ручные сценарии

1. **Кнопка**: в плавающей панели при наведении видна кнопка «Во весь экран»
   рядом с эквалайзером; клик открывает модалку на весь viewport.
2. **Вкладки**: по умолчанию активна «О треке» с фоном `primary`; переключение
   на «Очередь» меняет фон активной кнопки, справа появляется таблица; возврат
   на «О треке» скрывает таблицу.
3. **Обложка**: отображается обложка альбома текущего трека, визуально 2×
   относительно `DetailHeader`; на тёмной/светлой теме читаема; для трека без
   альбома — обложка артиста/placeholder; при отсутствии текущего трека —
   placeholder.
4. **Плеер**: под обложкой все контролы; строка звука видна без наведения и не
   схлопывается при уходе курсора; ширина панели совпадает с шириной обложки;
   play/pause, seek, громкость, shuffle, repeat, normalize работают; включение
   EQ показывает блок эквалайзера, слайдеры не ломают вёрстку.
5. **Очередь**: нет видимых заголовков столбцов; колонки «номер / трек+артист /
   длительность»; ссылки ведут на альбом и артиста и закрывают модалку; клик по
   строке запускает трек с этой позиции; текущая строка подсвечена и
   синхронно меняется при next/prev/shuffle; пустая очередь показывает
   сообщение.
6. **Закрытие**: «X» закрывает модалку; `Escape` закрывает (в том числе при
   фокусе на слайдере); закрытие плавающей панели закрывает и полный экран;
   воспроизведение при закрытии модалки продолжается.
7. **Glassmorphism**: фон окна полупрозрачный и размывает содержимое под ним;
   при отключённом/неподдерживаемом `backdrop-filter` остаётся читаемый
   непрозрачный fallback; проверить светлую, тёмную темы и стиль `neutral`.
8. **Адаптивность**: на узком окне очередь уходит под плеер, обложка и панель
   не выходят за пределы экрана; при раскрытом EQ контент скроллится.
9. **Слои**: модалка выше шапки и плавающей панели; тосты видны поверх неё;
   lightbox из модалки не открывается.
10. **Регрессии**: плавающая панель по-прежнему перетаскивается, закрывается,
    hover-строка звука работает; горячие клавиши Space/стрелки работают как
    раньше.

---

## 11. Риски и краевые случаи

- **`backdrop-filter` в WebKitGTK**: использовать `-webkit-backdrop-filter` и
  `@supports`-fallback; не полагаться только на blur для контраста текста.
- **Большие оригиналы обложек**: `size=full` может быть тяжелее preview, но
  запрашивается только при открытой модалке и один раз на трек. При
  необходимости отдельным шагом добавить серверный `size=large` (например,
  640px) вместо оригинала.
- **Stale cache обложки**: `TrackView` не содержит `cover_key`; в рамках одной
  сессии после замены обложки возможна старая картинка. Решение —
  опционально расширить `TrackView` ключом обложки.
- **EQ в колонке шириной обложки**: 10 полос + preamp помещаются в 26rem, но
  при малом viewport колонка сужается; предусмотреть вертикальный скролл
  контента и, при необходимости, горизонтальный скролл блока EQ.
- **Фокус и клавиатура**: `Escape` должен обрабатываться до `in_field`;
  модалка имеет `role="dialog"` и `aria-modal="true"`; вкладки — `role="tab"`/
  `aria-selected`; кнопка «X» — доступное имя.
- **Клики по ссылкам в очереди**: не вызывать `stop_propagation()` на ссылке;
  строка должна проверять `clicked_link`, иначе сломается SPA-навигация или
  запустится воспроизведение вместо перехода.
- **Пустая очередь/нет текущего трека**: модалка не должна паниковать и должна
  показывать placeholder/сообщение.

---

## 12. Критерии готовности

- [ ] Кнопка «Во весь экран» расположена рядом с кнопкой эквалайзера.
- [ ] Клик открывает модальное окно на весь экран.
- [ ] Есть вкладки «О треке» и «Очередь»; активная имеет фон `primary`.
- [ ] «О треке» показывает обложку и расширенную панель плеера без hover.
- [ ] «Очередь» дополнительно показывает справа таблицу без заголовков:
      номер, название трека (ссылка) + артист (ссылка), длительность.
- [ ] Обложка — 2× preview, источник как у альбома, с fallback.
- [ ] Панель плеера растянута по ширине обложки.
- [ ] Кнопка «X» в правом верхнем углу закрывает окно; `Escape` тоже.
- [ ] Фон окна имеет glassmorphism-эффект с читаемым fallback.
- [ ] Воспроизведение, очередь и существующая панель плеера не сломаны.
