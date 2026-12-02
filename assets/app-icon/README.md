# Reissbrett app icon

A pixel-art **blackletter "R"** in near-white on a near-black rounded tile, drawn by the project
owner. The wordmark that spells the whole name is in
[`docs/reissbrett_brand/`](../../docs/reissbrett_brand/README.md). (The files and ids still say
`reissbrett`; the product rename is a separate change.)

## Palette

Tailwind's gray scale, nothing else:

| Colour | Hex | Used for |
|---|---|---|
| gray-900 | `#111827` | the centre of the field (radial gradient) |
| gray-950 | `#030712` | the edge of the field |
| gray-50 | `#f9fafb` | the "R" |

## Geometry

A 256-unit tile (`viewBox="0 0 256 256"`), rounded square with `rx=56` (22 %, no border). The glyph
is a 26 x 25 grid of steps of about 7.17 units (a 36th of the tile, not a whole number of pixels at
the usual icon sizes), so its edges are anti-aliased at every size and the 16 px render reads as a
light letter-shaped mass rather than a crisp R. The macOS renders pad the tile onto Apple's
824/1024 icon grid; Windows and Linux use the tile edge to edge, with its rounded corners, like the
other Crafting Apps.

## Provenance

The owner's original vector drawing (`logo_appicon.svg`, drawn in an illustration tool; one path and
one gradient, no text, no embedded images). One edit from the supplied file: the field rectangle
covers the whole tile (it was 0.2 units short on the left and bottom, which left a transparent
sliver along those edges). License: see `LICENSE.txt`.

## Files

- `reissbrett.svg`: canonical master. It is also the hicolor scalable icon.
- `reissbrett-<size>.png` (16-1024): renders on the macOS grid; `packaging/macos/package.sh` builds
  the `.icns` from them.
- `reissbrett.ico`: Windows icon, 16-256 px, embedded in the `.exe` by `apps/reissbrett/build.rs`.
- `hicolor/<size>/apps/de.glennski.reissbrett.png` (16-512) and `hicolor/scalable/...svg`:
  Linux icon theme; the 256 px one is also the runtime window icon off macOS.

## Regenerate

Replace `reissbrett.svg`, then run `cargo xtask icon` (it needs `resvg`: `cargo install resvg`),
then `python3 packaging/nightly-icons.py` for the Nightly icons below, then
`python3 packaging/nightly-icon-tests.py`.

## Nightly icons

The Nightly build ships the same "R" in cyan on a teal field (Tailwind cyan-300 on cyan-900 shading
to cyan-950), so the two icons are told apart at 16 px without a badge, crescent or letter: the
stable icon is a near-black tile with a white letter, the Nightly a visibly teal tile with a cyan
letter. Nothing is upscaled: `reissbrett-1024.png` is the only input, each frame is an area average of
it, and every pixel is moved from the stable colours to the Nightly ones along its lightness
(shading and alpha are kept).

- `reissbrett-nightly.png`: the 512 px frame the Linux packages use.
- `reissbrett-nightly-<size>.png` (16-1024): the frames; `packaging/macos/nightly.sh` copies the
  committed `reissbrett-nightly.icns` into the bundle instead of building one on the runner.
- `reissbrett-nightly.ico`: 32bpp DIB frames for 16-128 px and a PNG frame for 256; embedded in the
  Nightly `.exe` by `apps/reissbrett/build.rs`.
- `reissbrett-nightly.icns`: PNG slots for 16-1024, including the @2x ones.
- `nightly-provenance.json`: the input and output hashes, the palette, the method and the
  generator's own hash.

`python3 packaging/nightly-icons.py --check` reports whether the committed files still match.
`packaging/nightly-icon-tests.py` checks both containers, the PNG CRCs, the provenance record and
that the two icons differ at 16 px.
