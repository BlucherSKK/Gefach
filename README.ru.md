<p align="center">
  <img src="data/gefach-logo.png" alt="Gefach Window Manager" width="280" />
</p>

### Другие языки

[English](README.md) · [Deutsch](README.de.md)

# Gefach

Лёгкий стековый Wayland-композитор на чистом Rust с **собственным стеком Wayland + DRM/GBM/EGL/GLES2** (без `libxkbcommon` / `xkb-data`, без `pixman`), встроенными блоками `<environment>` и `<autostart>` прямо в `rc.xml`, декларативным переключением раскладок и Unix-сокетом для Waybar.

## Философия

Gefach вдохновлялся **Openbox** — лёгкий, быстрый и настраиваемый через понятный XML. При этом проект ставит **удобство пользователя** выше догм, поэтому мы осознанно закрываем глаза на строгую UNIX-философию: вместо разбросанных по разным местам файлов `environment` / `autostart` и костылей через `XKB_DEFAULT_OPTIONS` всё важное — переменные окружения, автозапуск, мониторы, раскладки, хоткеи и IPC-сокет для панелей — собрано в одном `rc.xml` и работает из коробки. В конце концов, Linux — это *«Linux Is Not Unix»*.

## Возможности

- **Pure-Rust движок XKB (`crates/xkbcommon`)** — замена `xkbcommon 0.8.0` через `[patch.crates-io]` без единой строки C FFI, без линковки `libxkbcommon.so.0` и без `/usr/share/X11/xkb`. Генерирует валидный `XKB_KEYMAP_FORMAT_TEXT_V1` прямо в памяти (встроены `us`, `ru`, `de`, `ua`, `fr`, `es`, `pl`, `gb`, `by`, никаких `grp:*` хаков внутри XKB).
- **Единый конфиг `~/.config/gefach/rc.xml`**:
  - Отдельных файлов `environment` и `autostart` нет — оба блока живут прямо внутри `rc.xml`:
    ```xml
    <gefach_config>
      <environment>
        <var name="XCURSOR_THEME" value="Adwaita" />
        <var name="XCURSOR_SIZE" value="24" />
        <var name="MOZ_ENABLE_WAYLAND" value="1" />
        <var name="PATH" value="$HOME/.local/bin" append="yes" />
      </environment>

      <autostart>
        <exec>waybar</exec>
        <exec delay="500" command="foot" />
      </autostart>

      <keyboard>
        <default />
        <layouts>
          <layout code="us" short="US" name="English (US)" />
          <layout code="ru" short="RU" name="Russian" />
        </layouts>
        <keybind key="A-Shift">
          <action name="NextLayout" />
        </keybind>
      </keyboard>
    </gefach_config>
    ```
  - Поддерживаются краткий формат `<layouts>us,ru</layouts>`, подробные `<layout code="..." short="..." name="..." />`, действия `NextLayout`, `PreviousLayout`, `SetLayout`, раскладко-независимые хоткеи (например, `W-a` работает одинаково на US и RU) и чисто-модификаторные комбинации (`Alt+Shift` переключает на отпускании и не срабатывает на `Alt+Shift+Tab`).
- **Unix-сокет для Waybar и других панелей (`$GEFACH_LAYOUT_SOCKET`)**:
  По умолчанию `$XDG_RUNTIME_DIR/gefach-layout.sock` (переопределяется через `<layoutSocket>` в `rc.xml`). Отправляет NDJSON сразу при подключении и при каждой смене раскладки, а также принимает команды `get`, `next`, `prev`, `set <code|index>`:
  ```json
  {"text":"US","alt":"us","tooltip":"English (US)","class":"us","index":0,"code":"us","name":"English (US)","layouts":["us","ru"]}
  ```
  Пример модуля Waybar:
  ```jsonc
  "custom/layout": {
    "exec": "socat -u UNIX-CONNECT:$GEFACH_LAYOUT_SOCKET -",
    "return-type": "json",
    "format": "{}",
    "tooltip": true,
    "on-click": "printf 'next\\n' | socat - UNIX-CONNECT:$GEFACH_LAYOUT_SOCKET"
  }
  ```
