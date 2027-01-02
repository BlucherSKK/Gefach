[English](gfeyes-styles.md) | [Русский](gfeyes-styles.ru.md) | [Deutsch](gfeyes-styles.de.md)

# Custom gfeyes styles

`gfeyes` is the cursor-tracking eyes dockapp. A custom style is a folder in
the eye-theme search path, selected in `rc.xml` with `theme="name"` (or the
alias `eyes="name"`):

```xml
<dockapp name="gfeyes" theme="my-eyes" every="10" />
```

`theme="default"`, `theme="builtin"`, an empty value, or an unknown/unsafe
name (containing `/`, `\` or NUL) falls back to the built-in animated eyes.

## Where themes are loaded from

For a theme named `<name>`, `gfeyes` scans these roots in order:

1. `$XDG_DATA_HOME/gefach/eyes/` (only when `XDG_DATA_HOME` is set)
2. `~/.local/share/gefach/eyes/`
3. `~/.config/gefach/eyes/`
4. every `$XDG_DATA_DIRS` entry + `/gefach/eyes/`
   (default `XDG_DATA_DIRS` is `/usr/local/share:/usr/share`)
5. `/usr/local/share/gefach/eyes/` and `/usr/share/gefach/eyes/`

There are two kinds of styles:

- **Color style** — a text file named `eyes` inside `<root>/<name>/`
  (or a file named `<root>/<name>`).
- **Picture theme** — a folder with `theme.xml` and images in
  `<root>/<name>/`.

A valid picture theme wins over a color style with the same name. If no
picture theme is found, the color style is used; if that is missing or
invalid, the built-in eyes are shown.

The example picture theme shipped with the repository is
`data/eyes/furry-girl/`.

All files named in `theme.xml` must be plain filenames in the same folder as
`theme.xml` (no `/`, `\`, `.` or `..`).

## Color style (`eyes` file)

The file contains `key=value` lines. Blank lines and lines starting with `#`
are ignored, unknown keys are ignored. Colors accept `#rgb`, `#rrggbb`, and
`#rrggbbaa` (alpha is allowed).

Example `~/.config/gefach/eyes/cat/eyes`:

```ini
# colors
sclera=#f7f2e8
iris=#3d7a52
pupil=#090d0a
highlight=#ffffff
outline=theme
lid=#2b1d16

# iris/pupil size relative to the eye radius
iris-scale=0.50
pupil-scale=0.60
```

| Key | Default | Meaning |
| --- | --- | --- |
| `sclera` | `#f4f6f8` | White of the eye. |
| `iris` | `#4c6f99` | Iris color. |
| `pupil` | `#101216` | Pupil color. |
| `highlight` | `#ffffff` | Small highlight dot on the iris. |
| `outline` | `theme` | Eye outline color. `theme` follows the dockapp font color at draw time. |
| `lid` | `theme` | Eyelid color while blinking. `theme` follows the dockapp background at draw time. |
| `iris-scale` | `0.44` | Iris radius as a fraction of the eye radius, clamped to `0.15..0.9`. |
| `pupil-scale` | `0.62` | Pupil radius as a fraction of the iris radius, clamped to `0.15..0.9`. |

The built-in shape draws two eyes that follow the pointer and blink
periodically. A click makes them blink immediately.

## Picture theme (`theme.xml`)

A picture theme is a directory with `theme.xml`, PNG images, and optionally
an SVG mask or track. The root element is:

```xml
<?xml version="1.0" encoding="UTF-8"?>
<eyes size="512">
  ...
</eyes>
```

`size` is the coordinate space used by the theme (clamped to `1..512`).
For a `<background file="..."/>` theme the default is the PNG width; the
background PNG must be square.

PNG limits: at most 8 MiB, at most 2048×2048 pixels, and color types
RGB/RGBA/grayscale/grayscale-alpha (palette and 16-bit PNGs are expanded).
Keep the master artwork square and around 512×512 for best results.

The loader recognizes three picture-theme layouts. All `<eye>` elements must
use the same motion type.

### 1. Curved/color picture theme (modern)

Use `<curve>` in every eye, a color background, and a top layer:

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

- `<background color="#fff"/>` — flat color under the whole tile. `#` is
  required; `#rgb`, `#rgba`, `#rrggbb`, and `#rrggbbaa` are accepted.
- `<top file="mask-default.png"/>` — required. This layer sits above the
  pupils while idle. Pixels that are transparent in the eye sockets let the
  pupils show through.
- `<frames>` — optional blink frames. Each `<frame file="..." delay="..."/>`
  replaces the `<top>` layer while the blink plays. A missing `delay` is 80
  ms (also inherited from `<frames delay="...">`), clamped to 20..5000 ms.
  Transparent pixels in a frame let the pupils show through.
- `<eye pupil="left.png" size="140">` — `pupil` names the pupil PNG.
  `size` is the drawn pupil width in theme coordinates; omit it to use the
  PNG width.
- `<curve rest="0.5">` — polyline with two or more `<point x="..." y="..."/>`
  entries. `rest` (`0..1`, default `0.5`) is the resting position along the
  polyline. The pupil's opaque-pixel center rests on that point; moving the
  pointer slides it toward the looked-at end of the curve.
- Optional `<lid file="..."/>` is drawn above the pupils on every frame;
  transparent pixels keep the iris visible and opaque pixels cover it.

### 2. Tracked picture theme (SVG track)

Use `<track>` in every eye, a PNG master background, and PNG blink frames:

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

- `<background file="background.png"/>` — required square PNG master art.
  It stays visible under the pupils; the pupils track and the blink frames
  are drawn on top.
- `<frames>` — required, at least one `<frame>`. Each frame replaces the
  previous one; delay rules are the same as above (default 80 ms).
- `<track file="track.svg" rest="0..1"/>` — SVG path geometry used as the
  pupil track (SVG file up to 256 KiB). Stroke and fill attributes do not
  matter; lines and curves are flattened into a polyline. `rest` (`0..1`, default `0.5`) is the resting
  point along its length.
- The pupil PNG is centered on the track point. `<eye size="...">` is not
  used by this layout; scale the PNG itself or use a curved theme instead.
- Optional `<lid file="..."/>` works as in layout 1.

### 3. Legacy GIF/mask picture theme

For themes that have an animated GIF and an SVG mask:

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

- `<background file="background.png"/>` — required square PNG master image.
- `<animation file="animation.gif"/>` — optional GIF animation (up to 16 MiB,
  at most 64 frames, 2048 px side limit). GIF frame delays come from the file
  (minimum 20 ms). A click or the `every` timer plays the GIF once.
- `<eye cx="..." cy="..." pupil="...">` — `cx`/`cy` is the pupil's resting
  point in theme coordinates. `<arc rx="7" ry="7" start="-180" end="180"
  rest="-9.46"/>` defines the elliptical track: `rx`/`ry` must be positive;
  angles are degrees in screen coordinates (+y down); the track runs forward
  from `start` to `end`, equal angles mean a full 360° ellipse; `rest` is
  optional and defaults to the middle of the arc.
- `<mask file="mask.svg"/>` — required SVG mask (up to 1 MiB). Opaque pixels
  cover the pupils by revealing the artwork underneath, which draws the
  eyelid/closed eye. Optional `<blink x="..." y="..."/>` is the mask offset
  while blinking, and `<frame x="..." y="..."/>` entries in order give mask
  offsets for GIF frames (the `n` attribute is ignored; order matters).

## Animation and dockapp parameters

- `every` (aliases `interval`, `frequency`) — seconds of idle time before the
  picture frames play once. Default `15`. `0`, `off`, or `never` waits for a
  click. The value is clamped to 1 second..24 hours; invalid values use the
  default.
- A click always starts/restarts one blink pass. With no picture theme the
  built-in eyes blink immediately instead.
- The module uses a 100 ms tick; frame delays below 100 ms are still honored
  as closely as the tick allows.
- A color-only style (and the built-in eyes) ignores `every`: it uses the
  periodic built-in blink, and a click blinks immediately.
- Reconfigure (`W-S-r` by default or the `Reconfigure` action) reloads the
  module and its theme. The running compositor picks up the matching
  `gefach-dockapp-gfeyes` build and configuration on reconfigure.

## Troubleshooting

- Check the folder name matches `theme="..."` exactly and contains
  `theme.xml` (or the color-style `eyes` file).
- `theme.xml` must be valid XML. Do not put nested `<!-- ... -->` comments
  inside a comment and do not use `--` inside a comment; `roxmltree` rejects
  it.
- A picture theme must satisfy its layout requirements: curved themes need
  each eye to have `<curve>`, `<background color>` and `<top>`; tracked
  themes need each eye to have `<track>`, `<background file>` and `<frames>`;
  legacy themes need `<background file>`, `<mask>` and `<arc>` on every eye.
- Use plain filenames for images and SVG files in `theme.xml`.
- Colors in the `eyes` color-style file may omit `#`; colors in
  `theme.xml` require `#`.
- Check the project README for the current `gfeyes` parameters and module
  install instructions: [README.md](../README.md).
