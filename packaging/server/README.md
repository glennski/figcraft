# reissbrett-server in Docker

The image holds `reissbrett-server`, `reissbrett-cli` and the web editor. People sign in with an
account, the editor saves into it, and desktop apps and AI clients connect to the same server
(the design: [`docs/server-accounts.md`](../../docs/server-accounts.md); the server itself:
[`docs/server.md`](../../docs/server.md)).

## Run it

From the repository root (or this folder):

```sh
docker compose -f packaging/server/docker-compose.yml up -d --build
```

The first build compiles the web client and the server, which takes a while. The server then
listens on `127.0.0.1:47900` of the host.

### The first account

While there is no account, every page leads to `/setup`, which needs the **setup token** the server
prints to its log when it starts (it is also kept in `setup.token` in the data volume until used):

```sh
docker compose -f packaging/server/docker-compose.yml logs reissbrett | grep "no account yet"
```

Open the address in that line, enter the token, and make the first account (the administrator).
More accounts are made on the command line, inside the running container (no shell is needed:
the binary is run directly, and `-it` lets it ask for the password without showing it):

```sh
docker compose -f packaging/server/docker-compose.yml exec -it reissbrett \
  /usr/local/bin/reissbrett-server --config /etc/reissbrett-server/server.toml user add ada@example.com --name Ada --admin
```

`user list`, `user passwd EMAIL` and `user remove EMAIL` work the same way. A script gives the
password on standard input with `--password-stdin` (`-T` instead of `-it`); it is never an
argument. A new password or a removed account ends that person's sessions.

### TLS

Put a TLS proxy in front before anyone reaches it over the internet: the sign-in sends passwords.
The compose file has an optional Caddy that gets and renews a certificate by itself. Point a DNS
name at the machine, then:

```sh
cat > packaging/server/.env <<'EOF'
REISSBRETT_HOST=reissbrett.example.com
REISSBRETT_SERVER_PUBLIC_URL=wss://reissbrett.example.com/
EOF
docker compose -f packaging/server/docker-compose.yml --profile tls up -d --build
```

`public_url` starting with `wss://` is what makes the session cookie `Secure`. The server answers
at the root of its host name (sign-in, editor and WebSocket share the port), so give it a name of
its own. Any other proxy works too (see [`Caddyfile`](Caddyfile), [`nginx.conf`](nginx.conf)):
forward everything, keep the `Host` header and WebSocket upgrades, and set `trusted_proxy` to the
proxy's address.

## Settings

Every key of [`docs/server.md`](../../docs/server.md#configuration) is a `REISSBRETT_SERVER_*`
environment variable (add them under `environment:` in the compose file, or to `.env` and pass
them through). The image's own `server.toml` sets `listen`, `data` and `web_dir`; mount your own
over `/etc/reissbrett-server/server.toml` to change that. A file **without** `web_dir` (and without
`accounts = true`) runs the plain collaboration server of before: no accounts, no sign-in, no web
client.

## The command line in the container

The image has `reissbrett-cli`. It signs in to the server it sits next to like any other app, with
a code you confirm in a browser (any device will do), so nothing needs a password or a token on the
command line:

```sh
docker exec -it -e REISSBRETT_CLI_ACCOUNT_FILE=/data/cli-account.json reissbrett \
  reissbrett-cli login http://127.0.0.1:47900
docker exec -e REISSBRETT_CLI_ACCOUNT_FILE=/data/cli-account.json reissbrett reissbrett-cli files list
```

With the sign-in the container's CLI works on the files of the account without a window: `files list|create`,
`files render|export FILE --out …` (written inside the container: mount a folder or use `docker cp`) and
`files run FILE SCRIPT`, which edits the file live on the server, so the browser shows it at once.

Open the address it prints in your browser, sign in, check the code and press *Allow*. The app is
listed under *Connected apps* in your account, where you can end it. The sign-in is kept in the
`/data` volume (the container's user can't write elsewhere); see [`docs/cli.md`](../../docs/cli.md).

## Backups

Everything is in the `reissbrett-data` volume: accounts, sessions, files, links and the server key.
Copy it while the server is stopped (a plain copy of a running server can catch a file between its
snapshot and its log):

```sh
docker compose -f packaging/server/docker-compose.yml stop reissbrett
docker run --rm -v reissbrett-server_reissbrett-data:/data:ro -v "$PWD":/backup busybox \
  tar -C /data -czf /backup/reissbrett-data-$(date +%F).tar.gz .
docker compose -f packaging/server/docker-compose.yml start reissbrett
```

(The volume is named after the compose project, `reissbrett-server_reissbrett-data` when it is run
from this folder's parent as above; `docker volume ls` shows it.) The archive holds the password
hashes, the session hashes and the **server key**: keep it as private as the server. To restore,
stop the server, unpack into the volume and start it.

## Upgrading

```sh
git pull
docker compose -f packaging/server/docker-compose.yml up -d --build
```

The volume keeps everything; apps reconnect on their own.
