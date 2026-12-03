# Branching in Reißbrett

This is how this fork works. It replaces upstream's habit of branching from and merging into `main`;
everything else in [`AGENTS.md`](../AGENTS.md) (one issue per PR, checks, tests, licences) still holds.
`AGENTS.md` is a verbatim copy of upstream's standard and stays unedited, so the branch rules live here.

## Branches

| Branch | Lives | Purpose |
|---|---|---|
| `X.Y.Z` (for example `0.20.0`) | for good, never deleted | One per version. All work for that version lands here. |
| `main` | for good | The latest: always the same commit as the tip of the newest version branch. |
| `<type>/X.Y.Z/<topic>` (for example `feature/0.20.0/mcp-optimization`) | until merged | One change for one version. Deleted after the merge. |

`<type>` is `feature`, `fix`, `docs`, `ci` or `chore`. `<topic>` is lower case with hyphens.
The type comes first and the version second because git cannot hold both `0.20.0` and
`0.20.0/feature/…` as branches (the first is a file in `refs/heads`, the second needs a directory).

## Working on a version

1. **Start a version.** Branch `X.Y.Z` from `main`, and set its version in the first commit
   (`cargo xtask version set X.Y.Z`). From then on `main` follows that branch.
2. **Branch from the version branch.**
   `git switch -c feature/0.20.0/mcp-optimization 0.20.0`
3. **Open the PR against the version branch**, not against `main`. The gate (`ci.yml`) runs on every PR.
4. **Merge with a merge commit**, then delete the branch, on GitHub and locally:
   `git push origin --delete feature/0.20.0/mcp-optimization && git branch -D feature/0.20.0/mcp-optimization`
5. **Move `main`** if this is the newest version branch: `git push origin 0.20.0:main`. It is a
   fast-forward, so it never creates a commit. Nothing does this automatically yet.

An older version branch (a fix for `0.19.1` while `0.20.0` is under way) takes fixes through the same
steps; carry the fix to the newer version branches with a PR of its own if it applies there too.

## Releases

A prerelease is cut from the version branch: run [`prerelease.yml`](../.github/workflows/prerelease.yml)
with that branch as the ref and a version such as `0.20.0-rc.1`
(`gh workflow run prerelease.yml --ref 0.20.0 -f version=0.20.0-rc.1`). The release tag points at the
branch tip it was built from. Releases are unsigned (see [`fork-of-figcraft.md`](fork-of-figcraft.md)).

## Deleting

Never delete a version branch or `main`. Delete a `<type>/…` branch only after its PR is merged or closed.