- **Xwayland.** Gefach запускает процесс `Xwayland` и работает как его оконный менеджер. `<core><xwayland>yes|lazy|no</xwayland>` задаёт, когда он работает (по умолчанию `yes`, то же самое, что `always`). `lazy` заранее занимает X-сокет и стартует сервер, когда подключается первый X-клиент. Обычные X-окна становятся View с серверными рамками. Фокус клавиатуры, буфер обмена, первичное выделение и override-redirect окна (меню, подсказки, панели) живут вместе с остальным рабочим столом.
- **Бэкенды DRM/KMS, Winit и Headless**, серверные рамки (SSD), прилипание и правила окон, меню в стиле Openbox, утилита уведомлений `gefnag` и протоколы `zwlr_output_manager_v1` / `zwlr_screencopy_manager_v1` / `zwlr_layer_shell_v1`.

## Запуск Gefach

- **Из TTY (DRM/KMS):**
  ```bash
  export XDG_RUNTIME_DIR="/run/user/$(id -u)"
  gefach --backend drm
  ```
- **Через Display Manager** (`sddm`, `gdm`, `greetd`, `ly`): AUR и системный `./install.sh` автоматически ставят `data/gefach.desktop` в `/usr/share/wayland-sessions/gefach.desktop` — достаточно выбрать **Gefach** при входе.
- **Вложенно в окне (для разработки):**
  ```bash
  gefach --backend winit
  ```

### Обязательные и опциональные сервисы

- **Обязательно (DRM/TTY):**
  - Менеджер сессий: `systemd-logind` (по умолчанию в systemd-дистрибутивах) **или** `seatd` (пользователь в группах `video`, `render`, `input`).
  - `udevd` (`systemd-udevd`) для хотплага GPU и устройств ввода.
  - `XDG_RUNTIME_DIR` (обычно создаётся `pam_systemd` / `pam_rundir`).
- **Опционально (интеграция рабочего стола):**
  - Пользовательская сессия D-Bus (`dbus-broker` / `dbus-daemon`) для порталов, GTK/Qt и уведомлений.
  - `xdg-desktop-portal` + `xdg-desktop-portal-wlr` (`data/gefach-portals.conf`).
  - `pipewire` + `wireplumber` для звука; `polkit`-агент; `waybar` + `socat` для индикатора раскладки.
- **Не требуются:** `libxkbcommon`, `xkb-data`, `Xorg`/`Xwayland`.

## Установка и работа из коробки

Запустите `./install.sh` из собранного репозитория или распакованного релизного архива:

```bash
cargo build --release --bins
sudo ./install.sh          # или: ./install.sh --user-only
```

Установщик:
- Устанавливает `gefach`, `gefnag`, `gefach-sensible-terminal`, `gefach-config-wizard`, файлы сессии/портала/systemd и иконки.
- Кладёт системные дефолтные конфиги в `/etc/xdg/gefach/` и копирует `rc.xml`, `menu.xml`, `themerc-override` в `~/.config/gefach/` при первой установке. При обновлении (если в `~/.config/gefach/` уже есть конфиги) автогенерация и опросник автоматически пропускаются, чтобы не затереть ваши настройки (для перезаписи используйте `--force-config`).
- На чистой установке запускает интерактивный CLI-мастер в стиле `archinstall` (`gefach-config-wizard`):
  1. Определяет приоритетные разрешения мониторов через `wlr-randr` (или DRM sysfs fallback) и спрашивает номер `primary`-монитора.
  2. Открывает меню выбора раскладок (`+ Add layout`, `- Remove layout`, `Done`) до 4 штук из встроенного списка (`us`, `ru`, `de`, `ua`, `fr`, `es`, `pl`, `gb`, `by`).
  3. Предлагает выбрать кнопку переключения раскладки из популярных вариантов (или **Configure later**).
