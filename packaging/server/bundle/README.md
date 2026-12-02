# Reißbrett server in Docker

Reißbrett server @VERSION@: accounts, the web editor and the collaboration server in one container,
with its files in a Docker volume.

You need Docker with the Compose plugin (`docker compose version`) on a machine you control.

## Start

```sh
cp .env.example .env          # pins the version to run
docker compose up -d
docker compose logs reissbrett-server
```

The first start prints a **setup token** in the log. Open the server in a browser, go to `/setup`
(for example `http://localhost:47900/setup`), enter the token and create the first account. After
that, `/setup` is closed and you sign in at the server's address with that account. The desktop app
and AI clients connect with the same address and account.

The image is `@IMAGE@:@VERSION@`. If your registry shows it as private, sign in first with
`docker login ghcr.io`.

## HTTPS with Caddy

Anything outside your own machine should use HTTPS. `Caddyfile` is a sample for the Caddy service
in `docker-compose.yml`: put your host name in it (its DNS record must point at this machine, ports
80 and 443 open), then start Caddy with the server:

```sh
docker compose --profile caddy up -d
```

Caddy gets and renews the certificate itself. If you already run another reverse proxy, point it at
the server's port 47900 and ignore `Caddyfile`.

## Back up

Everything lives in the data volume (`/data` in the container). Stop the server for a consistent
copy, archive the volume, start it again:

```sh
docker compose stop reissbrett-server
docker run --rm --volumes-from "$(docker compose ps -aq reissbrett-server)" -v "$PWD":/backup alpine \
  tar -czf /backup/reissbrett-data.tar.gz -C /data .
docker compose start reissbrett-server
```

Keep copies off this machine, and test a restore. They hold your files and the accounts.

## Upgrade

Change `REISSBRETT_VERSION` in `.env` to the new release, then:

```sh
docker compose pull
docker compose up -d
```

Take a backup first. To go back, set the old version again.

## Build it yourself

If you would rather not pull the image, `docker-compose.yml` has a commented `build:` section that
builds the same version from the source on GitHub (`@GIT_URL@#v@VERSION@`). Switch the comments
around and run `docker compose up -d --build`. The first build takes a while.

## More

Settings, the account and sign-in design and everything the server can do: `docs/server.md` and
`docs/server-accounts.md` in the repository. Reißbrett is MIT OR Apache-2.0; see `LICENSE-MIT` and
`LICENSE-APACHE`.
