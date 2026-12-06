#!/usr/bin/env bash
# SPDX-FileCopyrightText: Cadasto B.V.
# SPDX-License-Identifier: BUSL-1.1
#
# The SemVer judge of the published crates (.claude/rules/crates-publishing.md,
# #349), after FerroBRIDGE's scripts/checks/semver.sh: cargo-semver-checks
# compares the public API of each crate with its newest release on crates.io
# and refuses a break that the version in the manifest does not answer with a
# minor bump while the crate is 0.x (0.x.y to 0.(x+1).0), the Cargo SemVer
# rules of https://doc.rust-lang.org/cargo/reference/semver.html. The judge
# runs every lint (`--release-type patch`) and names the level the change
# needs; the step from the release must reach it, and a version equal to the
# release answers a change that needs none. Each crate
# is judged twice: on the judge's default feature heuristic, and with
# --only-explicit-features (no default features), which is what a product
# built with `default-features = false` compiles against. A crate that
# declares no feature builds one API either way and is judged once. A public
# dependency (scripts/lib/public-deps.sh) moved to another compatibility line
# breaks the crate where the judge cannot see it, so it needs the next minor
# at patch 0. No specification governs where the judge runs: our own design.
# CI runs it on every pull request and in the merge queue, and the release
# plan over the crate a tag releases.
#
#   semver.sh [<crate>...]   judge the named crates, or every crate past
#                            0.0.0
#   semver.sh --changed <base>
#                            judge every crate past 0.0.0 when the change
#                            from <base> to HEAD reaches a crate, and
#                            nothing otherwise
#   semver.sh --pin          print the cargo-semver-checks version pinned in
#                            docs/VERSIONS.md, which CI installs
#   semver.sh --self-test    run the step level, summary reading, step
#                            verdict and public dependency verdict over
#                            fixtures, with no judge and no network
#
# A change that reaches no crate leaves every public API as it is on its
# base, so judging it would only judge the base: a pull request opened
# before a release and checked after it would be refused for the release's
# own changes. A change reaches the crates when it touches crates/, the
# workspace manifest or lock, the toolchain, the pin or this judge; it then
# judges every crate, since one crate's change can reach another's API
# through a re-export. A crate at 0.0.0, or with no release on crates.io, has
# nothing to compare with and is named as left out.
#
# The installed cargo-semver-checks must be the pinned version. Exit 1 when
# a crate's version does not answer its change, or the judge could not judge
# it (named apart from a break), 2 on a usage or setup error.
set -euo pipefail
root="$(cd "$(dirname "$0")/../.." && pwd)"
cd "$root"
# shellcheck disable=SC1091 # shellcheck is not run with -x; the library is checked on its own
. scripts/lib/public-deps.sh

usage() {
  echo "usage: semver.sh [<crate>...] | --changed <base> | --pin | --self-test" >&2
  exit 2
}

# The level of the step from $1 to $2 as cargo-semver-checks names it under
# The Cargo Book's rule: major when the left-most non-zero component moves,
# minor when the next one does, patch otherwise, and none for no step.
step_level() {
  local from="$1" to="$2" a1 a2 a3 b1 b2 b3
  IFS=. read -r a1 a2 a3 <<<"$from"
  IFS=. read -r b1 b2 b3 <<<"$to"
  if [[ "$a1" != "$b1" ]]; then
    echo major
  elif [[ "$a2" != "$b2" ]]; then
    if [[ "$b1" == 0 ]]; then echo major; else echo minor; fi
  elif [[ "$a3" != "$b3" ]]; then
    if [[ "$b1" == 0 ]] && [[ "$b2" == 0 ]]; then
      echo major
    elif [[ "$b1" == 0 ]]; then
      echo minor
    else
      echo patch
    fi
  else
    echo none
  fi
}

# The order of a level: a patch step answers what needs none.
rank() {
  case "$1" in
    none | patch) echo 0 ;;
    minor) echo 1 ;;
    major) echo 2 ;;
    *) return 1 ;;
  esac
}

