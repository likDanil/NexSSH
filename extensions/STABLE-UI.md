# Интерфейсы NexSSH · Stable DLL · API 1

В этой ветке все новые пакеты указывают `api = 1`. Для Stable используется C ABI `stable-1` и JSON. Установите сборку NexSSH с поддержкой `Block::Ui` один раз. Для дальнейших изменений дизайна достаточно собрать свою DLL и упаковать её в `.nexext`. ABI не содержит объектов GPUI, указателей на Client или хеша EXE. Для нового действия, которого нет в списке возможностей клиента, понадобится обновление клиента.

**Доверие.** DLL запускается в процессе NexSSH и имеет его права. Декларации разрешений управляют интерфейсом API. Они не изолируют произвольный код DLL. Устанавливайте проверенные пакеты.

## Диалоги, меню и уведомления

Для шаблонов нужен клиент с поддержкой `Slot::Dialog`, пакет Stable DLL с `api = 1` и разрешением `ui`. Запускайте его при старте через `events = ["startup"]`. Все шаблоны возвращайте в каждом View вместе с остальными точками монтирования.

### Своя форма

```rust
use nexssh_sdk::{Event, Ui, View, Slot, json};
fn render(e: Event) -> View {
    let mut state = e.state;
    if e.action == "dialog:profile:submit" {
        state = e.input; // JSON с name и enabled. Храните только несекретные данные.
    }
    let open = Ui::from_json(json!({
        "click":"dialog_open","target":"profile","text":"Профиль","pad":12
    })).unwrap();
    let form = Ui::from_json(json!({
        "dialog":"custom:profile","position":"center","width":400,
        "pad":20,"gap":10,"background":"#1c2028","color":"#f5f6fa",
        "radius":16,"fade_ms":150,"children":[
            {"text":"Название"},
            {"widget":"form_input","field":"name","required":true},
            {"row":true,"gap":8,"children":[{"text":"Включено"},
                {"widget":"form_toggle","field":"enabled","initial":"true"}]},
            {"when":"has_error","text":"{dialog_error}","color":"#ff897a"},
            {"row":true,"gap":16,"children":[
                {"click":"dialog_cancel","text":"Отмена","pad":8},
                {"click":"dialog_submit","text":"Сохранить","pad":8}]}
        ]
    })).unwrap();
    View { blocks: vec![open.block(),form.mount(Slot::Dialog)], state }
}
nexssh_sdk::stable_extension!(render);
```

Форму открывает кнопка того же расширения или один `Block::OpenDialog("profile".into())` из обработчика, например в ответ на `app:shortcut`. Фоновая подписка не открывает окно поверх другого. При отправке форма закрывается, а обработчик получает `dialog:profile:submit` и JSON в `Event.input`. Текст передаётся строкой, переключатель логическим значением. Отмена не передаёт значения. До 24 уникальных полей, имя из 1–64 латинских букв, цифр, дефисов или подчёркиваний. Начальное значение до 2048 байт, отправка до 4096 байт JSON. Для обязательного переключателя нужно значение true. Поля формы нельзя помещать в repeat.

### Замена окна NexSSH

Верните `Ui::from_json(...).unwrap().mount(Slot::Dialog)` с ключом `dialog`. Точный ключ приоритетнее общего шаблона `*`. Имена для подключения и работы с сеансами — `quick`, `add`, `edit`, `search`, `tabs`, `server_tabs`, `tab_options`, `session`, `shell`, `new_tab`, `forward`, `history`, `log`. Для файлов — `file_menu`, `folder`, `rename`, `mode`, `upload`, `download`, `remove`, `s3`, `s3_folder`, `s3_preview`, `s3_delete`, `s3_forget`. Остальные — `group`, `clone_group`, `ungroup`, `delete`, `notifications`, `settings`, `whats_new`, `restore_tabs`, `quit`. Подписка `dialog` сообщает о смене обычного диалога через `app:dialog` и `Event.app.dialog`. Значения штатных полей не входят в событие.

