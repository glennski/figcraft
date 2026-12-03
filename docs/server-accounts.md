# Accounts, sign-in and the web workspace on reissbrett-server

This is the design the account work builds to. It is the contract between the pieces (server,
web client, desktop app, MCP over HTTP); a piece that has to differ changes this file in the same
change. Running the server as it is today: [`server.md`](server.md).

## Goal

`reissbrett-server` becomes a product you run in Docker: a sign-in, a web editor that saves straight
into your account (no browser storage, no download dialogs), an OAuth server so AI clients and the
desktop app connect with one confirmation, MCP over HTTP, and the CLI in the same image. The
desktop app, once connected, shows **one** file list, the account's. It keeps a local replica for
offline work and syncs it. Without a connection it works as it does now.

## One port, one router

The hub's port answers WebSockets (as before) and plain HTTP through
`reissbrett_collab_net::hub::HttpService` (`crates/collab-net/src/hub/http.rs`). The server's service
lives in `apps/reissbrett-server/src/web/`: `mod.rs` holds `WebService` and a router that asks each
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
`/setup`), the value of a short-lived `reissbrett-csrf` cookie sent back as a field (double submit).
A `POST` a browser says came from another site (`Sec-Fetch-Site` other than `same-origin`/`none`)
is refused. Pages set `Content-Security-Policy: default-src 'none'` with the one inline style
sheet pinned by its hash (and `img-src 'self'`, which a browser applies to the page icon, `form-action 'self'`, `frame-ancestors 'none'`); the web client's
files get a policy that lets its wasm run (`'wasm-unsafe-eval'`, plus `'unsafe-inline'` scripts,
because trunk's loader is inline). Every response sets `X-Frame-Options: DENY` (except where
embedding is wanted), `Referrer-Policy: no-referrer` and, unless a handler says otherwise,
`Cache-Control: no-store`. The server answers at the root of its host name: its links are
absolute paths (`/login`), so it can't live under a path prefix of another site.

**The look.** Every page is one card on a page-coloured background, the wordmark above its title, in
the app's colours: Tailwind gray neutrals and the cyan signature colour, mapped as the app maps them
(`crates/ui-egui/src/theme.rs`): light is white and gray-100 with gray-900 text, cyan-600 buttons under
gray-950 ink and cyan-700 links and focus ring; dark is gray-800 and gray-900 with gray-50 text and cyan-400
buttons under gray-950 ink. The page follows `prefers-color-scheme`. The values live in one place,
`apps/reissbrett-server/src/web/theme.rs` (`LIGHT` and `DARK`), which generates the CSS custom
properties; the rules only ever say `var(--name)`. A test measures the pairs (text 4.5:1, outlines,
focus ring and logo 3:1) so a changed value that stops reading fails there. The style sheet is
that file's, system fonts only (a page can't load a font under the policy), 16 px gutters, controls at
least 44 px high; errors and notes carry a mark (a circled "!" or "i") besides their colour, links stay
underlined and the focus ring is 3 px. The wordmark is the inline SVG of `docs/reissbrett_brand`, drawn
in `currentColor` so the one copy is dark ink on a light page and bright ink on a dark one, with an
accessible name. The product's name, as pages say it, is `PRODUCT_NAME` in the same file.
`GET /favicon.svg` serves the app icon without a session (public, cached for a day, its own policy);
the pages link it.

Status: all of it is built: `setup`, `login`, `assets`, `api`, `oauth` and `mcp`.

## Accounts

- `accounts.json` in the data directory (written atomically, owner-readable only):
  `{"accounts": [...]}`, per account an `id` (random, URL-safe), `name`, `email` (unique, compared
  lower-cased), `password` (Argon2id PHC string, default parameters of the `argon2` crate), `created`
  (seconds), `admin: bool`. Passwords are at least 10 characters. The server reloads the file when
  it changes, so `reissbrett-server user …` works on a running server.
- Accounts are on when the config has `accounts = true` or a `web_dir`; otherwise the server is
  what it was and none of this exists.
