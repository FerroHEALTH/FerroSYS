#!/usr/bin/env bash
# SPDX-FileCopyrightText: Cadasto B.V.
# SPDX-License-Identifier: BUSL-1.1
# Starts the test PostgreSQL over verified TLS. A development CA made here
# signs a certificate for localhost alone; a one-shot init container copies
# the certificate, its key and a hostssl-only pg_hba.conf into a volume owned
# by the server's user, and the server starts with TLS 1.3 as its minimum
# (PostgreSQL 19 documentation, section 19.9, and section 20.1 for hostssl).
# Every connection the family ships verifies the server (no specification
# governs this: our own design, after the family rule on database traffic).
#
# Usage: IMAGE=<postgres image@digest> start.sh
# Writes FERROHEALTH_PERF_TEST_DATABASE_URL to $GITHUB_ENV.
set -euo pipefail

: "${IMAGE:?IMAGE names the PostgreSQL image}"
dir="${RUNNER_TEMP:?}/postgres-tls"
mkdir -p "$dir"
cd "$dir"

openssl req -x509 -newkey ec -pkeyopt ec_paramgen_curve:P-256 -nodes -days 2 \
  -subj "/CN=FerroSYS CI PostgreSQL CA" -keyout ca.key -out ca.crt \
  -addext "basicConstraints=critical,CA:TRUE" \
  -addext "keyUsage=critical,keyCertSign,cRLSign" 2> /dev/null
openssl req -new -newkey ec -pkeyopt ec_paramgen_curve:P-256 -nodes \
  -subj "/CN=localhost" -keyout server.key -out server.csr 2> /dev/null
printf '%s\n' \
  "subjectAltName=DNS:localhost" \
  "basicConstraints=critical,CA:FALSE" \
  "keyUsage=critical,digitalSignature" \
  "extendedKeyUsage=serverAuth" > server.ext
openssl x509 -req -in server.csr -CA ca.crt -CAkey ca.key -CAcreateserial \
  -days 2 -extfile server.ext -out server.crt 2> /dev/null
printf '%s\n' "local all all trust" "hostssl all all all trust" > pg_hba.conf
rm -f ca.key server.csr

docker volume create postgres-tls > /dev/null
docker run --rm -v "$dir:/src:ro" -v postgres-tls:/tls --entrypoint sh "$IMAGE" -c \
  'cp /src/server.crt /src/server.key /src/pg_hba.conf /tls/ && chown postgres:postgres /tls/* && chmod 600 /tls/server.key'
docker run -d --name postgres-tls -p 5432:5432 -e POSTGRES_HOST_AUTH_METHOD=trust \
  -v postgres-tls:/tls:ro "$IMAGE" \
  -c ssl=on -c ssl_cert_file=/tls/server.crt -c ssl_key_file=/tls/server.key \
  -c ssl_min_protocol_version=TLSv1.3 -c hba_file=/tls/pg_hba.conf > /dev/null
timeout 120 bash -c 'until docker exec postgres-tls pg_isready -q -U postgres -h 127.0.0.1; do sleep 1; done'

echo "FERROHEALTH_PERF_TEST_DATABASE_URL=postgres://postgres@localhost:5432/postgres?sslmode=verify-full&sslrootcert=$dir/ca.crt" >> "${GITHUB_ENV:?}"