- Укажите `position` из `center`, `top`, `bottom`, `left`, `right`, `anchor`, `absolute` (x, y) или `screen`. Для панели задайте width, при необходимости height, scroll и анимацию. Для экранного слоя задайте размеры в процентах. Узел `original` встраивает исходный полноэкранный слой в исходном виде. Его нельзя совмещать с повторным встраиванием штатных полей.
- Подстановки `{dialog_title}`, `{dialog_submit}`, `{dialog_error}`, `{dialog_kind}` и условия `has_error`, `has_fields` разрешаются клиентом. Виджет `dialog_body` показывает описание. Виджет `dialog_field` с `field:"0"` встраивает первое штатное поле. В `repeat:"dialog_fields"` доступны `{label}`, `{id}` и `secret`. Используйте `field:"{id}"`. В редакторе сервера поля 0–5 соответствуют имени, хосту, порту, пользователю, группе и пути к ключу. Пароли обрабатывает штатный элемент.
- Кнопка `dialog_native` возвращает исходное окно с введёнными данными, `dialog_cancel` отменяет действие, `dialog_submit` запускает штатную проверку и сохранение для поддерживаемых форм. Для удаления и других подтверждений кнопка открывает исходное подтверждение. Системные окна ОС не входят в API. Запросы аутентификации, доверия, выдачи разрешений и другие защищённые подтверждения сохраняют штатные элементы. Шаблон `protected` задаёт только border, radius и width в общей рамке таких подтверждений.
- В `file_menu` используйте `click:"dialog_action"` с target из `file_open`, `file_download`, `file_edit`, `file_rename`, `file_mode`, `file_remove`. В `tab_options` доступны `select`, `reconnect`, `close_tab`. В списке вкладок используйте `target:"select:{id}"`. В меню запуска и собственных окнах доступны quick, local, add, add_s3, history, settings, tabs, find, forward, toggle_files, home, activity, shell.
- В центре уведомлений доступны `repeat:"notifications"`, подстановки name, detail, level и условие section. Нажатие `notification_choose` вызывает штатный обработчик. `Slot::Notice` оформляет текст `{notice}` в штатной строке состояния. `Slot::MenuItem` меняет вид строки выпадающего списка высотой 30 пикселей с `{label}`, selected и focused. Выбор обрабатывает клиент. `Slot::Popup` оборачивает список или палитру и требует `original`.

## Собственная отрисовка через Canvas

Для отрисовки холста и терминала можно использовать один обработчик DLL.

В манифесте укажите `permissions = ["ui", "canvas"]`. Вместе с `stable_extension!(render)` используйте `nexssh_sdk::stable_canvas!(draw)`. Второй макрос экспортирует `nexssh_paint_v1`. Обработчик `fn draw(c: &mut nexssh_sdk::canvas::Canvas<'_>)` вызывается синхронно в потоке интерфейса и может выполняться параллельно с render. Передавайте состояние через строку `canvas_data`, доступную как `c.data()`. Избегайте ожидания, сети и дисковых операций в draw. Все ссылки действуют только во время вызова.

- Укажите `widget = "canvas"`, уникальный `canvas_id`, ширину и высоту. Узел не содержит детей. Начало координат в левом верхнем углу. Методы `rect`, `line` и `text` принимают логические пиксели и цвета 0xRRGGBBAA. Команды выполняются по порядку в границах холста. Для анимации используйте `time_ms()` и `next_frame()` в активном окне.
- С `interactive = true` обработчик render получает события `canvas:<id>:down`, `up`, `right`, `drag` и `scroll`. Поле `Event.input` содержит JSON с x, y и delta. После щелчка по холсту событие `canvas:<id>:key` передаёт имя клавиши из списка `keys`. Escape снимает фокус.
- В ответ на down, right или key можно вернуть один корневой `Block::Invoke("toggle_files".into())`. Также доступны `home`, `sidebar`, `settings`, `tabs`, `next_tab`, `previous_tab`, `zoom_in`, `zoom_out`, `zoom_reset` и `find`. Действие пропускается, если во время обработки сменилась вкладка или открыто модальное окно.
- Для отрисовки терминала задайте `paint_terminal = true` на корне замены Terminal и вложите `widget = "original"`. Вызов с `id() == "terminal"` даёт размер ячейки, курсор и геометрию видимых фрагментов. Метод `run(index, x, y, fg, bg)` выводит исходный фрагмент с цветами 0xRRGGBB. Через Canvas клиент не передаёт строку вывода сеанса или ввод в терминал. Если переместить текст, координаты выделения и мыши останутся привязаны к исходной сетке.
- На кадр доступно 16 КиБ строк и 4096 команд на обычном холсте либо 1024 плюс две команды на каждый фрагмент терминала. Пустой или некорректный кадр возвращает штатную отрисовку терминала и оставляет обычный холст пустым. Это не защищает процесс от сбоя или зависания нативной DLL.