- При первом запуске сам `gefach` также автоматически создаёт дефолтный `~/.config/gefach/`, если конфиг отсутствует.

Флаги: `--user-only`, `--force-config`, `--no-wizard`.

## Тема

Gefach читает `openbox-3/themerc` (или `gefach/themerc`) для `<theme><name>`. Имя `default` не загружает файл темы и `themerc-override`. Все значения остаются встроенными, меняет их только `<overwrite>`. Строка имеет вид `имя: значение`. Имя Gefach задаёт этот объект напрямую. Имя, которое есть только в Openbox, заполняет объекты Gefach из таблицы ниже, и только если это имя Gefach ещё не задано. Побеждает первый ключ Openbox, который заполнил имя. Более поздняя строка с именем Gefach заменяет значение.

`<theme><overwrite>` применяется после файла темы и после `themerc-override`. Каждый `<item>` задаёт одно имя Gefach и не идёт по алиасам Openbox. `name` — объект Gefach. Значение — текст элемента или атрибут `value`. Неизвестное имя пропускается.

```xml
<theme>
  <name>default</name>
  <overwrite>
    <item name="osd.border.color">#4b4c65</item>
    <item name="osd.border.width" value="1" />
  </overwrite>
</theme>
```

Цвет: `#rgb`, `#rrggbb`, `#rrggbbaa`, `transparent` или имя цвета CSS, например `red`, `blue`, `cyan`, `magenta`, `orange`, `purple`, `navy`, `teal`, `lime`, `gray`/`grey`. Регистр не важен, пробелы, дефисы и подчёркивания отбрасываются (`dark cyan` и `dark-cyan` — это `darkcyan`). `green` — `#008000`, `lime` — `#00ff00`, как в CSS. Целое меньше минимума из таблицы поднимается до минимума. Выравнивание текста: `left`, `center`, `right`. Фон со словом `splitvertical` — разрезной градиент, со словом `vertical` — вертикальный, любой другой текст — сплошной цвет.

