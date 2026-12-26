<p align="center">
  <img src="data/gefach-logo.png" alt="Gefach Window Manager" width="280" />
</p>

### Weitere Sprachen

[English](README.md) · [Русский](README.ru.md)

# Gefach

Leichtgewichtiger Wayland-Stacking-Kompositor in reinem Rust auf einem **eigenen Wayland- + DRM/GBM/EGL/GLES2-Stack** (ohne `smithay`, ohne `libxkbcommon` / `xkb-data`, ohne `pixman`), mit integrierten `<environment>`- und `<autostart>`-Blöcken direkt in `rc.xml`, deklarativem Tastaturlayout-Wechsel und einem Waybar-tauglichen Unix-Domain-Socket.

## Philosophie

Gefach ist inspiriert von **Openbox** — schlank, schnell und über klares XML konfigurierbar. Gleichzeitig steht bei uns die **Benutzerfreundlichkeit** über strengen Dogmen, weshalb wir bei der strikten UNIX-Philosophie bewusst ein Auge zudrücken: Statt Einstellungen über getrennte `environment`-/`autostart`-Dateien zu verstreuen und auf `XKB_DEFAULT_OPTIONS`-Workarounds angewiesen zu sein, bündelt Gefach Umgebungsvariablen, Autostart-Einträge, Monitoranordnung, Tastaturlayouts, Tastenkürzel und Panel-IPC sauber in einer zentralen `rc.xml`. Schließlich steht Linux für *„Linux Is Not Unix“*.

## Funktionen

- **Pure-Rust-XKB-Engine (`crates/xkbcommon`)** — Drop-in-Ersatz für `xkbcommon 0.8.0` via `[patch.crates-io]`, komplett ohne C-FFI, ohne `libxkbcommon.so.0`-Linkung und ohne `/usr/share/X11/xkb`. Erzeugt standardkonforme `XKB_KEYMAP_FORMAT_TEXT_V1`-Keymaps direkt im Speicher (integrierte Layouts `us`, `ru`, `de`, `ua`, `fr`, `es`, `pl`, `gb`, `by`, ohne `grp:*`-Hacks in XKB).
- **Einheitliche Konfiguration in `~/.config/gefach/rc.xml`**:
  - Keine separaten `environment`- oder `autostart`-Dateien mehr — beide stehen direkt in `rc.xml`:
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
  - Unterstützt Kurzform `<layouts>us,ru</layouts>`, ausführliche `<layout code="..." short="..." name="..." />`, die Aktionen `NextLayout`, `PreviousLayout`, `SetLayout`, layoutunabhängige Shortcuts (z. B. funktioniert `W-a` sowohl unter US als auch RU) sowie reine Modifikator-Kombinationen (`Alt+Shift` schaltet beim Loslassen um und löst bei `Alt+Shift+Tab` nicht versehentlich aus).
- **Waybar-fertiger Unix-Domain-Socket (`$GEFACH_LAYOUT_SOCKET`)**:
  Standardmäßig `$XDG_RUNTIME_DIR/gefach-layout.sock` (anpassbar über `<layoutSocket>` in `rc.xml`). Sendet beim Verbinden und bei jedem Layout-Wechsel NDJSON und akzeptiert die Befehle `get`, `next`, `prev`, `set <code|index>`:
  ```json
  {"text":"US","alt":"us","tooltip":"English (US)","class":"us","index":0,"code":"us","name":"English (US)","layouts":["us","ru"]}
  ```
  Beispiel für ein Waybar-Modul:
  ```jsonc
  "custom/layout": {
    "exec": "socat -u UNIX-CONNECT:$GEFACH_LAYOUT_SOCKET -",
    "return-type": "json",
    "format": "{}",
    "tooltip": true,
    "on-click": "printf 'next\\n' | socat - UNIX-CONNECT:$GEFACH_LAYOUT_SOCKET"
  }
  ```
- **DRM/KMS-, Winit- und Headless-Backends**, serverseitige Fensterdekoration (SSD), Snapping und Fensterregeln, Openbox-kompatible Menüs, Benachrichtigungstool `gefnag` sowie `zwlr_output_manager_v1` / `zwlr_screencopy_manager_v1` / `zwlr_layer_shell_v1`.

## Gefach starten

- **Aus einer TTY (DRM/KMS):**
  ```bash
  export XDG_RUNTIME_DIR="/run/user/$(id -u)"
  gefach --backend drm
  ```
