---
title: "Appearance"
description: "Theme, accent color and text size."
section: customize
---

## Theme

`Settings → Appearance` has light, dark and 16 color themes: nine dark ones and seven light ones. Turn on Match system to follow your computer's light or dark setting. The drawing at the top of the page shows your choice right away.

![Draggy's Appearance settings: a drawing of the app, Match system, accent color, text size and the dark themes.](shot:app-settings-appearance)

## Theme packs

A theme pack is a small JSON file holding colors, and if you like a font and a wallpaper. Import one from a file or by pasting it under `Settings → Appearance`, then press Apply. Press the same button again to turn it off. Choosing a theme or an accent color also turns it off. Export saves the pack in use, or the theme and accent color you have chosen when no pack is on.

```json
{
  "format": "draggy-theme-pack",
  "version": 1,
  "name": "Deep water",
  "mode": "dark",
  "colors": { "canvas": "#0a192f", "base": "#112240", "raised": "#1d3557", "text": "#e6f1ff", "accent": "#64ffda" },
  "fontFamily": "Inter, sans-serif"
}
```

`mode` is `light` or `dark`. `accent` and `fontFamily` are optional, and a font has to be installed on your computer to show. `wallpaper` is optional too: a PNG, JPEG or WebP picture written as a base64 `data:` address of at most 450 KB. Draggy does not load anything from the web for a pack, and warns you when the text would be hard to read.

## Accent color

The accent colors buttons, the progress bar, switches, links, selection and focus rings. There are seven: vermilion (the default), blue, orange, green, pink, sky blue and yellow.

## Text size

The same page sets the text size, from 7 to 16 pixels, with 13 as the default. It sizes all text in the app, not only chats, and the rest of the text keeps its proportion: chat text is a little larger than the menus. <kbd>Ctrl</kbd>+<kbd>+</kbd> and <kbd>Ctrl</kbd>+<kbd>-</kbd> (<kbd>Cmd</kbd> on a Mac) zoom the whole window on top of it.