- First start: with no account, every page redirects to `/setup`, which needs the **setup token**
  the server prints to its log at start (like `key`; also kept in `setup.token` in the data
  directory until the first account exists) and creates the first account (admin). No
  open registration; further accounts: `reissbrett-server user add|list|remove|passwd`.
- Sign-in attempts are rate-limited per address (10 failures in 15 minutes) and per account (5); a
  wrong password and an unknown email answer identically and do the same work (a hash is verified
  either way). Wrong setup tokens are limited per address too. A locked account stays locked for
  its window even for the right password, so someone who knows an email can make that person wait.

## Credentials

| Credential | Looks like | Carried | Lives |
|---|---|---|---|
| Web session | `fcs_<32 random bytes, base64url>` | cookie `__Host-reissbrett` (`HttpOnly; Secure` behind TLS; `SameSite=Lax`; `Path=/`) | 30 days, sliding |
| Access token | `fct_…` | `Authorization: Bearer` | 1 hour |
| Refresh token | `fcr_…` | request body only | 90 days, rotated on use |
| WebSocket ticket | `fcw_…` | the hello's token as `acct.fcw_…` | 60 s, single use |
| MCP session token | `fca_…` | the hello's token, as it is, in the join link of the server's own MCP sessions | 24 h, good at every reconnect |
| Authorization code | `fcc_…` | the redirect's query, then the token request | 60 s, single use, in memory |

The cookie is `__Host-reissbrett` only when the server knows it is behind TLS (a `wss://`
`public_url`); over plain HTTP, which browsers refuse that prefix on, it is `reissbrett` without
`Secure`. Its `Max-Age` is 400 days; the 30 days are the server's: a session is extended to a full
30 days when it is used more than an hour after it was last extended. A credential also stops
working when its account is removed or its password changed (it remembers which password it was
made under), even if that happened through the `user` command in another process. A used refresh
token is gone; presenting an already-rotated one just fails (no family-wide revocation yet). A
refresh keeps the pair's family id, which is what an open connection hangs on (below), and leaves
the tickets and MCP session tokens made from it alone. (A *code* presented twice does end the
family it made: see OAuth below.)