| Имя Gefach | Значение | Источник Openbox-3, если имени Gefach нет |
| --- | --- | --- |
| `border.width` | целое ≥ 0 | `borderWidth` |
| `window.active.border.color` | цвет | `border.color` |
| `window.inactive.border.color` | цвет | `border.color` |
| `window.active.title.bg.color` | цвет | |
| `window.inactive.title.bg.color` | цвет | |
| `window.active.title.bg` | градиент | |
| `window.inactive.title.bg` | градиент | |
| `window.*.title.bg` | градиент обоих окон | |
| `window.active.title.bg.colorTo` | цвет | |
| `window.inactive.title.bg.colorTo` | цвет | |
| `window.active.title.bg.color.splitTo` | цвет | |
| `window.inactive.title.bg.color.splitTo` | цвет | |
| `window.active.title.bg.colorTo.splitTo` | цвет | |
| `window.inactive.title.bg.colorTo.splitTo` | цвет | |
| `window.active.label.text.color` | цвет | |
| `window.inactive.label.text.color` | цвет | |
| `window.label.text.justify` | `left`, `center`, `right` | |
| `window.titlebar.padding.width` | целое ≥ 0 | `padding.width` |
| `window.titlebar.padding.height` | целое ≥ 0 | |
| `window.button.width` | целое ≥ 12 | |
| `window.button.height` | целое ≥ 12 | |
| `window.button.spacing` | целое ≥ 0 | |
| `window.button.hover.bg.color` | цвет | |
| `window.button.hover.bg.corner-radius` | целое ≥ 0 | |
| `window.active.button.unpressed.image.color` | цвет | |
| `window.inactive.button.unpressed.image.color` | цвет | |
| `window.active.button.NAME.unpressed.image.color` | цвет | `NAME`: `icon`/`menu`/`windowmenu`, `iconify`/`minimize`, `max`/`maximize`, `close`, `shade`, `alldesktops`/`omnipresent` |
| `window.inactive.button.NAME.unpressed.image.color` | цвет | те же `NAME` |
| `window.active.shadow.size` | целое ≥ 0 | |
| `window.inactive.shadow.size` | целое ≥ 0 | |
| `window.active.shadow.color` | цвет | |
| `window.inactive.shadow.color` | цвет | |
| `window.active.indicator.toggled-keybind.color` | цвет | |
| `menu.overlap.x` | целое | |
| `menu.overlap.y` | целое | |
| `menu.width.min` | целое ≥ 20 | |
| `menu.width.max` | целое ≥ минимальной ширины | |
| `menu.border.width` | целое ≥ 0 | |
| `menu.border.color` | цвет | `menu.title.bg.border.color`, затем `border.color` |
| `menu.items.bg.color` | цвет | |
| `menu.items.text.color` | цвет | |
| `menu.items.active.bg.color` | цвет | |
| `menu.items.active.text.color` | цвет | |
| `menu.items.padding.x` | целое ≥ 0 | |
| `menu.items.padding.y` | целое ≥ 0 | |
| `menu.separator.width` | целое ≥ 1 | |
| `menu.separator.padding.width` | целое ≥ 0 | |
| `menu.separator.padding.height` | целое ≥ 0 | |
| `menu.separator.color` | цвет | |
| `menu.title.bg.color` | цвет | |
| `menu.title.text.color` | цвет | |
| `menu.title.text.justify` | `left`, `center`, `right` | |
| `osd.bg.color` | цвет | `window.active.title.bg.color` |
| `osd.border.color` | цвет | `window.active.border.color`, затем `border.color` |
| `osd.border.width` | целое ≥ 0 | `border.width`, `borderWidth` |
| `osd.label.text.color` | цвет | `window.active.label.text.color` |
| `osd.hilight.bg.color` | цвет | `menu.items.active.bg.color` |
| `osd.unhilight.bg.color` | цвет | `menu.items.bg.color` |
| `osd.window-switcher.style-classic.width` | целое ≥ 200 | |
| `osd.window-switcher.style-classic.padding` | целое ≥ 0 | |
| `osd.window-switcher.style-classic.item.active.bg.color` | цвет | то же поле, что `osd.hilight.bg.color` |
| `osd.window-switcher.style-classic.item.active.border.color` | цвет | `menu.items.active.bg.border.color` |
| `osd.window-switcher.style-classic.item.active.border.width` | целое ≥ 0 | |
| `osd.workspace-switcher.boxes.width` | целое ≥ 8 | |
| `osd.workspace-switcher.boxes.height` | целое ≥ 8 | |
| `osd.workspace-switcher.boxes.border.width` | целое ≥ 0 | |
| `snapping.overlay.region.bg.color` | цвет | |
| `snapping.overlay.edge.bg.color` | цвет | |
| `snapping.overlay.region.border.width` | целое ≥ 0 | |
| `snapping.overlay.edge.border.width` | целое ≥ 0 | |
| `snapping.overlay.region.border.color` | цвет | |
| `snapping.overlay.edge.border.color` | цвет | |

`osd.hilight.bg.color` и `osd.window-switcher.style-classic.item.active.bg.color` — один цвет. В Breeze-Dark рамка переключателя берётся из `border.color` (`#000000`), рамка выбранной строки — из `menu.items.active.bg.border.color` (`#4b4c65`). Если в теме нет ни цвета OSD, ни этих источников, рамка OSD по-прежнему берётся из цвета текста активного заголовка.

## Переключатель окон

`<windowSwitcher>` в `rc.xml` управляет `NextWindow` и `PreviousWindow`. Поле задаётся атрибутом `<windowSwitcher>` или дочерним элементом с тем же именем. Логические значения: `yes`/`true`/`on`/`1` и `no`/`false`/`off`/`0`.

