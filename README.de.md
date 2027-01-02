<p align="center">
  <img src="data/gefach-logo.png" alt="Gefach Window Manager" width="280" />
</p>

### Weitere Sprachen

[English](README.md) · [Русский](README.ru.md)

# Gefach

Leichtgewichtiger Wayland-Stacking-Kompositor in reinem Rust auf einem **eigenen Wayland- + DRM/GBM/EGL/GLES2-Stack** (ohne `libxkbcommon` / `xkb-data`, ohne `pixman`), mit integrierten `<environment>`- und `<autostart>`-Blöcken direkt in `rc.xml`, deklarativem Tastaturlayout-Wechsel und einem Waybar-tauglichen Unix-Domain-Socket.

<p align="center">
  <img src="demo.webp" alt="Gefach-Demo" width="100%" />
</p>

## Inhalt

- [Philosophie](#philosophie)
- [Funktionen](#funktionen)
- [Gefach starten](#gefach-starten)
- [Installation & Out-of-the-Box-Setup](#installation--out-of-the-box-setup)
- [Konfiguration](#konfiguration)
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
- [Thema](#thema)
- [Fensterwechsler](#fensterwechsler)
- [Actions](#actions)
- [Bauen & Testen](#bauen--testen)
- [Isolierter 3-Monitor-Test in Debian 13 VM](#isolierter-3-monitor-test-in-debian-13-vm)
- [Lizenz](#lizenz)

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
- **Xwayland.** Gefach startet den Prozess `Xwayland` und ist dessen Fenstermanager. `<core><xwayland>yes|lazy|no</xwayland>` legt fest, wann er läuft (Vorgabe `yes`, gleichbedeutend mit `always`). `lazy` bindet den X-Socket und startet den Server beim ersten X-Client. Normale X-Fenster werden Views mit serverseitiger Dekoration. Tastaturfokus, Zwischenablage, Primary-Selection und Override-Redirect-Fenster (Menüs, Tooltips, Leisten) gehören zum restlichen Desktop.
- **Ziehen.** `<core><disableFloatingRender>yes</disableFloatingRender>` (Vorgabe `no`) zeichnet vom Fenster, das mit der Maus verschoben wird, nur den Rahmen. Der Client-Puffer bleibt verborgen, bis die Taste losgelassen wird. Ein Fenster ohne serverseitige Dekoration bekommt eine hohle Kontur in der Rahmenfarbe. Eine Größenänderung zeichnet den Inhalt weiter.
- **Einrast-Vorschau.** Wird standardmäßig über den Fenstern gezeichnet (`<placement>below</placement>` legt sie darunter). Sie blendet sich aus halber Zielgröße und Transparenz null an der Mitte der eingerasteten Kante (oder Ecke bei Eck-Snap) über `200` ms entlang `cubic-bezier(0.5, 0.2, 0.8, 0.5)` ein. Abschaltbar und anpassbar über `<snapping><animation>` oder `<snapping><overlay><animation>` (`enabled`, `duration`, `curve`). Eingerastete und maximierte Fenster bleiben auf den nutzbaren Bereich des Zielmonitors beschnitten, bis der Client seinen neuen Puffer überträgt.
- **Adaptive Sync.** `<core><adaptiveSync value="yes" notify="yes"/>` (beide Vorgabe `no`) schaltet DRM `VRR_ENABLED` nur für einen Ausgang ein, den ein sichtbares, nicht eingerolltes Vollbildfenster bedeckt, und kann bei Statuswechsel eine D-Bus-Sitzungsmeldung senden.
- **Burn-my-window.** Ein optionaler Top-Level-Block `<burnMyWindow>` mit unabhängigen Schaltern `<enable-on-open>` und `<enable-on-close>` (beide standardmäßig `no`) animiert das Öffnen und Schließen von Wayland- und Xwayland-Fenstern mit `<theme>` als `fire` (glattes Feuer, Standard), `doom-fire`, `rgbwarp`, `incinerate`, `matrix`, `glide`, `broken-glass`, `apparition` oder `aperture-panels` über `<duration>600</duration>` ms (bis `10000`) im GLES2- und Software-Renderer.
- **Texturierte & seitenspezifische Fensterrahmen.** `window.active.border`, `window.inactive.border` und `dockapp.border` unterstützen `type="color|texture|sidecolor"`, PNG-Texturen (Unix-Pfad oder Base64-PNG) mit 3 Kachel-Regimen sowie separate Farben pro Seite (`color-up`, `color-down`, `color-left`, `color-right`).
- **Window-Maker-Dockapps.** Ein optionaler Top-Level-Block `<dockapps>` lädt versionsgleiche `gefach-dockapp-<name>`-Module in derselben Laufzeit über einen gemeinsamen `mpsc`-Worker-Pool — unterstützt mehrere `<dock>`-Panels (keine Überlappung; Drag wählt den nächsten freien Platz), 20 Positionen, Drag-and-Drop samt gemeinsamem `snap_overlay`, additiver Kantenresistenz und 7 Modulen (`gfclock`, `gfsystemtray`, `gfinfo`, `gfeyes`, `gfscreensaver`, `gfmix`, `gflayout`). Bei `gfclock` steht die Tageszahl links und der Monat über dem Wochentag. `gfsystemtray` hat dieselbe Fläche wie die anderen Kacheln, zeigt höchstens vier Icons wie Waybars Tray und behält das letzte Icon, wenn ein Lesevorgang scheitert. `gfinfo` zeichnet `net-load` um die Mitte (Empfang nach oben, Versand nach unten), Temperaturen und Last nach oben und bietet einen Sandwich-Modus (eine Metrik sichtbar; Rechtsklick nächste, Linksklick vorherige). `gflayout` zeigt das aktive Tastaturlayout aus dem Layout-IPC-Socket in einem dunklen Feld; `CAPS` und `NUM` leuchten bernsteinfarben, solange Caps Lock / Num Lock aktiv sind, Linksklick nächste und Rechtsklick vorherige. Der Text folgt `<core><language>` oder `LANG`. `<dockapps behavior>` ist ein Wort: `reserve` (Vorgabe), `reserve-below-fullscreen` (reserviert Platz, fällt bei Vollbild auf seinem Monitor darunter), `reserve-below-focused-fullscreen` (reserviert Platz, fällt nur bei fokussiertem Vollbild darunter), `below` oder `above`.
- **Boot-Splash.** Bis der erste Client nach dem Login einen Puffer überträgt, zeichnet Gefach einen rotierenden ASCII-Torus statt eines leeren Hintergrunds und beendet ihn beim ersten Client-Puffer dauerhaft.
- **DRM/KMS-, Winit- und Headless-Backends**, serverseitige Fensterdekoration (SSD), Snapping und Fensterregeln, Openbox-kompatible Menüs, Benachrichtigungstool `gefnag` sowie moderne Wayland-Protokolle einschließlich `wp_viewport`, synchronisiertem `wl_subsurface` (`set_sync`/`set_desync`, `place_above`/`place_below`), `wp_fractional_scale_v1`, `wp_cursor_shape_v1`, `ext_session_lock_v1`, `ext_image_copy_capture_v1`, `ext_workspace_manager_v1`, `zwlr_foreign_toplevel_manager_v1`, `zwlr_data_control_v1` / `ext_data_control_v1`, `wp_tearing_control_v1`, `wp_drm_lease_device_v1`, `zwlr_gamma_control_manager_v1`, `zwlr_output_manager_v1`, `zwlr_screencopy_manager_v1` und `zwlr_layer_shell_v1`.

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
- Installiert `gefach`, `gefnag`, `gefach-sensible-terminal`, `gefach-config-wizard` und `gefach-update-wizard`, Desktop-/Portal-/systemd-Dateien und Icons.
- `gefach-update-wizard` lädt das neueste GitHub-Release herunter, prüft die `.sha256`-Prüfsumme und installiert bzw. aktualisiert `gefach-bin` unter Arch Linux über `pacman -U`.
- Installiert System-Standards nach `/etc/xdg/gefach/` und legt `rc.xml`, `menu.xml` und `themerc-override` bei der Erstinstallation in `~/.config/gefach/` an. Bei Updates (sobald bereits Benutzerkonfigurationen existieren) werden Auto-Generierung und Assistent automatisch übersprungen (mit `--force-config` erzwingbar).
- Startet bei Neuinstallation den interaktiven Assistenten `gefach-config-wizard` im `archinstall`-Stil:
  1. Ermittelt bevorzugte Monitorauflösungen über `wlr-randr` (oder DRM-Sysfs-Fallback) und fragt nach der Nummer des `primary`-Monitors.
  2. Öffnet ein Tastaturlayout-Menü (`+ Add layout`, `- Remove layout`, `Done`) für bis zu 4 Layouts (`us`, `ru`, `de`, `ua`, `fr`, `es`, `pl`, `gb`, `by`).
  3. Lässt dich eine Umschaltkombination aus bekannten Presets wählen (oder **Configure later**).
- Beim ersten Start legt `gefach` fehlende Benutzerkonfigurationen in `~/.config/gefach/` ebenfalls automatisch an.

Optionen: `--user-only`, `--force-config`, `--no-wizard`.

## Konfiguration

`rc.xml` liegt in `~/.config/gefach/rc.xml`. Das Wurzelelement ist `<gefach_config>` oder `<openbox_config>`. Ein Kind mit unbekanntem Namen wird ignoriert. Ein Wahrheitswert akzeptiert `yes`, `true`, `on`, `1` und `no`, `false`, `off`, `0`. Jeder andere Text lässt den Tabellen-Standardwert stehen. `Reconfigure` liest die Datei neu. Eine Zeile mit **nicht angewendet** wird gespeichert und ändert das Verhalten noch nicht.

### core

| Option | Vorgabe | Wirkung |
| --- | --- | --- |
| `decoration` | `server` | `server` zeichnet die Titelleiste und weist den Client auf serverseitige Dekoration. `client` überlässt die Dekoration dem Client. `no`, `none`, `false`, `off` oder `0` zeichnet keine Titelleiste und weist trotzdem serverseitige Dekoration zu, damit GTK und Firefox keine eigene malen. |
| `gap` | `0` | Pixel zwischen einem neu platzierten oder eingerasteten Fenster und der nutzbaren Fläche. |
| `adaptiveSync` | `no` | `value="yes"` (oder der Elementtext `yes`, `true`, `on` oder `1`) setzt die Connector-Eigenschaft `VRR_ENABLED` nur auf dem Ausgang, den ein sichtbares, nicht eingerolltes Vollbildfenster vollständig bedeckt. Die anderen Ausgänge bleiben aus. `notify="yes"` schickt eine Sitzungsmeldung, wenn dieser Ausgang Adaptive Sync ein- oder ausschaltet. `notify` ist standardmäßig `no`. `<adaptiveSync>yes</adaptiveSync>` ist `<adaptiveSync value="yes"/>`. Jeder andere Wert lässt Adaptive Sync aus. Ein Connector ohne `VRR_ENABLED` bleibt unverändert. |
| `allowTearing` | `no` | `yes` und `fullscreen` erlauben einen asynchronen Page-Flip, wenn der Client Tearing verlangt. `fullscreenforced` erlaubt ihn auch für jedes Vollbildfenster auf diesem Ausgang. Jeder andere Text ist `no`. |
| `autoEnableOutputs` | `yes` | **Nicht angewendet.** Angeschlossene Ausgänge werden eingeschaltet, sofern kein `<output enable="no">` das verbietet. |
| `reuseOutputMode` | `no` | **Nicht angewendet.** |
| `primarySelection` | `yes` | `no` schaltet die Primary Selection für Wayland und X11 aus. |
| `xwayland` | `yes` | `yes` und `always` starten `Xwayland` beim Anmelden. `lazy` bindet den X-Socket und startet den Server beim ersten X-Client. `no`, `false`, `off`, `0`, `disabled` oder `never` hört nicht zu und bietet `xwayland_shell_v1` nicht an. |
| `disableFloatingRender` | `no` | `yes` zeichnet nur den Rahmen des Fensters, das mit dem Zeiger verschoben wird, einschließlich eines Fensters aus `xdg_toplevel_drag`. Der Client-Puffer kehrt zurück, wenn die Geste endet. Ein Fenster ohne serverseitige Dekoration erhält eine hohle Kontur in der Rahmenfarbe. Eine Größenänderung zeichnet den Inhalt weiter. Ein Vollbildfenster in diesem Zustand verdeckt den Hintergrund nicht mehr. |
| `language` | `LANG` | Text der Dockapps. Auch `<lang>` und `<locale>`. Leer nimmt `LANG`, dann `LC_ALL`, dann `LC_MESSAGES`. Ein POSIX-Tag (`ru_RU.UTF-8`), ein Archinstall-Code (`ru`, `pt_BR`, `zh-CN`) oder der englische bzw. eigene Name der Sprache. Ein unbekannter Wert ist Englisch. Die Liste ist jede Sprache im Archinstall-Menü. |

### placement

| Option | Vorgabe | Wirkung |
| --- | --- | --- |
| `policy` | `cascade` | `cascade` versetzt jedes neue Fenster um `cascadeOffset`. `automatic` sucht auf einem 32-Pixel-Gitter die Stelle mit der geringsten Überlappung. `center` zentriert das Fenster. `cursor` legt die Mitte auf den Zeiger. Jeder andere Text ist `cascade`. |
| `cascadeOffset` | `x="40" y="30"` | Schritt von `cascade` in Pixeln. Jedes Attribut ist optional. Ein Schritt unter 12 wird auf 12 angehoben. |

### focus

| Option | Vorgabe | Wirkung |
| --- | --- | --- |
| `followMouse` | `no` | `yes` fokussiert das Fenster unter dem Zeiger, wenn der Zeiger in die Client-Fläche eintritt. |
| `followMouseRequiresMovement` | `yes` | **Nicht angewendet.** Bei `followMouse` folgt der Fokus dem Zeiger immer. |
| `raiseOnFocus` | `no` | `yes` hebt das Fenster an, wenn der Fokus dem Zeiger folgt. |
| `raiseOnFocusDelay` | `0` | Millisekunden. Ein negativer Wert wird 0. **Nicht angewendet.** Das Anheben erfolgt sofort. |

### theme

Farben, Verläufe und die Openbox-Namentabelle stehen unter [Thema](#thema). Dort auch die Farben des Fensterwechsler-OSD.

| Option | Vorgabe | Wirkung |
| --- | --- | --- |
| `name` | keines | Name des Themenverzeichnisses. `default` oder ein fehlendes `name` lädt keine Themendatei. |
| `icon` | keines | Symbolthema. Ohne Thema nutzt der Wechsler das GTK-Symbolthema, dann hicolor. |
| `fallbackAppIcon` | `gefach` | Symbolname, wenn das Anwendungssymbol fehlt. |
| `overwrite` | leer | `<item name="...">` setzt einen Gefach-Themenschlüssel nach der Themendatei. Der Wert ist der Elementtext oder das Attribut `value`. |
| `cornerRadius` | `8` | Eckenradius der serverseitigen Titelleiste in Pixeln. Unter 0 wird 0. |
| `keepBorder` | `yes` | **Nicht angewendet.** |
| `maximizedDecoration` | alles außer `none` | `none` blendet die Titelleiste eines in beide Richtungen maximierten Fensters aus. Der Rahmen bleibt. |
| `dropShadows` | `no` | **Nicht angewendet.** |
| `dropShadowsOnTiled` | `no` | **Nicht angewendet.** |
| `titlebar` / `showTitle` | `yes` | `no` blendet den Titeltext aus. Die Leiste selbst bleibt. |
| `titlebar` / `layout` | `icon:iconify,max,close` | Schaltflächen links von `:`, dann rechts davon. Namen: `icon`/`menu`/`windowmenu`, `iconify`/`minimize`, `max`/`maximize`, `close`, `shade`, `desk`/`alldesktops`/`omnipresent`. |
| `font` | `sans`, Größe `10` | `place` ist `ActiveWindow`, `InactiveWindow`, `MenuHeader`, `MenuItem` oder `OnScreenDisplay`/`OSD`. Ein leeres `place` setzt alle diese Stellen. `name`, `size` (mindestens 6), `weight` (`bold`) und `slant` (`italic`) sind Attribute oder Kindelemente. |

### resistance

| Option | Vorgabe | Wirkung |
| --- | --- | --- |
| `screenEdgeStrength` | `20` | Pixel, die der Zeiger zurücklegen muss, um ein gezogenes Fenster über einen Bildschirmrand zu schieben. |
| `windowEdgeStrength` | `20` | **Nicht angewendet.** |
| `unSnapThreshold` | `20` | **Nicht angewendet.** |
| `unMaximizeThreshold` | `150` | Pixel, die der Zeiger zurücklegen muss, bevor ein Ziehen ein maximiertes Fenster auf seine schwebende Größe zurücksetzt. |

### resize

| Option | Vorgabe | Wirkung |
| --- | --- | --- |
| `popupShow` | `Never` | `Always` oder `NonPixel`. **Nicht angewendet.** |
| `drawContents` | `yes` | **Nicht angewendet.** Eine Größenänderung zeichnet den Inhalt immer. `disableFloatingRender` gilt nur für das Verschieben. |
| `cornerRange` | die halbe Titelleistenhöhe, mindestens 12 | Pixel ab einer Ecke, die beim Treffertest als diese Ecke zählen. |
| `minimumArea` | `8` | Trefferzone um den Rahmen in Pixeln. Sie ist mindestens so breit wie der Rahmen. Unter 0 wird 0. |

### snapping

| Option | Vorgabe | Wirkung |
| --- | --- | --- |
| `range` | innen `10`, außen `10` | Abstand in Pixeln, bei dem ein gezogenes Fenster einrastet. Die Attribute `inner` und `outer` setzen jede Seite. Text ohne diese Attribute setzt beide. |
| `cornerRange` | `50` | Abstand von einer Bildschirmecke, der ein Eck-Einrasten wählt. |
| `overlay` | an, über den Fenstern | `enabled` ist ein Attribut. `<placement>below</placement>` zeichnet die Vorschau unter den Fenstern. `<placement>above</placement>` (oder jeder andere Text) zeichnet sie darüber. |
| `animation` | an `yes`, Dauer `200`, Kurve `cubic-bezier(0.5, 0.2, 0.8, 0.5)` | Einblend-Animation der Einrast-Vorschau (startet halb so groß und transparent an der Mitte der Kante oder an der Ecke). Erlaubt direkt in `<snapping>` oder in `<snapping><overlay>`. Akzeptiert Attribute `enabled`, `duration` (ms, max. `10000`) und `curve`, Text `<animation>no</animation>` oder Kindelemente `<enabled>`, `<duration>` und `<curve>` (CSS-String oder Attribute `x1`/`y1`/`x2`/`y2`; `x1`/`x2` in `0..=1`). |
| `topMaximize` | `yes` | Einrasten an der Oberkante maximiert das Fenster. `no` rastet an der oberen Hälfte ein. |
| `notifyClient` | `always` | `never`, `region`, `edge` oder `always`. **Nicht angewendet.** |

```xml
<snapping>
  <overlay enabled="yes">
    <placement>above</placement>
    <!-- enabled="no" deaktiviert die Einblend-Animation -->
    <animation enabled="yes" duration="200" curve="cubic-bezier(0.5, 0.2, 0.8, 0.5)" />
  </overlay>
</snapping>
```

### desktops

Attribute von `<desktops>` und gleichnamige Kindelemente gelten beide. `number` unter 1 bedeutet einen Arbeitsbereich. Eine erzeugte Liste ist auf 256 Namen begrenzt. Eine ausdrückliche `<names>`-Liste ist nicht begrenzt und ersetzt `number`.

| Option | Vorgabe | Wirkung |
| --- | --- | --- |
| `number` | ein Bereich namens `Default` | Baut `prefix 1` … `prefix N`, wenn `<names>` fehlt. |
| `prefix` | `Workspace` | Präfix eines erzeugten Namens. |
| `popupTime` | `1000` | Millisekunden, die das Arbeitsbereich-OSD sichtbar bleibt. |
| `initial` | der erste Bereich | Name des Bereichs beim Start. |
| `names` / `name` | keine | Ausdrückliche Namen in Reihenfolge. |

### margin

Jedes `<margin>` fügt einen Einschub der nutzbaren Fläche hinzu. Attribute in Pixeln: `top`, `bottom`, `left`, `right` (Vorgabe `0`) und `output` (jeder Ausgang, wenn das Attribut fehlt).

### regions

`<regions dropIndicator="no">` umschließt die Liste. `dropIndicator` ist **nicht angewendet**. Jede `<region>` braucht `name`, `x`, `y`, `width` und `height` als Prozent des Ausgangs (`50` oder `50%`). `SnapToRegion` sucht über `name`.

### windowSwitcher

Felder und Verhalten stehen unter [Fensterwechsler](#fensterwechsler). Vorgaben: `preview`, `outlines`, `unshade` und `show` sind `yes`. `order` ist `focus`. OSD-`style` ist `classic` und `output` ist `all`. `fontSize` ist die OSD-Schriftgröße plus 2.

### keyboard

`<default/>` stellt die eingebauten Tastenbindungen unten wieder her. Ohne `<default/>` löscht das erste `<keybind>` diese Bindungen. Ein späteres `<keybind>` mit demselben Tastenwert und demselben Zeitpunkt (Druck oder Loslassen) ersetzt das frühere. Eine leere Aktionsliste oder ein einzelnes `None` entfernt die Bindung.

| Option | Vorgabe | Wirkung |
| --- | --- | --- |
| `repeatRate` | `25` | Tastenwiederholung, Wiederholungen pro Sekunde. |
| `repeatDelay` | `600` | Verzögerung vor der ersten Wiederholung in Millisekunden. |
| `layouts` | `us`, dann `ru` | `<layout code="us" short="US" name="English (US)" />` oder ein kommagetrennter Text wie `us,ru`. `name` ohne `code` ist der Layout-Code. |
| `layoutSocket` | `$XDG_RUNTIME_DIR/gefach-layout.sock` | Pfad des Layout-IPC-Sockets. |
| `numlock` | nicht gesetzt | **Nicht angewendet.** |
| `keybind` | die Tabelle unten | `key` ist `W-Return` oder ein Modifikator-Akkord wie `A-Shift`. Modifikatoren: `W` Super, `A` Alt, `S` Shift, `C` Ctrl, `M` Meta, `H` Hyper. `onRelease="yes"` führt die Aktion beim Loslassen aus. Ein Modifikator-Akkord läuft bereits beim Loslassen. `allowWhenLocked="yes"` läuft bei gesperrter Sitzung. |

Eingebaute Bindungen: `A-Shift` nächstes Layout, `A-Tab` / `A-S-Tab` Fensterwechsler, `W-Return` Terminal, `A-F4` schließen, `W-a` Maximieren umschalten, `W-d` Desktop zeigen, `W-Left` / `W-Right` / `W-Up` / `W-Down` an diese Kante einrasten, `A-Space` Client-Menü, sowie Lautstärke- und Helligkeitstasten über `pactl` und `brightnessctl`.

### mouse

`<default/>` stellt die eingebauten Mausbindungen wieder her. Ohne das löscht das erste `<context>` sie. Ein `<mousebind>` mit demselben Kontext, denselben Modifikatoren, derselben Taste und demselben Ereignis ersetzt das frühere. Eine leere Aktionsliste oder ein einzelnes `None` entfernt die Bindung.

| Option | Vorgabe | Wirkung |
| --- | --- | --- |
| `doubleClickTime` | `500` | Millisekunden zwischen zwei Klicks, die als Doppelklick zählen. |
| `hideCursor` | `no` | `yes` blendet den Zeiger nach `hideCursorDelay` ohne Bewegung aus. |
| `hideCursorDelay` | `5000` | Millisekunden, bis der Zeiger verschwindet. |
| `context` | die Liste unten | `name` ist `Frame`, `Titlebar`, `Title`, `Border`, `Top`, `Bottom`, `Left`, `Right`, `TLCorner`, `TRCorner`, `BLCorner`, `BRCorner`, `Close`, `Maximize`, `Iconify`, `WindowMenu`, `Shade`, `AllDesktops`, `Client`, `Desktop`, `Root` oder `All`. |
| `mousebind` | | `button` ist `Left`, `Middle`, `Right`, `Side`, `Extra`, mit denselben Modifikator-Präfixen wie bei Tasten. `action` ist `Press`, `Release`, `Click`, `DoubleClick`, `Drag` oder `Scroll`. Scroll nutzt `direction` `Up`, `Down`, `Left` oder `Right`. |

Eingebaute Mausbindungen: Ziehen an einem Rahmen mit der linken Taste ändert die Größe. Super oder Alt mit der linken Taste verschiebt, mit der rechten ändert die Größe. Die Titelleiste fokussiert und hebt beim Drücken, öffnet das Client-Menü beim Rechtsklick, verschiebt beim Ziehen und maximiert beim Doppelklick. Scroll nach oben auf der Titelleiste rollt das Fenster ein, nach unten wieder aus. Die Schaltflächen für Minimieren, Maximieren, Schließen, Fenstermenü, Shade und alle Arbeitsbereiche führen diese Aktionen aus. Ein Druck auf den Client fokussiert und hebt an. Ein Rechtsklick auf die Arbeitsfläche öffnet das Wurzelmenü. Scroll auf der Arbeitsfläche wechselt den Arbeitsbereich.

### libinput

Jedes `<device category="default">` trifft diesen Gerätenamen, und die Kategorie `default` trifft jedes Gerät ohne eigenen Namen. Ein weggelassenes Feld bleibt beim Geräte-Standard.

| Feld | Wirkung |
| --- | --- |
| `naturalScroll` | `yes` oder `no`. |
| `tap` | Tippen als Klick. |
| `leftHanded` | Tauscht die primäre Taste. |
| `middleEmulation` | Emuliert die mittlere Taste. |
| `accelSpeed` | Von `-1` bis `1`. |
| `scrollMethod` | `none`, `twofinger`, `edge` oder `onbutton`. |
| `accelProfile` | `flat` oder `adaptive`. |

### windowRules

Eine `<windowRule>` braucht `identifier` oder `title` (Globs) und mindestens eine Wirkung. `matchOnce="yes"` trifft ein einzelnes neues Fenster.

| Attribut | Wirkung |
| --- | --- |
| `serverDecoration` | `yes` oder `no` erzwingt serverseitige Dekoration für dieses Fenster. |
| `skipTaskbar` | `yes` lässt das Fenster aus dem Fensterwechsler. |
| `fixedPosition` | `yes` hindert `place_window` daran, es zu verschieben. |
| `ignoreConfigureRequest` | **Nicht angewendet.** |
| Kind-`<action>` | Läuft, wenn das Fenster erscheint. Die Aktionen sind dieselben wie unter [Actions](#actions). |

### outputs

Ein `<output>` je Monitor. Ein späterer Eintrag mit demselben `name` ersetzt den früheren. Der Namensvergleich ignoriert die Großschreibung.

| Attribut | Vorgabe | Wirkung |
| --- | --- | --- |
| `name` | erforderlich | Anschlussname, zum Beispiel `HDMI-A-1`. |
| `mode` | der bevorzugte Modus | `1920x1080`, `1920x1080@144` oder `1920x1080@59.94`. Die Bildwiederholung ist in Hertz. |
| `pos` | automatisch | `x,y` in globalen logischen Pixeln, zum Beispiel `1920,0`. |
| `transform` | `normal` | `normal`, `90`, `180`, `270`, `flipped`, `flipped-90`, `flipped-180`, `flipped-270`. |
| `scale` | `1` | Bruchskalierung. Ein Wert von `0.1` oder darunter wird ignoriert. |
| `primary` | `no` | `yes` macht diesen Ausgang zum primären. |
| `enable` | `yes` | `no` schaltet diesen Ausgang aus. |

### environment

`<var>`, `<env>` und `<set>` setzen eine Variable. `name` ist erforderlich. `value` ist ein Attribut oder der Elementtext. `append="yes"` hängt an den bestehenden Wert an. Die Variablen gehen an den Kompositor und bei `Reconfigure` an den Sitzungsbus.

### autostart

`<exec>`, `<command>`, `<run>` und `<item>` starten ein Programm. Der Befehl ist das Attribut `command` oder der Elementtext. `delay` sind Millisekunden vor dem Start. Die Vorgabe ist `0`.

### burnMyWindow

Top-Level-Block für Burn-my-window-Öffnungs- und Schließanimationen. Akzeptiert außerdem `<burn-my-window>`, `<burnMyWindows>` und `<burn-my-windows>`. Optionen können als Attribute oder Kindelemente angegeben werden (Kindelemente haben Vorrang).

| Option | Standard | Wirkung |
| --- | --- | --- |
| `enable-on-open` | `no` | `yes`/`no`-Schalter für Öffnungsanimationen (Aliase `enableOnOpen`, `enable_on_open`). |
| `enable-on-close` | `no` | `yes`/`no`-Schalter für Schließanimationen (Aliase `enableOnClose`, `enable_on_close`). |
| `theme` | `fire` | Name der Animation. Unterstützt: `fire` (glattes Feuer), `doom-fire` (pixeliges `fire`; Aliase `doom_fire`, `doomfire`), `rgbwarp` (Aliase `rgb-warp`, `rgb_warp`), `incinerate`, `matrix`, `glide`, `broken-glass` (Aliase `broken_glass`, `brokenglass`), `apparition` und `aperture-panels` (Aliase `aperture_panels`, `aperturepanels`). Unbekannte Werte behalten das aktuelle Thema und protokollieren eine Warnung. |
| `duration` | `600` | Animationsdauer in Millisekunden (optionales Suffix `ms`, auf `10000` begrenzt). `0` spielt keine Animation ab. |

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

Optionaler Top-Level-Block `<dockapps>` (auch `<dockApps>` und `<dock-apps>`), der quadratische Window-Maker-Module (`gefach-dockapp-<name>.so`) in Gefach über einen gemeinsamen `mpsc`-Worker-Pool lädt. Jedes Modul muss exakt zur Gefach-Version passen und wird zusätzlich als eigenes AUR-Paket (`gefach-dockapp-<name>`) bereitgestellt.

| Option | Standard | Beschreibung |
| --- | --- | --- |
| `enabled` | `no` | Aktiviert Dockapps (automatisch `yes`, wenn `<dockapp>`-Einträge ohne explizites `enabled` angegeben sind). |
| `size` | `64` | Seitenlänge der quadratischen Dockapp-Kachel in Pixeln (`24..=256`). |
| `position` | `right-center` | Startposition (eine von 20: 4 Mitten `top-center`, `bottom-center`, `left-center`, `right-center`; 8 Viertel-/Dreiviertel-Punkte `{top,bottom,left,right}-{quarter,three-quarters}`; 8 Ecken `{top,bottom,left,right}-{start,end}`). |
| `output` | primär | Name des Zielmonitors. |
| `resistance` | `0` | Zusätzlicher Abstand hinter dem Dock. Bei reservierenden Modi (`reserve`, `reserve-below-fullscreen`, `reserve-below-focused-fullscreen`) reserviert das `size + resistance` und addiert `resistance` auf `screenEdgeStrength` dieser Kante. |
| `gap` | `0` | Abstand zwischen den Kacheln in Pixeln. |
| `behavior` | `reserve` | `reserve` hält die Kante frei und verschiebt Fenster. `reserve-below-fullscreen` reserviert weiter Platz, zeichnet das Dock aber unter Fenstern, solange ein Vollbildfenster auf diesem Monitor offen ist. `reserve-below-focused-fullscreen` reserviert weiter Platz und zeichnet es nur unter dem Vollbildfenster, solange es fokussiert ist. `below` zeichnet das Dock unter Fenstern, ohne Platz zu reservieren. `above` zeichnet das Dock über Fenstern, ohne Platz zu reservieren. Ebenfalls gültig: `resist`, `resize`, `windows`, `default`; `below-fullscreen`, `under-fullscreen`, `fullscreen-below`, `reserve-under-fullscreen`; `below-focused-fullscreen`, `under-focused-fullscreen`, `focused-fullscreen-below`, `reserve-under-focused-fullscreen`, `reserve-below-active-fullscreen`, `below-active-fullscreen`; `under`, `bottom`; `over`, `top`. |

Mit `<dock>`-Untertags innerhalb von `<dockapps>` lassen sich mehrere Dock-Panels anlegen; jedes `<dock>` erbt äußere Attribute (`size`, `position`, `output`, `resistance`, `gap`, `behavior`) und kann sie überschreiben. Zwei Docks dürfen nicht dieselbe Position auf demselben Monitor belegen: Das zweite wird ausgeblendet und mit einer Warnung protokolliert.

Das Dock lässt sich mit der linken Maustaste (ab der Ziehschwelle), der mittleren Maustaste oder `Alt`/`Super` + links auf jede Seite und jeden Monitor ziehen und nutzt dieselbe `snap_overlay`-Vorschau wie Fenster. Ist der Zielplatz bereits belegt, rastet das Overlay auf dem nächstgelegenen freien Platz ein. Bei reservierenden Modi (`reserve`, `reserve-below-fullscreen`, `reserve-below-focused-fullscreen`) rücken schwebende, gekachelte und maximierte Fenster in den freien Bereich, auch ein Fenster, das auf einem bereits verschobenen liegt. `behavior="below"` und `behavior="above"` lassen die Fenstergeometrie unverändert. Die neue Position wird nicht über Sitzungen hinweg gespeichert.

Der Text der Dockapps folgt `<core><language>`, oder `LANG`, wenn das leer ist.

Verfügbare Module:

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
    <td align="center" width="25%"><img src="docs/dockapps/gfeyes-furry-girl.gif" alt="gfeyes-furry-girl" width="128" /><br /><code>gfeyes theme="furry-girl"</code><br /><a href="https://github.com/BlucherSKK/Gefach/tree/main/data/eyes/furry-girl">von GitHub herunterladen</a></td>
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

- `gfclock` — `wmclock`-artiges 7-Segment-LCD mit Kalenderkarte (`format="24h|12h"`, Klick schaltet um). Die Tageszahl sitzt links vertikal zentriert. Der Monat steht über dem Wochentag.
- `gfsystemtray` — `wmsystemtray`-artiger SNI-Systemtray auf demselben flachen Hintergrund und derselben eingelassenen Fase wie die anderen Dockapps. Höchstens vier Icons im 2×2-Raster, der Rest wird abgeschnitten. Icons wie in Waybars Tray: `IconName` (Datei, dann `IconThemePath`, dann das Thema), sonst die größte `IconPixmap`, plus Overlay in der Ecke. `Status=Passive` bleibt verborgen. Schlägt das Lesen der Eigenschaften fehl, bleibt das letzte Icon, solange der Dienst seinen Bus-Namen besitzt. Ein Name, der nur kurz aus dem Watcher fällt, bleibt ein paar Abfragen lang. Ein Klick aktiviert das Icon unter dem Zeiger.
- `gfinfo` — eine Kurve im `wmifinfo`-Feld. `metric` (oder derselbe Name in `interface`) ist `net-load` (Vorgabe: Empfang steigt von der Mitte, Versand fällt von ihr; ein NIC-Name in `interface` und ein Klick wechseln das Interface), `cpu-temp`, `gpu-temp`, `cpu-load`, `gpu-load`, `ram-load` oder `vram-load`. Die Überschrift ist dieser Name. Die übrigen Metriken steigen vom unteren Rand. Last nutzt 0–100. Temperatur ist standardmäßig Celsius (`unit="c"`); `unit="f"` zeigt Fahrenheit. Der Sandwich-Modus (`mode="sandwich"`, `sandwich="yes"`, `metric="all"` oder eine Kommaliste wie `metric="cpu-load,ram-load,gpu-temp"`) aktualisiert alle gewählten Metriken weiter, zeigt aber nur eine an: Rechtsklick wechselt zur nächsten, Linksklick zur vorherigen Metrik, Scrollen wechselt das Netzwerkinterface bei `net-load`.
- `gfeyes` — `wmeyes`-artige Augen, die dem Cursor folgen und gelegentlich blinzeln. `theme="name"` lädt ein Verzeichnis wie ein Cursor-Thema: `~/.local/share/gefach/eyes/<name>/`, `~/.config/gefach/eyes/<name>/`, dann `gefach/eyes/<name>/` unter `XDG_DATA_DIRS`. Darin liegt `theme.xml`. `<background color>` ist die flache Farbe unter den Pupillen. Jedes `<eye pupil size>` nennt die Pupillen-PNG und eine `<curve rest>` aus `<point x y>`. Die Pupille ruht bei `rest` (0..1 entlang des Pfads) und gleitet zu dem Ende, in dessen Richtung der Zeiger schaut. `<top file>` ist die Schicht über den Pupillen und in den Augenhöhlen durchsichtig. `<frames>` listet die Animation. Jedes `<frame file delay>` ersetzt diese oberste Schicht für `delay` Millisekunden; ohne `delay` sind es 80. Die Liste kann länger als drei Frames sein. Bis die Animation startet, zeigt die Kachel die Farbe, die Pupillen und die obere Schicht. `every` (auch `interval` und `frequency`) ist, wie viele Sekunden das dauert, bevor die Frames einmal laufen. Vorgabe ist 15. `0` oder `off` wartet auf einen Klick. Ein Klick startet denselben Durchlauf. `default` behält die eingebauten Augen, die `every` ignorieren. Ein Verzeichnis mit `animation.gif`, einem `<arc>` pro Auge und `mask.svg` spielt weiter auf die alte Art: das GIF liegt unter den Pupillen, die Maske deckt sie. Im Repository liegt nur noch `data/eyes/furry-girl/` — [von GitHub herunterladen](https://github.com/BlucherSKK/Gefach/tree/main/data/eyes/furry-girl). Wie Farbstile und Bildthemes erstellt werden, steht unter [Eigene gfeyes-Stile](docs/gfeyes-styles.de.md).
- `gfscreensaver` (Alias `gfsreensaver`) — live gerenderter Mini-Bildschirmschoner (`style="gears|donut|snow"`, Linksklick wechselt Stil, Rechtsklick pausiert). `gears` zeichnet drei Zahnräder mit Dicke und Licht.
- `gfmix` — `wmix`-artiger Drehregler mit LED-Pegelanzeige über `wpctl`/`pactl`/`amixer`. `type="volume"` (Vorgabe) regelt die Standard-Ausgabe, `type="microphone"` die Standard-Eingabe und zeigt `MIC` über dem Regler statt `VOL`. `step="5"`, Scrollen regelt den Pegel, Rechtsklick oder Kopfzeile schaltet stumm.
- `gflayout` — Tastaturlayout-Anzeige, die dem Layout-IPC-Socket folgt (`socket="..."`, sonst `GEFACH_LAYOUT_SOCKET`, `XDG_RUNTIME_DIR/gefach-layout.sock` oder `/tmp/gefach-layout-<uid>.sock`). Zeigt den kurzen Code des aktiven Layouts (bis vier Zeichen) in einem dunklen Feld sowie `CAPS`-/`NUM`-Zeilen unten, die bei aktivem Caps Lock / Num Lock bernsteinfarben leuchten (sonst gedimmt). Linksklick verlangt das nächste Layout, Rechtsklick das vorherige, Scrollen wechselt ebenfalls. Die JSON-Zeile des Layout-IPC-Sockets enthält `"capslock": true|false` und `"numlock": true|false`; Änderungen an beiden Locks werden sofort gesendet.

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

## Thema

Gefach liest `openbox-3/themerc` (oder `gefach/themerc`) für `<theme><name>`. Der Name `default` lädt keine Theme-Datei und kein `themerc-override`. Alle Werte bleiben die eingebauten, und nur `<overwrite>` ändert sie. Eine Zeile hat die Form `Name: Wert`. Ein Gefach-Name setzt dieses Objekt direkt. Ein Name, den es nur in Openbox gibt, füllt die Gefach-Objekte aus der Tabelle, und nur wenn dieser Gefach-Name noch nicht gesetzt ist. Der erste Openbox-Schlüssel, der einen Namen füllt, gewinnt. Eine spätere Zeile mit dem Gefach-Namen ersetzt den Wert.

`<theme><overwrite>` gilt nach der Theme-Datei und nach `themerc-override`. Jedes `<item>` setzt einen Gefach-Namen und folgt den Openbox-Aliasen nicht. `name` ist das Gefach-Objekt. Der Wert ist der Elementtext oder das Attribut `value`. Ein unbekannter Name wird übergangen.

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

Für `window.active.border`, `window.inactive.border` und `dockapp.border` akzeptiert `<item>` die Attribute `type="color|texture|sidecolor"`, `color="hex|css-name"` (bei `type="texture"` ignoriert), `texture="unixpath|base64(png)"` sowie `color-up`/`color-down`/`color-left`/`color-right`. Bei Texturen: größer als `3 * border_width` in beiden Achsen nutzt die 4 Ecken und schneidet Kantenstreifen (mit Wiederholung); zwischen `border_width` und `3 * border_width` kachelt ein zentriertes `border_width × border_width`-Quadrat; kleiner als `border_width` beschneidet auf ein zentriertes Quadrat und kachelt deterministisch gemischt.

Farbe: `#rgb`, `#rrggbb`, `#rrggbbaa`, `transparent` oder ein CSS-Farbname wie `red`, `blue`, `cyan`, `magenta`, `orange`, `purple`, `navy`, `teal`, `lime`, `gray`/`grey`. Großschreibung ist egal, Leerzeichen, Bindestriche und Unterstriche fallen weg (`dark cyan` und `dark-cyan` sind `darkcyan`). `green` ist `#008000` und `lime` ist `#00ff00`, wie in CSS. Eine Ganzzahl unter dem Minimum der Tabelle wird auf das Minimum angehoben. Textausrichtung: `left`, `center`, `right`. Ein Hintergrund mit `splitvertical` ist ein geteilter Verlauf, einer mit `vertical` ein senkrechter Verlauf, jeder andere Text eine feste Farbe.

| Gefach-Name | Wert | Openbox-3-Quelle, wenn der Gefach-Name fehlt |
| --- | --- | --- |
| `border.width` | Ganzzahl ≥ 0 | `borderWidth` |
| `window.active.border` | Farbe / Textur / sidecolor | `window.active.border.color`, danach `border.color` |
| `window.inactive.border` | Farbe / Textur / sidecolor | `window.inactive.border.color`, danach `border.color` |
| `window.active.title.bg.color` | Farbe | |
| `window.inactive.title.bg.color` | Farbe | |
| `window.active.title.bg` | Verlauf | |
| `window.inactive.title.bg` | Verlauf | |
| `window.*.title.bg` | Verlauf beider Fenster | |
| `window.active.title.bg.colorTo` | Farbe | |
| `window.inactive.title.bg.colorTo` | Farbe | |
| `window.active.title.bg.color.splitTo` | Farbe | |
| `window.inactive.title.bg.color.splitTo` | Farbe | |
| `window.active.title.bg.colorTo.splitTo` | Farbe | |
| `window.inactive.title.bg.colorTo.splitTo` | Farbe | |
| `window.active.label.text.color` | Farbe | |
| `window.inactive.label.text.color` | Farbe | |
| `window.label.text.justify` | `left`, `center`, `right` | |
| `window.titlebar.padding.width` | Ganzzahl ≥ 0 | `padding.width` |
| `window.titlebar.padding.height` | Ganzzahl ≥ 0 | |
| `window.button.width` | Ganzzahl ≥ 12 | |
| `window.button.height` | Ganzzahl ≥ 12 | |
| `window.button.spacing` | Ganzzahl ≥ 0 | |
| `window.button.hover.bg.color` | Farbe | |
| `window.button.hover.bg.corner-radius` | Ganzzahl ≥ 0 | |
| `window.active.button.unpressed.image.color` | Farbe | |
| `window.inactive.button.unpressed.image.color` | Farbe | |
| `window.active.button.NAME.unpressed.image.color` | Farbe | `NAME`: `icon`/`menu`/`windowmenu`, `iconify`/`minimize`, `max`/`maximize`, `close`, `shade`, `alldesktops`/`omnipresent` |
| `window.inactive.button.NAME.unpressed.image.color` | Farbe | dieselben `NAME` |
| `window.active.shadow.size` | Ganzzahl ≥ 0 | |
| `window.inactive.shadow.size` | Ganzzahl ≥ 0 | |
| `window.active.shadow.color` | Farbe | |
| `window.inactive.shadow.color` | Farbe | |
| `window.active.indicator.toggled-keybind.color` | Farbe | |
| `menu.overlap.x` | Ganzzahl | |
| `menu.overlap.y` | Ganzzahl | |
| `menu.width.min` | Ganzzahl ≥ 20 | |
| `menu.width.max` | Ganzzahl ≥ Mindestbreite | |
| `menu.border.width` | Ganzzahl ≥ 0 | |
| `menu.border.color` | Farbe | `menu.title.bg.border.color`, danach `border.color` |
| `menu.items.bg.color` | Farbe | |
| `menu.items.text.color` | Farbe | |
| `menu.items.active.bg.color` | Farbe | |
| `menu.items.active.text.color` | Farbe | |
| `menu.items.padding.x` | Ganzzahl ≥ 0 | |
| `menu.items.padding.y` | Ganzzahl ≥ 0 | |
| `menu.separator.width` | Ganzzahl ≥ 1 | |
| `menu.separator.padding.width` | Ganzzahl ≥ 0 | |
| `menu.separator.padding.height` | Ganzzahl ≥ 0 | |
| `menu.separator.color` | Farbe | |
| `menu.title.bg.color` | Farbe | |
| `menu.title.text.color` | Farbe | |
| `menu.title.text.justify` | `left`, `center`, `right` | |
| `osd.bg.color` | Farbe | `window.active.title.bg.color` |
| `osd.border.color` | Farbe | `window.active.border.color`, danach `border.color` |
| `osd.border.width` | Ganzzahl ≥ 0 | `border.width`, `borderWidth` |
| `osd.label.text.color` | Farbe | `window.active.label.text.color` |
| `osd.hilight.bg.color` | Farbe | `menu.items.active.bg.color` |
| `osd.unhilight.bg.color` | Farbe | `menu.items.bg.color` |
| `osd.window-switcher.style-classic.width` | Ganzzahl ≥ 200 | |
| `osd.window-switcher.style-classic.padding` | Ganzzahl ≥ 0 | |
| `osd.window-switcher.style-classic.item.active.bg.color` | Farbe | dasselbe Feld wie `osd.hilight.bg.color` |
| `osd.window-switcher.style-classic.item.active.border.color` | Farbe | `menu.items.active.bg.border.color` |
| `osd.window-switcher.style-classic.item.active.border.width` | Ganzzahl ≥ 0 | |
| `osd.workspace-switcher.boxes.width` | Ganzzahl ≥ 8 | |
| `osd.workspace-switcher.boxes.height` | Ganzzahl ≥ 8 | |
| `osd.workspace-switcher.boxes.border.width` | Ganzzahl ≥ 0 | |
| `snapping.overlay.region.bg.color` | Farbe | |
| `snapping.overlay.edge.bg.color` | Farbe | |
| `snapping.overlay.region.border.width` | Ganzzahl ≥ 0 | |
| `snapping.overlay.edge.border.width` | Ganzzahl ≥ 0 | |
| `snapping.overlay.region.border.color` | Farbe | |
| `snapping.overlay.edge.border.color` | Farbe | |
| `dockapp.border` | Farbe / Textur / sidecolor | `window.active.border`, `window.active.border.color`, `border.color` |
| `dockapp.border.width` | Ganzzahl ≥ 0 | `border.width`, `borderWidth` |
| `dockapp.bg.color` | Farbe | `window.active.title.bg.color` |
| `dockapp.font.color` | Farbe | `window.active.label.text.color` |
| `dockapp.font.name` | Schriftname | `<font place="DockApp">` / aktive Fensterschrift |
| `dockapp.font.size` | Zahl `6..=128` | `<font place="DockApp">` / aktive Fensterschriftgröße |

`osd.hilight.bg.color` und `osd.window-switcher.style-classic.item.active.bg.color` sind eine Farbe. In Breeze-Dark kommt der Rahmen des Wechslers aus `border.color` (`#000000`), der Rahmen der gewählten Zeile aus `menu.items.active.bg.border.color` (`#4b4c65`). Hat ein Thema weder eine OSD-Farbe noch eine dieser Quellen, fällt der OSD-Rahmen weiter auf die Textfarbe des aktiven Titels zurück.

## Fensterwechsler

`<windowSwitcher>` in `rc.xml` steuert `NextWindow` und `PreviousWindow`. Ein Feld ist ein Attribut von `<windowSwitcher>` oder ein Kindelement mit demselben Namen. Boolesche Werte sind `yes`/`true`/`on`/`1` und `no`/`false`/`off`/`0`.

```xml
<windowSwitcher preview="yes" outlines="yes" unshade="yes" order="focus">
  <osd show="yes" style="classic" output="all" fontSize="18" />
</windowSwitcher>
```

| Feld | Vorgabe | Werte |
| --- | --- | --- |
| `preview` | `yes` | `yes`, `no` |
| `outlines` | `yes` | `yes`, `no` |
| `unshade` | `yes` | `yes`, `no` |
| `order` | `focus` | `focus`, `age` |
| `show` | `yes` | `yes`, `no` |
| `osd style` | `classic` | `classic`, `thumbnail` |
| `osd output` | `all` | `all`, `cursor`, `focused`, `primary` oder ein Output-Name |
| `osd fontSize` | OSD-Schrift | Zahl ≥ 6, Größe in Pixeln |

`preview="yes"` hebt das markierte Fenster an, holt es aus dem minimierten Zustand und gibt ihm den Tastaturfokus, solange der Zyklus offen ist. Abbrechen stellt Fokus, Stapelreihenfolge, Shade und Minimize wieder her. `preview="no"` bewegt nur die Markierung im OSD.

`outlines="yes"` zeichnet einen Rahmen um das markierte Fenster auf jedem Monitor, den das Fenster schneidet. Der Rahmen hängt nicht an `show` und `output`. `outlines="no"` zeichnet keinen Rahmen.

`unshade="yes"` rollt ein beschattetes Fenster auf, solange es markiert ist. Die Auswahl lässt Shade aus. Abbrechen stellt Shade wieder her. `NextWindowImmediate` und `PreviousWindowImmediate` lassen das gewählte Fenster bei `yes` ebenfalls unbeschattet. Sie öffnen kein OSD und nutzen `preview` nicht.

`order="focus"` folgt der Fokus-Geschichte. Fenster ohne Eintrag folgen danach, die obersten im Stapel zuerst. Der erste Schritt trifft das zuvor fokussierte Fenster. `order="age"` folgt der Erzeugungsreihenfolge, der erste Schritt nimmt das Fenster nach dem fokussierten. Beide Listen sind der aktuelle Arbeitsbereich ohne Fenster mit `skipTaskbar`. Minimierte Fenster bleiben in der Liste.

`show="no"` auf `<windowSwitcher>` oder auf `<osd>` blendet das OSD aus. Der Zyklus läuft weiter.

`style="classic"` ist eine senkrechte Liste der Titel. Links in der Zeile steht das Anwendungssymbol. Der Name kommt vom Fenstersymbol, von der App-Id und vom Feld `Icon=` der `.desktop`-Datei. Gesucht wird in `<theme><icon>`. Ohne Thema gilt das GTK-Symbolthema, danach hicolor. `org.mozilla.firefox` sucht auch `firefox`. Ein leeres Client-Bild belegt den Symbolplatz nicht. Fehlt das Symbol, gilt `<fallbackAppIcon>` (Vorgabe `gefach`). Fehlt auch das, bleibt die Zeile ohne Symbol. Der Abstand zwischen Symbol und Titel ist die halbe Symbolgröße. Die Symbolgröße ist die Zeilenhöhe der OSD-Schrift.

`fontSize` auf `<osd>` oder auf `<windowSwitcher>` setzt diese Schrift in Pixeln und gilt vor einem allgemeinen `<font>` und vor `<font place="osd">`. Ein Kind `<fontSize>` gilt ebenfalls. Ohne `fontSize` bleibt die OSD-Schriftgröße plus 2.

`style="thumbnail"` ist ein Gitter mit höchstens vier Spalten. Jede Zelle zeigt die Fensterfläche, eingepasst in ein Feld von 160×96, und darunter den Titel. `style` wird nur aus `<osd>` gelesen. Jeder Wert außer `thumbnail` ist `classic`. Jeder `order` außer `age` ist `focus`.

`output` wählt die Monitore, auf denen das OSD erscheint:

- `all` zeichnet es auf jedem Monitor.
- `cursor`, `pointer` und `mouse` zeichnen es auf dem Monitor unter dem Zeiger. Liegt der Zeiger auf keinem Monitor, gilt der primäre.
- `focused` und `active` zeichnen es auf dem Monitor des fokussierten Fensters.
- `primary` zeichnet es auf dem primären Monitor.
- Jeder andere Text ist ein Output-Name ohne Berücksichtigung der Großschreibung. Ein unbekannter Name fällt auf den primären Monitor zurück.

`output` darf auf `<windowSwitcher>` oder auf `<osd>` stehen. Der Zyklus bleibt offen, solange Alt oder Super gehalten wird, je nachdem womit er geöffnet wurde.

## Actions

Actions sind die Befehle in `<keybind>`, `<mousebind>` und Menüeinträgen. Eine Fenster-Action nimmt das Fenster unter dem Zeiger oder aus dem Menüeintrag. Fehlt das, gilt das fokussierte Fenster. Ein Parameter ist ein Attribut oder ein Kindelement mit demselben Namen.

### MoveToCenter

`MoveToCenter` setzt das Fenster in die Mitte eines Monitors. Ein maximiertes, eingerastetes oder Vollbildfenster kehrt zuerst zur schwebenden Größe vor diesem Zustand zurück.

`outputs` ist eine Liste, getrennt durch Leerzeichen oder Kommas:

- Ein Output-Name, zum Beispiel `HDMI-A-1`, wählt diesen Monitor. Ein Name ohne passenden eingeschalteten Output wird übergangen.
- `cursor` setzt den Zeiger in die Fenstermitte. Ohne Output-Namen wählt es außerdem den Monitor unter dem Zeiger.
- `nocursor` lässt den Zeiger liegen und wählt seinen Monitor nicht.
- `focus` gibt dem Fenster den Tastaturfokus. Ohne Output-Namen, und wenn `cursor` keinen Monitor wählt, gilt der Monitor des fokussierten Fensters.
- `nofocus` ändert den Fokus nicht und wählt den Monitor des fokussierten Fensters nicht.

Das letzte Vorkommen eines Schlüsselworts gewinnt. Diese vier Wörter sind reserviert, ein Output mit einem solchen Namen lässt sich darüber nicht wählen. Ein Monitorname schlägt `cursor` und `focus`. Wenn beide einen Monitor wählen würden, gewinnt `cursor`. Ohne `outputs` bleibt das Fenster auf dem Monitor, der es schon enthält, der Zeiger bleibt liegen, und das Fenster erhält den Fokus. Lässt sich der Monitor nicht bestimmen, nimmt Gefach den Monitor unter dem Zeiger und danach den primären.

```xml
<keybind key="W-c">
  <action name="MoveToCenter" outputs="HDMI-A-1 cursor nofocus" />
</keybind>
```

### Fenster

- `Close` bittet den Client zu schließen. `Kill` sendet dasselbe `send_close` und beendet den Client nicht.
- `Focus` fokussiert das Fenster und wechselt bei Bedarf auf seinen Arbeitsbereich. `Unfocus` nimmt den Fokus weg. `Raise` und `Lower` ändern die Stapelreihenfolge.
- `Iconify` minimiert das Fenster und fokussiert das nächste sichtbare Fenster des aktuellen Bereichs.
- `Move` startet ein interaktives Verschieben. `Resize` startet eine Größenänderung an der Rahmenkante unter dem Zeiger oder an der nächstliegenden Ecke.
- `MoveTo` setzt den Ursprung der Clientfläche auf `x` und `y`. `MoveRelative` addiert `x` und `y`.
- `ResizeTo` setzt die Clientgröße auf `width` und `height`. Eine fehlende Seite behält ihre aktuelle Größe. `ResizeRelative` verschiebt die Kanten um `left`, `right`, `top` und `bottom`. Der Client bleibt mindestens 100 auf 60.
- `MoveToEdge` schiebt das Fenster an eine Seite der nutzbaren Fläche unter dem Zeiger. `direction` ist `left`, `right`, `up`/`top` oder `down`/`bottom`.
- `MoveToCursor` legt die Fenstermitte auf den Zeiger.
- `MoveToOutput` schiebt das Fenster in die Mitte eines anderen Monitors, ohne die Größe zu ändern. `output` ist ein Monitorname. Ohne Namen bedeutet `direction` `left`/`prev`/`previous` den vorherigen Output in der Liste, jeder andere Wert den nächsten. `wrap="yes"` wickelt an den Enden um.
- `FitToOutput` verkleinert das Fenster, bis es in die nutzbare Fläche unter dem Zeiger passt, und hält es darin.
- `AutoPlace` platziert das Fenster neu. `policy` ist `cascade`, `center`, `automatic` oder `cursor`. Danach gilt wieder die Policy aus der Konfiguration.
- `Maximize`, `UnMaximize` und `ToggleMaximize` nehmen `direction`: `both` (Vorgabe), `horizontal` oder `vertical`.
- `ToggleFullscreen`, `SetFullscreen` und `UnsetFullscreen` füllen den ganzen Output. Im Vollbild sind die serverseitigen Dekorationen aus.
- `Shade`, `Unshade` und `ToggleShade` rollen das Fenster auf die Titelleiste und wieder auf.
- `ToggleDecorations` schaltet serverseitige Dekorationen um. `SetDecorations` schaltet sie bei `decorations="none"` aus und bei jedem anderen Wert an.
- `ToggleAlwaysOnTop`, `ToggleAlwaysOnBottom` und `ToggleOmnipresent` schalten die obere Ebene, die untere Ebene und die Sichtbarkeit auf jedem Arbeitsbereich um.
- `SnapToEdge` und `ToggleSnapToEdge` rasten an `direction` ein: `left`, `right`, `up`/`top`, `down`/`bottom` oder eine Ecke wie `top-left`. `combine="yes"` verbindet die neue Kante mit dem aktuellen Snap. Keine der beiden Actions löst den Snap. `UnSnap` hebt Maximize und Snap auf und stellt die gespeicherte Geometrie wieder her.
- `SnapToRegion` und `ToggleSnapToRegion` setzen das Fenster auf eine `<region name="...">` aus `rc.xml`. Der Name steht in `region`. Keine der beiden Actions löst den Snap.
- `SendToDesktop` verschiebt das Fenster auf einen anderen Bereich. `to` ist `left`/`prev`/`previous`, `right`/`next`, `current`, `last`, eine Nummer ab 1 oder ein Bereichsname. `follow` wechselt mit (Vorgabe ja). `wrap` wickelt an den Enden um (Vorgabe ja).
- `NextWindow` und `PreviousWindow` öffnen den Fensterwechsler und gehen die Fenster des aktuellen Bereichs durch, auch minimierte. Der Zyklus bleibt offen, solange Alt oder Super gehalten wird, je nachdem womit er geöffnet wurde. `NextWindowImmediate` und `PreviousWindowImmediate` aktivieren das nächste oder vorherige Fenster ohne Wechsler.

`GrowToEdge` und `ShrinkToEdge` werden in der Konfiguration angenommen und tun nichts.

### Sitzung, Arbeitsbereiche und Eingabe

- `None` tut nichts. `Debug` schreibt Ausgaben, Fenster, den Arbeitsbereich und die Zeigerposition ins Log.
- `Execute` startet `command` (oder `execute`) asynchron. `Exit` beendet den Compositor. `Reconfigure` liest die Konfiguration neu, exportiert `<environment>`-Variablen in die Aktivierungsumgebung von D-Bus/`systemd --user` und sendet eine Desktop-Benachrichtigung (`org.freedesktop.Notifications`). `ShowMenu` öffnet `menu` (Vorgabe `root-menu`). `atCursor` ist standardmäßig ja.
- `GoToDesktop` wechselt den Arbeitsbereich. `to` und `wrap` gelten wie bei `SendToDesktop`.
- `ToggleShowDesktop` minimiert jedes sichtbare Fenster des aktuellen Bereichs. Der nächste Aufruf stellt diese Menge wieder her.
- `FocusOutput` setzt den Zeiger in die Mitte eines Monitors. `output`, `direction` und `wrap` gelten wie bei `MoveToOutput`. `MoveToOutput` bewegt das Fenster, nicht den Zeiger.
- `ToggleKeybinds` ignoriert Tastenbindungen, bis die Action erneut läuft. `ToggleKeybinds` selbst läuft in diesem Zustand weiter.
- `WarpCursor` setzt den Zeiger auf absolute logische `x` und `y`. Der Wert `to` wird ignoriert. `HideCursor` versteckt den Zeiger, bis er sich bewegt.
- `NextLayout`, `PreviousLayout` (dasselbe wie `PrevLayout`) und `SetLayout` wechseln das Tastaturlayout. `SetLayout` liest `layout` oder `to`.
- `If` wertet `<query>` (`<identifier>`- und `<title>`-Globs sowie boolesche Werte `<shaded>` und `<maximized>`, wobei `maximized` auch Vollbild einschließt) auf dem Zielfenster aus und führt `<then>` aus, wenn alle angegebenen Bedingungen zutreffen (oder `<query>` leer ist), sonst `<else>`. `ForEach` führt die verschachtelten Actions oder die Actions in `<then>` einmal für jedes Fenster aus.

`VirtualOutputAdd` und `VirtualOutputRemove` werden in der Konfiguration angenommen und tun nichts.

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
