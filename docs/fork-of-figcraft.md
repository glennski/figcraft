# Reißbrett is a fork of FigCraft

Reißbrett ([glennski/reissbrett](https://github.com/glennski/reissbrett)) is a fork of
[FigCraft](https://github.com/storytold/figcraft) by [storytold](https://github.com/storytold) and the
[ArtCraft](https://getartcraft.com/) team. FigCraft is the upstream project and wrote nearly all of
this code; the upstream history is part of this repository. Both are MIT OR Apache-2.0
([`NOTICE`](../NOTICE)).

## What the fork changes

| | FigCraft (upstream) | Reißbrett (this fork) |
|---|---|---|
| Display name | FigCraft | Reißbrett (`Reissbrett` where a file name or release title must be ASCII) |
| Crates, binaries, directories | `figcraft-*`, `figcraft`, `figcraft-cli` | `reissbrett-*`, `reissbrett`, `reissbrett-cli` |
| Bundle id | `ai.storyteller.figcraft` | `de.glennski.reissbrett` |
| Environment variables | `FIGCRAFT_*` | `REISSBRETT_*` |
| Icon and wordmarks | ArtCraft's | own artwork ([`reissbrett_brand/`](reissbrett_brand/), [`assets/app-icon/`](../assets/app-icon/)) |
| Releases | signed and notarized, from `storytold/figcraft` | unsigned releases and prereleases, from [`prerelease.yml`](../.github/workflows/prerelease.yml) |
| Server image | `ghcr.io/storytold/figcraft-server` | `ghcr.io/glennski/reissbrett-server` |

## What stays compatible

- **Files:** `.figcraft` stays the file extension, so files open in both apps.
- **Links:** `figcraft://` invite links still open the app.
- **Plugins:** the plugin ABI keeps its `figcraft` names (`plugins/`), so FigCraft plugins run unchanged.
- **Format crate:** the dependency `craft-figcraft-format` keeps its name.
- **Shared libraries:** the `storytold/craft-*` crates (craft-libs, craft-fonts, craft-i18n, craft-common-actions) are used as upstream does.

## What is still upstream's

- The default sharing server `collab.craftapps.dev` ([`online-sharing-terms.md`](online-sharing-terms.md)).
- The rules for contributors and agents in [`AGENTS.md`](../AGENTS.md), a copy of upstream's standard.
- The names ArtCraft and FigCraft; they are not covered by the licence.

## Following upstream

```sh
git remote add upstream https://github.com/storytold/figcraft
git fetch upstream
```

The rename touched most files, so merging upstream's changes will conflict in many places. Bugs
that are not about the rename may belong upstream as well.
