# Branching in Reißbrett

This is how this fork works. It replaces upstream's habit of one branch and one pull request per
change; everything else in [`AGENTS.md`](../AGENTS.md) (checks, tests, licences, one topic per commit
series) still holds. `AGENTS.md` is a verbatim copy of upstream's standard and stays unedited, so the
branch rules live here.

The fork has one maintainer. The aim is one gate and one review point per **version**, not per change.

## Branches

| Branch | Lives | Purpose |
|---|---|---|
| `X.Y.Z` (for example `0.20.0`) | for good, never deleted | One per version. Ordinary work is committed here directly. |
| `main` | for good | The latest merged version. Moves only when a version is merged into it. |
| `<type>/X.Y.Z/<topic>` (for example `ci/0.20.0/macos-split-build`) | until merged | A short-lived branch for a risky change (below). Deleted after the merge. |

`<type>` is `feature`, `fix`, `docs`, `ci` or `chore`. `<topic>` is lower case with hyphens.
The type comes first and the version second because git cannot hold both `0.20.0` and
`0.20.0/feature/…` as branches (the first is a file in `refs/heads`, the second needs a directory).

## Working on a version

1. **Start a version.** Branch `X.Y.Z` from `main` and set its version in the first commit
   (`cargo xtask version set X.Y.Z`).
2. **Commit on the version branch.** Work goes straight onto `X.Y.Z` in small commits, one topic per
   commit series, with the checks of the crates you changed (`cargo fmt`, `cargo clippy -p <crate>
   --all-targets`, `cargo test -p <crate>`). No branch and no pull request per change.
3. **Use a short-lived branch and a pull request against `X.Y.Z` only for what is risky:**
   changes to `.github/workflows/`, to the trust lists in `packaging/` (for example
   `REVIEWED_STABLE_RELEASE_CALLERS`), to release, signing or secrets handling, and anything large
   or experimental that may not land. Merge with a merge commit, then delete the branch, on GitHub and locally.
4. **Check the version branch before a release.** Continuous integration runs on pushes to `main` and
   on pull requests, **not on pushes to version branches**. Start it by hand:
   `gh workflow run ci.yml --ref X.Y.Z`, and read the result with `gh run list --branch X.Y.Z`.
   (A push trigger for version branches would need its own pull request, because it changes
   `.github/workflows/`.)
5. **Cut prereleases from the version branch** (see Releases). Fix what they show with more commits.
6. **Merge the version into `main` with one pull request** `X.Y.Z` → `main` when the version is
   ready. The gate (`ci.yml`) runs on that pull request. Merge with a merge commit and keep `X.Y.Z`.
   `main` is then the latest merged version, not necessarily the tip of the newest version branch.

An older version branch (a fix for `0.19.1` while `0.20.0` is under way) takes fixes the same way, with
its own pull request into `main`; carry the fix to the newer version branches if it applies there too.
A hotfix that must not wait goes on its own short-lived branch with a pull request against `main`.

0.19.1 and its release candidates were cut from `main`, before this model; its final release is too.
The first version branch under this model is `0.20.0`.

## Releases

A prerelease is cut from the version branch: run [`prerelease.yml`](../.github/workflows/prerelease.yml)
with that branch as the ref and a version such as `0.20.0-rc.1`
(`gh workflow run prerelease.yml --ref 0.20.0 -f version=0.20.0-rc.1`). The release tag points at the
branch tip it was built from, so check the branch (step 4) before you start it.
Releases are unsigned (see [`fork-of-figcraft.md`](fork-of-figcraft.md)).

## Agents

An agent commits on the version branch as described and runs the crate checks before it pushes. It
asks before it merges a version into `main`, deletes a branch or starts a release, unless the
maintainer has given a standing permission for that step.

## Deleting

Never delete a version branch or `main`. Delete a `<type>/…` branch only after its pull request is
merged or closed.
