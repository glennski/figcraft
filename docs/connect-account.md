# Connect to a server account

The desktop app can connect to a `reissbrett-server` that has accounts
([`server-accounts.md`](server-accounts.md) is the design; [`server.md`](server.md) runs the
server). Connected, the account's files are the app's files: **one list**, each with a copy on this
computer that is kept in step ([`unified-files.md`](unified-files.md)). Connecting signs in, keeps the
sign-in, and turns the home screen into that list.

## In the app

**Preferences ▸ Server account**:

1. Type the server's address (`reissbrett.example.com`, `reissbrett.example.com:8443` or
   `https://reissbrett.example.com`). A bare name is `https`, except this computer (`localhost`,
   `127.0.0.1`), which is `http`, so a server started for a try-out needs no certificate. A path,
   query or fragment in the address is dropped; a name and password in it are refused.
2. **Connect with browser** opens your browser at the server's `/oauth/authorize`. Sign in there if
   you aren't, confirm once, and the page says you can close it; the app is signed in. The wait ends
   after five minutes, or at **Cancel**.
3. Or fold open **Use email and password instead**, enter them and **Sign in**. The password is sent
   once to `POST /api/v1/session` and then dropped from the form and from memory; it is never kept.

The line under the heading says the state: *Not connected*, *Waiting for you to confirm in the
browser…*, *Signed in as Ada (ada@example.com) on https://…*, or *Couldn't connect: <why>*. It is a
live region: a screen reader reads a change wherever the keyboard is. **Disconnect** ends the
session on the server and forgets the sign-in here; **the copies of your files stay on this computer**,
so signing in again is instant, and when some hold changes the server doesn't have it says which and
asks first (they are sent when you sign in to the same account again). **Sign out and remove local
copies…** is a separate, confirmed step that also removes the copies; files with changes the server
doesn't have are named, and removing those needs one more confirmation.

An address that starts with `http://` works, with a warning in words: the password and the files
travel unencrypted. Use it for a server on your own machine or network only.

## What is kept

Only the **refresh token**, the server address, the account's id (it names the folder of its copies)
and the name and email shown in the state line, in
`account.json` in the settings folder (the same folder as the preferences), readable by you alone
on macOS, Linux and FreeBSD (on Windows the settings folder is already in your profile). The access
token (an hour) lives in memory and is renewed with the refresh token; each renewal replaces the
refresh token on disk with the new one the server sends. Nothing else is written: no password, no
access token, no authorization code. The preferences file doesn't hold any of it.

If the server says the sign-in is over (it expired after 90 days, was revoked in
`/account/connections`, or a newer sign-in used the refresh token), the app forgets it and the state
line asks you to connect again. A server that can't be reached doesn't sign you out.

Nothing a token or a password is in is logged or put in a command's result, a summary, the
journal of commands or `Debug` output.

## Commands

Automation does what the panel does (`docs/control-protocol.md`, `docs/mcp.md`):

- `account.connect {url, email?, password?}`: with `email` and `password`, signs in with them and
  answers with who it is. Without them it is the browser flow, which waits for a person at the
  browser: only the **Connect with browser** button starts that. Any other caller gets
  `requested: "ui"` (the app shows Preferences at the account with the address filled in when a
  person's action asked; the control channel and MCP drop requests for dialogs), so a script never
  opens a browser or blocks the window.
- `account.status {refresh?}`: `{connected, server, name, email, files, plainHttp, connecting,
  problem}`; `refresh: true` asks the server (and renews an expired sign-in), otherwise nothing
  leaves the computer.
- `account.disconnect {removeLocalCopies?, confirm?, discardUnsent?}`: signs out, and gives up a
  browser sign-in that is still waiting. The copies of the account's files stay unless
  `removeLocalCopies` (which needs `confirm: true`, and is refused while a file holds changes the
  server doesn't have, unless `discardUnsent: true`); the answer says how many files still hold
  changes (`unsent`).
- The account's files: `account.files.list | create | open | rename | delete | import`,
  `account.sync.status`, `account.sync.run` ([`unified-files.md`](unified-files.md)).

While automation roots confine a session (`reissbrett-cli mcp`), commands don't reach the network
and neither do these.

## What the app sends

| When | Request |
|---|---|
| Password sign-in | `POST /api/v1/session {email, password, client}` |
| Browser sign-in | the browser at `GET /oauth/authorize?response_type=code&client_id=reissbrett-desktop&redirect_uri=http://127.0.0.1:<port>/callback&scope=files mcp&state=…&code_challenge=…&code_challenge_method=S256`; then `POST /oauth/token` (form-encoded: `grant_type=authorization_code`, `code`, `redirect_uri`, `client_id`, `code_verifier`), and `GET /api/v1/me` for the name |
| Keeping the sign-in | `POST /api/v1/session/refresh {refresh_token}` when the access token has run out (or the server refused it), once at a time |
| Status line, file list | `GET /api/v1/me`, `GET /api/v1/files` (the count after a sign-in is the first; the home screen asks again every 45 seconds, every 8 while the server can't be reached) |
| New, rename, delete, import | `POST /api/v1/files {name}`, `PATCH /api/v1/files/{id} {name}`, `DELETE /api/v1/files/{id}`, `POST /api/v1/files?name=…` with a document snapshot (`application/vnd.figcraft.snapshot`) |
| Opening a file | the WebSocket, hello token `acct.<access token>`, made fresh for each connection (a reconnect too); the token is only ever sent to the server the app is signed in to |
| Disconnect | `DELETE /api/v1/session` |

The browser flow is OAuth 2.1 for a native app (RFC 8252, RFC 7636): the redirect goes to a
listener the app opens on `127.0.0.1` at a port the system picks. It takes one request, the one
with this sign-in's random `state`; another path, another method, a missing or wrong `state` or an
oversize request is answered and ignored, and the listener is gone after the first good callback.
The PKCE verifier is 256 random bits and never leaves the app but in the token request. The app
follows no redirect (a sign-in must not travel to an address you didn't type), reads at most 1 MiB
of an answer and gives each request 15 seconds.

## In code

`reissbrett_collab_net::account` (`crates/collab-net/src/account.rs`): `Accounts` (cloneable, shared
by the threads that need it; `NetLink::with_accounts` installs one), `ServerUrl`, `RemoteFile`.
`Accounts::files()` lists the account's files, `Accounts::files_request` does the engine's files
requests (list, create, rename, delete, import), `Accounts::access_token()` gives a fresh access token
and `Accounts::token_source` is what a joining connection asks for the hello token each time it
connects. The engine reaches it through `NetRequest::Account` / `NetRequest::AccountFiles` like the
other server requests, so nothing below the L6 crates knows a token. The copies of the files are
`reissbrett_collab_net::replicas::FileReplicas`, behind the engine's `ReplicaStore` trait.
