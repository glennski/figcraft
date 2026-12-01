# Accounts, sign-in and the web workspace on figcraft-server

This is the design the account work builds to. It is the contract between the pieces (server,
web client, desktop app, MCP over HTTP); a piece that has to differ changes this file in the same
change. Running the server as it is today: [`server.md`](server.md).

## Goal

`figcraft-server` becomes a product you run in Docker: a sign-in, a web editor that saves straight
into your account (no browser storage, no download dialogs), an OAuth server so AI clients and the
desktop app connect with one confirmation, MCP over HTTP, and the CLI in the same image. The
desktop app, once connected, shows **one** file list, the account's. It keeps a local replica for
offline work and syncs it. Without a connection it works as it does now.

## One port, one router

The hub's port answers WebSockets (as before) and plain HTTP through
`figcraft_collab_net::hub::HttpService` (`crates/collab-net/src/hub/http.rs`). The server's service
lives in `apps/figcraft-server/src/web/`: `mod.rs` holds `WebService` and a router that asks each
handler in turn (`fn handle(&self, ctx, req) -> Option<HttpResponse>`); a feature adds one file and
one line to that chain, so parallel work doesn't collide.

| Handler | Routes |
|---|---|
| `setup` | `GET/POST /setup` (only while there is no account) |
| `login` | `GET/POST /login`, `POST /logout` |
| `api` | `/api/v1/*` (JSON, below) |
| `oauth` | `/.well-known/oauth-*`, `/oauth/*` |
| `mcp` | `/mcp` |
| `assets` | everything else: the web client (`--web-dir`) after sign-in |

Pages are server-rendered HTML with **no JavaScript** (AGENTS.md: apps are Rust only; also what
lets password managers save the form). Everything printed into a page is escaped. State-changing
forms carry a CSRF token: tied to the session once there is one (the SHA-256 of a fixed label and
the session token, so only the cookie's holder can compute it), and, before there is one (`/login`,
`/setup`), the value of a short-lived `figcraft-csrf` cookie sent back as a field (double submit).
A `POST` a browser says came from another site (`Sec-Fetch-Site` other than `same-origin`/`none`)
is refused. Pages set `Content-Security-Policy: default-src 'none'` with the one inline style
sheet pinned by its hash (and `form-action 'self'`, `frame-ancestors 'none'`); the web client's
files get a policy that lets its wasm run (`'wasm-unsafe-eval'`, plus `'unsafe-inline'` scripts,
because trunk's loader is inline). Every response sets `X-Frame-Options: DENY` (except where
embedding is wanted), `Referrer-Policy: no-referrer` and, unless a handler says otherwise,
`Cache-Control: no-store`. The server answers at the root of its host name: its links are
absolute paths (`/login`), so it can't live under a path prefix of another site.

Status: `setup`, `login`, `assets` and `api` are built; `oauth` and `mcp` are not yet.

## Accounts

- `accounts.json` in the data directory (written atomically, owner-readable only):
  `{"accounts": [...]}`, per account an `id` (random, URL-safe), `name`, `email` (unique, compared
  lower-cased), `password` (Argon2id PHC string, default parameters of the `argon2` crate), `created`
  (seconds), `admin: bool`. Passwords are at least 10 characters. The server reloads the file when
  it changes, so `figcraft-server user …` works on a running server.
- Accounts are on when the config has `accounts = true` or a `web_dir`; otherwise the server is
  what it was and none of this exists.
- First start: with no account, every page redirects to `/setup`, which needs the **setup token**
  the server prints to its log at start (like `key`; also kept in `setup.token` in the data
  directory until the first account exists) and creates the first account (admin). No
  open registration; further accounts: `figcraft-server user add|list|remove|passwd`.
- Sign-in attempts are rate-limited per address (10 failures in 15 minutes) and per account (5); a
  wrong password and an unknown email answer identically and do the same work (a hash is verified
  either way). Wrong setup tokens are limited per address too. A locked account stays locked for
  its window even for the right password, so someone who knows an email can make that person wait.

## Credentials

| Credential | Looks like | Carried | Lives |
|---|---|---|---|
| Web session | `fcs_<32 random bytes, base64url>` | cookie `__Host-figcraft` (`HttpOnly; Secure` behind TLS; `SameSite=Lax`; `Path=/`) | 30 days, sliding |
| Access token | `fct_…` | `Authorization: Bearer` | 1 hour |
| Refresh token | `fcr_…` | request body only | 90 days, rotated on use |
| WebSocket ticket | `fcw_…` | the hello's token as `acct.fcw_…` | 60 s, single use |