Only SHA-256 hashes of tokens are stored (`sessions.json`: `{"credentials": [...]}`, each with the
hash, kind, account, times and a family id tying an access token to its refresh token); nothing
secret is logged except the setup token, deliberately, until it is used. A browser
can't hand its `HttpOnly` cookie to a WebSocket hello, so a signed-in page asks
`GET /api/v1/ws-ticket` (cookie-authenticated) and sends the ticket. Native clients send their
access token as `acct.fct_…` (only one with the scope `files`). The store's `admit` resolves an
`acct.` token to an account and admits it to the files that account owns (full access); a web
session's own token is never taken in a hello. The server's own MCP sessions (below) say hello with
an `fca_` token, which a join link can carry (a link's token has no `.`, so no `acct.` prefix) and
which the hub takes without the prefix.

A ticket remembers what it was made from, its **origin**: the web session, or the family of the
access token. A ticket whose origin was signed out before it is used is refused. An `fca_` token
has the family of the access token of its MCP session as its origin, and ends with it.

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

Auth: the session cookie (every scope), or a bearer access token (`Authorization: Bearer fct_…`)
with the scope `files` (any other token gets `403 insufficient_scope`; only `DELETE /session`,
which ends the presented credential, takes a token of any scope). Every request
signed in by the cookie that isn't a `GET` also needs the `X-CSRF` header (`GET /me` gives its
value as `csrf`), and any cookie-signed request a browser says another site started
(`Sec-Fetch-Site` other than `same-origin`/`none`) is refused. Bodies are JSON
(`Content-Type: application/json`, else `415`). Errors are `{"error": "<code>", "message":
"<text>"}`: `unauthorized` (401, a bearer token also gets `WWW-Authenticate: Bearer
error="invalid_token"`), `forbidden`/`csrf`/`insufficient_scope` (403), `not_found` (404; also for another account's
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
| `POST /files?name=…` with `Content-Type: application/vnd.figcraft.snapshot` | `201`, the new file: the body is `reissbrett_collab::message::encode` of a document's snapshot (the changes that build it), which the server checks as it does a published file and keeps as the file's first state **with its ids as they are**: how the desktop app puts a file from the computer, or one made offline, in the account. The only request whose body may be larger than 1 MiB (up to the server's file limit) |
| `PATCH /files/{id}` `{name}` | `200`, the file; renames it in the list (the document inside keeps its own name) |
| `DELETE /files/{id}` | `204`; deletes it for good, and whoever is in it is disconnected |

A file's content never goes over this API: clients open its id over the WebSocket like any live
session (snapshot + log, resume, merge).

## OAuth 2.1 and MCP

The server is its own authorization server (`web/oauth.rs`). Where it says it is: with a
`public_url` that, always; without one the request's `Host` is repeated only when it names this
machine (`localhost`, a loopback address, the address it listens on), otherwise the listen address
is. A client can't make the server put another site's name in a document or a challenge.

| Endpoint | What it does |
|---|---|
| `GET /.well-known/oauth-authorization-server` | RFC 8414 metadata: issuer, `authorization_endpoint`, `token_endpoint`, `registration_endpoint`, scopes `files mcp`, response type `code`, grants `authorization_code` and `refresh_token`, auth method `none`, challenge method `S256`, `authorization_response_iss_parameter_supported` |
| `GET /.well-known/oauth-protected-resource` (also `…/mcp`) | RFC 9728 metadata: `resource` is `<base>/mcp`, `authorization_servers`, `scopes_supported` `["mcp"]`, bearer in the header |
| `POST /oauth/register` | RFC 7591, JSON, **public clients only** (`token_endpoint_auth_method` absent or `none`). One to five redirect URIs (at most 512 bytes each): `https`, or `http` to `localhost`, `127.0.0.1` or `[::1]`; no user information, no fragment. A name (100 characters, whitespace collapsed), scopes, grant and response types it can have. 10 registrations per address per 15 minutes (only kept ones count); at most 500 clients are kept in `oauth-clients.json` (the oldest client nobody holds a credential for makes room, else `503`) |
| `GET/POST /oauth/authorize` | needs the web session, else `303 /login?next=<the whole request>`. Checks the client, the redirect URI (exact; a loopback URI matches on host, path and query, any port), `response_type=code`, `code_challenge` with `S256` only, scopes the client may have (none asked: all of them), `resource` (when sent: this server's `/mcp` or base). A client or redirect that doesn't check out is told to the person on a page, never redirected to; any other error goes to the client (`error`, `state`, `iss`). The consent page names the client, the account, what each scope means and where the browser goes back to; *Allow*/*Deny* post the same fields with the session's CSRF value. Its CSP lets the form end only at `self` and the client's own origin (a redirect after a form is checked against `form-action`), and it can't be framed |
| `POST /oauth/device_authorization` | RFC 8628, form-encoded `client_id` and `scope`: for programs with no browser. Only the pre-registered client `reissbrett-cli` may use it (`unauthorized_client` for any other). Answers `{device_code, user_code (BCDF-GHJK), verification_uri, verification_uri_complete, expires_in: 600, interval: 5}`. 20 requests per address per 15 minutes |
| `GET/POST /oauth/device` | the page where the person types the user code (needs the web session, else `303 /login?next=…`; `?user_code=` goes straight to the consent page), sees the app and its scopes, and presses *Allow* or *Deny* (CSRF as for `/oauth/authorize`). 10 wrong codes per address per 15 minutes, then `429` |
| `POST /oauth/token` | form-encoded, errors as RFC 6749 JSON. `authorization_code`: code, `client_id`, `redirect_uri` (as authorized), `code_verifier` (43 to 128 characters). `refresh_token`: the token, `client_id` (the one it was made for), optionally the same `scope`. `urn:ietf:params:oauth:grant-type:device_code`: `device_code`, `client_id`; answers `authorization_pending` (asking again soon after is `slow_down`), `access_denied`, `expired_token`, or the token pair once, with the person's answer given at once (waiting codes live in memory for 10 minutes). Any client secret or `Authorization` header is `invalid_client`. 30 failures per address per 15 minutes, then `429` |
| `GET /account/connections`, `POST /account/connections/revoke` | the apps the signed-in account allowed (one line per client, with its scopes) and a *Revoke* per client: its access and refresh tokens end and its MCP sessions close |

A code (`fcc_…`) is single use, lives 60 seconds, is kept in memory (hash only) and is bound to
client, redirect URI, challenge, account and scope. It is used up the first time it is presented,
whatever comes of it; presented again it ends the tokens it made (`invalid_grant`). Access tokens
last an hour and refresh tokens 90 days, rotated on use; each credential carries the scopes it was
granted (`files`: list, open and edit the account's files; `mcp`: use `/mcp`) and the client it
was made for; a credential without scopes (first-party, from before them) is all of them. The desktop
app's client `reissbrett-desktop` is built in: redirects `http://127.0.0.1/callback`,
`http://[::1]/callback` and `http://localhost/callback` on any port. There is no revocation endpoint
(RFC 7009): *Connected apps* is how access ends. `POST` from a browser that says it came from another
site is refused by the router, so browser-resident clients can't use the token or registration
endpoints (there is no CORS on them; the metadata documents allow any origin).

`POST /mcp` is MCP's Streamable HTTP transport with JSON answers (`web/mcp.rs`): it needs a
bearer token with scope `mcp`; without one it answers `401` with `WWW-Authenticate: Bearer
resource_metadata="<base>/.well-known/oauth-protected-resource"` (plus `error="invalid_token"` for
a token that is wrong, ran out or was revoked), and `403` `insufficient_scope` for a token without
`mcp`. Tools act on the token's account only, through a headless engine session (one per MCP
workspace, on a thread of its own: one for each account and OAuth client, not for each connection) that joins the file's live session, so people in the browser see
the agent's edits live. The server's MCP has **no** file-system access: its session runs with an
empty set of automation roots (every path is refused, every network is off) and the one server it
may join is this one; `open_file` takes a file id, `save_file` and `sync_mappings` don't exist, and
exports come back as data. (`reissbrett-cli mcp` keeps requiring both automation roots; `reissbrett-cli mcp --server` is a stdio bridge to this endpoint with the CLI's own sign-in, see [cli.md](cli.md), and `reissbrett-cli files render|export|run` work on a file of the account through the same live join.)
Limits: 1 MiB a request, 24 MiB an answer, 240 requests a minute per token, four workspaces per
account (the least recently used makes room), 64 in all, 30 idle minutes, 120 seconds to answer.
`Mcp-Session-Id` is made by `initialize` and repeated on answers, but never required: a request
without it, or with one the server doesn't know, reaches the app's workspace. A request
with an `Origin` that isn't the server's is `403` (rebinding), `Accept` must allow
`application/json`, `Content-Type` must be `application/json`, an `MCP-Protocol-Version` must be one
`reissbrett-mcp` supports; `GET` is `405`; `DELETE` is answered `204` and leaves the workspace to its idle end.

**Where files come from.** The MCP tools list, create and open files through
`web::mcp::AccountFiles` (`list(account)`, `create(account, name)`, `link(account, file, local,
hello)`). `start` gives them `StoreFiles`: the server's own store, the same files `/api/v1/files`
lists (by the `account` of each file's `meta.json`) made through the same `create_account_file`
(so `max_account_files` applies). (`start_with` in tests stands in for it with fakes.) `open_file`
checks the id against `list` of the token's account before asking for a link, and `link` checks
once more, so another account's file is the same refusal as one that doesn't exist, and the hub
checks the file's owner a third time when it admits the hello. The link is a `ws://` invite to this
server with the MCP session's own hello token: `ws://<local>/?file=<id>&token=fca_…`.

An MCP session is bound to the access token's family (what a refresh keeps): it has a hello token
of its own made when it starts (`Accounts::agent_token`), good for 24 hours and again at every
reconnect, so a session whose WebSocket dropped (a network change, a server restart) resumes
where it was; a ticket (single use) couldn't. Everything ends together when the app's access does,
whichever way it ends: *Revoke* on the connected apps page, `DELETE /api/v1/session` with the
token, a new password for the account, the account removed. The next MCP request is `401`; the
session's thread and its engine session are dropped at the next MCP request of anyone (no timer);
and the hub closes its WebSocket within the recheck time (3 s) and refuses its hello token from
then on. A session older than 24 hours cannot reconnect (its `fca_` token has run out): the agent
starts a new session.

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
  `account.files.list|create|open|rename|delete` (the desktop app answers them too, from its own
  connection; `account.files.import`, `account.sync.status` and `account.sync.run` are the desktop's). The ones that ask the server (all but `open`
  and `status`) run in the app's background, since a page can't wait for `fetch`: a script
  that waits for the answer (the control channel) is told so, and `account.files.list
  {refresh: false}` reads what the page last learned; `account.files.open {id}` joins at once.
  The headless engine (CLI) has no browser to ask with and says so (the server's MCP sessions
  don't need to: they join with their own token, above). A ticket is good once: team-library
  requests, which open their own connection with a link's token, aren't made for a file of the
  account yet.
- **Desktop**: Preferences ▸ Server account. *Connect* opens the browser at `/oauth/authorize`
  (code + PKCE, loopback redirect, client `reissbrett-desktop`); if the person is signed in there
  it is one click. *Server URL + email + password* uses `POST /api/v1/session`. Only the refresh
  token is kept (in the settings folder, owner-readable). Commands `account.connect {url}` /
  `account.disconnect` / `account.status` exist in the engine, so automation does the same.
- **Command line**: `reissbrett-cli login SERVER` signs in with a device code (`POST
  /oauth/device_authorization`, the person confirms at `/oauth/device`, client `reissbrett-cli`), for
  places with no browser, such as the server's own container; see [`cli.md`](cli.md#login-server-logout-whoami-files-listcreate).
  Built: see [`connect-account.md`](connect-account.md). The client is tested against this server,
  not a stand-in (`desktop_client_tests.rs`: password sign-in, the browser flow with a person's
  browser played by the test, a restart that renews with a rotated refresh token, the file list,
  sign-out, and the sign-in ended at the server). What the client does where this file was
  silent, which the server must therefore accept (and does):
  - The loopback redirect URI is `http://127.0.0.1:<port>/callback`; the authorize request carries
    `response_type=code`, `client_id=reissbrett-desktop`, `scope=files mcp`, `state` and the S256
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
- **One file list** (built; [`unified-files.md`](unified-files.md) is the design and what it can and
  can't promise): connected, the home screen shows the account's files only (no *Local* / *Online*
  split), each with how it stands (synced, syncing, offline, changes waiting, not uploaded yet). A file
  that is open also exists as a **copy** in the settings folder (`replicas/<server>/<account>/<file>/`:
  the file as the server confirmed it, as it is here, and the client the app was), written as it is
  edited. It opens from the copy at once and joins the session as that client with a fresh access token
  (`acct.<token>`, made for each connection, so a reconnect after an hour is fine); what was done
  meanwhile merges when the server answers (the three-way merge of "Try again"). The files requests are
  the desktop client's (`Accounts::files_request`: list, create, rename, delete and the snapshot upload
  above). New files made without the server are drafts uploaded when it is back; File ▸ Open becomes
  *Import a file from this computer…*. Disconnect keeps the copies; removing them is its own confirmed
  step and never drops work the server hasn't got without a further yes. Not connected: today's
  behaviour.

## Docker

`packaging/server/Dockerfile` builds the server **and** the web client (`trunk`) into one image
with `reissbrett-cli`. Two compose files run it, with the same project name and data volume
(`reissbrett-data`) but not the same service names:

- `docker-compose.yml` builds from a checkout (`docker compose up -d --build`): service
  `reissbrett`, optional Caddy as profile `tls` with `Caddyfile.docker` (`REISSBRETT_HOST`).
- `docker-compose.release.yml` is the template of the release (`package-compose.sh` fills in the
  image, version and clone URL and zips it with `.env.example`, a `Caddyfile` and a README):
  service `reissbrett-server` pulling `ghcr.io/storytold/figcraft-server:<version>`, optional Caddy
  as profile `caddy`. Don't switch from one to the other on a running install without
  `docker compose down` first (the services have different names).

First start prints the setup token to the container log. How to run it, make accounts and back
up: `packaging/server/README.md` (from a checkout) or the README in the release's zip.
