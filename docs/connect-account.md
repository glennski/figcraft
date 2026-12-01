# Connect to a server account

The desktop app can connect to a `figcraft-server` that has accounts
([`server-accounts.md`](server-accounts.md) is the design; [`server.md`](server.md) runs the
server). Connecting is the first step towards the account's files in the app; for now it signs in,
keeps the sign-in and lists the account's files for the parts that follow.

## In the app

**Preferences ▸ Server account**:

1. Type the server's address (`figcraft.example.com`, `figcraft.example.com:8443` or
   `https://figcraft.example.com`). A bare name is `https`, except this computer (`localhost`,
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
session on the server and forgets the sign-in here.

An address that starts with `http://` works, with a warning in words: the password and the files
travel unencrypted. Use it for a server on your own machine or network only.

## What is kept

Only the **refresh token**, the server address and the name and email shown in the state line, in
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
- `account.disconnect`: signs out, and gives up a browser sign-in that is still waiting.

While automation roots confine a session (`figcraft-cli mcp`), commands don't reach the network
and neither do these.

## What the app sends

| When | Request |
|---|---|
| Password sign-in | `POST /api/v1/session {email, password, client}` |
| Browser sign-in | the browser at `GET /oauth/authorize?response_type=code&client_id=figcraft-desktop&redirect_uri=http://127.0.0.1:<port>/callback&scope=files mcp&state=…&code_challenge=…&code_challenge_method=S256`; then `POST /oauth/token` (form-encoded: `grant_type=authorization_code`, `code`, `redirect_uri`, `client_id`, `code_verifier`), and `GET /api/v1/me` for the name |
| Keeping the sign-in | `POST /api/v1/session/refresh {refresh_token}` when the access token has run out (or the server refused it), once at a time |
| Status line, file list | `GET /api/v1/me`, `GET /api/v1/files` (the count after a sign-in is the first) |
| Disconnect | `DELETE /api/v1/session` |

The browser flow is OAuth 2.1 for a native app (RFC 8252, RFC 7636): the redirect goes to a
listener the app opens on `127.0.0.1` at a port the system picks. It takes one request, the one
with this sign-in's random `state`; another path, another method, a missing or wrong `state` or an
oversize request is answered and ignored, and the listener is gone after the first good callback.
The PKCE verifier is 256 random bits and never leaves the app but in the token request. The app
follows no redirect (a sign-in must not travel to an address you didn't type), reads at most 1 MiB
of an answer and gives each request 15 seconds.

## In code

`figcraft_collab_net::account` (`crates/collab-net/src/account.rs`): `Accounts` (cloneable, shared
by the threads that need it; `NetLink::with_accounts` installs one), `ServerUrl`, `RemoteFile`.
`Accounts::files()` lists the account's files and `Accounts::access_token()` gives a fresh access
token and the server for opening a file over the live protocol; the file list in the app builds on
those. The engine reaches it through `NetRequest::Account` like the other server requests, so
nothing below the L6 crates knows a token.
