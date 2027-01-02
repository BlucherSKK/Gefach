[English](gfeyes-styles.md) | [Русский](gfeyes-styles.ru.md) | [Deutsch](gfeyes-styles.de.md)

# Eigene gfeyes-Stile

`gfeyes` ist das Dockapp mit den Augen, die dem Zeiger folgen. Ein eigener
Stil ist ein Ordner im Suchpfad für Augenthemen, ausgewählt in `rc.xml` mit
`theme="name"` (oder dem Alias `eyes="name"`):

```xml
<dockapp name="gfeyes" theme="my-eyes" every="10" />
```

`theme="default"`, `theme="builtin"`, ein leerer Wert oder ein unbekannter bzw.
unsicherer Name (mit `/`, `\` oder NUL) fällt auf die eingebauten animierten
Augen zurück.

## Wo Themes geladen werden

Für ein Theme namens `<name>` durchsucht `gfeyes` diese Wurzelverzeichnisse
in dieser Reihenfolge:

1. `$XDG_DATA_HOME/gefach/eyes/` (nur wenn `XDG_DATA_HOME` gesetzt ist)
2. `~/.local/share/gefach/eyes/`
3. `~/.config/gefach/eyes/`
4. jeden `$XDG_DATA_DIRS`-Eintrag + `/gefach/eyes/`
   (Standard für `XDG_DATA_DIRS` ist `/usr/local/share:/usr/share`)
5. `/usr/local/share/gefach/eyes/` und `/usr/share/gefach/eyes/`

Es gibt zwei Arten von Stilen:

- **Farbstil** — eine Textdatei namens `eyes` in `<root>/<name>/`
  (oder eine Datei namens `<root>/<name>`).
- **Bildtheme** — ein Ordner mit `theme.xml` und Bildern in
  `<root>/<name>/`.

Ein gültiges Bildtheme hat Vorrang vor einem Farbstil gleichen Namens. Gibt es
kein Bildtheme, wird der Farbstil verwendet; fehlt auch dieser oder ist er
ungültig, erscheinen die eingebauten Augen.

Das Beispiel-Bildtheme im Repository ist `data/eyes/furry-girl/`.

Alle in `theme.xml` genannten Dateien müssen einfache Dateinamen im selben
Ordner wie `theme.xml` sein (kein `/`, `\`, `.` oder `..`).

## Farbstil (Datei `eyes`)

Die Datei enthält Zeilen `schlüssel=wert`. Leere Zeilen und Zeilen, die mit
`#` beginnen, werden ignoriert; unbekannte Schlüssel ebenfalls. Farben
akzeptieren `#rgb`, `#rrggbb` und `#rrggbbaa` (Alpha erlaubt).

Beispiel `~/.config/gefach/eyes/cat/eyes`:

```ini
# Farben
sclera=#f7f2e8
iris=#3d7a52
pupil=#090d0a
highlight=#ffffff
outline=theme
lid=#2b1d16

# Iris-/Pupillengröße relativ zum Augenradius
iris-scale=0.50
pupil-scale=0.60
```

| Schlüssel | Standard | Bedeutung |
| --- | --- | --- |
| `sclera` | `#f4f6f8` | Weiß des Auges. |
| `iris` | `#4c6f99` | Farbe der Iris. |
| `pupil` | `#101216` | Farbe der Pupille. |
| `highlight` | `#ffffff` | Kleiner Glanzpunkt auf der Iris. |
| `outline` | `theme` | Farbe der Augenkontur. `theme` folgt der Dockapp-Schriftfarbe beim Zeichnen. |
| `lid` | `theme` | Farbe des Augenlids beim Blinzeln. `theme` folgt dem Dockapp-Hintergrund beim Zeichnen. |
| `iris-scale` | `0.44` | Irisradius als Anteil des Augenradius, begrenzt auf `0.15..0.9`. |
| `pupil-scale` | `0.62` | Pupillenradius als Anteil des Irisradius, begrenzt auf `0.15..0.9`. |

Die eingebaute Form zeichnet zwei Augen, die dem Zeiger folgen und regelmäßig
blinzeln. Ein Klick lässt sie sofort blinzeln.

## Bildtheme (`theme.xml`)

Ein Bildtheme ist ein Ordner mit `theme.xml`, PNG-Bildern und optional einer
SVG-Maske oder einem SVG-Track. Das Wurzelelement ist:

```xml
<?xml version="1.0" encoding="UTF-8"?>
<eyes size="512">
  ...
</eyes>
```

`size` ist der Koordinatenraum des Themes (begrenzt auf `1..512`). Bei einem
Theme mit `<background file="..."/>` ist der Standard die PNG-Breite; das
Hintergrund-PNG muss quadratisch sein.

PNG-Grenzen: höchstens 8 MiB, höchstens 2048×2048 Pixel und die Farbtypen
RGB/RGBA/Graustufen/Graustufen mit Alpha (Paletten- und 16-Bit-PNGs werden
erweitert). Das Master-Bild am besten quadratisch und etwa 512×512 halten.

Der Loader kennt drei Bildtheme-Varianten. Alle `<eye>`-Elemente müssen
denselben Bewegungstyp verwenden.

### 1. Bildtheme mit Kurven und Farbhintergrund (modern)

In jedem Auge `<curve>` verwenden, dazu einen Farbhintergrund und eine obere
Ebene:

```xml
<?xml version="1.0" encoding="UTF-8"?>
<eyes size="512">
  <background color="#ffffff"/>
  <top file="mask-default.png"/>
  <frames>
    <frame file="blink-1.png" delay="100"/>
    <frame file="blink-2.png" delay="233"/>
    <frame file="blink-3.png" delay="100"/>
  </frames>
  <eye pupil="left.png" size="140">
    <curve rest="0.5">
      <point x="110.3" y="310.5"/>
      <point x="118.3" y="307.5"/>
      <point x="126.3" y="310.5"/>
    </curve>
  </eye>
  <eye pupil="right.png" size="140">
    <curve rest="0.5">
      <point x="307.4" y="292.5"/>
      <point x="315.4" y="288.5"/>
      <point x="323.4" y="292.5"/>
    </curve>
  </eye>
</eyes>
```

- `<background color="#fff"/>` — flache Farbe unter der ganzen Kachel. Das
  `#` ist Pflicht; `#rgb`, `#rgba`, `#rrggbb` und `#rrggbbaa` werden
  akzeptiert.
- `<top file="mask-default.png"/>` — erforderlich. Diese Ebene liegt über den
  Pupillen, solange nicht geblinzelt wird. Transparente Pixel in den
  Augenhöhlen lassen die Pupillen durch.
- `<frames>` — optionale Blinzelbilder. Jedes
  `<frame file="..." delay="..."/>` ersetzt die `<top>`-Ebene während des
  Blinzelns. Fehlt `delay`, gelten 80 ms (auch von `<frames delay="...">`),
  begrenzt auf 20..5000 ms. Transparente Pixel lassen die Pupillen durch.
- `<eye pupil="left.png" size="140">` — `pupil` nennt das Pupillen-PNG.
  `size` ist die gezeichnete Pupillenbreite in Theme-Koordinaten; ohne Angabe
  gilt die PNG-Breite.
- `<curve rest="0.5">` — Polylinie aus mindestens zwei
  `<point x="..." y="..."/>`. `rest` (`0..1`, Standard `0.5`) ist die
  Ruheposition entlang der Polylinie. Der Schwerpunkt der undurchsichtigen
  Pupillenpixel ruht darauf; beim Bewegen des Zeigers gleitet die Pupille zum
  Ende der Kurve, in dessen Richtung der Zeiger schaut.
- Optionales `<lid file="..."/>` wird in jedem Frame über den Pupillen
  gezeichnet; transparente Pixel lassen die Iris sichtbar, undurchsichtige
  verdecken sie.

### 2. Bildtheme mit SVG-Track

In jedem Auge `<track>` verwenden, dazu ein PNG-Master und PNG-Blinzelframes:

```xml
<?xml version="1.0" encoding="UTF-8"?>
<eyes size="512">
  <background file="background.png"/>
  <frames>
    <frame file="blink-1.png" delay="100"/>
    <frame file="blink-2.png" delay="120"/>
    <frame file="blink-3.png" delay="100"/>
  </frames>
  <eye pupil="pupil-left.png">
    <track file="track-left.svg" rest="0.25"/>
  </eye>
  <eye pupil="pupil-right.png">
    <track file="track-right.svg" rest="0.5"/>
  </eye>
</eyes>
```

- `<background file="background.png"/>` — erforderliches quadratisches
  PNG-Masterbild. Es bleibt unter den Pupillen sichtbar; Pupillen und
  Blinzelframes werden darüber gezeichnet.
- `<frames>` — erforderlich, mindestens ein `<frame>`. Jeder Frame ersetzt den
  vorigen; für Verzögerungen gilt dasselbe wie oben (Standard 80 ms).
- `<track file="track.svg" rest="0..1"/>` — SVG-Pfadgeometrie als
  Pupillenspur (SVG-Datei bis 256 KiB). Strich- und Füllattribute sind egal;
  Linien und Kurven werden zu einer Polylinie abgeflacht. `rest` (`0..1`, Standard `0.5`) ist der
  Ruhepunkt entlang der Länge.
- Das Pupillen-PNG wird auf dem Track-Punkt zentriert. `<eye size="...">` wird
  in dieser Variante nicht verwendet; skaliere die PNG direkt oder nutze ein
  Kurven-Theme.
- Optionales `<lid file="..."/>` funktioniert wie in Variante 1.

### 3. Altes GIF-/Masken-Bildtheme

Für Themes mit animiertem GIF und SVG-Maske:

```xml
<?xml version="1.0" encoding="UTF-8"?>
<eyes size="220">
  <background file="background.png"/>
  <animation file="animation.gif"/>
  <eye cx="147" cy="68" pupil="pupil.png">
    <arc rx="7" ry="7" start="-180" end="180" rest="-9.46"/>
  </eye>
  <mask file="mask.svg">
    <blink x="122" y="58"/>
    <frame n="0" x="122" y="40"/>
    <frame n="1" x="122" y="40"/>
  </mask>
</eyes>
```

- `<background file="background.png"/>` — erforderliches quadratisches
  PNG-Masterbild.
- `<animation file="animation.gif"/>` — optionales GIF (maximal 16 MiB,
  höchstens 64 Frames, Seite bis 2048 px). GIF-Frame-Verzögerungen kommen aus
  der Datei (mindestens 20 ms). Ein Klick oder der Timer `every` spielt das
  GIF einmal ab.
- `<eye cx="..." cy="..." pupil="...">` — `cx`/`cy` ist der Ruhepunkt der
  Pupille in Theme-Koordinaten. `<arc rx="7" ry="7" start="-180" end="180"
  rest="-9.46"/>` definiert die elliptische Spur: `rx`/`ry` müssen positiv
  sein; Winkel sind Grad in Bildschirmkoordinaten (+y nach unten); die Spur
  läuft vorwärts von `start` nach `end`, gleiche Winkel bedeuten eine volle
  360°-Ellipse; `rest` ist optional und standardmäßig die Mitte des Bogens.
- `<mask file="mask.svg"/>` — erforderliche SVG-Maske (bis 1 MiB).
  Undurchsichtige Pixel verdecken die Pupillen, indem sie das Bild darunter
  zeigen — so wird das Augenlid/geschlossene Auge gezeichnet. Optionales
  `<blink x="..." y="..."/>` ist der Maskenoffset beim Blinzeln, und
  `<frame x="..." y="..."/>`-Einträge in Reihenfolge geben die Maskenoffsets
  für GIF-Frames an (das Attribut `n` wird ignoriert; die Reihenfolge zählt).

## Animation und Dockapp-Parameter

- `every` (Aliase `interval`, `frequency`) — Sekunden Ruhezeit, bevor die
  Theme-Frames einmal abgespielt werden. Standard `15`. `0`, `off` oder
  `never` wartet auf einen Klick. Der Wert wird auf 1 Sekunde..24 Stunden
  begrenzt; ungültige Werte nutzen den Standard.
- Ein Klick startet/startet einen Blinzel-Durchlauf neu. Ohne Bildtheme
  blinzeln die eingebauten Augen sofort.
- Das Modul tickt alle 100 ms; Frame-Verzögerungen unter 100 ms werden so
  genau wie der Tick erlaubt ausgeführt.
- Ein reiner Farbstil (und die eingebauten Augen) ignoriert `every`: er nutzt
  das eingebaute periodische Blinzeln, und ein Klick blinzelt sofort.
- Reconfigure (`W-S-r` standardmäßig oder die Aktion `Reconfigure`) lädt das
  Modul und sein Theme neu. Der laufende Compositor übernimmt den
  passenden `gefach-dockapp-gfeyes`-Build und die Konfiguration beim
  Reconfigure.

## Fehlerbehebung

- Prüfe, ob der Ordnername exakt zu `theme="..."` passt und `theme.xml` (oder
  die Farbstildatei `eyes`) enthält.
- `theme.xml` muss gültiges XML sein. Keine verschachtelten `<!-- ... -->`
  Kommentare und kein `--` innerhalb eines Kommentars verwenden; `roxmltree`
  lehnt das ab.
- Ein Bildtheme muss die Anforderungen seiner Variante erfüllen: Kurven-Themes
  brauchen `<curve>` in jedem Auge sowie `<background color>` und `<top>`;
  Track-Themes brauchen `<track>` in jedem Auge, `<background file>` und
  `<frames>`; alte Themes brauchen `<background file>`, `<mask>` und `<arc>`
  in jedem Auge.
- In `theme.xml` nur einfache Dateinamen aus demselben Ordner verwenden.
- In der Farbstildatei `eyes` darf `#` bei Farben fehlen; in `theme.xml` ist
  `#` Pflicht.
- Aktuelle `gfeyes`-Parameter und Modul-Installation stehen in
  [README.de.md](../README.de.md).
