<p align="center">
  <img src="data/gefach-logo.png" alt="Gefach Window Manager" width="280" />
</p>

### Weitere Sprachen

[English](README.md) · [Русский](README.ru.md)

# Gefach

Leichtgewichtiger Wayland-Stacking-Kompositor in reinem Rust auf einem **eigenen Wayland- + DRM/GBM/EGL/GLES2-Stack** (ohne `libxkbcommon` / `xkb-data`, ohne `pixman`), mit integrierten `<environment>`- und `<autostart>`-Blöcken direkt in `rc.xml`, deklarativem Tastaturlayout-Wechsel und einem Waybar-tauglichen Unix-Domain-Socket.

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
- Installiert `gefach`, `gefnag`, `gefach-sensible-terminal`, `gefach-config-wizard`, Desktop-/Portal-/systemd-Dateien und Icons.
- Installiert System-Standards nach `/etc/xdg/gefach/` und legt `rc.xml`, `menu.xml` und `themerc-override` bei der Erstinstallation in `~/.config/gefach/` an. Bei Updates (sobald bereits Benutzerkonfigurationen existieren) werden Auto-Generierung und Assistent automatisch übersprungen (mit `--force-config` erzwingbar).
- Startet bei Neuinstallation den interaktiven Assistenten `gefach-config-wizard` im `archinstall`-Stil:
  1. Ermittelt bevorzugte Monitorauflösungen über `wlr-randr` (oder DRM-Sysfs-Fallback) und fragt nach der Nummer des `primary`-Monitors.
  2. Öffnet ein Tastaturlayout-Menü (`+ Add layout`, `- Remove layout`, `Done`) für bis zu 4 Layouts (`us`, `ru`, `de`, `ua`, `fr`, `es`, `pl`, `gb`, `by`).
  3. Lässt dich eine Umschaltkombination aus bekannten Presets wählen (oder **Configure later**).
- Beim ersten Start legt `gefach` fehlende Benutzerkonfigurationen in `~/.config/gefach/` ebenfalls automatisch an.

Optionen: `--user-only`, `--force-config`, `--no-wizard`.

## Thema

Gefach liest `openbox-3/themerc` (oder `gefach/themerc`) für `<theme><name>`. Der Name `default` lädt keine Theme-Datei und kein `themerc-override`. Alle Werte bleiben die eingebauten, und nur `<overwrite>` ändert sie. Eine Zeile hat die Form `Name: Wert`. Ein Gefach-Name setzt dieses Objekt direkt. Ein Name, den es nur in Openbox gibt, füllt die Gefach-Objekte aus der Tabelle, und nur wenn dieser Gefach-Name noch nicht gesetzt ist. Der erste Openbox-Schlüssel, der einen Namen füllt, gewinnt. Eine spätere Zeile mit dem Gefach-Namen ersetzt den Wert.

`<theme><overwrite>` gilt nach der Theme-Datei und nach `themerc-override`. Jedes `<item>` setzt einen Gefach-Namen und folgt den Openbox-Aliasen nicht. `name` ist das Gefach-Objekt. Der Wert ist der Elementtext oder das Attribut `value`. Ein unbekannter Name wird übergangen.

```xml
<theme>
  <name>default</name>
  <overwrite>
    <item name="osd.border.color">#4b4c65</item>
    <item name="osd.border.width" value="1" />
  </overwrite>
</theme>
```

Farbe: `#rgb`, `#rrggbb`, `#rrggbbaa`, `transparent` oder ein CSS-Farbname wie `red`, `blue`, `cyan`, `magenta`, `orange`, `purple`, `navy`, `teal`, `lime`, `gray`/`grey`. Großschreibung ist egal, Leerzeichen, Bindestriche und Unterstriche fallen weg (`dark cyan` und `dark-cyan` sind `darkcyan`). `green` ist `#008000` und `lime` ist `#00ff00`, wie in CSS. Eine Ganzzahl unter dem Minimum der Tabelle wird auf das Minimum angehoben. Textausrichtung: `left`, `center`, `right`. Ein Hintergrund mit `splitvertical` ist ein geteilter Verlauf, einer mit `vertical` ein senkrechter Verlauf, jeder andere Text eine feste Farbe.

| Gefach-Name | Wert | Openbox-3-Quelle, wenn der Gefach-Name fehlt |
| --- | --- | --- |
| `border.width` | Ganzzahl ≥ 0 | `borderWidth` |
| `window.active.border.color` | Farbe | `border.color` |
| `window.inactive.border.color` | Farbe | `border.color` |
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
- `Execute` startet `command` (oder `execute`) asynchron. `Exit` beendet den Compositor. `Reconfigure` liest die Konfiguration neu. `ShowMenu` öffnet `menu` (Vorgabe `root-menu`). `atCursor` ist standardmäßig ja.
- `GoToDesktop` wechselt den Arbeitsbereich. `to` und `wrap` gelten wie bei `SendToDesktop`.
- `ToggleShowDesktop` minimiert jedes sichtbare Fenster des aktuellen Bereichs. Der nächste Aufruf stellt diese Menge wieder her.
- `FocusOutput` setzt den Zeiger in die Mitte eines Monitors. `output`, `direction` und `wrap` gelten wie bei `MoveToOutput`. `MoveToOutput` bewegt das Fenster, nicht den Zeiger.
- `ToggleKeybinds` ignoriert Tastenbindungen, bis die Action erneut läuft. `ToggleKeybinds` selbst läuft in diesem Zustand weiter.
- `WarpCursor` setzt den Zeiger auf absolute logische `x` und `y`. Der Wert `to` wird ignoriert. `HideCursor` versteckt den Zeiger, bis er sich bewegt.
- `NextLayout`, `PreviousLayout` (dasselbe wie `PrevLayout`) und `SetLayout` wechseln das Tastaturlayout. `SetLayout` liest `layout` oder `to`.
- `If` führt immer die Actions in `<then>` aus. Die Bedingung wird nicht geprüft, `<else>` entfällt. `ForEach` führt die verschachtelten Actions oder die Actions in `<then>` einmal für jedes Fenster aus.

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
