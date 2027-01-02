<p align="center">
  <img src="data/gefach-logo.png" alt="Gefach Window Manager" width="280" />
</p>

### Другие языки

[English](README.md) · [Deutsch](README.de.md)

# Gefach

Лёгкий стековый Wayland-композитор на чистом Rust с **собственным стеком Wayland + DRM/GBM/EGL/GLES2** (без `libxkbcommon` / `xkb-data`, без `pixman`), встроенными блоками `<environment>` и `<autostart>` прямо в `rc.xml`, декларативным переключением раскладок и Unix-сокетом для Waybar.

<p align="center">
  <img src="demo.webp" alt="Демонстрация Gefach" width="100%" />
</p>

## Содержание

- [Философия](#философия)
- [Возможности](#возможности)
- [Запуск Gefach](#запуск-gefach)
- [Установка и работа из коробки](#установка-и-работа-из-коробки)
- [Конфигурация](#конфигурация)
  - [core](#core)
  - [placement](#placement)
  - [focus](#focus)
  - [theme](#theme)
  - [resistance](#resistance)
  - [resize](#resize)
  - [snapping](#snapping)
  - [desktops](#desktops)
  - [margin](#margin)
  - [regions](#regions)
  - [windowSwitcher](#windowswitcher)
  - [keyboard](#keyboard)
  - [mouse](#mouse)
  - [libinput](#libinput)
  - [windowRules](#windowrules)
  - [outputs](#outputs)
  - [environment](#environment)
  - [autostart](#autostart)
  - [burnMyWindow](#burnmywindow)
  - [dockapps](#dockapps)
- [Тема](#тема)
- [Переключатель окон](#переключатель-окон)
- [Actions](#actions)
- [Сборка и тесты](#сборка-и-тесты)
- [Изолированный тест в Debian 13 VM (3 монитора)](#изолированный-тест-в-debian-13-vm-3-монитора)
- [Лицензия](#лицензия)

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
- **Перетаскивание.** `<core><disableFloatingRender>yes</disableFloatingRender>` (по умолчанию `no`) рисует у окна, которое двигают мышью, только рамку. Буфер клиента скрыт, пока кнопка не отпущена. Окно без серверных декораций получает полую обводку цветом рамки. Изменение размера по-прежнему рисует содержимое.
- **Предпросмотр прилипания.** По умолчанию рисуется поверх окон (`<placement>below</placement>` опускает его под окна). Появляется из половинного размера и нулевой прозрачности от середины края (или угла для углового snap) за `200` мс по кривой `cubic-bezier(0.5, 0.2, 0.8, 0.5)`. Отключается и настраивается через `<snapping><animation>` или `<snapping><overlay><animation>` (`enabled`, `duration`, `curve`). Окна при snap/maximize обрезаются по рабочей области целевого монитора, пока клиент не закоммитит новый буфер.
- **Адаптивный синк.** `<core><adaptiveSync value="yes" notify="yes"/>` (оба по умолчанию `no`) включает DRM `VRR_ENABLED` только на выходе, который целиком закрывает видимое несвёрнутое полноэкранное окно, и может отправлять D-Bus уведомление при переключении.
- **Burn-my-window.** Необязательный глобальный блок `<burnMyWindow>` с независимыми переключателями `<enable-on-open>` и `<enable-on-close>` (оба по умолчанию `no`) анимирует открытие и закрытие окон Wayland и Xwayland с `<theme>`: `fire` (плавный огонь, по умолчанию), `doom-fire`, `rgbwarp`, `incinerate`, `matrix`, `glide`, `broken-glass`, `apparition` или `aperture-panels` за `<duration>600</duration>` мс (максимум `10000`) в GLES2 и программном рендерерах.
- **Текстурные и посторонние рамки окон.** `window.active.border`, `window.inactive.border` и `dockapp.border` поддерживают `type="color|texture|sidecolor"`, PNG-текстуры (Unix-путь или base64 PNG) с 3 режимами заполнения и отдельные цвета для каждой стороны (`color-up`, `color-down`, `color-left`, `color-right`).
- **Докапы в стиле Window Maker.** Необязательный глобальный блок `<dockapps>` подгружает модули `gefach-dockapp-<name>` той же версии в единый рантайм с общим пулом воркеров `mpsc`, поддерживает несколько панелей `<dock>` (без перекрытий; при перетаскивании снап выбирает ближайшее свободное место), 20 стартовых позиций, перетаскивание с общим `snap_overlay`, суммарный `resistance` и 7 модулей (`gfclock`, `gfsystemtray`, `gfinfo`, `gfeyes`, `gfscreensaver`, `gfmix`, `gflayout`). У `gfclock` число дня слева, месяц над днём недели справа. `gfsystemtray` рисуется как остальные плитки, показывает не больше четырёх иконок в духе трея Waybar и оставляет прошлую иконку, если чтение не удалось. `gfinfo` для `net-load` рисует приём вверх и передачу вниз от середины, температуру и нагрузку — столбцами снизу вверх, и поддерживает режим «бутерброда» (отображается одна метрика: ПКМ — следующая, ЛКМ — предыдущая). `gflayout` показывает активную раскладку из IPC-сокета раскладок в тёмном колодце, `CAPS` и `NUM` загораются янтарным при активных Caps Lock / Num Lock, ЛКМ — следующая, ПКМ — предыдущая. Текст докапов берётся из `<core><language>` или из `LANG`. `<dockapps behavior>` задаётся словом: `reserve` (по умолчанию), `reserve-below-fullscreen` (всегда резервирует край, но уходит под полноэкранное окно на своём мониторе), `reserve-below-focused-fullscreen` (резервирует край, но уходит под полноэкранное окно только пока оно в фокусе), `below` или `above`.
- **Заставка при входе.** Пока первый клиент не закоммитил буфер после входа, Gefach рисует вращающийся ASCII-пончик вместо пустого фона и навсегда отключает заставку после первого клиентского буфера.
- **Бэкенды DRM/KMS, Winit и Headless**, серверные рамки (SSD), прилипание и правила окон, меню в стиле Openbox, утилита уведомлений `gefnag` и современные Wayland-протоколы: `wp_viewport`, синхронизируемый `wl_subsurface` (`set_sync`/`set_desync`, `place_above`/`place_below`), `wp_fractional_scale_v1`, `wp_cursor_shape_v1`, `ext_session_lock_v1`, `ext_image_copy_capture_v1`, `ext_workspace_manager_v1`, `zwlr_foreign_toplevel_manager_v1`, `zwlr_data_control_v1` / `ext_data_control_v1`, `wp_tearing_control_v1`, `wp_drm_lease_device_v1`, `zwlr_gamma_control_manager_v1`, `zwlr_output_manager_v1`, `zwlr_screencopy_manager_v1` и `zwlr_layer_shell_v1`.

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
- Устанавливает `gefach`, `gefnag`, `gefach-sensible-terminal`, `gefach-config-wizard` и `gefach-update-wizard`, файлы сессии/портала/systemd и иконки.
- `gefach-update-wizard` скачивает самый новый релиз с GitHub, проверяет контрольную сумму `.sha256` и ставит/обновляет `gefach-bin` через `pacman -U` на Arch Linux.
- Кладёт системные дефолтные конфиги в `/etc/xdg/gefach/` и копирует `rc.xml`, `menu.xml`, `themerc-override` в `~/.config/gefach/` при первой установке. При обновлении (если в `~/.config/gefach/` уже есть конфиги) автогенерация и опросник автоматически пропускаются, чтобы не затереть ваши настройки (для перезаписи используйте `--force-config`).
- На чистой установке запускает интерактивный CLI-мастер в стиле `archinstall` (`gefach-config-wizard`):
  1. Определяет приоритетные разрешения мониторов через `wlr-randr` (или DRM sysfs fallback) и спрашивает номер `primary`-монитора.
  2. Открывает меню выбора раскладок (`+ Add layout`, `- Remove layout`, `Done`) до 4 штук из встроенного списка (`us`, `ru`, `de`, `ua`, `fr`, `es`, `pl`, `gb`, `by`).
  3. Предлагает выбрать кнопку переключения раскладки из популярных вариантов (или **Configure later**).
- При первом запуске сам `gefach` также автоматически создаёт дефолтный `~/.config/gefach/`, если конфиг отсутствует.

Флаги: `--user-only`, `--force-config`, `--no-wizard`.

## Конфигурация

`rc.xml` лежит в `~/.config/gefach/rc.xml`. Корневой элемент — `<gefach_config>` или `<openbox_config>`. Дочерний элемент с неизвестным именем игнорируется. Логическое значение принимает `yes`, `true`, `on`, `1` и `no`, `false`, `off`, `0`. Любой другой текст оставляет значение по умолчанию из таблицы. `Reconfigure` перечитывает файл. Строка с пометкой **не применяется** сохраняется и на поведение пока не влияет.

### core

| Опция | По умолчанию | Действие |
| --- | --- | --- |
| `decoration` | `server` | `server` рисует заголовок и сообщает клиенту серверные декорации. `client` оставляет декорации клиенту. `no`, `none`, `false`, `off` или `0` не рисует заголовок и всё равно сообщает серверные декорации, поэтому GTK и Firefox не рисуют свой. |
| `gap` | `0` | Пиксели между новым или прилипшим окном и рабочей областью. |
| `adaptiveSync` | `no` | `value="yes"` (или текст элемента `yes`, `true`, `on`, `1`) ставит свойство разъёма `VRR_ENABLED` только на том выходе, который целиком закрывает видимое несвернутое полноэкранное окно. Остальные выходы остаются выключенными. `notify="yes"` шлёт уведомление в сессионный D-Bus, когда на этом выходе адаптивный синк включается или выключается. По умолчанию `notify` — `no`. `<adaptiveSync>yes</adaptiveSync>` — это `<adaptiveSync value="yes"/>`. Любое другое значение оставляет синк выключенным. Выход без `VRR_ENABLED` не меняется. |
| `allowTearing` | `no` | `yes` и `fullscreen` разрешают асинхронный page flip, когда клиент просит tearing. `fullscreenforced` разрешает его и любому полноэкранному окну на этом выходе. Остальной текст — это `no`. |
| `autoEnableOutputs` | `yes` | **Не применяется.** Подключённые выходы включаются, если нет `<output enable="no">`. |
| `reuseOutputMode` | `no` | **Не применяется.** |
| `primarySelection` | `yes` | `no` выключает первичное выделение в Wayland и X11. |
| `xwayland` | `yes` | `yes` и `always` запускают `Xwayland` при входе. `lazy` занимает X-сокет и стартует сервер при первом X-клиенте. `no`, `false`, `off`, `0`, `disabled` или `never` не слушает сокет и не объявляет `xwayland_shell_v1`. |
| `disableFloatingRender` | `no` | `yes` рисует только рамку окна, которое двигают мышью, в том числе окна из `xdg_toplevel_drag`. Буфер клиента возвращается, когда жест закончен. Окно без серверных декораций получает полую обводку цветом рамки. Изменение размера по-прежнему рисует содержимое. Полноэкранное окно в этом состоянии больше не закрывает фон. |
| `language` | `LANG` | Текст докапов. То же самое — `<lang>` и `<locale>`. Пустое значение берёт `LANG`, затем `LC_ALL`, затем `LC_MESSAGES`. Принимается тег POSIX (`ru_RU.UTF-8`), код Archinstall (`ru`, `pt_BR`, `zh-CN`) или английское либо родное имя языка. Неизвестное значение — английский. Список — все языки меню Archinstall. |

### placement

| Опция | По умолчанию | Действие |
| --- | --- | --- |
| `policy` | `cascade` | `cascade` сдвигает каждое новое окно на `cascadeOffset`. `automatic` ищет на сетке в 32 пикселя место с наименьшим перекрытием. `center` ставит окно в центр. `cursor` ставит центр на указатель. Любой другой текст — это `cascade`. |
| `cascadeOffset` | `x="40" y="30"` | Шаг `cascade` в пикселях. Каждый атрибут необязателен. Шаг меньше 12 поднимается до 12. |

### focus

| Опция | По умолчанию | Действие |
| --- | --- | --- |
| `followMouse` | `no` | `yes` фокусирует окно под указателем, когда указатель входит в клиентскую область. |
| `followMouseRequiresMovement` | `yes` | **Не применяется.** При `followMouse` фокус следует за указателем всегда. |
| `raiseOnFocus` | `no` | `yes` поднимает окно, когда фокус следует за указателем. |
| `raiseOnFocusDelay` | `0` | Миллисекунды. Отрицательное значение становится 0. **Не применяется.** Подъём происходит сразу. |

### theme

Цвета, градиенты и таблица имён Openbox — в разделе [Тема](#тема). Там же цвета OSD переключателя окон.

| Опция | По умолчанию | Действие |
| --- | --- | --- |
| `name` | нет | Имя каталога темы. `default` или отсутствие `name` не загружает файл темы. |
| `icon` | нет | Тема иконок. Без неё переключатель берёт тему GTK, затем hicolor. |
| `fallbackAppIcon` | `gefach` | Имя иконки, если иконки приложения нет. |
| `overwrite` | пусто | `<item name="...">` задаёт один ключ темы Gefach после файла темы. Значение — текст элемента или атрибут `value`. |
| `cornerRadius` | `8` | Радиус углов серверного заголовка в пикселях. Ниже 0 становится 0. |
| `keepBorder` | `yes` | **Не применяется.** |
| `maximizedDecoration` | всё, кроме `none` | `none` прячет заголовок окна, развёрнутого в обе стороны. Рамка остаётся. |
| `dropShadows` | `no` | **Не применяется.** |
| `dropShadowsOnTiled` | `no` | **Не применяется.** |
| `titlebar` / `showTitle` | `yes` | `no` прячет текст заголовка. Сама полоса остаётся. |
| `titlebar` / `layout` | `icon:iconify,max,close` | Кнопки слева от `:`, затем справа. Имена: `icon`/`menu`/`windowmenu`, `iconify`/`minimize`, `max`/`maximize`, `close`, `shade`, `desk`/`alldesktops`/`omnipresent`. |
| `font` | `sans`, размер `10` | `place` — это `ActiveWindow`, `InactiveWindow`, `MenuHeader`, `MenuItem` или `OnScreenDisplay`/`OSD`. Пустой `place` задаёт все эти места. `name`, `size` (не меньше 6), `weight` (`bold`) и `slant` (`italic`) — атрибуты или дочерние элементы. |

### resistance

| Опция | По умолчанию | Действие |
| --- | --- | --- |
| `screenEdgeStrength` | `20` | Сколько пикселей должен пройти указатель, чтобы протащить окно за край экрана. |
| `windowEdgeStrength` | `20` | **Не применяется.** |
| `unSnapThreshold` | `20` | **Не применяется.** |
| `unMaximizeThreshold` | `150` | Сколько пикселей должен пройти указатель, прежде чем перетаскивание вернёт развёрнутое окно к плавающему размеру. |

### resize

| Опция | По умолчанию | Действие |
| --- | --- | --- |
| `popupShow` | `Never` | `Always` или `NonPixel`. **Не применяется.** |
| `drawContents` | `yes` | **Не применяется.** Ресайз всегда рисует содержимое. `disableFloatingRender` влияет только на перенос. |
| `cornerRange` | половина высоты заголовка, не меньше 12 | Пиксели от угла, которые при проверке попадания считаются этим углом. |
| `minimumArea` | `8` | Зона попадания вокруг рамки в пикселях. Она не меньше ширины рамки. Ниже 0 становится 0. |

### snapping

| Опция | По умолчанию | Действие |
| --- | --- | --- |
| `range` | внутренний `10`, внешний `10` | Расстояние в пикселях, на котором перетаскиваемое окно прилипает. Атрибуты `inner` и `outer` задают стороны. Текст без атрибутов задаёт обе. |
| `cornerRange` | `50` | Расстояние от угла экрана, которое выбирает прилипание к углу. |
| `overlay` | включён, рисуется над окнами | `enabled` — атрибут. `<placement>below</placement>` рисует предпросмотр под окнами. `<placement>above</placement>` (или любой другой текст) рисует его над ними. |
| `animation` | включена `yes`, длительность `200`, кривая `cubic-bezier(0.5, 0.2, 0.8, 0.5)` | Анимация появления предпросмотра (стартует в половину размера и с нулевой прозрачностью от середины края или угла). Работает прямо внутри `<snapping>` или внутри `<snapping><overlay>`. Принимает атрибуты `enabled`, `duration` (мс, максимум `10000`) и `curve`, текст `<animation>no</animation>`, либо дочерние `<enabled>`, `<duration>` и `<curve>` (CSS-строка или атрибуты `x1`/`y1`/`x2`/`y2`; `x1`/`x2` должны быть в `0..=1`). |
| `topMaximize` | `yes` | Прилипание к верхнему краю разворачивает окно. `no` прилипает к верхней половине. |
| `notifyClient` | `always` | `never`, `region`, `edge` или `always`. **Не применяется.** |

```xml
<snapping>
  <overlay enabled="yes">
    <placement>above</placement>
    <!-- enabled="no" отключает анимацию появления -->
    <animation enabled="yes" duration="200" curve="cubic-bezier(0.5, 0.2, 0.8, 0.5)" />
  </overlay>
</snapping>
```

### desktops

Атрибуты `<desktops>` и одноимённые дочерние элементы равнозначны. `number` меньше 1 означает один стол. Сгенерированный список обрезается до 256 имён. Явный список `<names>` не обрезается и заменяет `number`.

| Опция | По умолчанию | Действие |
| --- | --- | --- |
| `number` | один стол с именем `Default` | Строит `prefix 1` … `prefix N`, если нет `<names>`. |
| `prefix` | `Workspace` | Префикс сгенерированного имени. |
| `popupTime` | `1000` | Сколько миллисекунд виден OSD стола. |
| `initial` | первый стол | Имя стола при старте. |
| `names` / `name` | нет | Явные имена столов по порядку. |

### margin

Каждый `<margin>` добавляет один отступ рабочей области. Атрибуты в пикселях: `top`, `bottom`, `left`, `right` (по умолчанию `0`) и `output` (все выходы, если атрибут опущен).

### regions

`<regions dropIndicator="no">` оборачивает список. `dropIndicator` **не применяется**. У каждого `<region>` нужны `name`, `x`, `y`, `width` и `height` в процентах выхода (`50` или `50%`). `SnapToRegion` ищет регион по `name`.

### windowSwitcher

Поля и поведение описаны в [Переключателе окон](#переключатель-окон). По умолчанию `preview`, `outlines`, `unshade` и `show` равны `yes`. `order` — `focus`. У OSD `style` — `classic`, `output` — `all`. `fontSize` — размер шрифта OSD плюс 2.

### keyboard

`<default/>` возвращает встроенные кейбинды из таблицы ниже. Без `<default/>` первый `<keybind>` эти встроенные привязки стирает. Более поздний `<keybind>` с тем же ключом и тем же моментом (нажатие или отпускание) заменяет предыдущий. Пустой список действий или одно `None` удаляет привязку.

| Опция | По умолчанию | Действие |
| --- | --- | --- |
| `repeatRate` | `25` | Автоповтор, повторов в секунду. |
| `repeatDelay` | `600` | Задержка до первого повтора в миллисекундах. |
| `layouts` | `us`, затем `ru` | `<layout code="us" short="US" name="English (US)" />` или текст через запятую, например `us,ru`. `name` без `code` — это код раскладки. |
| `layoutSocket` | `$XDG_RUNTIME_DIR/gefach-layout.sock` | Путь сокета IPC раскладки. |
| `numlock` | не задан | **Не применяется.** |
| `keybind` | таблица ниже | `key` — это `W-Return` или аккорд модификаторов вроде `A-Shift`. Модификаторы: `W` Super, `A` Alt, `S` Shift, `C` Ctrl, `M` Meta, `H` Hyper. `onRelease="yes"` выполняет действие на отпускании. Аккорд модификаторов и так выполняется на отпускании. `allowWhenLocked="yes"` работает при заблокированной сессии. |

Встроенные кейбинды: `A-Shift` следующая раскладка, `A-Tab` / `A-S-Tab` переключатель окон, `W-Return` терминал, `A-F4` закрыть, `W-a` развернуть, `W-d` показать стол, `W-Left` / `W-Right` / `W-Up` / `W-Down` прилипание к краю, `A-Space` меню окна, клавиши громкости и яркости через `pactl` и `brightnessctl`.

### mouse

`<default/>` возвращает встроенные привязки мыши. Без него первый `<context>` их стирает. `<mousebind>` с тем же контекстом, модификаторами, кнопкой и событием заменяет предыдущий. Пустой список действий или одно `None` удаляет привязку.

| Опция | По умолчанию | Действие |
| --- | --- | --- |
| `doubleClickTime` | `500` | Миллисекунды между двумя щелчками, которые считаются двойным щелчком. |
| `hideCursor` | `no` | `yes` прячет указатель через `hideCursorDelay` без движения. |
| `hideCursorDelay` | `5000` | Миллисекунды до скрытия указателя. |
| `context` | список ниже | `name`: `Frame`, `Titlebar`, `Title`, `Border`, `Top`, `Bottom`, `Left`, `Right`, `TLCorner`, `TRCorner`, `BLCorner`, `BRCorner`, `Close`, `Maximize`, `Iconify`, `WindowMenu`, `Shade`, `AllDesktops`, `Client`, `Desktop`, `Root` или `All`. |
| `mousebind` | | `button`: `Left`, `Middle`, `Right`, `Side`, `Extra`, с теми же префиксами модификаторов, что у клавиш. `action`: `Press`, `Release`, `Click`, `DoubleClick`, `Drag` или `Scroll`. Прокрутка использует `direction`: `Up`, `Down`, `Left` или `Right`. |

Встроенные привязки: перетаскивание рамки левой кнопкой меняет размер. Super или Alt с левой кнопкой двигает окно, с правой меняет размер. Заголовок фокусирует и поднимает по нажатию, правый щелчок открывает меню окна, перетаскивание двигает, двойной щелчок разворачивает. Прокрутка вверх на заголовке сворачивает в заголовок, вниз разворачивает. Кнопки сворачивания, разворачивания, закрытия, меню, shade и всех столов выполняют эти действия. Нажатие по клиенту фокусирует и поднимает. Правый щелчок по столу открывает корневое меню. Прокрутка по столу меняет рабочий стол.

### libinput

Каждый `<device category="default">` совпадает с именем устройства, а категория `default` — со всеми, для кого своего имени нет. Пропущенное поле остаётся значением устройства.

| Поле | Действие |
| --- | --- |
| `naturalScroll` | `yes` или `no`. |
| `tap` | Нажатие касанием. |
| `leftHanded` | Меняет основную кнопку. |
| `middleEmulation` | Эмулирует среднюю кнопку. |
| `accelSpeed` | От `-1` до `1`. |
| `scrollMethod` | `none`, `twofinger`, `edge` или `onbutton`. |
| `accelProfile` | `flat` или `adaptive`. |

### windowRules

`<windowRule>` требует `identifier` или `title` (шаблоны) и хотя бы один эффект. `matchOnce="yes"` срабатывает на одном новом окне.

| Атрибут | Действие |
| --- | --- |
| `serverDecoration` | `yes` или `no` задаёт серверные декорации этому окну. |
| `skipTaskbar` | `yes` убирает окно из переключателя. |
| `fixedPosition` | `yes` не даёт `place_window` его сдвинуть. |
| `ignoreConfigureRequest` | **Не применяется.** |
| дочерний `<action>` | Выполняется при появлении окна. Действия те же, что в [Actions](#actions). |

### outputs

Один `<output>` на монитор. Более поздняя запись с тем же `name` заменяет предыдущую. Сравнение имени без учёта регистра.

| Атрибут | По умолчанию | Действие |
| --- | --- | --- |
| `name` | обязателен | Имя разъёма, например `HDMI-A-1`. |
| `mode` | предпочтительный режим | `1920x1080`, `1920x1080@144` или `1920x1080@59.94`. Частота в герцах. |
| `pos` | автоматически | `x,y` в глобальных логических пикселях, например `1920,0`. |
| `transform` | `normal` | `normal`, `90`, `180`, `270`, `flipped`, `flipped-90`, `flipped-180`, `flipped-270`. |
| `scale` | `1` | Дробный масштаб. Значение `0.1` и ниже игнорируется. |
| `primary` | `no` | `yes` делает выход основным. |
| `enable` | `yes` | `no` выключает этот выход. |

### environment

`<var>`, `<env>` и `<set>` задают одну переменную. `name` обязателен. `value` — атрибут или текст элемента. `append="yes"` дописывает к текущему значению. Переменные попадают в окружение композитора и при `Reconfigure` — на сессионную шину.

### autostart

`<exec>`, `<command>`, `<run>` и `<item>` запускают одну программу. Команда — атрибут `command` или текст элемента. `delay` — миллисекунды до запуска. По умолчанию `0`.

### burnMyWindow

Глобальный блок анимации открытия/закрытия окон (burn-my-window). Также принимаются имена `<burn-my-window>`, `<burnMyWindows>` и `<burn-my-windows>`. Параметры задаются атрибутами или дочерними элементами (дочерние важнее).

| Опция | По умолчанию | Действие |
| --- | --- | --- |
| `enable-on-open` | `no` | Включение `yes`/`no` для анимации открытия окон (алиасы `enableOnOpen`, `enable_on_open`). |
| `enable-on-close` | `no` | Включение `yes`/`no` для анимации закрытия окон (алиасы `enableOnClose`, `enable_on_close`). |
| `theme` | `fire` | Название анимации. Поддерживаются `fire` (плавный огонь), `doom-fire` (пиксельный `fire`; алиасы `doom_fire`, `doomfire`), `rgbwarp` (алиасы `rgb-warp`, `rgb_warp`), `incinerate`, `matrix`, `glide`, `broken-glass` (алиасы `broken_glass`, `brokenglass`), `apparition` и `aperture-panels` (алиасы `aperture_panels`, `aperturepanels`). Неизвестное имя оставляет текущую тему и пишет предупреждение в лог. |
| `duration` | `600` | Длительность анимации в миллисекундах (допустим суффикс `ms`, максимум `10000`). `0` не запускает анимацию. |

```xml
<burnMyWindow>
  <enable-on-open>no</enable-on-open>
  <enable-on-close>no</enable-on-close>
  <theme>fire</theme>
  <duration>600</duration>
</burnMyWindow>
```

<table>
  <tr>
    <td align="center" width="33%"><img src="docs/animations/fire.gif" alt="fire" width="100%" /><br /><code>fire</code></td>
    <td align="center" width="33%"><img src="docs/animations/doom-fire.gif" alt="doom-fire" width="100%" /><br /><code>doom-fire</code></td>
    <td align="center" width="33%"><img src="docs/animations/rgbwarp.gif" alt="rgbwarp" width="100%" /><br /><code>rgbwarp</code></td>
  </tr>
  <tr>
    <td align="center" width="33%"><img src="docs/animations/incinerate.gif" alt="incinerate" width="100%" /><br /><code>incinerate</code></td>
    <td align="center" width="33%"><img src="docs/animations/matrix.gif" alt="matrix" width="100%" /><br /><code>matrix</code></td>
    <td align="center" width="33%"><img src="docs/animations/glide.gif" alt="glide" width="100%" /><br /><code>glide</code></td>
  </tr>
  <tr>
    <td align="center" width="33%"><img src="docs/animations/broken-glass.gif" alt="broken-glass" width="100%" /><br /><code>broken-glass</code></td>
    <td align="center" width="33%"><img src="docs/animations/apparition.gif" alt="apparition" width="100%" /><br /><code>apparition</code></td>
    <td align="center" width="33%"><img src="docs/animations/aperture-panels.gif" alt="aperture-panels" width="100%" /><br /><code>aperture-panels</code></td>
  </tr>
</table>

### dockapps

Необязательный глобальный блок `<dockapps>` (также `<dockApps>` и `<dock-apps>`) загружает квадратные модули в стиле Window Maker (`gefach-dockapp-<name>.so`) в процесс Gefach на общий пул воркеров `mpsc`. Каждый модуль должен совпадать по версии с Gefach и распространяется отдельным пакетом в AUR (`gefach-dockapp-<name>`).

| Параметр | По умолчанию | Описание |
| --- | --- | --- |
| `enabled` | `no` | Включает докапы (автоматически `yes`, если указаны `<dockapp>` без явного `enabled`). |
| `size` | `64` | Размер стороны квадратного докапа в пикселях (`24..=256`). |
| `position` | `right-center` | Стартовое положение дока — одно из 20 (4 середины: `top-center`, `bottom-center`, `left-center`, `right-center`; 8 на 1/4 и 3/4: `{top,bottom,left,right}-{quarter,three-quarters}`; 8 по краям: `{top,bottom,left,right}-{start,end}`). |
| `output` | основной | Имя целевого монитора. |
| `resistance` | `0` | Дополнительный отступ от дока. При режимах с резервом (`reserve`, `reserve-below-fullscreen`, `reserve-below-focused-fullscreen`) резервирует `size + resistance` у края дока и суммируется с обычным `screenEdgeStrength` окон. |
| `gap` | `0` | Зазор между докапами в пикселях. |
| `behavior` | `reserve` | `reserve` — док освобождает край и сдвигает окна. `reserve-below-fullscreen` — всегда резервирует край, но при полноэкранном окне на своём мониторе уходит под него. `reserve-below-focused-fullscreen` — резервирует край и уходит под полноэкранное окно только пока оно в фокусе. `below` — док всегда под окнами, без резерва. `above` — док всегда над окнами, без резерва. Также принимаются `resist`, `resize`, `windows`, `default`; `below-fullscreen`, `under-fullscreen`, `fullscreen-below`, `reserve-under-fullscreen`; `below-focused-fullscreen`, `under-focused-fullscreen`, `focused-fullscreen-below`, `reserve-under-focused-fullscreen`, `reserve-below-active-fullscreen`, `below-active-fullscreen`; `under`, `bottom`; `over`, `top`. |

Внутри `<dockapps>` можно задавать несколько панелей через субтег `<dock>`: каждая панель наследует внешние параметры (`size`, `position`, `output`, `resistance`, `gap`, `behavior`) и может их переопределять. Два дока не могут занять одно положение на одном мониторе: второй по счёту не отображается, а в лог пишется предупреждение.

Док можно перетаскивать ЛКМ (после порога смещения), средней кнопкой мыши или `Alt`/`Super` + ЛКМ на любую сторону и монитор — используется тот же `snap_overlay`, что и для окон. Если на выбранном месте уже стоит другой док, оверлей привязывается к ближайшему свободному месту. При режимах с резервом (`reserve`, `reserve-below-fullscreen`, `reserve-below-focused-fullscreen`) после переноса плавающие, тайловые и максимизированные окна смещаются под новый отступ, в том числе окно, лежащее на уже сдвинутом. `behavior="below"` и `behavior="above"` геометрию окон не трогают. Положение после перетаскивания не сохраняется на следующую сессию.

Текст докапов берётся из `<core><language>`, а если его нет — из `LANG`.

Доступные модули:

<table>
  <tr>
    <td align="center" width="25%"><img src="docs/dockapps/gfclock.gif" alt="gfclock" width="128" /><br /><code>gfclock</code></td>
    <td align="center" width="25%"><img src="docs/dockapps/gfsystemtray.gif" alt="gfsystemtray" width="128" /><br /><code>gfsystemtray</code></td>
    <td align="center" width="25%"><img src="docs/dockapps/gflayout.gif" alt="gflayout" width="128" /><br /><code>gflayout</code></td>
    <td align="center" width="25%"><img src="docs/dockapps/gfmix-volume.gif" alt="gfmix-volume" width="128" /><br /><code>gfmix type="volume"</code></td>
  </tr>
  <tr>
    <td align="center" width="25%"><img src="docs/dockapps/gfmix-microphone.gif" alt="gfmix-microphone" width="128" /><br /><code>gfmix type="microphone"</code></td>
    <td align="center" width="25%"><img src="docs/dockapps/gfeyes-default.gif" alt="gfeyes-default" width="128" /><br /><code>gfeyes</code></td>
    <td align="center" width="25%"><img src="docs/dockapps/gfeyes-furry-girl.gif" alt="gfeyes-furry-girl" width="128" /><br /><code>gfeyes theme="furry-girl"</code><br /><a href="https://github.com/BlucherSKK/Gefach/tree/main/data/eyes/furry-girl">скачать с GitHub</a></td>
    <td align="center" width="25%"><img src="docs/dockapps/gfscreensaver-gears.gif" alt="gfscreensaver-gears" width="128" /><br /><code>gfscreensaver style="gears"</code></td>
  </tr>
  <tr>
    <td align="center" width="25%"><img src="docs/dockapps/gfscreensaver-donut.gif" alt="gfscreensaver-donut" width="128" /><br /><code>gfscreensaver style="donut"</code></td>
    <td align="center" width="25%"><img src="docs/dockapps/gfscreensaver-snow.gif" alt="gfscreensaver-snow" width="128" /><br /><code>gfscreensaver style="snow"</code></td>
    <td align="center" width="25%"><img src="docs/dockapps/gfinfo-net-load.gif" alt="gfinfo-net-load" width="128" /><br /><code>gfinfo net-load</code></td>
    <td align="center" width="25%"><img src="docs/dockapps/gfinfo-cpu-temp.gif" alt="gfinfo-cpu-temp" width="128" /><br /><code>gfinfo cpu-temp</code></td>
  </tr>
  <tr>
    <td align="center" width="25%"><img src="docs/dockapps/gfinfo-cpu-temp-f.gif" alt="gfinfo-cpu-temp-f" width="128" /><br /><code>gfinfo cpu-temp °F</code></td>
    <td align="center" width="25%"><img src="docs/dockapps/gfinfo-gpu-temp.gif" alt="gfinfo-gpu-temp" width="128" /><br /><code>gfinfo gpu-temp</code></td>
    <td align="center" width="25%"><img src="docs/dockapps/gfinfo-gpu-temp-f.gif" alt="gfinfo-gpu-temp-f" width="128" /><br /><code>gfinfo gpu-temp °F</code></td>
    <td align="center" width="25%"><img src="docs/dockapps/gfinfo-cpu-load.gif" alt="gfinfo-cpu-load" width="128" /><br /><code>gfinfo cpu-load</code></td>
  </tr>
  <tr>
    <td align="center" width="25%"><img src="docs/dockapps/gfinfo-gpu-load.gif" alt="gfinfo-gpu-load" width="128" /><br /><code>gfinfo gpu-load</code></td>
    <td align="center" width="25%"><img src="docs/dockapps/gfinfo-ram-load.gif" alt="gfinfo-ram-load" width="128" /><br /><code>gfinfo ram-load</code></td>
    <td align="center" width="25%"><img src="docs/dockapps/gfinfo-vram-load.gif" alt="gfinfo-vram-load" width="128" /><br /><code>gfinfo vram-load</code></td>
    <td align="center" width="25%"><img src="docs/dockapps/gfinfo-sandwich.gif" alt="gfinfo-sandwich" width="128" /><br /><code>gfinfo sandwich</code></td>
  </tr>
</table>

- `gfclock` — часы с 7-сегментным LCD и календарём в духе `wmclock` (`format="24h|12h"`, клик переключает 24ч/12ч). Число дня стоит слева по вертикальному центру, справа месяц над днём недели.
- `gfsystemtray` — системный трей SNI в духе `wmsystemtray` на том же плоском фоне и врезной фаске, что и остальные докапы. Не больше четырёх иконок сеткой 2×2, остальные обрезаются. Иконки берутся как в трее Waybar: `IconName` (файл, затем `IconThemePath`, затем тема), иначе самый крупный `IconPixmap`, плюс оверлей в углу. `Status=Passive` скрыт. Если свойства не прочитались, остаётся прошлая иконка, пока сервис владеет именем на шине. Краткое исчезновение из списка watcher тоже не убирает иконку сразу. Клик активирует иконку под курсором.
- `gfinfo` — один график в колодце `wmifinfo`. `metric` (или то же имя в `interface`): `net-load` (по умолчанию: приём вверх от середины, передача вниз; имя сетевого интерфейса в `interface` и клик переключают его), `cpu-temp`, `gpu-temp`, `cpu-load`, `gpu-load`, `ram-load`, `vram-load`. Заголовок — это имя метрики. Остальные метрики идут столбцами снизу вверх. Нагрузка — по шкале 0–100. Температура по умолчанию в Цельсиях (`unit="c"`); `unit="f"` показывает Фаренгейты. Режим «бутерброда» (`mode="sandwich"`, `sandwich="yes"`, `metric="all"` или список через запятую `metric="cpu-load,ram-load,gpu-temp"`) продолжает опрашивать все выбранные метрики, но показывает только текущую: ПКМ — следующая метрика, ЛКМ — предыдущая метрика, колесо прокрутки меняет сетевой интерфейс на `net-load`.
- `gfeyes` — глаза в духе `wmeyes`, следящие за курсором и периодически моргающие. `theme="name"` берёт папку, как тема курсора: `~/.local/share/gefach/eyes/<name>/`, `~/.config/gefach/eyes/<name>/`, затем `gefach/eyes/<name>/` в `XDG_DATA_DIRS`. В папке `theme.xml`. `<background color>` — ровный цвет под зрачками. У каждого `<eye pupil size>` свой PNG и кривая `<curve rest>` из точек `<point x y>`. В покое зрачок стоит на `rest` (0..1 по длине пути) и едет к тому концу, куда смотрит курсор. `<top file>` — слой над зрачками, прозрачный в глазницах. `<frames>` перечисляет анимацию. Каждый `<frame file delay>` на `delay` миллисекунд заменяет этот верхний слой; без `delay` это 80. Кадров может быть больше трёх. Пока анимация не запущена, на плитке цвет, зрачки и верхний слой. `every` (также `interval` и `frequency`) — сколько секунд это длится, прежде чем кадры один раз проиграются. По умолчанию 15. `0` или `off` ждут клика. Клик запускает тот же проход. `default` оставляет встроенные глаза, они `every` не читают. Папка со старым `animation.gif`, дугой `<arc>` у каждого глаза и `mask.svg` играет по-прежнему: GIF под зрачками, маска их закрывает. В репозитории остаётся тема `data/eyes/furry-girl/` — её можно скачать с [GitHub](https://github.com/BlucherSKK/Gefach/tree/main/data/eyes/furry-girl). Как создавать цветовые стили и картиночные темы — см. [Свои стили gfeyes](docs/gfeyes-styles.ru.md).
- `gfscreensaver` (алиас `gfsreensaver`) — живой мини-скринсейвер в духе `wmxss`, рисуемый в рантайме (`style="gears|donut|snow"`: объёмные шестерни с толщиной и светом, ASCII-бублик, падающий снег; ЛКМ меняет стиль, ПКМ ставит на паузу).
- `gfmix` — микшер в духе `wmix` (ручка и LED-шкала через `wpctl`/`pactl`/`amixer`). `type="volume"` (по умолчанию) управляет громкостью вывода, `type="microphone"` — громкостью ввода по умолчанию и показывает над ручкой `МИКРО` вместо `ЗВУК` (в английской версии `MIC` вместо `VOL`). `step="5"`, колесо меняет уровень, ПКМ или клик по заголовку переключает mute.
- `gflayout` — индикатор раскладки клавиатуры, читающий IPC-сокет раскладок (`socket="..."`, иначе `GEFACH_LAYOUT_SOCKET`, `XDG_RUNTIME_DIR/gefach-layout.sock` или `/tmp/gefach-layout-<uid>.sock`). Показывает короткий код активной раскладки (до четырёх символов) в тёмном колодце и подписи `CAPS` / `NUM` внизу, которые загораются янтарным при активных Caps Lock / Num Lock (иначе тусклые). ЛКМ просит следующую раскладку, ПКМ — предыдущую, колесо тоже переключает. В JSON-строке IPC-сокета раскладок есть `"capslock": true|false` и `"numlock": true|false`; смена любого лока рассылается сразу.

```xml
<dockapps enabled="yes" size="64" resistance="8" gap="2">
  <dock position="right-center" behavior="reserve-below-fullscreen">
    <dockapp name="gfclock" format="24h" />
    <dockapp name="gfsystemtray" />
    <dockapp name="gfinfo" mode="sandwich" />
  </dock>
  <dock position="left-center" behavior="reserve-below-focused-fullscreen">
    <dockapp name="gfeyes" />
    <dockapp name="gfscreensaver" style="gears" />
    <dockapp name="gfmix" step="5" />
    <dockapp name="gflayout" />
  </dock>
</dockapps>
```

## Тема

Gefach читает `openbox-3/themerc` (или `gefach/themerc`) для `<theme><name>`. Имя `default` не загружает файл темы и `themerc-override`. Все значения остаются встроенными, меняет их только `<overwrite>`. Строка имеет вид `имя: значение`. Имя Gefach задаёт этот объект напрямую. Имя, которое есть только в Openbox, заполняет объекты Gefach из таблицы ниже, и только если это имя Gefach ещё не задано. Побеждает первый ключ Openbox, который заполнил имя. Более поздняя строка с именем Gefach заменяет значение.

`<theme><overwrite>` применяется после файла темы и после `themerc-override`. Каждый `<item>` задаёт одно имя Gefach и не идёт по алиасам Openbox. `name` — объект Gefach. Значение — текст элемента или атрибут `value`. Неизвестное имя пропускается.

```xml
<theme>
  <name>default</name>
  <overwrite>
    <item name="window.active.border" type="color" color="#5e81ac" />
    <item name="window.inactive.border" type="sidecolor" color-up="#4c566a" color-down="#2e3440" color-left="#3b4252" color-right="#3b4252" />
    <item name="dockapp.border" type="texture" texture="/path/to/border.png" />
    <item name="osd.border.color">#4b4c65</item>
    <item name="osd.border.width" value="1" />
  </overwrite>
</theme>
```

Для `window.active.border`, `window.inactive.border` и `dockapp.border` элемент `<item>` поддерживает `type="color|texture|sidecolor"`, `color="hex|css-name"` (игнорируется при `type="texture"`), `texture="unixpath|base64(png)"` и `color-up`/`color-down`/`color-left`/`color-right`. Для текстур: если изображение больше `3 * border_width` по обеим сторонам — берутся 4 угла и полосы для прямых участков с повтором копии при исчерпании; если между `border_width` и `3 * border_width` — берётся центральный квадрат шириной `border_width` и тайлится; если меньше `border_width` — обрезается до центрального квадрата и заполняется детерминированно вразнобой.

Цвет: `#rgb`, `#rrggbb`, `#rrggbbaa`, `transparent` или имя цвета CSS, например `red`, `blue`, `cyan`, `magenta`, `orange`, `purple`, `navy`, `teal`, `lime`, `gray`/`grey`. Регистр не важен, пробелы, дефисы и подчёркивания отбрасываются (`dark cyan` и `dark-cyan` — это `darkcyan`). `green` — `#008000`, `lime` — `#00ff00`, как в CSS. Целое меньше минимума из таблицы поднимается до минимума. Выравнивание текста: `left`, `center`, `right`. Фон со словом `splitvertical` — разрезной градиент, со словом `vertical` — вертикальный, любой другой текст — сплошной цвет.

| Имя Gefach | Значение | Источник Openbox-3, если имени Gefach нет |
| --- | --- | --- |
| `border.width` | целое ≥ 0 | `borderWidth` |
| `window.active.border` | цвет / текстура / sidecolor | `window.active.border.color`, затем `border.color` |
| `window.inactive.border` | цвет / текстура / sidecolor | `window.inactive.border.color`, затем `border.color` |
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
| `dockapp.border` | цвет / текстура / sidecolor | `window.active.border`, `window.active.border.color`, `border.color` |
| `dockapp.border.width` | целое ≥ 0 | `border.width`, `borderWidth` |
| `dockapp.bg.color` | цвет | `window.active.title.bg.color` |
| `dockapp.font.color` | цвет | `window.active.label.text.color` |
| `dockapp.font.name` | имя шрифта | `<font place="DockApp">` / шрифт активного окна |
| `dockapp.font.size` | число `6..=128` | `<font place="DockApp">` / размер шрифта активного окна |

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
- `Execute` асинхронно запускает `command` (или `execute`). `Exit` останавливает композитор. `Reconfigure` перечитывает конфиг, выгружает переменные из `<environment>` в окружение активации D-Bus/`systemd --user` и отправляет уведомление (`org.freedesktop.Notifications`). `ShowMenu` открывает `menu` (по умолчанию `root-menu`). `atCursor` по умолчанию да.
- `GoToDesktop` переключает рабочий стол. `to` и `wrap` те же, что у `SendToDesktop`.
- `ToggleShowDesktop` сворачивает все видимые окна текущего стола. Повторный вызов возвращает этот набор.
- `FocusOutput` ставит указатель в центр монитора. Поля `output`, `direction` и `wrap` те же, что у `MoveToOutput`. `MoveToOutput` двигает окно, а не указатель.
- `ToggleKeybinds` игнорирует хоткеи, пока действие не выполнят снова. Само `ToggleKeybinds` в этом состоянии всё ещё выполняется.
- `WarpCursor` ставит указатель в абсолютные логические `x` и `y`. Значение `to` не читается. `HideCursor` прячет указатель, пока он не сдвинется.
- `NextLayout`, `PreviousLayout` (то же, что `PrevLayout`) и `SetLayout` меняют раскладку. `SetLayout` читает `layout` или `to`.
- `If` проверяет `<query>` (шаблоны glob для `<identifier>` и `<title>`, булевы `<shaded>` и `<maximized>`, где `maximized` также совпадает с полноэкранным режимом) на целевом окне: если все указанные условия совпали (или `<query>` пуст), выполняются действия из `<then>`, иначе — из `<else>`. `ForEach` выполняет вложенные действия или действия из `<then>` по одному разу для каждого окна.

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
