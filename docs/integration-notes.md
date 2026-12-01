# Integration notes: accounts, OAuth/MCP, desktop sign-in, theme, logos, release packaging

What a maintainer should know about how these branches were combined (`integration/reissbrett`).
The design stays in [`server-accounts.md`](server-accounts.md); this lists decisions and gaps.

## Decisions

- **One credential model.** A refresh keeps the pair's family (an open connection hangs on it) and
  leaves tickets and MCP session tokens made from it alone. `Granted` carries the family.
- **MCP sessions join with their own hello token** (`fca_…`, 24 h, reusable), not a ticket, so a
  session whose WebSocket dropped can reconnect. A join link's token can't contain a `.`, so the
  hub also takes `fca_` without the `acct.` prefix. A session older than 24 h can't reconnect: the
  agent starts a new one.
- **Scopes.** `/api/v1` needs `files` for a bearer token (a web session is every scope); the hub
  admits an access token in a hello only with `files`. An MCP-only token reaches the files only
  through the MCP tools.
- **Engine names.** The page's files API is `FilesReq`/`FilesReply`/`NetRequest::AccountFiles`/
  `LiveLink::account_files`; the desktop's sign-in keeps `AccountReq`/`NetRequest::Account`. The
  desktop's view of its sign-in is `live.server_account`. `account.status` is one command for both
  (`signedIn` and `connected` in either answer).
- **collab-net.** `account.rs` is the desktop client; the browser build's JSON reading is
  `account_api.rs`.

## Not built / not checked

- The desktop app counts and lists the account's files (`Accounts::files`) but has no "Your files"
  home and `account.files.*` are refused outside the browser build; opening a file with the
  access token (`acct.<token>`) works at the server (tested), the app doesn't do it yet.
- The server-rendered pages (sign-in, setup, consent, connected apps) have their own blue-on-black
  styling, not the gray/cyan theme of the editor.
- The editor's new strings are English only (AGENTS.md rule 16); in a German browser the sidebar
  shows German beside them.
- The Docker image, the release workflow and `trunk build` were not run here (no registry, no
  GitHub runner); `package-compose.sh`, `docker compose config`, actionlint and shellcheck were.
  The release compose (service `figcraft-server`, profile `caddy`) and the source compose
  (service `figcraft`, profile `tls`) differ in names by design of their branches; both are
  documented in `server-accounts.md`.
- `fig_font_names_tests::an_imported_file_finds_installed_families_by_their_other_names` fails in a
  full `cargo test -p figcraft-engine` run (it passes alone) on the base commit too, with
  `craft-fonts` available.
- Engine tests that need the font set (`board_code*`, `board_mindmap*`, `dev::codegen`,
  `fig_font_names`) fail without `craft-fonts` (13 to 14 failures reported before the fonts were
  fetched); with `CRAFT_FONTS_DIR` set only the test above is left.