- **Über einen Display-Manager** (`sddm`, `gdm`, `greetd`, `ly`): AUR und `./install.sh` (Systeminstallation) installieren `data/gefach.desktop` automatisch nach `/usr/share/wayland-sessions/gefach.desktop` — einfach beim Login **Gefach** wählen.
- **Verschachtelt im Fenster (Entwicklung):**
  ```bash
  gefach --backend winit
  ```

### Erforderliche und optionale Systemdienste

- **Erforderlich (DRM/TTY):**
  - Seat-Manager: `systemd-logind` (Standard auf systemd-Systemen) **oder** `seatd` (Benutzer in den Gruppen `video`, `render`, `input`).
  - `udevd` (`systemd-udevd`) für GPU- und Eingabegeräte-Hotplug.
  - `XDG_RUNTIME_DIR` (wird üblicherweise von `pam_systemd` / `pam_rundir` angelegt).
- **Optional (Desktop-Integration):**
  - D-Bus-Benutzersitzung (`dbus-broker` / `dbus-daemon`) für Portale, GTK/Qt und Benachrichtigungen.
  - `xdg-desktop-portal` + `xdg-desktop-portal-wlr` (`data/gefach-portals.conf`).
  - `pipewire` + `wireplumber` für Audio; `polkit`-Agent; `waybar` + `socat` für die Layout-Anzeige.
- **Nicht erforderlich:** `libxkbcommon`, `xkb-data`, `Xorg`/`Xwayland`.

## Installation & Out-of-the-Box-Setup

Führe `./install.sh` entweder aus einem gebauten Repository oder aus einem entpackten Release-Archiv aus:

```bash
cargo build --release --bins
sudo ./install.sh          # oder: ./install.sh --user-only
```

Das Installationsskript:
- Installiert `gefach`, `gefnag`, `gefach-sensible-terminal`, `gefach-auto-outputs`, Desktop-/Portal-/systemd-Dateien und Icons.
- Installiert System-Standards nach `/etc/xdg/gefach/` und legt `rc.xml`, `menu.xml` und `themerc-override` bei der Erstinstallation in `~/.config/gefach/` an. Bei Updates (sobald bereits Benutzerkonfigurationen existieren) werden Auto-Generierung und Assistent automatisch übersprungen (mit `--force-config` erzwingbar).
- Startet bei Neuinstallation den interaktiven Assistenten `gefach-auto-outputs` im `archinstall`-Stil:
  1. Ermittelt bevorzugte Monitorauflösungen über `wlr-randr` (oder DRM-Sysfs-Fallback) und fragt nach der Nummer des `primary`-Monitors.
  2. Öffnet ein Tastaturlayout-Menü (`+ Add layout`, `- Remove layout`, `Done`) für bis zu 4 Layouts (`us`, `ru`, `de`, `ua`, `fr`, `es`, `pl`, `gb`, `by`).
  3. Lässt dich eine Umschaltkombination aus bekannten Presets wählen (oder **Configure later**).
- Beim ersten Start legt `gefach` fehlende Benutzerkonfigurationen in `~/.config/gefach/` ebenfalls automatisch an.

Optionen: `--user-only`, `--force-config`, `--no-auto-outputs`.

## Bauen & Testen

```bash
cargo build --release --bins
cargo test
ldd target/release/gefach | grep -i xkb   # leer!
```

## Isolierter 3-Monitor-Test in Debian 13 VM

Startet eine Debian-13-(Trixie)-VM in QEMU/KVM und zeigt alle 3 Monitore gemeinsam in einem Fenster (QEMU D-Bus + GTK3), inklusive Waybar-Layout-Widget und `Send Keys`-Menü:
- `Virtual-1` (Primär): `1280x720 @ 60Hz`, Position `(720, 0)`, `normal`
- `Virtual-2` (Links): `720x480 @ 75Hz`, Position `(0, 120)`, `normal`
- `Virtual-3` (Rechts, vertikal): `720x360 @ 30Hz`, Position `(2000, 0)`, `transform=90`

```bash
chmod +x isolated_test/run_isolated_test.sh isolated_test/verify_vm.sh
# Interaktives 3-Monitor-Grid in einem Fenster:
./isolated_test/run_isolated_test.sh
# Automatisierte Headless-Prüfung (ohne-xkb-ldd + Waybar + Live-Socket + Alt+Shift):
./isolated_test/run_isolated_test.sh --verify
```

## Lizenz

Lizenziert unter der **GNU GPLv3** (`GPL-3.0-only`). Siehe [LICENSE](LICENSE).