## Быстрый старт

Создайте библиотеку Rust `my-ui` с типом `cdylib` и подключите [SDK](sdk) с функцией `panels`. Положите рядом с Cargo.toml файл manifest.toml с уникальным идентификатором. Для сборки нужны Rust для Windows x64 MSVC, Python 3.11+ и [pack_stable.py](pack_stable.py).

```toml
api = 1
id = "demo.my-ui"
name = "My UI"
version = "1.0.0"
command = "My UI"
dock = "right"
permissions = ["ui"]
events = ["startup", "layout"]
```

В `src/lib.rs` можно начать с такого обработчика.

```rust
use nexssh_sdk::{json, Block, Event, Slot, Ui, View};

fn render(e: Event) -> View {
    let dense = (e.state == "dense") ^ (e.action == "toggle");
    let home = Ui::from_json(json!({
        "height_pct":100, "full_bleed":true, "scroll":true,
        "pad":24, "gap":12, "background":"surface",
        "children":[
            {"text":"Серверы  /  {total}", "size":26, "bold":true},
            {"text":"Изменить плотность", "click":"event:toggle", "pad":10,
             "background":"active", "hover":"hover", "radius":10},
            {"repeat":"servers","gap":6,"children":[
                {"text":"{name}   {address}   {status}", "click":"connect",
                 "height":if dense {32} else {54}, "px":14,
                 "background":"elevated", "radius":12}
            ]}
        ]
    })).unwrap();
    View {
        blocks: vec![Block::Button("Изменить плотность".into(), "toggle".into()),
                     home.mount(Slot::Home)],
        state: if dense { "dense".into() } else { String::new() },
    }
}
nexssh_sdk::stable_extension!(render);
```

Из корня проекта выполните `python extensions/pack_stable.py my-ui`. Установите `my-ui.nexext` в настройках и подтвердите включение DLL. При замене уже установленного пакета удалите старый экземпляр из настроек, затем установите новый. Удаление очищает состояние. Для разработки можно использовать отдельный профиль через `NEXSSH_DATA_DIR`.

## Области и жизненный цикл

* `Ui::mount(slot)` заменяет область. Доступны `Title`, `Sidebar`, `Home`, `Pane`, `Body`, `Status`, `Terminal`, `Storage`, `Files`, `Commands`, `Settings`, `SettingsNav`, `SettingsPage` и `Setting`. Для вставки рядом используйте `Block::Mount(slot, Placement::Before, vec![tree.block()])` или `After`. Для собственной панели верните `tree.block()` вне Mount.
* Каждый ответ View содержит полный набор вставок расширения. Верните View без Mount для возврата к обычному виду. Если несколько пакетов заменяют одну область, приоритет получает последняя замена в порядке сортировки ID.
* Для единственного дерева внутри Mount флаги `home_only` и `no_tabs` ограничивают замену главной страницей и отсутствием вкладок соответственно. В Home флаг `full_bleed` убирает внешнюю рамку. В Title системные кнопки окна остаются справа. Действие `panel` в заменённом Title переносит туда кнопку запуска расширения.
* Чтобы временно приостановить вставки, нажмите Ctrl+Alt+Shift+F12. Для запуска без автоматической загрузки нативных расширений используйте `--no-native`.
* События манифеста приходят как `app:startup`, `app:tabs`, `app:session`, `app:layout` и `app:data`. Включите `shortcut = "ctrl-alt-shift-r"` и событие `shortcut`, чтобы получать `app:shortcut` при нажатии. Без подписки комбинация открывает панель.
* `event:toggle` передаёт `e.action == "toggle"`. В `e.input` приходит идентификатор строки или заданный `target`. Зарезервированы `open`, `app:*`, `host:*`. Строка View.state хранится локально и поступает в Event.state. Не записывайте в неё секреты.