```xml
<windowSwitcher preview="yes" outlines="yes" unshade="yes" order="focus">
  <osd show="yes" style="classic" output="all" fontSize="18" />
</windowSwitcher>
```

| Поле | По умолчанию | Значения |
| --- | --- | --- |
| `preview` | `yes` | `yes`, `no` |
| `outlines` | `yes` | `yes`, `no` |
| `unshade` | `yes` | `yes`, `no` |
| `order` | `focus` | `focus`, `age` |
| `show` | `yes` | `yes`, `no` |
| `osd style` | `classic` | `classic`, `thumbnail` |
| `osd output` | `all` | `all`, `cursor`, `focused`, `primary` или имя выхода |
| `osd fontSize` | шрифт OSD | число ≥ 6, размер в пикселях |

`preview="yes"` поднимает подсвеченное окно, разворачивает его из minimize и отдаёт ему фокус клавиатуры, пока цикл открыт. Отмена цикла возвращает фокус, порядок в стеке, shade и minimize. `preview="no"` двигает только подсветку в OSD.

`outlines="yes"` рисует рамку вокруг подсвеченного окна на каждом мониторе, с которым окно пересекается. Рамка не зависит от `show` и `output`. `outlines="no"` рамку не рисует.

`unshade="yes"` на время подсветки снимает shade. Выбор окна оставляет shade снятым. Отмена цикла возвращает shade. `NextWindowImmediate` и `PreviousWindowImmediate` при `yes` тоже оставляют выбранное окно без shade. OSD они не открывают и `preview` не используют.

`order="focus"` идёт по истории фокуса. Окна, которых в истории нет, идут следом, сначала верхние в стеке. Первый шаг попадает на предыдущее сфокусированное окно. `order="age"` идёт по порядку создания, первый шаг берёт следующее после сфокусированного. Оба списка — текущий рабочий стол без окон с `skipTaskbar`. Свёрнутые окна в списке остаются.

`show="no"` на `<windowSwitcher>` или на `<osd>` прячет OSD. Цикл при этом работает.

`style="classic"` — вертикальный список заголовков. Слева у строки иконка приложения. Имя берётся из значка окна, app id и поля `Icon=` в файле `.desktop`. Ищется в теме из `<theme><icon>`. Если тема не задана, берётся тема иконок GTK, затем hicolor. `org.mozilla.firefox` также ищет `firefox`. Пустая картинка клиента не занимает место иконки. Если имени нет, берётся `<fallbackAppIcon>` (по умолчанию `gefach`). Если нет и её, строка без иконки. Зазор между иконкой и заголовком — половина размера иконки. Размер иконки равен высоте строки шрифта OSD.

`fontSize` на `<osd>` или на `<windowSwitcher>` задаёт этот шрифт в пикселях и сильнее общего `<font>` и `<font place="osd">`. Допустимо и дочернее `<fontSize>`. Без `fontSize` остаётся размер шрифта OSD плюс 2.

`style="thumbnail"` — сетка до четырёх колонок. В ячейке поверхность окна, вписанная в поле 160×96, и под ней заголовок. `style` читается только из `<osd>`. Любое значение кроме `thumbnail` — это `classic`. Любой `order` кроме `age` — это `focus`.

`output` выбирает мониторы, на которых рисуется OSD:

- `all` — на каждом мониторе.
- `cursor`, `pointer` и `mouse` — на мониторе под указателем. Если указатель ни на одном мониторе, берётся основной.
- `focused` и `active` — на мониторе окна в фокусе.
- `primary` — на основном мониторе.
- Любой другой текст — имя выхода без учёта регистра. Неизвестное имя заменяется основным монитором.

`output` можно поставить на `<windowSwitcher>` или на `<osd>`. Цикл держится, пока зажат Alt или Super, которым его открыли.

## Actions

Actions — команды в `<keybind>`, `<mousebind>` и пунктах меню. Оконное действие берёт окно под курсором или из пункта меню. Если его нет, берётся окно в фокусе. Параметр задаётся атрибутом или дочерним элементом с тем же именем.

