# Themes

Each folder here is a theme that ships with Arcade Player 1.3. **Settings → Appearance → Theme** switches between them. Every installed theme appears there: the built-in ones, plus any folder you put in `<data folder>\themes\` (`%APPDATA%\arcade-desktop-player\themes\` on Windows). A theme in the data folder with the same folder name as a built-in theme replaces that one.

| Folder | What it is |
|---|---|
| `flat-blue/` (default), `flat-grey/`, `flat-orange/` | Built from the *01 Flat Theme* pixel-art UI pack: the panel frame, slot, button, input field, label bar, bar fill, the animated select brackets and the toggle icons. The primary buttons are the pack's button recoloured to each theme's colour |

The font is [Press Start 2P](https://fonts.google.com/specimen/Press+Start+2P) by CodeMan38, under the SIL Open Font License (`ui/fonts/OFL.txt`). Its 8×8 glyphs land on exactly k×k screen pixels per font pixel.

## Adding a theme

Make a folder with the images and a `theme.json` (below), then put it in `<data folder>\themes\` to try it, or in `rust/themes/` to ship it. Check that the art's license allows it to be shipped inside an app, and, since the repository is public, to be in a public repository.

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
  "name": "My theme",
  "author": "Who drew it",
  "dark": true,
  "font": { "family": "Press Start 2P", "size": 8, "lineHeight": 12 },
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
  },
  "focus": { "frames": ["select-1.png", "select-2.png"], "slice": 11, "outset": 3, "fps": 8 },
  "icons": { "toggleOn": "toggle-on.png", "toggleOff": "toggle-off.png" }
}
```

All sizes are in art pixels.

| Field | Meaning |
|---|---|
| `font.family` / `font.file` | A font name, or a font file in the theme folder (`.ttf`, `.otf`, `.woff2`). The default is the bundled Press Start 2P |
| `font.size`, `font.lineHeight` | Text size and line height, in art pixels. Headings are twice the size |
| `colors` | Text and status colours. Anything left out falls back to built-in defaults. `labelOk`, `labelWarn` colour the status labels' text, and `cardDanger` the "missing" note on a card |
| `background.image` | Tiled behind everything, at k× |
| `parts.<name>.image` | Image file in the theme folder |
| `parts.<name>.rect` | `[x, y, w, h]`: use only this rectangle of the image. Use this for a pack that is one sprite sheet |
| `parts.<name>.slice` | Where to cut, measured in from each side: `[top, right, bottom, left]`, or one number for all four. Default: a third of the image |
| `parts.<name>.padding` | Space between the slice lines and the content, in addition to the slices |
| `parts.<name>.edges` | `"stretch"` (default) or `"repeat"` |
| `parts.<name>.text`, `parts.<name>.muted` | Text colour, and secondary-text colour, on this part |
| `focus.frames` | Optional. Images drawn around the focused element as brackets, as frames of an animation. Each is 9-sliced with `focus.slice` |
| `focus.outset`, `focus.fps` | How far the brackets sit outside the element (art pixels), and the frame rate |
| `icons.toggleOn`, `icons.toggleOff` | Optional. Small images shown before On/Off on toggle settings |

**Parts:**
- `panel`: header bars, dialogs and controller cards.
- `card` and `cardFocus`: game cards and settings rows.
- `button`, `buttonFocus` (also used on hover), `buttonActive` (pressed), `buttonPrimary` and `buttonPrimaryActive`: buttons. `buttonPrimary` is used for the main action and the selected tab.
- `input`: the link box and dropdowns.
- `pill`: status labels, setting values and key names.
- `meter`: the exit-hold bar.

A state that's left out uses its base part: `buttonFocus` falls back to `button`, `buttonPrimaryActive` to `buttonActive`.