# The level the judge's output on stdin says the change needs (none, minor or
# major); empty when it printed no summary. The judge runs with
# `--release-type patch`, so its summary names the highest level a failed lint
# requires: a run classified by the version step alone skips every lint the
# step answers, and a minor step on 0.x skips them all.
judged_level() {
  awk '
    { gsub(/\033\[[0-9;]*m/, "") }
    $1 == "Summary" {
      if ($0 ~ /requires new major version/) level = "major"
      else if ($0 ~ /requires new minor version/) level = "minor"
      else level = "none"
    }
    END { if (level != "") print level }
  '
}

# The verdict on crate $1 stepping from $2 to $3 when the judge found the
# change needs level $4: the step must reach that level.
step_verdict() {
  local crate="$1" previous="$2" current="$3" needed="$4" step
  step="$(step_level "$previous" "$current")"
  if [[ "$(rank "$needed")" -gt "$(rank "$step")" ]]; then
    echo "::error::semver: $crate $previous -> $current is a $step-level step and its change needs $needed; a breaking change bumps the minor while the crate is 0.x (.claude/rules/crates-publishing.md)." >&2
    return 1
  fi
  echo "semver: $crate $previous -> $current is a $step-level step; its change needs $needed"
}

# The verdict on the public dependencies of crate $1 at $2 against its release
# $3, whose normal dependencies the crates.io document $4 lists, read with the
# manifests of the working directory. A public dependency on another line
# breaks the crate where the judge cannot see it: it needs the next minor, at
# patch 0.
dependency_verdict() {
  local crate="$1" current="$2" previous="$3" release="$4" declared moved
  declared="$(declared_public < "crates/$crate/Cargo.toml")"
  moved="$(moved_lines \
    "$(jq -r '.dependencies[] | select(.kind == "normal") | "\(.crate_id) \(.req)"' "$release" | public_lines "$declared")" \
    "$(manifest_requirements Cargo.toml "crates/$crate/Cargo.toml" | public_lines "$declared")")"
  [[ -n "$moved" ]] || return 0
  if answers_move "$previous" "$current"; then
    echo "semver: $crate leaves its line for its public dependencies ($moved)"
    return 0
  fi
  echo "::error::semver: $crate moves from $previous to $current while a public dependency moves to another compatibility line ($moved); that breaks its consumers, so it takes the next minor at patch 0 (.claude/rules/crates-publishing.md)." >&2
  return 1
}

# Each case writes a one-crate workspace whose crate declares rustls and axum
# public, and a crates.io dependency document of its release.
self_test() {
  local tmp failures=0
  tmp="$(mktemp -d)"
  trap 'rm -rf "$tmp"' RETURN
  mkdir -p "$tmp/crates/demo"
  # The tree requiring ferrohealth-demo on $1, serde on $2, rustls on $3 and
  # axum on $4; the release required 0.4.0, 1.0.0, 0.23.0 and 0.8.0.
  tree() {
    printf '[workspace]\nmembers = ["crates/demo"]\n\n[workspace.dependencies]\nrustls = { version = "%s", default-features = false }\n' "$3" > "$tmp/Cargo.toml"
    printf '[package]\nname = "demo"\n\n[package.metadata.ferrohealth]\npublic-dependencies = ["rustls", "axum"]\n\n[dependencies]\nferrohealth-demo = "%s"\nserde = "%s"\nrustls.workspace = true\naxum = { version = "%s", default-features = false }\n' "$1" "$2" "$4" > "$tmp/crates/demo/Cargo.toml"
  }
  printf '%s' '{"dependencies": [
    {"crate_id": "ferrohealth-demo", "req": "^0.4.0", "kind": "normal"},
    {"crate_id": "serde", "req": "^1.0.0", "kind": "normal"},
    {"crate_id": "rustls", "req": "^0.23.0", "kind": "normal"},
    {"crate_id": "axum", "req": "^0.8.0", "kind": "normal"},
    {"crate_id": "tokio", "req": "^1.0.0", "kind": "dev"}]}' > "$tmp/release.json"
  expect() {
    local want="$1" label="$2" got=0
    shift 2
    (cd "$tmp" && dependency_verdict demo "$@" "$tmp/release.json" > /dev/null 2>&1) || got=1
    if [[ "$got" -ne "$want" ]]; then
      echo "semver: self-test: $label: exit $got, wanted $want" >&2
      failures=$((failures + 1))
    fi
  }

  tree 0.4.2 1.0.0 0.23.9 0.8.4
  expect 0 "patch steps on every line" 0.1.4 0.1.3
  tree 0.4.0 2.0.0 0.23.0 0.8.0
  expect 0 "a private dependency on another line with a patch step" 0.1.4 0.1.3
  tree 0.5.0 1.0.0 0.23.0 0.8.0
  expect 1 "a family dependency on another line with a patch step" 0.1.4 0.1.3
  tree 0.4.0 1.0.0 0.24.0 0.8.0
  expect 1 "a declared rustls on another line with a patch step" 0.1.4 0.1.3
  expect 1 "a declared rustls on another line at the released version" 0.1.3 0.1.3
  expect 0 "a declared rustls on another line with the next minor" 0.2.0 0.1.3
  tree 0.4.0 1.0.0 0.23.0 0.9.0
  expect 1 "a declared axum on another line with a patch step" 0.1.4 0.1.3
  expect 1 "a declared axum on another line with a minor step off patch 0" 0.2.1 0.1.3
  expect 0 "a declared axum on another line with the next minor" 0.2.0 0.1.3
  expect 0 "a declared axum on another line with a minor that skips one" 0.3.0 0.1.3

  # The level of a step, cargo-semver-checks' names under The Cargo Book.
  level() {
    local want="$1" from="$2" to="$3" got
    got="$(step_level "$from" "$to")"
    if [[ "$got" != "$want" ]]; then
      echo "semver: self-test: step $from -> $to: $got, wanted $want" >&2
      failures=$((failures + 1))
    fi
  }
  level minor 0.1.3 0.1.4
  level major 0.1.3 0.2.0
  level major 0.0.3 0.0.4
  level patch 1.2.3 1.2.4
  level minor 1.2.3 1.3.0
  level major 1.2.3 2.0.0
  level none 0.1.3 0.1.3

  # The level read from the judge's summary, with its colour codes.
  judged() {
    local want="$1" label="$2" summary="$3" got
    got="$(printf '%b\n' "$summary" | judged_level)"
    if [[ "$got" != "$want" ]]; then
      echo "semver: self-test: judged $label: '$got', wanted '$want'" >&2
      failures=$((failures + 1))
    fi
  }
  judged major "a major lint failed" '     Checked [   0.1s] 260 checks: 259 pass, 1 fail, 0 warn, 0 skip\n\n     Summary semver requires new major version: 1 major and 0 minor checks failed'
  judged minor "a minor lint failed" '     Summary semver requires new minor version: 0 major and 1 minor checks failed'
  judged none "every lint passed" '     \033[1;32mSummary\033[0m no semver update required'
  judged "" "no summary" 'error: failed to build rustdoc for crate demo'

  # The verdict on a step against the level the judge found.
  verdict() {
    local want="$1" label="$2" previous="$3" current="$4" judged="$5" got=0
    step_verdict demo "$previous" "$current" "$judged" > /dev/null 2>&1 || got=1
    if [[ "$got" -ne "$want" ]]; then
      echo "semver: self-test: verdict $label: exit $got, wanted $want" >&2
      failures=$((failures + 1))
    fi
  }
  verdict 1 "a break on a patch step" 0.1.3 0.1.4 major
  verdict 0 "a break on a minor step" 0.1.3 0.2.0 major
  verdict 0 "a break on a 0.0.z step" 0.0.3 0.0.4 major
  verdict 1 "a break at the released version" 0.1.3 0.1.3 major
  verdict 0 "a minor-level change on a patch step" 0.1.3 0.1.4 minor
  verdict 1 "a minor-level change at the released version" 0.1.3 0.1.3 minor
  verdict 0 "no change at the released version" 0.1.3 0.1.3 none
  verdict 0 "no change on a minor step" 0.1.3 0.2.0 none
  verdict 1 "a break on a patch step past 1.0" 1.2.3 1.2.4 major
  verdict 1 "a minor-level change on a patch step past 1.0" 1.2.3 1.2.4 minor

  if [[ "$failures" -ne 0 ]]; then
    echo "semver: self-test: $failures case(s) failed" >&2
    return 1
  fi
  echo "semver: self-test passed"
}