The cookie is `__Host-figcraft` only when the server knows it is behind TLS (a `wss://`
`public_url`); over plain HTTP, which browsers refuse that prefix on, it is `figcraft` without
`Secure`. Its `Max-Age` is 400 days; the 30 days are the server's: a session is extended to a full
30 days when it is used more than an hour after it was last extended. A credential also stops
working when its account is removed or its password changed (it remembers which password it was
made under), even if that happened through the `user` command in another process. A used refresh
token is gone; presenting an already-rotated one just fails (no family-wide revocation yet). A
refresh keeps the pair's family id, which is what an open connection hangs on (below).

Only SHA-256 hashes of tokens are stored (`sessions.json`: `{"credentials": [...]}`, each with the
hash, kind, account, times and a family id tying an access token to its refresh token); nothing
secret is logged except the setup token, deliberately, until it is used. A browser
can't hand its `HttpOnly` cookie to a WebSocket hello, so a signed-in page asks
`GET /api/v1/ws-ticket` (cookie-authenticated) and sends the ticket. Native clients send their
access token as `acct.fct_…`. The store's `admit` resolves an `acct.` token to an account and
admits it to the files that account owns (full access); a web session's own token is never taken
in a hello.

A ticket remembers what it was made from, its **origin**: the web session, or the family of the
access token. A ticket whose origin was signed out before it is used is refused.

## Files belong to accounts

A file's `meta.json` gets `account: <id>` (absent in files from before, which load unchanged and
behave exactly as they did). A file with an account is admitted only to that account's
credentials (and to share links its owner made, as today; a file made through the API starts with
none); it isn't expired unopened like a file published without the key. Files without an account
keep working unchanged (server key, owner tokens, public mode). `docs/server.md` stays true for
them. A hello for a file that isn't the account's, or isn't there, is refused with the same words
(`this file isn't on the server`), so nobody learns which ids exist.

An admitted connection is known by its origin. The hub asks the store every few seconds (3 s;
`Backend::recheck_every` / `still_valid`, which the server answers for every link, share links
included) whether it still stands: its web session or the access token's refresh token lives and
its account exists with the password the credential was made under, and the file is still there
and still the account's. When it doesn't (signed out, expired, a new password, the account or the
file removed) the connection is closed with the reason and the client doesn't retry; what the
person did stays in their copy. A refresh doesn't end a connection.

Quotas: `max_account_files` (default 1000) per account on top of `max_files`; a file's size and
the free-disk limits are the store's, as for any file (a change over them is refused with the reason
and not kept).

## JSON API (`/api/v1`)

