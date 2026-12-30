---
title: Configuration
description: The environment variables austeris reads.
---

Every variable is prefixed `AUSTERIS_`, and no binary reads a `.env` file:
whatever starts the process owns its environment. A stray `.env` in a working
directory must not change how a deployment behaves.

## Every service

| Variable | Default | Meaning |
| --- | --- | --- |
| `AUSTERIS_DATABASE_URL` | — | PostgreSQL connection string. Required by a service that owns a schema; the gateway runs without it. |
| `AUSTERIS_BIND` | `0.0.0.0:8080` | Address this process serves HTTP on - the gateway's, when it runs every service. |
| `AUSTERIS_GRPC_BIND` | `0.0.0.0:9090` | Address a service run on its own serves gRPC to its peers on. Never publish this port. Ignored by `austeris serve` running every service, which binds loopback ports of its own. |
| `AUSTERIS_MAX_CONNECTIONS` | `5` | Pooled connections, per service. Several services share one PostgreSQL, so each takes a small slice - in one process as in several. |
| `AUSTERIS_ACQUIRE_TIMEOUT_SECS` | `30` | How long a request waits for a free connection. |
| `RUST_LOG` | `austeris=info,tower_http=info,warn` | Log filter. |

## Every service in one process

| Variable | Default | Meaning |
| --- | --- | --- |
| `AUSTERIS_DEMO` | `false` | `true` fills an empty installation with a made-up household before starting. Refused when any real person has an account, and refused by a service run on its own - see [Demo](/austeris/reference/demo/). |
| `AUSTERIS_BACKUP_DIR` | unset | The folder a copy of the books is kept in every day, and before an upgrade changes them - see [Copies and restoring](/austeris/reference/backup/). Unset, none are kept. The install file sets it to `/backups`. Read by `austeris backup` too, as where to put a copy when it is not told. |
| `AUSTERIS_BACKUP_KEEP` | `14` | How many daily copies stay. The first of each of the last twelve months stays beyond them. |

## The gateway, run on its own

| Variable | Default | Meaning |
| --- | --- | --- |
| `AUSTERIS_IDENTITY_ADDR` | `http://identity:8080` | Where to forward `/api/v1/auth/...`. |
| `AUSTERIS_IDENTITY_GRPC_ADDR` | `http://identity:9090` | Where to validate sessions. |
| `AUSTERIS_LEDGER_ADDR` | `http://ledger:8080` | Where to forward `/api/v1/ledger/...`. |
| `AUSTERIS_MARKET_ADDR` | `http://market:8080` | Where to forward `/api/v1/market/...`. |
| `AUSTERIS_IMPORTS_ADDR` | `http://imports:8080` | Where to forward `/api/v1/imports/...`. |
| `AUSTERIS_PORTFOLIO_ADDR` | `http://portfolio:8080` | Where to forward `/api/v1/portfolio/...`. |

Every routed service has a pair, `AUSTERIS_<SERVICE>_ADDR` and
`AUSTERIS_<SERVICE>_GRPC_ADDR`, so one service can be run outside compose while
the rest stay in it. The defaults are the compose service names, which is what
a container per service uses. A gateway running in the same process as the
services reads none of them: it knows where it put them.

## identity

| Variable | Default | Meaning |
| --- | --- | --- |
| `AUSTERIS_FIRST_USER` | `owner@austeris.local` | The address the first account is created under, on an installation that has none. |
| `AUSTERIS_SECURE_COOKIES` | unset | Set to `true` to mark session cookies `Secure`. Leave it off on plain HTTP, or the browser drops every session cookie and sign-in fails with nothing saying why. |

## market

| Variable | Default | Meaning |
| --- | --- | --- |
| `AUSTERIS_CMC_API_KEY` | unset | CoinMarketCap key. Without it that price source is switched off: the service starts, says so once, and serves whatever prices are already stored. |

## imports

A module: on unless switched off, and then not started at all - see
[Imports](/austeris/reference/imports/).

| Variable | Default | Meaning |
| --- | --- | --- |
| `AUSTERIS_IMPORTS` | `on` | `off` switches the module off: it is not started, its paths answer `module.switched_off`, and the web interface does not offer it. Read by the process running it and by the gateway. |
| `AUSTERIS_INBOX` | unset | The folder receipts are taken in from, every half minute: `<inbox>/<sign-in address>/`, and `<inbox>/<sign-in address>/<account>/` for receipts paid from that account. Unset, no folder is watched. The compose files set it to `/inbox`. |

Exchange slips are read by Tesseract when it is on the `PATH` - the image carries
it, with English and Spanish. Without it the module starts, says so once, and
answers a photo with `slip.ocr_unavailable`.

## portfolio

A module: on unless switched off, and then not started at all - see
[Portfolio](/austeris/reference/portfolio/).

| Variable | Default | Meaning |
| --- | --- | --- |
| `AUSTERIS_PORTFOLIO` | `on` | `off` switches the module off: it is not started, its paths answer `module.switched_off`, and the web interface does not offer it. Read by the process running it and by the gateway. The entries its trades booked stay in the books, still kept by it: switched on again, it changes them as before. |

## The CLI

| Variable | Default | Meaning |
| --- | --- | --- |
| `AUSTERIS_URL` | `http://127.0.0.1:8084` | Which installation `austeris add`, `austeris import`, `austeris summary` and `austeris login` talk to. Read by the CLI, never by a service. |
| `AUSTERIS_SUMMARY_DIR` | - | The folder `austeris summary --md` writes its `YYYY-MM.md` notes into - a vault's, say - when `--to` does not name one. Read by the CLI, never by a service. |

## The compose files

Read by compose from `.env`, not by any binary:

| Variable | Default | Meaning |
| --- | --- | --- |
| `COMPOSE_PROFILES` | - | `single` for every service in one container, `split` for a container per service. The install file starts nothing but the database without one of them; `--profile split` on the command line wins over `.env`. |
| `POSTGRES_PASSWORD` | - | The database password, required by the install file. Generate it: `openssl rand -hex 24`. |
| `AUSTERIS_VERSION` | `latest` | Which published image to run. Pin it: an unattended `pull` should not follow `latest`. |
| `AUSTERIS_PORT` | `8084` | The published port - the only one. |
| `AUSTERIS_INBOX_DIR` | `./inbox` | The folder on the host that is the container's `/inbox`. |
| `AUSTERIS_INBOX_GID` | `1000` | The group that owns that folder, which the container joins so it can move each file it has read: 1000 is the first user of a Raspberry Pi or a Linux desktop. `stat -c %g inbox` says which it is. |
| `AUSTERIS_BACKUPS` | `backups` | Where the container's `/backups` is: a volume of that name, or a folder on the host - `./backups` - writable by the group above. |
| `AUSTERIS_DB_PORT` | `5434` | Development file only: where PostgreSQL is published for a developer's own tools. |