if [[ "${1:-}" == "--self-test" ]]; then
  [[ "$#" -eq 1 ]] || usage
  self_test
  exit
fi

# The Pin cell of the cargo-semver-checks row, its backticks stripped.
pin="$(awk -F'|' '$2 ~ /^ *cargo-semver-checks *$/ { v = $3; gsub(/[^0-9.]/, "", v); print v; exit }' \
  docs/VERSIONS.md)"
if [[ -z "$pin" ]]; then
  echo "semver: docs/VERSIONS.md pins no cargo-semver-checks version" >&2
  exit 2
fi
if [[ "${1:-}" == "--pin" ]]; then
  [[ "$#" -eq 1 ]] || usage
  echo "$pin"
  exit 0
fi

if ! installed="$(cargo semver-checks --version 2>/dev/null)"; then
  echo "semver: cargo-semver-checks is not installed; install $pin (cargo binstall cargo-semver-checks@$pin)" >&2
  exit 2
fi
if [[ "$installed" != "cargo-semver-checks $pin" ]]; then
  echo "semver: found '$installed', docs/VERSIONS.md pins $pin" >&2
  exit 2
fi

if [[ "${1:-}" == "--changed" ]]; then
  [[ "$#" -eq 2 ]] || usage
  if ! changed="$(git diff --name-only "$2" HEAD)"; then
    echo "semver: cannot compare $2 with HEAD" >&2
    exit 2
  fi
  if ! grep -qE '^(crates/|Cargo\.toml$|Cargo\.lock$|rust-toolchain\.toml$|docs/VERSIONS\.md$|scripts/checks/semver\.sh$|scripts/lib/public-deps\.sh$)' <<<"$changed"; then
    echo "semver: the change from $2 reaches no crate; every public API is its base's"
    exit 0
  fi
  set --
