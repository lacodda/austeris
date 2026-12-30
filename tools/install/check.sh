#!/usr/bin/env bash
# Installs austeris the way the guide says to, in an empty folder, and uses it.
#
# The install file and the guide are what a stranger has. This follows them
# literally - the same .env, the same commands - against an image that is not
# published yet, and then does what somebody would do next: signs in with the
# password from the log, looks at the first screen, takes a copy, puts it back,
# asks the doctor. Once in each of the two shapes.
#
#   ./tools/install/check.sh <image>
#
# It wants Docker, and a machine with nothing of austeris on it: the containers
# and volumes it makes are removed at the end.
set -euo pipefail

image=${1:?which image to check: ./tools/install/check.sh ghcr.io/lacodda/austeris:0.20.0}
here="$(cd "$(dirname "$0")/../.." && pwd)"
port=${AUSTERIS_PORT:-8084}
at="http://127.0.0.1:$port"

if docker volume inspect austeris-check_db-data >/dev/null 2>&1; then
    echo "a check is running here, or one was cut short: docker compose -p austeris-check down -v" >&2
    exit 1
fi

folder=$(mktemp -d)
cd "$folder"
export COMPOSE_PROJECT_NAME=austeris-check

finish() {
    local code=$?
    if [ "$code" -ne 0 ]; then
        docker compose --profile single --profile split ps --all || true
        docker compose --profile single --profile split logs --tail 60 || true
    fi
    docker compose --profile single --profile split down --volumes --remove-orphans >/dev/null 2>&1 || true
    # What a container made in a folder of ours belongs to its user.
    docker run --rm --user 0 --entrypoint rm -v "$folder:/it" "$image" -rf /it/inbox /it/backups >/dev/null 2>&1 || true
    rm -rf "$folder"
    exit "$code"
}
trap finish EXIT

say() { printf '\n== %s\n' "$*"; }

# An answer that is not what it should be is worth seeing whole.
expect() {
    local what=$1 wanted=$2 got=$3
    if ! grep -Eq "$wanted" <<<"$got"; then
        printf '%s: wanted /%s/, got:\n%s\n' "$what" "$wanted" "$got" >&2
        exit 1
    fi
    echo "$what: as it should be"
}

say "The guide's four lines"
cp "$here/docker-compose.install.yml" docker-compose.yml
printf 'COMPOSE_PROFILES=single\nPOSTGRES_PASSWORD=%s\n' "$(openssl rand -hex 24)" > .env
chmod 600 .env
# The image under check stands in for the published one.
docker tag "$image" ghcr.io/lacodda/austeris:check
printf 'AUSTERIS_VERSION=check\nAUSTERIS_PORT=%s\n' "$port" >> .env
docker compose up -d --wait --wait-timeout 180

say "Signing in with what the log says"
log=$(docker compose logs --no-log-prefix austeris)
email=$(sed -n 's/^ *email: *//p' <<<"$log" | head -1)
password=$(sed -n 's/^ *password: *//p' <<<"$log" | head -1)
sign_in() {
    curl -fsS -c jar -X POST "$at/api/v1/auth/login" -H 'Content-Type: application/json' \
        -d "{\"email\":\"$email\",\"password\":\"$password\"}"
}
expect "the sign-in" '"status":"ok"' "$(sign_in)"

say "The first thing recorded, and the first screen"
curl -fsS -b jar -X POST "$at/api/v1/ledger/accounts" -H 'Content-Type: application/json' \
    -d '{"name":"Wallet","kind":"cash","currency":"EUR","opening_balance":"120.50"}' >/dev/null
first_screen() {
    expect "the web interface" '<div id="root"' "$(curl -fsS "$at/")"
    expect "the balances" 'Wallet' "$(curl -fsS -b jar "$at/api/v1/ledger/balances")"
    expect "the dashboard" '120\.5' "$(curl -fsS -b jar "$at/api/v1/dashboard")"
    expect "the services" '"name":"dashboard","ready":true' "$(curl -fsS "$at/api/v1/installation")"
}
first_screen

say "A copy, off the machine and back"
docker compose exec -T austeris austeris backup
docker compose exec -T austeris austeris backup - > austeris.jsonl.gz
expect "the copy" 'Wallet' "$(gunzip -c austeris.jsonl.gz)"
expect "the day's copy" 'austeris-[0-9-]+\.jsonl\.gz' "$(docker compose exec -T austeris ls /backups)"
if docker compose run --rm -T austeris restore --replace - < austeris.jsonl.gz; then
    echo "it was put back under a running austeris" >&2
    exit 1
fi
docker compose stop austeris
docker compose run --rm -T austeris restore --replace - < austeris.jsonl.gz
docker compose up -d --wait --wait-timeout 180
expect "signing in again" '"status":"ok"' "$(sign_in)"
first_screen

say "What the doctor says"
docker compose exec -T austeris austeris doctor
report=$(docker compose exec -T austeris austeris doctor --report -)
if grep -Eq "$email|postgres://|/backups|EUR" <<<"$report"; then
    printf 'the report says whose it is:\n%s\n' "$report" >&2
    exit 1
fi

say "A container per service, on the same books"
docker compose down
docker compose --profile split up -d --wait --wait-timeout 180
expect "signing in" '"status":"ok"' "$(sign_in)"
first_screen
docker compose --profile split run --rm backup backup
docker compose --profile split exec -T backup austeris doctor

say "It installs, and it works"
