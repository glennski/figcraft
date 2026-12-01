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
forms carry a CSRF token tied to the session. Every page sets `Content-Security-Policy:
default-src 'self'` (the client's wasm needs `'wasm-unsafe-eval'`), `X-Frame-Options: DENY` (except where
embedding is wanted), `Referrer-Policy: no-referrer`.

## Accounts

- `accounts.json` in the data directory (written atomically, owner-readable only): per account an
  `id` (random, URL-safe), `name`, `email` (unique, compared lower-cased), `password` (Argon2id
  PHC string), `created`, `admin: bool`.
- First start: with no account, every page redirects to `/setup`, which needs the **setup token**
  the server prints to its log at start (like `key`) and creates the first account (admin). No
  open registration; further accounts: `figcraft-server user add|list|remove|passwd`.
- Sign-in attempts are rate-limited per address and per account; a wrong password and an unknown
  email answer identically and take the same time.

## Credentials

| Credential | Looks like | Carried | Lives |
|---|---|---|---|
| Web session | `fcs_<32 random bytes, base64url>` | cookie `__Host-figcraft` (`HttpOnly; Secure` behind TLS; `SameSite=Lax`; `Path=/`) | 30 days, sliding |
| Access token | `fct_…` | `Authorization: Bearer` | 1 hour |
| Refresh token | `fcr_…` | request body only | 90 days, rotated on use |
| WebSocket ticket | `fcw_…` | the hello's token as `acct.fcw_…` | 60 s, single use |

Only SHA-256 hashes of tokens are stored (`sessions.json`); nothing secret is logged. A browser
can't hand its `HttpOnly` cookie to a WebSocket hello, so a signed-in page asks
`GET /api/v1/ws-ticket` (cookie-authenticated) and sends the ticket. Native clients send their
access token as `acct.fct_…`. The store's `admit` resolves an `acct.` token to an account and
admits it to the files that account owns (full access).

## Files belong to accounts

A file's metadata gets `account: Option<id>`; a file with an account is admitted only to that
account's tokens (and to share links the owner made, as today). Files without one keep working
unchanged (server key, owner tokens, public mode). `docs/server.md` stays true for them.

## JSON API (`/api/v1`)

Auth: session cookie or bearer access token (cookie-authenticated `POST`/`DELETE` also need the
`X-CSRF` header). Errors are `{"error": "<code>", "message": "<text>"}`.

| Request | Answer |
|---|---|
| `GET /me` | `{id, name, email, admin}` |
| `POST /session` `{email, password, client?}` | `{access_token, refresh_token, expires_in, account}` for first-party clients (the desktop app's "server URL + email + password" sign-in) |
| `POST /session/refresh` `{refresh_token}` | a new pair |
| `DELETE /session` | revokes the presented credential |
| `GET /ws-ticket` | `{ticket, expires_in}` |
| `GET /files` | `[{id, name, bytes, updated, shared}]` of the account |
| `POST /files` `{name}` | creates an empty file: `{id}` |
| `PATCH /files/{id}` `{name}` / `DELETE /files/{id}` | rename / remove |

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

- **Web**: the editor is served after sign-in. It lists the account's files on its home screen,
  opens one over the WebSocket with a ticket, and every edit is live-synced: no save dialog.
- **Desktop**: Preferences ▸ Server account. *Connect* opens the browser at `/oauth/authorize`
  (code + PKCE, loopback redirect, client `figcraft-desktop`); if the person is signed in there
  it is one click. *Server URL + email + password* uses `POST /api/v1/session`. Only the refresh
  token is kept (in the settings folder, owner-readable). Commands `account.connect {url}` /
  `account.disconnect` / `account.status` exist in the engine, so automation does the same.
  Built: see [`connect-account.md`](connect-account.md). What the client does where this file was
  silent, which the server must therefore accept:
  - The loopback redirect URI is `http://127.0.0.1:<port>/callback`; the authorize request carries
    `response_type=code`, `client_id=figcraft-desktop`, `scope=files mcp`, `state` and the S256
    `code_challenge`.
  - `POST /oauth/token` is **form-encoded** (RFC 6749): `grant_type=authorization_code`, `code`,
    `redirect_uri`, `client_id`, `code_verifier`. Its answer needs `access_token`, `refresh_token`
    (the app keeps no sign-in without one) and `expires_in`; it doesn't need to name the account
    (the app asks `GET /api/v1/me`).
  - The refresh token the token endpoint issues is renewed at `POST /api/v1/session/refresh
    {refresh_token}` like the one `POST /api/v1/session` issues: one refresh credential, rotated on
    use. A `400`, `401` or `403` there ends the sign-in on the desktop; anything else (or no answer)
    leaves it for later.
  - Any `401` on a bearer request makes the app renew once and repeat the request.
  - `GET /api/v1/files` entries: `id` (string), `name`, `bytes`, `updated` (seconds since 1970, a
    number or numeric string; absent is fine), `shared` (bool).
  - Redirects are never followed (`3xx` is an error that says to use the final address): a server
    behind an `http` to `https` redirect is addressed as `https://…`.
  - `account.connect {url}` without credentials, from automation, only *requests* the window: the
    browser flow is started by the Connect button (it waits for a person), so scripts get
    `requested: "ui"`; `account.connect {url, email, password}` signs in at once.
- **One file list**: connected, the home screen shows the account's files only (no *Local* /
  *Online* split). Each open file has a local replica (the engine's recovery folder machinery) so
  it opens fast and edits made offline are sent on reconnect; the collab protocol merges
  operations, so the same account on two devices doesn't need anyone to resolve anything. Opening a
  `.figcraft` from disk offers *Import into your account*. Disconnected: today's behaviour.

## Docker

`packaging/server/Dockerfile` builds the server **and** the web client (`trunk`) into one image
with `figcraft-cli`; `packaging/server/docker-compose.yml` runs it with a data volume and an
optional Caddy for TLS. First start prints the setup token to the container log.
