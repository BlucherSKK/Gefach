<p align="center">
  <img src="data/gefach-logo.png" alt="Gefach Window Manager" width="280" />
</p>

### Другие языки

[English](README.md) · [Deutsch](README.de.md)

# Gefach

Лёгкий стековый Wayland-композитор на чистом Rust с **собственным стеком Wayland + DRM/GBM/EGL/GLES2** (без `smithay`, без `libxkbcommon` / `xkb-data`, без `pixman`), встроенными блоками `<environment>` и `<autostart>` прямо в `rc.xml`, декларативным переключением раскладок и Unix-сокетом для Waybar.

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
- Устанавливает `gefach`, `gefnag`, `gefach-sensible-terminal`, `gefach-auto-outputs`, файлы сессии/портала/systemd и иконки.
- Кладёт системные дефолтные конфиги в `/etc/xdg/gefach/` и копирует `rc.xml`, `menu.xml`, `themerc-override` в `~/.config/gefach/` при первой установке. При обновлении (если в `~/.config/gefach/` уже есть конфиги) автогенерация и опросник автоматически пропускаются, чтобы не затереть ваши настройки (для перезаписи используйте `--force-config`).
- На чистой установке запускает интерактивный CLI-мастер в стиле `archinstall` (`gefach-auto-outputs`):
  1. Определяет приоритетные разрешения мониторов через `wlr-randr` (или DRM sysfs fallback) и спрашивает номер `primary`-монитора.
  2. Открывает меню выбора раскладок (`+ Add layout`, `- Remove layout`, `Done`) до 4 штук из встроенного списка (`us`, `ru`, `de`, `ua`, `fr`, `es`, `pl`, `gb`, `by`).
  3. Предлагает выбрать кнопку переключения раскладки из популярных вариантов (или **Configure later**).
- При первом запуске сам `gefach` также автоматически создаёт дефолтный `~/.config/gefach/`, если конфиг отсутствует.

Флаги: `--user-only`, `--force-config`, `--no-auto-outputs`.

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
