# figcraft-server in Docker

The image holds `figcraft-server`, `figcraft-cli` and the web editor. People sign in with an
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
docker compose -f packaging/server/docker-compose.yml logs figcraft | grep "no account yet"
```

Open the address in that line, enter the token, and make the first account (the administrator).
More accounts are made on the command line, inside the running container (no shell is needed:
the binary is run directly, and `-it` lets it ask for the password without showing it):

```sh
docker compose -f packaging/server/docker-compose.yml exec -it figcraft \
  /usr/local/bin/figcraft-server --config /etc/figcraft-server/server.toml user add ada@example.com --name Ada --admin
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
FIGCRAFT_HOST=figcraft.example.com
FIGCRAFT_SERVER_PUBLIC_URL=wss://figcraft.example.com/
EOF
docker compose -f packaging/server/docker-compose.yml --profile tls up -d --build
```

`public_url` starting with `wss://` is what makes the session cookie `Secure`. The server answers
at the root of its host name (sign-in, editor and WebSocket share the port), so give it a name of
its own. Any other proxy works too (see [`Caddyfile`](Caddyfile), [`nginx.conf`](nginx.conf)):
forward everything, keep the `Host` header and WebSocket upgrades, and set `trusted_proxy` to the
proxy's address.

## Settings

Every key of [`docs/server.md`](../../docs/server.md#configuration) is a `FIGCRAFT_SERVER_*`
environment variable (add them under `environment:` in the compose file, or to `.env` and pass
them through). The image's own `server.toml` sets `listen`, `data` and `web_dir`; mount your own
over `/etc/figcraft-server/server.toml` to change that. A file **without** `web_dir` (and without
`accounts = true`) runs the plain collaboration server of before: no accounts, no sign-in, no web
client.

## Backups

Everything is in the `figcraft-data` volume: accounts, sessions, files, links and the server key.
Copy it while the server is stopped (a plain copy of a running server can catch a file between its
snapshot and its log):

```sh
docker compose -f packaging/server/docker-compose.yml stop figcraft
docker run --rm -v figcraft-server_figcraft-data:/data:ro -v "$PWD":/backup busybox \
  tar -C /data -czf /backup/figcraft-data-$(date +%F).tar.gz .
docker compose -f packaging/server/docker-compose.yml start figcraft
```

(The volume is named after the compose project, `figcraft-server_figcraft-data` when it is run
from this folder's parent as above; `docker volume ls` shows it.) The archive holds the password
hashes, the session hashes and the **server key**: keep it as private as the server. To restore,
stop the server, unpack into the volume and start it.

## Upgrading

```sh
git pull
docker compose -f packaging/server/docker-compose.yml up -d --build
```

The volume keeps everything; apps reconnect on their own.
