# Reissbrett wordmarks

The wide "Reißbrett" logo (the wordmark spells the name with a ß; the code and the namespace use
"ss"), drawn by the project owner as a pixel-art blackletter. The app icon is the same lettering
reduced to the "R": see [`assets/app-icon/`](../../assets/app-icon/README.md).

| File | Ink | Use it on |
|---|---|---|
| `logo_reissbrett-dark.svg`, `logo_reissbrett-dark_<h>h.png` | gray-950 `#030712` | light backgrounds |
| `logo_reissbrett-bright.svg`, `logo_reissbrett-bright_<h>h.png` | gray-50 `#f9fafb` | dark backgrounds |

- The SVGs are the masters: one filled path each, no text, no embedded images (viewBox 1286.33 x 256).
  Prefer them wherever SVG works.
- The PNGs are renders of the SVGs at 128, 256 and 512 px height, for places that need a bitmap.
- Do not recolour, stretch or add effects. Keep clear space of at least the height of the "R"'s
  smallest step (about 1/28 of the logo's height) around it.

## Where they are used

- `README.md` header: a `<picture>` that shows the bright file in dark mode and the dark file in
  light mode, by relative path so it also works in forks.

## Licence

Original work, MIT OR Apache-2.0 at your option: [`LICENSE.txt`](LICENSE.txt). Provenance is
recorded in [`ATTRIBUTION.md`](../../ATTRIBUTION.md).