## Свойства Ui

Все свойства необязательны. [Типы полей](sdk/src/ui.rs) задают формат. Неизвестные свойства отклоняются.

| Назначение | Поля |
| --- | --- |
| Компоновка | `children` образуют колонку. `row`, `center`, `between`, `grow`, `gap`, `pad`, `px`, `py`, `scroll`, `clip` |
| Размеры | `width`, `height`, `width_pct`, `height_pct`, `absolute`, `x`, `y`. Значения в пикселях, проценты от 1 до 100 |
| Стиль | `background`, конечный цвет `gradient`, угол `angle`, `color`, `border`, `hover`, `radius`, `shadow`, `opacity` от 0 до 100, плавное появление `fade_ms` до 5000 мс |
| Контент | `text`, `bold`, `size`, `icon` из набора NexSSH, `widget` со значением search, logo, bell, drag или resize |
| Векторная графика | `vector` содержит данные SVG path в поле 100 × 100. `stroke` задаёт толщину, 0 означает заливку. `paths` содержит массивы высот от 0 до 255 с равномерным шагом по X |
| Условия | `when` с именем логического поля или отрицанием, например `!connected`. `min_width` и `max_width` используют ширину рабочей области |
| Действия | `click`, необязательный `target` с идентификатором или шаблоном, например `{id}` |
| Списки | `repeat` с одним дочерним шаблоном. `columns` до 8 колонок. `cell_width` задаёт ширину для расчёта числа колонок |

Для цветов доступны ключи темы, например `surface`, `elevated`, `text-2`, и значения `#RRGGBB` или `#RRGGBBAA`.

## Данные и действия

Шаблоны в тексте и цветах раскрывает клиент. Для этого достаточно `ui`. Поля общей области — `total`, `online`, `down`, `avg`, `tabs`, `query`, `empty`, `storage`, `pins`, `running`, `paused`, `checking`, `light`, `sidebar`, `home`.

| repeat | Доступные поля строки | Действия |
| --- | --- | --- |
| servers, profiles | id, name, initial, host, port, address, group, first_in_group, connected, pinned, status, status_color, tcp_ms, metrics, cpu, ram, disk, uptime | connect, edit, pin, files |
| buckets | id, name, address, group | bucket, edit_bucket |
| groups | name | event с собственным target |
| tabs | id, name, active, status | select |

Список servers учитывает закрепление, profiles группирует профили. Оба учитывают строку поиска. Нагрузка доступна при наличии актуальных метрик. Общие действия — panel, sidebar, settings, quick, shell, local, add, add_s3, import, clear, check, pause, pins, activity, tabs. Клиент выполняет их по клику пользователя.

Для обработки данных в Rust добавьте `data` к permissions. В `e.app.data` поступит JSON со списками tabs, groups, buckets и profiles. При достижении бюджета 40 000 байт поле truncated станет true. Для автоматического обновления добавьте `data` к events. Контекст также содержит width, height, light, active_tab, session, sidebar, compact, status_bar, font_size.

## Встраивание штатных компонентов

Чтобы использовать функциональность NexSSH, укажите `{"widget":"original","grow":true}` в дереве замены. Встроить исходный компонент можно один раз, вне repeat. Для полной замены исключите его из дерева. При скрытии терминала клиент блокирует обычный ввод с клавиатуры в скрытый сеанс. Состояние SSH-соединения сохраняется. Системные запросы доверия и пароля остаются в клиенте.