Auth: the session cookie, or a bearer access token (`Authorization: Bearer fct_…`). Every request
signed in by the cookie that isn't a `GET` also needs the `X-CSRF` header (`GET /me` gives its
value as `csrf`), and any cookie-signed request a browser says another site started
(`Sec-Fetch-Site` other than `same-origin`/`none`) is refused. Bodies are JSON
(`Content-Type: application/json`, else `415`). Errors are `{"error": "<code>", "message":
"<text>"}`: `unauthorized` (401, a bearer token also gets `WWW-Authenticate: Bearer
error="invalid_token"`), `forbidden`/`csrf` (403), `not_found` (404; also for another account's
file), `method_not_allowed` (405), `unsupported_media_type` (415), `bad_request` (400),
`invalid_credentials` (401), `invalid_grant` (401), `too_many_attempts` (429), `limit_reached`
(409, the account's file count), `refused` (400, the reason in `message`), `server_error` (500).

| Request | Answer |
|---|---|
| `GET /me` | `{id, name, email, admin, csrf?}` (`csrf`: for the cookie only) |
| `POST /session` `{email, password, client?}` | `{access_token, refresh_token, token_type: "Bearer", expires_in, account: {id, name, email, admin}}` for first-party clients (the desktop app's "server URL + email + password" sign-in). Rate-limited with the sign-in page's counters (10 failures an address, 5 an account in 15 minutes) |
| `POST /session/refresh` `{refresh_token}` | a new pair, as above without `account` (30 failed refreshes an address in 15 minutes lock that address out) |
| `DELETE /session` | `204`; revokes the presented credential (a bearer token ends its whole pair; the cookie's session also clears the cookie) |
| `GET /ws-ticket` | `{ticket, expires_in}` |
| `GET /files` | `[{id, name, bytes, updated, shared}]` of the account, the last changed first |
| `POST /files` `{name?}` | `201` with the new file as above (empty, named `Untitled` without a name); the document is an empty one with a first page the engine opens like any |
| `PATCH /files/{id}` `{name}` | `200`, the file; renames it in the list (the document inside keeps its own name) |
| `DELETE /files/{id}` | `204`; deletes it for good, and whoever is in it is disconnected |

A file's content never goes over this API: clients open its id over the WebSocket like any live
session (snapshot + log, resume, merge).

## OAuth 2.1 and MCP

The server is its own authorization server: metadata at `/.well-known/oauth-authorization-server`
(RFC 8414) and `/.well-known/oauth-protected-resource` (RFC 9728, resource `/mcp`);
`POST /oauth/register` (RFC 7591, public clients only); `GET/POST /oauth/authorize` (needs the
web session, otherwise `/login?next=…`; shows what the client asks for; **authorization code with
PKCE S256 only**; the redirect URI is registered exactly, except loopback URIs
(`http://127.0.0.1:<any port>/…`, RFC 8252) which match on host and path); `POST /oauth/token`
(`authorization_code`, `refresh_token`). Scopes: `files` (list, open and edit the account's
files) and `mcp`. A client registered by the desktop app's name is pre-registered as
`figcraft-desktop` (public, loopback redirect). `/account/connections` lists granted clients and
revokes them.

`POST /mcp` is MCP's Streamable HTTP transport (JSON responses): it needs a bearer token with
scope `mcp`; without one it answers `401` with `WWW-Authenticate: Bearer
resource_metadata="<…/.well-known/oauth-protected-resource>"`, which is how a client such as
Claude finds the sign-in. Tools act on the token's account only (its files), through a headless
engine session that joins the file's live session, so people in the browser see the agent's
edits live. The server's MCP has **no** file-system access (`file.*` commands that name a path are
refused); exports come back as data. (`figcraft-cli mcp` keeps requiring both automation roots.)

## Desktop and web clients

- **Web** (built): the editor is served after sign-in. At start the page asks `GET /api/v1/me` on
  its own origin; an answer that is an account (any other server, or none, answers nothing like
  it) puts the page in account mode, and a page served any other way is what it always was.
  The home screen then starts on **Your files** (name, size, changed), fed by `/api/v1/files`.
  *New file* makes one through the API and opens it; a row opens its file, and its menu renames
  or deletes it (confirmed). Opening a file joins its live session on the page origin's WebSocket
  (`ws(s)://` the same host): the join link is `figcraft://join?server=wss://host/&file=<id>&account=1`,
  which holds no secret, and each connection, a reconnect too, asks `GET /api/v1/ws-ticket` and
  says hello with `acct.<ticket>`. Every edit syncs live; the tab has nothing unsaved once the
  server has what it sent, File ▸ Save only says so (no dialog, no download), and the account's
  files live nowhere in the browser (the crash-recovery copy of unsaved local files stays). A `401`
  from any request, a ticket included, takes the page to `/login?next=<where it was>`.
  Everything the UI does is a registered command: `account.status` and
  `account.files.list|create|open|rename|delete`. The ones that ask the server (all but `open`
  and `status`) run in the app's background, since a page can't wait for `fetch`: a script
  that waits for the answer (the control channel) is told so, and `account.files.list
  {refresh: false}` reads what the page last learned; `account.files.open {id}` joins at once.
  The headless engine (CLI, MCP) has no browser to ask with and says so. A ticket is good once:
  team-library requests, which open their own connection with a link's token, aren't made for
  a file of the account yet.
- **Desktop**: Preferences ▸ Server account. *Connect* opens the browser at `/oauth/authorize`
  (code + PKCE, loopback redirect, client `figcraft-desktop`); if the person is signed in there
  it is one click. *Server URL + email + password* uses `POST /api/v1/session`. Only the refresh
  token is kept (in the settings folder, owner-readable). Commands `account.connect {url}` /
  `account.disconnect` / `account.status` exist in the engine, so automation does the same.
- **One file list**: connected, the home screen shows the account's files only (no *Local* /
  *Online* split). Each open file has a local replica (the engine's recovery folder machinery) so
  it opens fast and edits made offline are sent on reconnect; the collab protocol merges
  operations, so the same account on two devices doesn't need anyone to resolve anything. Opening a
  `.figcraft` from disk offers *Import into your account*. Disconnected: today's behaviour.

## Docker

`packaging/server/Dockerfile` builds the server **and** the web client (`trunk`) into one image
with `figcraft-cli`; `packaging/server/docker-compose.yml` runs it with a data volume and an
optional Caddy for TLS (`--profile tls`). First start prints the setup token to the container log.
How to run it, make accounts and back up: `packaging/server/README.md`.