### MoveToCenter

`MoveToCenter` ставит окно в центр монитора. Развёрнутое, приклеенное к краю и полноэкранное окно сначала возвращается к плавающему размеру, который был до этого состояния.

`outputs` — список через пробел или запятую:

- Имя выхода, например `HDMI-A-1`, выбирает этот монитор. Имя, которого нет среди включённых выходов, пропускается.
- `cursor` переносит указатель в центр окна. Если имя выхода не задано, выбирается монитор под указателем.
- `nocursor` не двигает указатель и не выбирает его монитор.
- `focus` отдаёт окну фокус клавиатуры. Если имя выхода не задано и `cursor` не выбирает монитор, берётся монитор окна в фокусе.
- `nofocus` не меняет фокус и не выбирает монитор окна в фокусе.

Последний повтор ключевого слова побеждает. Эти четыре слова зарезервированы: выход с таким именем этим параметром не выбрать. Имя монитора сильнее `cursor` и `focus`. Если монитор выбирают оба слова, побеждает `cursor`. Без `outputs` окно остаётся на мониторе, который его уже содержит, указатель не двигается, окно получает фокус. Если такой монитор не находится, берётся монитор под указателем, затем основной.

```xml
<keybind key="W-c">
  <action name="MoveToCenter" outputs="HDMI-A-1 cursor nofocus" />
</keybind>
```

### Окно

- `Close` просит клиент закрыться. `Kill` шлёт тот же `send_close` и клиент не уничтожает.
- `Focus` фокусирует окно и при необходимости переключает рабочий стол. `Unfocus` снимает фокус. `Raise` и `Lower` меняют порядок в стеке.
- `Iconify` сворачивает окно и фокусирует следующее видимое окно текущего стола.
- `Move` начинает перетаскивание. `Resize` начинает изменение размера от рамки под курсором или от ближайшего к курсору угла.
- `MoveTo` ставит начало клиентской области в `x`, `y`. `MoveRelative` прибавляет `x` и `y`.
- `ResizeTo` задаёт клиентский размер `width` и `height`. Пропущенная сторона остаётся как есть. `ResizeRelative` сдвигает края на `left`, `right`, `top` и `bottom`. Клиент остаётся не меньше 100 на 60.
- `MoveToEdge` прижимает окно к стороне полезной области под курсором. `direction`: `left`, `right`, `up`/`top`, `down`/`bottom`.
- `MoveToCursor` ставит центр окна на указатель.
- `MoveToOutput` переносит окно в центр другого монитора и размер не меняет. `output` — имя монитора. Без имени `direction` `left`/`prev`/`previous` идёт к предыдущему выходу в списке, любое другое значение — к следующему. `wrap="yes"` заворачивает список на концах.
- `FitToOutput` уменьшает окно, пока оно не влезет в полезную область под курсором, и зажимает его внутри неё.
- `AutoPlace` раскладывает окно заново. `policy`: `cascade`, `center`, `automatic` или `cursor`. После этого политика из конфига возвращается.
- `Maximize`, `UnMaximize` и `ToggleMaximize` принимают `direction`: `both` (по умолчанию), `horizontal` или `vertical`.
- `ToggleFullscreen`, `SetFullscreen` и `UnsetFullscreen` занимают весь выход. В полноэкранном режиме серверные декорации скрыты.
- `Shade`, `Unshade` и `ToggleShade` сворачивают окно до заголовка и разворачивают его.
- `ToggleDecorations` переключает серверные декорации. `SetDecorations` выключает их при `decorations="none"` и включает при любом другом значении.
- `ToggleAlwaysOnTop`, `ToggleAlwaysOnBottom` и `ToggleOmnipresent` переключают верхний слой, нижний слой и показ на всех рабочих столах.
- `SnapToEdge` и `ToggleSnapToEdge` клеят окно к `direction`: `left`, `right`, `up`/`top`, `down`/`bottom` или угол вроде `top-left`. `combine="yes"` складывает новое направление с текущим. Снап они не снимают. `UnSnap` снимает maximize и снап и возвращает сохранённую геометрию.
- `SnapToRegion` и `ToggleSnapToRegion` подгоняют окно под `<region name="...">` из `rc.xml`. Имя берётся из `region`. Снап они не снимают.
- `SendToDesktop` переносит окно на другой стол. `to`: `left`/`prev`/`previous`, `right`/`next`, `current`, `last`, номер с единицы или имя стола. `follow` переключает стол следом (по умолчанию да). `wrap` заворачивает концы (по умолчанию да).
- `NextWindow` и `PreviousWindow` открывают переключатель и шагают по окнам текущего стола, включая свёрнутые. Цикл держится, пока зажат Alt или Super, которым его открыли. `NextWindowImmediate` и `PreviousWindowImmediate` активируют следующее или предыдущее окно без переключателя.

