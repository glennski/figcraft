# Attribution

Every asset bundled in this repository (images, icons, fonts, data files) is listed here with its
author, source and licence. `cargo xtask assets` fails if a file under `assets/`, `docs/reissbrett_brand/` or
`docs/images/` is missing from this list.

Reißbrett's user-interface icons are drawn in code (`crates/ui-egui/src/icons.rs`): original work,
MIT OR Apache-2.0. No third-party icon sets are used or shipped. The Icons tab can download Phosphor Icons
(`@phosphor-icons/core` 2.1.1) and Bootstrap Icons (`bootstrap-icons` 1.13.2), both MIT, from the npm
registry when the user asks; each library's licence file is unpacked beside its icons and nothing of
them is in this repository or its builds.

## Assets in this repository

| Path | Author | Source | Licence | Notes |
|---|---|---|---|---|
| `assets/app-icon/` (all files: `reissbrett.svg`, `reissbrett-*.png`, `reissbrett.ico`, `reissbrett-nightly*`, `hicolor/`) | The project owner (pixel-art blackletter "R", drawn as vector art) | Original work, see [`assets/app-icon/README.md`](assets/app-icon/README.md); derived files rendered by `cargo xtask icon`, the Nightly variants by `packaging/nightly-icons.py` | MIT OR Apache-2.0, [`assets/app-icon/LICENSE.txt`](assets/app-icon/LICENSE.txt) | Reissbrett app icon (stable and Nightly) |
| `docs/reissbrett_brand/` (all files: `logo_reissbrett-dark.svg`, `logo_reissbrett-bright.svg`, `logo_reissbrett-*_<height>h.png`) | The project owner (pixel-art blackletter wordmark, drawn as vector art) | Original work, see [`docs/reissbrett_brand/README.md`](docs/reissbrett_brand/README.md); the PNGs are renders of the SVGs | MIT OR Apache-2.0, [`docs/reissbrett_brand/LICENSE.txt`](docs/reissbrett_brand/LICENSE.txt) | Reissbrett wordmark for light and dark backgrounds |
| `docs/images/` (all screenshots and exports: `shot-*.png`, `art-*.png`) | Reißbrett contributors | Screenshots of Reißbrett showing synthetic demo documents made in Reißbrett, and PNG exports of those documents by Reißbrett's renderer | MIT OR Apache-2.0 | No third-party artwork |
| `examples/*.figcraft` | Reißbrett contributors | Synthetic demo documents built through Reißbrett's command API; invented copy, shapes and vectors drawn from scratch, no images or embedded fonts | MIT OR Apache-2.0 | Text uses Inter (OFL, from craft-fonts or the system); no third-party artwork |

## Fonts (build input, not in this repository)

Release builds embed fonts from the optional craft-fonts build input
([storytold/craft-fonts](https://github.com/storytold/craft-fonts), `CRAFT_FONTS_DIR`). Its own
`ATTRIBUTION.md` and licence files are authoritative; the packages ship each font's licence.

| Family | Licence | Upstream |
|---|---|---|
| Inter | SIL Open Font License 1.1 | https://github.com/rsms/inter |
| Archivo | SIL Open Font License 1.1 | [Google Fonts / Archivo](https://github.com/google/fonts/tree/6c70c829f09ea345d3590406693220ea35c6553f/ofl/archivo) |
| Roboto, Montserrat, Lato, Open Sans, Poppins, Nunito Sans, Merriweather, Playfair Display, Carlito, Caladea | SIL Open Font License 1.1 | Google Fonts / upstream repositories (see craft-fonts) |
| Liberation Sans, Serif, Mono | SIL Open Font License 1.1 | https://github.com/liberationfonts |
| BIZ UDPGothic, BIZ UDMincho, Shippori Mincho, Noto Sans Arabic, Noto Sans Georgian | SIL Open Font License 1.1 | Google Fonts (see craft-fonts) |

The central catalog also contains Adobe-authored Source Sans 3 and Source Serif 4.
Reißbrett filters both families from every build in accordance with its asset policy.

egui's default fonts (compiled into the `egui`/`epaint` crates) keep their own licences (OFL / Apache-2.0 / Ubuntu Font Licence); see those crates.

## egui dependency font icons

| Asset | Author | Source | Licence | Use |
|---|---|---|---|---|
| `epaint_default_fonts::EGUI_ICONS`, `epaint_default_fonts::EMOJI_ICON` (dependency font inputs) | John Slegers | [egui 6d518fc7](https://github.com/storytold/egui/tree/6d518fc799681571963842f95b55a6b68431b15a/crates/epaint_default_fonts/fonts), [emoji-icon-font](https://github.com/jslegers/emoji-icon-font) | MIT (Copyright (c) 2014 John Slegers; full upstream text in `NOTICE`) | egui-icons.ttf is the five-glyph subset, included by default_fonts independently of monochrome_emoji_fonts; emoji-icon-font.ttf is the full monochrome fallback. Dependency assets unmodified here; no font file copied into this repository. |

## Interface colours

| Path | Author | Source | Licence | Use |
|---|---|---|---|---|
| `crates/ui-egui/src/palette.rs` (the whole steps of the `gray` and `cyan` scales) | Tailwind Labs, Inc. | [Tailwind CSS v3.4.17](https://github.com/tailwindlabs/tailwindcss/blob/v3.4.17/src/public/colors.js) (`src/public/colors.js`) | MIT (Copyright (c) Tailwind Labs, Inc.; full text in `NOTICE`) | The sRGB values of steps 50 to 950, as published. The steps between them (75, 150 … 925) are Reißbrett's own OKLab midpoints of two neighbours. No Tailwind code is included. |

## Arabic interface catalog

| Path | Contributor | Source | Licence | Review |
|---|---|---|---|---|
| `crates/ui-egui/locales/ar.toml` | @hussain-hz with OpenAI Codex (AI-assisted) | Original Arabic wording from Reißbrett's English catalog and engine command labels; no proprietary localisation consulted | MIT OR Apache-2.0 | Draft; native-speaker review and maintainer approval pending |
