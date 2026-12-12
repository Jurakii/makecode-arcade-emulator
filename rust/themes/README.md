# Themes

Each folder here is a theme that ships with Arcade Player 1.3. **Settings → Appearance → Theme** switches between them. Every installed theme appears there: the built-in ones, plus any folder you put in `<data folder>\themes\` (`%APPDATA%\arcade-desktop-player\themes\` on Windows). A theme in the data folder with the same folder name as a built-in theme replaces that one.

| Folder | What it is |
|---|---|
| `night/`, `day/` | Built-in themes, drawn by `make-builtin.py` |
| `incoming/` | **Upload a UI pack here.** Its images get sliced into themes from here |

## Uploading a pixel-art UI pack

Upload the pack, as a zip or as its folders, into `rust/themes/incoming/`. On GitHub: open the branch, go to `rust/themes/incoming/`, then **Add file → Upload files**. Each theme in the pack becomes a folder next to `night/`, with a `theme.json` that gives the slice lines for each panel and button.

Check that the pack's license allows the images to be shipped inside an app. If the repository is public, the license must also allow them to be in a public repository.

## How a theme is drawn

The UI is drawn at a whole-number scale **k**: each pixel of the theme's art becomes exactly k×k screen pixels. k is the largest whole number for which the UI fits a 480×300 art-pixel layout in the window. **Settings → Interface size** can fix it at 1x to 6x instead. On Windows, the page is zoomed against the display scaling, such as 125%, so that k really is whole device pixels.

Images are never scaled as a whole. A panel or button is cut into 9 slices: 4 corners, 4 edges and the centre.

```
 slice: [top, right, bottom, left]
 ┌───┬──────────┬───┐
 │ C │   edge   │ C │  top
 ├───┼──────────┼───┤
 │ e │  centre  │ e │
 │ d │  (fill)  │ d │
 ├───┼──────────┼───┤
 │ C │   edge   │ C │  bottom
 └───┴──────────┴───┘
```

- **Corners** are drawn at k× and never stretched.
- **Edges** are scaled k× across. Along their length they are stretched (`"edges": "stretch"`, the default) or tiled (`"edges": "repeat"`). Stretching only keeps pixels square when an edge is the same along its whole length, which is usual for UI packs. Use `"repeat"` for patterned edges, such as rivets or wood grain.
- **The centre** fills the rest.

So a big panel and a small button show pixels of the same size. Element widths and heights are kept to whole art pixels, so edges never fall half-way through a screen pixel.

## theme.json

```json
{
  "name": "Night",
  "author": "Who drew it",
  "dark": true,
  "font": { "family": "Pixelify Sans", "size": 8, "lineHeight": 12 },
  "colors": {
    "background": "#14141c", "text": "#f2f2f2", "muted": "#9a9ab4", "accent": "#ff8c1a",
    "accentText": "#1b1006", "ok": "#6ee04a", "warn": "#ffd23f", "danger": "#e8424b", "line": "#34344a"
  },
  "background": { "image": "background.png" },
  "parts": {
    "panel":         { "image": "panel.png", "slice": [2, 2, 2, 2], "padding": [4, 6, 4, 6] },
    "button":        { "image": "ui.png", "rect": [0, 32, 10, 12], "slice": [2, 2, 4, 2], "padding": [1, 5, 1, 5] },
    "buttonFocus":   { "image": "ui.png", "rect": [10, 32, 10, 12], "slice": [2, 2, 4, 2] },
    "buttonPrimary": { "image": "ui.png", "rect": [20, 32, 10, 12], "slice": [2, 2, 4, 2], "text": "#ffffff" }
  }
}
```

All sizes are in art pixels.

| Field | Meaning |
|---|---|
| `font.family` / `font.file` | A font name, or a font file in the theme folder (`.ttf`, `.otf`, `.woff2`). The default is the bundled Pixelify Sans |
| `font.size`, `font.lineHeight` | Text size and line height, in art pixels. Headings are twice the size |
| `colors` | Text and status colours. Anything left out falls back to Night's colours |
| `background.image` | Tiled behind everything, at k× |
| `parts.<name>.image` | Image file in the theme folder |
| `parts.<name>.rect` | `[x, y, w, h]`: use only this rectangle of the image. Use this for a pack that is one sprite sheet |
| `parts.<name>.slice` | Where to cut, measured in from each side: `[top, right, bottom, left]`, or one number for all four. Default: a third of the image |
| `parts.<name>.padding` | Space between the slice lines and the content, in addition to the slices |
| `parts.<name>.edges` | `"stretch"` (default) or `"repeat"` |
| `parts.<name>.text` | Text colour on this part |

**Parts:**
- `panel`: header bars, dialogs and controller cards.
- `card` and `cardFocus`: game cards and settings rows.
- `button`, `buttonFocus` (also used on hover), `buttonActive` (pressed) and `buttonPrimary`: buttons. `buttonPrimary` is used for the main action and the selected tab.
- `input`: the link box and dropdowns.
- `pill`: status labels, setting values and key names.
- `meter`: the exit-hold bar.

A state that's left out uses its base part: `buttonFocus` falls back to `button`.

## Remaking the built-in themes

```bash
python3 make-builtin.py
```

It needs Pillow. The colours are at the bottom of the script.