`GrowToEdge` и `ShrinkToEdge` в конфиге принимаются и ничего не делают.

### Сессия, столы и ввод

- `None` ничего не делает. `Debug` пишет в лог число выходов и окон, рабочий стол и позицию указателя.
- `Execute` асинхронно запускает `command` (или `execute`). `Exit` останавливает композитор. `Reconfigure` перечитывает конфиг. `ShowMenu` открывает `menu` (по умолчанию `root-menu`). `atCursor` по умолчанию да.
- `GoToDesktop` переключает рабочий стол. `to` и `wrap` те же, что у `SendToDesktop`.
- `ToggleShowDesktop` сворачивает все видимые окна текущего стола. Повторный вызов возвращает этот набор.
- `FocusOutput` ставит указатель в центр монитора. Поля `output`, `direction` и `wrap` те же, что у `MoveToOutput`. `MoveToOutput` двигает окно, а не указатель.
- `ToggleKeybinds` игнорирует хоткеи, пока действие не выполнят снова. Само `ToggleKeybinds` в этом состоянии всё ещё выполняется.
- `WarpCursor` ставит указатель в абсолютные логические `x` и `y`. Значение `to` не читается. `HideCursor` прячет указатель, пока он не сдвинется.
- `NextLayout`, `PreviousLayout` (то же, что `PrevLayout`) и `SetLayout` меняют раскладку. `SetLayout` читает `layout` или `to`.
- `If` всегда выполняет действия внутри `<then>`. Условие не проверяется, `<else>` не выполняется. `ForEach` выполняет вложенные действия или действия из `<then>` по одному разу для каждого окна.

`VirtualOutputAdd` и `VirtualOutputRemove` в конфиге принимаются и ничего не делают.

## Сборка и тесты

```bash
cargo build --release --bins
cargo test
ldd target/release/gefach | grep -i xkb   # пусто!
```

## Изолированный тест в Debian 13 VM (3 монитора)

Запускает QEMU/KVM VM с Debian 13 (Trixie), отображая все 3 монитора в одном окне (QEMU D-Bus + GTK3), с Waybar-виджетом раскладки и меню `Send Keys`:
- `Virtual-1` (основной): `1280x720 @ 60Hz`, позиция `(720, 0)`, `normal`
- `Virtual-2` (левый): `720x480 @ 75Hz`, позиция `(0, 120)`, `normal`
- `Virtual-3` (правый, вертикальный): `720x360 @ 30Hz`, позиция `(2000, 0)`, `transform=90`

```bash
chmod +x isolated_test/run_isolated_test.sh isolated_test/verify_vm.sh
# Интерактивная сетка из 3 мониторов в одном окне:
./isolated_test/run_isolated_test.sh
# Автоматическая headless-проверка (ldd без xkb + Waybar + живой Unix-сокет + Alt+Shift):
./isolated_test/run_isolated_test.sh --verify
```

## Лицензия

Распространяется под лицензией **GNU GPLv3** (`GPL-3.0-only`). Подробнее в [LICENSE](LICENSE).