fi

# The `[package]` table's own `version` in the manifest on stdin.
package_version() {
  awk -F'"' '/^\[package\]/{p=1; next} /^\[/{p=0} p && /^version[[:space:]]*=/{print $2; exit}'
}

log="$(mktemp)"
document="$(mktemp)"
trap 'rm -f "$log" "$document"' EXIT

# Reads the crates.io API document at path $1 under /api/v1/crates/ into
# $document and prints the HTTP status, 000 when no answer came. The
# User-Agent names the script and never a person.
crates_io() {
  local path="$1"
  curl --proto '=https' --tlsv1.2 -sS -o "$document" -w '%{http_code}' \
    -H 'User-Agent: ferrosys-semver (scripts/checks/semver.sh)' \
    "https://crates.io/api/v1/crates/$path" 2>/dev/null || true
}

# Judges crate $1 at $2 against its release $3 in one feature pass, named $4,
# with the extra arguments given to the judge, and sets `level` to the level
# the judge found the change needs. `--release-type patch` makes the judge run
# every lint and name that level; step_verdict then holds the step to it. Only
# a summary the judge printed counts as a judgement: a judge that could not
# build, or failed with no failed lint, is named apart from a break.
judge() {
  local crate="$1" current="$2" previous="$3" pass="$4" status=0 started="$SECONDS"
  shift 4
  echo "semver: $crate $previous -> $current, $pass"
  cargo semver-checks check-release --package "$crate" --release-type patch --color never "$@" > "$log" 2>&1 || status=$?
  cat "$log"
  echo "semver: $crate, $pass: $((SECONDS - started))s"
  level="$(judged_level < "$log")"
  if [[ -z "$level" ]] || { [[ "$status" -ne 0 ]] && [[ "$level" == none ]]; }; then
    echo "::error::semver: cargo-semver-checks could not judge $crate $current against $previous ($pass, exit $status); this is no SemVer verdict, see its output above." >&2
    return 1
  fi
  echo "semver: $crate on $pass needs $level"
}

crates=("$@")
if [[ "${#crates[@]}" -eq 0 ]]; then
  for manifest in crates/*/Cargo.toml; do
    crates+=("$(basename "$(dirname "$manifest")")")
  done
fi

if ! features="$(cargo metadata --no-deps --format-version 1 --locked)"; then
  echo "semver: cargo metadata could not read the workspace" >&2
  exit 2
fi

failed=""
for crate in "${crates[@]}"; do
  [[ -f "crates/$crate/Cargo.toml" ]] || { echo "semver: no crate crates/$crate" >&2; exit 2; }
  current="$(package_version < "crates/$crate/Cargo.toml")"
  if [[ "$current" == "0.0.0" ]]; then
    echo "semver: $crate is at 0.0.0, with no release to compare with; left out"
    continue
  fi
  status="$(crates_io "$crate")"
  previous=""
  case "$status" in
    200) previous="$(jq -r '.crate.max_stable_version // empty' "$document")" ;;
    404) ;;
    *)
      echo "semver: crates.io answered $status for $crate" >&2
      exit 2
      ;;
  esac
  if [[ -z "$previous" ]] || [[ "$previous" == "0.0.0" ]]; then
    echo "semver: $crate has no release on crates.io to compare with; left out"
    continue
  fi
  verdict=0
  needed=none
  level=""
  if judge "$crate" "$current" "$previous" "the default feature heuristic"; then
    needed="$level"
  else
    verdict=1
  fi
  # NOTE: cargo-semver-checks check-release --help: both passes enable no
  # feature of a crate that declares none, so the second would judge the same API.
  if [[ "$(jq -r --arg c "$crate" '.packages[] | select(.name == $c) | .features | length' <<<"$features")" == "0" ]]; then
    echo "semver: $crate declares no feature, so the default feature heuristic judged the build no default features gives"
  elif judge "$crate" "$current" "$previous" "no default features" --only-explicit-features; then
    [[ "$(rank "$level")" -le "$(rank "$needed")" ]] || needed="$level"
  else
    verdict=1
  fi
  if [[ "$verdict" -eq 0 ]]; then
    step_verdict "$crate" "$previous" "$current" "$needed" || verdict=1
  fi
  status="$(crates_io "$crate/$previous/dependencies")"
  if [[ "$status" != "200" ]]; then
    echo "semver: crates.io answered $status for the dependencies of $crate $previous" >&2
    exit 2
  fi
  dependency_verdict "$crate" "$current" "$previous" "$document" || verdict=1
  [[ "$verdict" -eq 0 ]] || failed="$failed $crate"
done

if [[ -n "$failed" ]]; then
  echo "semver: refused:$failed" >&2
  exit 1
fi
echo "semver: every judged version answers its change"
