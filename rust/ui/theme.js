// Pixel-art themes: 9-slice images at a whole-number scale.
//
// Every art pixel is drawn as exactly k x k screen pixels (k = 1, 2, 3, ...), whatever the
// window size or Windows display scaling. To do that the UI is laid out in device pixels:
// #ui is zoomed by 1 / devicePixelRatio, and --px is k device pixels. Panels and buttons are
// never scaled as whole images: each is cut into 9 slices (CSS border-image). Corners are
// drawn at k x, edges are scaled by k across and stretched (or repeated) along, and the
// centre fills the rest, so a big panel has the same pixel size as a small button.
//
// A theme is a folder with theme.json; see rust/themes/README.md for the format.
(function () {
  const PARTS = ["panel", "card", "cardFocus", "button", "buttonFocus", "buttonActive", "buttonPrimary", "input", "pill", "meter"];
  const FALLBACK = "night";
  const BASE_W = 480; // art pixels the UI needs across ...
  const BASE_H = 300; // ... and down, at the smallest useful size
  const objectUrls = [];
  let scalePref = 0;  // 0 = auto
  let fontPx = 8;

  const isWindows = /Windows/.test(navigator.userAgent);
  const base = window.__ARCADE_THEME_BASE || (isWindows ? "http://theme.localhost/" : "theme://localhost/");
  const fileUrl = (id, rel) => base + encodeURIComponent(id) + "/" + rel.split("/").map(encodeURIComponent).join("/");

  function loadImage(src) {
    return new Promise((resolve, reject) => {
      const img = new Image();
      img.crossOrigin = "anonymous";
      img.onload = () => resolve(img);
      img.onerror = () => reject(new Error("Can't load " + src));
      img.src = src;
    });
  }

  // A part may be a rectangle of a larger sprite sheet ("rect": [x, y, w, h]). border-image
  // can't take part of an image, so that rectangle is copied out into its own image.
  async function partUrl(id, part) {
    const src = fileUrl(id, part.image);
    const img = await loadImage(src);
    if (!Array.isArray(part.rect)) return { url: src, w: img.naturalWidth, h: img.naturalHeight };
    const [x, y, w, h] = part.rect.map(n => n | 0);
    const canvas = document.createElement("canvas");
    canvas.width = w;
    canvas.height = h;
    canvas.getContext("2d").drawImage(img, x, y, w, h, 0, 0, w, h);
    const blob = await new Promise(r => canvas.toBlob(r, "image/png"));
    const url = URL.createObjectURL(blob);
    objectUrls.push(url);
    return { url, w, h };
  }

  // [top, right, bottom, left], CSS order. One number means all four.
  function four(v, fallback) {
    if (typeof v === "number") return [v, v, v, v];
    if (Array.isArray(v) && v.length === 4 && v.every(n => typeof n === "number" && n >= 0)) return v.map(n => Math.round(n));
    if (Array.isArray(v) && v.length === 2) return [v[0], v[1], v[0], v[1]].map(n => Math.round(n));
    return fallback;
  }

  const px = n => `calc(var(--px) * ${n})`;

  async function apply(id) {
    let theme;
    try {
      const res = await fetch(fileUrl(id, "theme.json"), { cache: "no-store" });
      if (!res.ok) throw new Error(res.status);
      theme = await res.json();
    } catch (e) {
      if (id !== FALLBACK) return apply(FALLBACK);
      throw new Error("No theme could be loaded: " + e.message);
    }

    const vars = {};
    const colors = Object.assign({
      background: "#14141c", text: "#f2f2f2", muted: "#a0a0b4", accent: "#ff8c1a", accentText: "#1b1b24",
      ok: "#6ee04a", warn: "#ffd23f", danger: "#e8424b", line: "#3a3a50"
    }, theme.colors || {});
    for (const [k, v] of Object.entries(colors)) vars["--c-" + k] = String(v);

    const parts = theme.parts || {};
    for (const name of PARTS) {
      // A missing state falls back to its base part (buttonFocus -> button, ...).
      const part = parts[name] || parts[name.replace(/(Focus|Active|Primary)$/, "")];
      const key = "--" + name.replace(/[A-Z]/g, c => "-" + c.toLowerCase());
      if (!part || !part.image) {
        vars[key + "-img"] = "none";
        vars[key + "-bw"] = "0";
        vars[key + "-slice"] = "0";
        continue;
      }
      let img;
      try { img = await partUrl(id, part); }
      catch (e) { console.warn(e.message); continue; }
      const third = Math.max(1, Math.floor(Math.min(img.w, img.h) / 3));
      const slice = four(part.slice, [third, third, third, third]);
      const pad = four(part.padding, [0, 0, 0, 0]);
      vars[key + "-img"] = `url("${img.url}")`;
      vars[key + "-slice"] = slice.join(" ") + " fill";
      vars[key + "-bw"] = slice.map(px).join(" ");
      vars[key + "-pad"] = pad.map(px).join(" ");
      vars[key + "-repeat"] = part.edges === "repeat" ? "repeat" : "stretch";
      if (part.text) vars[key + "-text"] = String(part.text);
    }

    if (theme.background && theme.background.image) {
      try {
        const bg = await partUrl(id, theme.background);
        vars["--bg-img"] = `url("${bg.url}")`;
        vars["--bg-w"] = px(bg.w);
        vars["--bg-h"] = px(bg.h);
      } catch (e) { vars["--bg-img"] = "none"; }
    } else {
      vars["--bg-img"] = "none";
    }

    const font = theme.font || {};
    fontPx = Number(font.size) > 0 ? Number(font.size) : 8;
    let family = font.family || "Pixelify Sans";
    if (font.file) {
      family = "theme-" + id;
      try {
        const face = new FontFace(family, `url("${fileUrl(id, font.file)}")`);
        await face.load();
        document.fonts.add(face);
      } catch (e) { family = "Pixelify Sans"; }
    }
    vars["--font"] = `"${family}", "Pixelify Sans", monospace`;
    vars["--font-px"] = String(fontPx);
    vars["--line-px"] = String(Number(font.lineHeight) > 0 ? Number(font.lineHeight) : Math.round(fontPx * 1.5));

    const root = document.documentElement.style;
    for (const [k, v] of Object.entries(vars)) root.setProperty(k, v);
    document.documentElement.dataset.theme = id;
    document.documentElement.style.colorScheme = theme.dark === false ? "light" : "dark";
    fit();
    return theme;
  }

  // Picks k and sizes #ui in device pixels. Called on resize and display-scale changes too.
  function fit() {
    const dpr = window.devicePixelRatio || 1;
    const w = Math.round(window.innerWidth * dpr);
    const h = Math.round(window.innerHeight * dpr);
    const auto = Math.max(1, Math.floor(Math.min(w / BASE_W, h / BASE_H)));
    const k = scalePref > 0 ? scalePref : auto;
    const ui = document.getElementById("ui");
    const root = document.documentElement.style;
    root.setProperty("--px", k + "px");
    root.setProperty("--k", String(k));
    if (ui) {
      ui.style.zoom = String(1 / dpr);
      ui.style.width = w + "px";
      ui.style.height = h + "px";
    }
    return k;
  }

  let lastDpr = window.devicePixelRatio;
  window.addEventListener("resize", () => { fit(); lastDpr = window.devicePixelRatio; });
  // Moving the window to a screen with other display scaling changes the ratio without a resize.
  setInterval(() => { if (window.devicePixelRatio !== lastDpr) { lastDpr = window.devicePixelRatio; fit(); } }, 1000);

  window.ArcadeTheme = {
    apply,
    fit,
    setScale(pref) { scalePref = Math.max(0, Math.min(8, pref | 0)); return fit(); },
    scale() { return parseInt(getComputedStyle(document.documentElement).getPropertyValue("--k"), 10) || 1; },
    fallback: FALLBACK
  };
})();
