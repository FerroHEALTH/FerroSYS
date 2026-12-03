#!/usr/bin/env bash
# SPDX-FileCopyrightText: Cadasto B.V.
# SPDX-License-Identifier: BUSL-1.1
# Fetches what cargo-deny reads, once, with a bounded retry, so the checks
# after it run with `--offline` and a transient refusal of the RustSec
# advisory database clone fails only this step.
#
# `cargo deny fetch all` fetches the advisory databases deny.toml names (the
# RustSec database by default), the crates.io index entries the yanked check
# reads, the crates of the graph and the std-replacement data
# (`cargo deny fetch --help`, cargo-deny 0.20). With `--offline`, cargo-deny
# "will also not fetch advisory databases" and Cargo "will restrict itself to
# crates that are downloaded locally" (cargo-deny book, Common options,
# `--offline`). The attempt count and the delays are our own design: no
# specification governs them.
#
# A fetch that still fails after the last attempt exits 1 naming the fetch,
# so no check reads a missing or stale database as a clean audit.
#
# Usage: scripts/checks/deny-fetch.sh   (no arguments)
# DENY_FETCH_ATTEMPTS sets the attempts (default 4) and DENY_FETCH_DELAY the
# first delay in seconds (default 15), which doubles after each failure.
set -euo pipefail

# shellcheck source=scripts/lib/guard-args.sh
. "$(dirname "$0")/../lib/guard-args.sh"
guard_no_args "$@"
cd "$(dirname "$0")/../.."

cargo deny --version >/dev/null 2>&1 || {
  echo "deny-fetch: cargo-deny is required (cargo install cargo-deny)" >&2
  exit 2
}

attempts="${DENY_FETCH_ATTEMPTS:-4}"
delay="${DENY_FETCH_DELAY:-15}"
[[ "$attempts" =~ ^[1-9][0-9]*$ && "$delay" =~ ^[0-9]+$ ]] || {
  echo "deny-fetch: DENY_FETCH_ATTEMPTS must be a positive integer and DENY_FETCH_DELAY a whole number of seconds" >&2
  exit 2
}

for ((attempt = 1; attempt <= attempts; attempt++)); do
  if cargo deny fetch all; then
    echo "ok: cargo-deny fetched the advisory database, the index and the crates (attempt $attempt of $attempts)"
    exit 0
  fi
  if ((attempt < attempts)); then
    echo "deny-fetch: attempt $attempt of $attempts failed; retrying in ${delay}s" >&2
    sleep "$delay"
    delay=$((delay * 2))
  fi
done

echo "::error::deny-fetch: cargo-deny could not fetch the RustSec advisory database, the index or the crates in $attempts attempts; no advisory check ran, so this is no audit result." >&2
exit 1