```rust
let terminal = Ui::from_json(json!({
    "height_pct":100,
    "palette":[0x0c141c,0xd7e9f4],
    "cursor":"underline",
    "children":[
        {"row":true,"height":40,"gap":10,"children":[
            {"text":"{active_title}","grow":true},
            {"text":"SFTP","when":"remote","click":"toggle_files"},
            {"icon":"search","click":"find"}
        ]},
        {"widget":"original","grow":true}
    ]
})).unwrap().mount(Slot::Terminal);
```

* `Terminal` действует на область сетки. `palette` в корне — до 18 чисел RGB, по порядку фон, текст и 16 цветов ANSI. Пропущенные цвета берутся из текущей темы. Значения cursor — bar, block и underline. `terminal_only` на корневом узле ограничивает вставку активной вкладкой терминала. На экране S3 применяется `Storage`. Панель команд доступна через `Commands`, когда она видима.
* `Settings` охватывает содержимое настроек под системной строкой окна. `SettingsNav` отвечает за навигацию, `SettingsPage` — за содержимое раздела. Задайте `page` от 0 до 11 на корне, чтобы оформить один раздел. Список `repeat: "settings"` содержит id, name, active. Для перехода используйте settings_page, для возврата — dismiss_settings. Поле штатного поиска можно разместить через settings_search.
* `Setting` принимает один шаблон замены. Он применяется к строкам стандартного каталога. Внутри доступны id, label, hint, enabled, checked и kind. В этой области original означает контрол настройки с его реальной логикой. Специализированные страницы оформляются через SettingsPage. Настройки доверия, авторизации и подтверждений не изменяются программно через это API.
* `Files` охватывает SFTP-панель. Для текущей папки доступны path, busy и error. Виджет location встраивает адресную строку. Список `repeat: "files"` содержит id, name, directory, selected, bytes, permissions, modified. Используйте file_select, file_open, file_up, file_refresh, file_sort_name, file_sort_size, file_sort_date, file_menu, file_download, file_upload, file_folder, file_rename, file_remove, file_mode, file_edit, file_detach, file_close. Действия со строками проверяются по текущему каталогу. Операции используют те же диалоги, что и встроенная панель.
* Дополнительные действия — home, tab_options, close_tab, next_tab, previous_tab, reconnect, find, copy, paste, history, forward, toggle_files, zoom_in, zoom_out, zoom_reset, fullscreen и status. Для close_tab, tab_options и reconnect передайте id вкладки в target или оставьте его пустым для активной вкладки.

## События, контекст и анимация

Подписки `terminal`, `focus`, `settings`, `files` добавляют события смены режима терминала, фокуса окна, раздела настроек и содержимого панели файлов. Передаются снимки актуального состояния. Быстрые изменения могут объединяться. В Event.app доступны terminal, focused, settings_page и files_open. Сочетание разрешения data и подписки files добавляет в снимок данных путь и метаданные видимых записей. Содержимое файлов, ввод с клавиатуры и вывод терминала через эти события не передаются.

В шаблонах доступны terminal, active_title, active_id, remote, files_open, settings_page, settings_title. При `on_hover: "card"` DLL получает `hover:card:enter` и `hover:card:leave`. Указатель мыши обрабатывается только на собственных элементах расширения.

Для анимации задайте `frames` из 2–64 троек [смещение X, смещение Y, непрозрачность в процентах], `duration_ms` от 100 до 30000 и необязательный `looping`. Кадры распределены равномерно, интерполяция линейная. Для пульсации используйте pulse_ms от 250 до 30000. Для появления со сдвигом добавьте slide_px к fade_ms. Приоритет имеют frames, затем pulse_ms, затем fade_ms.

## Лимиты

Вход Stable 1 ограничен 65 536 байтами, JSON ответа — 32 768 байтами, состояние — 8192 байтами. Для большого числа записей используйте repeat. У дерева до 384 узлов в описании и до 16 уровней вложенности ниже корня. Вложенные repeat не поддерживаются. Клиент ограничивает каждое развёрнутое дерево 20 000 узлов. Оконные кнопки и системные диалоги остаются под управлением клиента.
