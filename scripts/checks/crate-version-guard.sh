#!/usr/bin/env bash
# SPDX-FileCopyrightText: Cadasto B.V.
# SPDX-License-Identifier: BUSL-1.1
# The crate version rule. Every crate under crates/ keeps its own version in
# its own manifest, released by the tag `<crate>-v<version>`. For each one:
# the version never moves backwards, Cargo.lock carries it, and once it moves
# past the 0.0.0 name holder crates/<crate>/CHANGELOG.md has a section for
# it. A change that moves a version is a release change and moves all three
# together (no specification governs this: our own design).
#
# A public dependency (scripts/lib/public-deps.sh) required on another
# compatibility line than the base requires it on breaks the crate where
# cargo-semver-checks cannot see it (#349), so the crate takes the next minor
# at patch 0 in the same change (.claude/rules/crates-publishing.md). A base
# version with no `<crate>-v<version>` tag on origin is a minor an earlier
# change opened and no release carries yet, so the move rides on it.
#
# A `ferrohealth-*` requirement of [workspace.dependencies] above a crates.io
# copy of the same crate that Cargo.lock holds on the same compatibility line
# fails the publish dry run under --locked, where the packaged crate resolves
# the requirement against the registry and the lock cannot move (#594), so the
# guard names the lock entry and the `cargo update --precise` that moves it.
#
# Usage: scripts/checks/crate-version-guard.sh <base-ref> [head-ref]
#        scripts/checks/crate-version-guard.sh --self-test
set -euo pipefail
cd "$(dirname "$0")/../.."
# shellcheck disable=SC1091 # shellcheck is not run with -x; the library is checked on its own
. scripts/lib/public-deps.sh

# Each case builds a one-crate workspace in a scratch repository whose origin
# is itself, and runs a copy of this script there.
self_test() {
  local guard tmp failures=0
  guard="$PWD/scripts/checks/crate-version-guard.sh"
  tmp="$(mktemp -d)"
  trap 'rm -rf "$tmp"' RETURN
  export GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1
  t_git() { git -C "$tmp/repo" -c user.name=self-test -c user.email=self-test@example.invalid -c commit.gpgsign=false -c tag.gpgsign=false "$@"; }
  # The crate at version $1, requiring ferrohealth-demo on $2, serde on $3,
  # rustls on $4 and axum on $5, with rustls and axum declared public unless
  # $6 names the declaration to write instead.
  state() {
    local version="$1" demo="$2" serde="$3" rustls="$4" axum="$5" declared="${6-\"rustls\", \"axum\"}"
    printf '[workspace]\nmembers = ["crates/demo"]\n\n[workspace.dependencies]\nferrohealth-demo = "%s"\nserde = "%s"\nrustls = { version = "%s", default-features = false }\n' "$demo" "$serde" "$rustls" > "$tmp/repo/Cargo.toml"
    printf '[package]\nname = "demo"\nversion = "%s"\n\n[package.metadata.ferrohealth]\npublic-dependencies = [%s]\n\n[dependencies]\nferrohealth-demo.workspace = true\nserde = { workspace = true, optional = true }\nrustls.workspace = true\naxum = { version = "%s", default-features = false }\n' "$version" "$declared" "$axum" > "$tmp/repo/crates/demo/Cargo.toml"
    printf '[[package]]\nname = "demo"\nversion = "%s"\n' "$version" > "$tmp/repo/Cargo.lock"
    grep -qF "## [$version]" "$tmp/repo/crates/demo/CHANGELOG.md" 2> /dev/null ||
      printf '## [%s]\n' "$version" >> "$tmp/repo/crates/demo/CHANGELOG.md"
    t_git add -A
    t_git commit -qm "demo $version on ferrohealth-demo $demo, serde $serde, rustls $rustls, axum $axum"
  }
  expect() {
    local want="$1" label="$2" got=0
    shift 2
    (cd "$tmp/repo" && bash scripts/checks/crate-version-guard.sh "$@" > /dev/null 2>&1) || got=1
    if [[ "$got" -ne "$want" ]]; then
      echo "crate-version-guard: self-test: $label: exit $got, wanted $want" >&2
      failures=$((failures + 1))
    fi
  }

  mkdir -p "$tmp/repo/crates/demo" "$tmp/repo/scripts/checks" "$tmp/repo/scripts/lib"
  git init -q -b main "$tmp/repo"
  cp "$guard" "$tmp/repo/scripts/checks/"
  cp "$PWD/scripts/lib/public-deps.sh" "$tmp/repo/scripts/lib/"
  t_git remote add origin "$tmp/repo"
  state 0.1.3 0.4.0 1.0.0 0.23.0 0.8.0
  t_git tag demo-v0.1.3
  t_git branch released

  state 0.1.4 0.4.2 1.0.0 0.23.9 0.8.4
  expect 0 "a patch step on the public dependencies' lines" released HEAD
  printf '[[package]]\nname = "demo"\nversion = "0.0.9"\nsource = "registry+https://github.com/rust-lang/crates.io-index"\n\n[[package]]\nname = "demo"\nversion = "0.1.4"\n' > "$tmp/repo/Cargo.lock"
  t_git commit -qam "demo 0.1.4 beside a registry copy of 0.0.9"
  expect 0 "the member's lock entry beside a registry copy of another version" released HEAD
  state 0.1.2 0.4.2 1.0.0 0.23.0 0.8.0
  expect 1 "a version that moves backwards" released HEAD
  state 0.1.3 0.5.0 1.0.0 0.23.0 0.8.0
  expect 1 "a public dependency on another line at the released version" released HEAD
  state 0.1.4 0.5.0 1.0.0 0.23.0 0.8.0
  expect 1 "a public dependency on another line with a patch step" released HEAD
  state 0.2.1 0.5.0 1.0.0 0.23.0 0.8.0
  expect 1 "a public dependency on another line with a minor step off patch 0" released HEAD
  state 0.2.0 0.5.0 1.0.0 0.23.0 0.8.0
  expect 0 "a public dependency on another line with the next minor" released HEAD
  t_git branch opened
  state 0.2.0 0.6.0 1.0.0 0.23.0 0.8.0
  expect 0 "a second move on a minor no release carries yet" opened HEAD
  t_git checkout -q -b private released
  state 0.1.4 0.4.0 2.0.0 0.23.0 0.8.0
  expect 0 "a private dependency on another line with a patch step" released HEAD
  t_git checkout -q -b rustls released
  state 0.1.4 0.4.0 1.0.0 0.24.0 0.8.0
  expect 1 "a declared rustls on another line with a patch step" released HEAD
  state 0.2.0 0.4.0 1.0.0 0.24.0 0.8.0
  expect 0 "a declared rustls on another line with the next minor" released HEAD
  t_git checkout -q -b axum released
  state 0.1.3 0.4.0 1.0.0 0.23.0 0.9.0
  expect 1 "a declared axum on another line at the released version" released HEAD
  state 0.2.1 0.4.0 1.0.0 0.23.0 0.9.0
  expect 1 "a declared axum on another line with a minor step off patch 0" released HEAD
  state 0.2.0 0.4.0 1.0.0 0.23.0 0.9.0
  expect 0 "a declared axum on another line with the next minor" released HEAD
  state 0.3.0 0.4.0 1.0.0 0.23.0 0.10.0
  expect 0 "a declared axum on another line with a minor that skips one" released HEAD
  t_git checkout -q -b dropped released
  state 0.1.4 0.4.0 1.0.0 0.23.0 0.9.0 '"rustls"'
  expect 1 "an axum the change stops declaring, on another line with a patch step" released HEAD
  t_git checkout -q -b undeclared released
  state 0.1.3 0.4.0 1.0.0 0.23.0 0.8.0 '"rustls"'
  t_git tag -f demo-v0.1.3 > /dev/null
  t_git branch -f released
  state 0.1.4 0.4.0 1.0.0 0.23.0 0.9.0 '"rustls"'
  expect 0 "an undeclared axum on another line with a patch step" released HEAD
  t_git checkout -q -b stale released
  state 0.1.4 0.4.2 1.0.0 0.23.0 0.8.0
  registry_copy() {
    printf '[[package]]\nname = "demo"\nversion = "0.1.4"\n\n[[package]]\nname = "ferrohealth-demo"\nversion = "%s"\nsource = "registry+https://github.com/rust-lang/crates.io-index"\n' "$1" > "$tmp/repo/Cargo.lock"
    t_git commit -qam "a registry copy of ferrohealth-demo $1"
  }
  registry_copy 0.4.0
  expect 1 "a raised ferrohealth-* caret above its registry copy in the lock" released HEAD
  registry_copy 0.4.2
  expect 0 "a raised ferrohealth-* caret with its registry copy moved" released HEAD
  registry_copy 0.3.9
  expect 0 "a ferrohealth-* registry copy on another compatibility line" released HEAD

  if [[ "$failures" -ne 0 ]]; then
    echo "crate-version-guard: self-test: $failures case(s) failed" >&2
    return 1
  fi
  echo "crate-version-guard: self-test passed"
}

if [[ "${1:-}" == "--self-test" ]]; then
  self_test
  exit
fi

base="${1:?usage: crate-version-guard.sh <base-ref> [head-ref] | --self-test}"
head="${2:-HEAD}"

# Each reader consumes all of stdin: one that exits early makes `git show`
# die of SIGPIPE on a file larger than the pipe buffer, which pipefail turns
# into a failure of the guard.

# The `version` key of `[package]` in a Cargo.toml read on stdin.
package_version() {
  awk '/^\[package\]/{p=1; next} /^\[/{p=0}
       !done && p && /^version[[:space:]]*=/{gsub(/.*=[[:space:]]*"|".*/, ""); print; done=1}'
}

# The version of the workspace member $1 in a Cargo.lock read on stdin: the
# entry of that name with no `source`, since a registry copy of the same
# name, which another dependency requires, carries one.
locked_version() {
  local member="$1"
  awk -v name="$member" '
    function judge() { if (!done && n == name && !src && v != "") { print v; done = 1 } }
    /^\[\[package\]\]/ { judge(); n = ""; v = ""; src = 0; next }
    /^name = / { n = $0; sub(/^name = "/, "", n); sub(/"$/, "", n) }
    /^version = / { v = $0; sub(/^version = "/, "", v); sub(/"$/, "", v) }
    /^source = / { src = 1 }
    END { judge() }'
}

# One "name requirement" line per `ferrohealth-*` key of
# [workspace.dependencies] in a Cargo.toml read on stdin.
family_requirements() {
  awk '/^\[/ { table = $0; next }
       table == "[workspace.dependencies]" && match($0, /^ferrohealth-[A-Za-z0-9_-]+/) {
         name = substr($0, 1, RLENGTH); line = $0
         if (match(line, /version[[:space:]]*=[[:space:]]*"[^"]*"/) ||
             match(line, /^[A-Za-z0-9_-]+[[:space:]]*=[[:space:]]*"[^"]*"/)) {
           s = substr(line, RSTART, RLENGTH); sub(/^[^"]*"/, "", s); sub(/"$/, "", s)
           print name, s
         }
       }'
}

# One "name version" line per crates.io entry of a Cargo.lock read on stdin.
registry_copies() {
  awk 'function judge() { if (n != "" && v != "" && reg) print n, v }
       /^\[\[package\]\]/ { judge(); n = ""; v = ""; reg = 0; next }
       /^name = / { n = $0; sub(/^name = "/, "", n); sub(/"$/, "", n) }
       /^version = / { v = $0; sub(/^version = "/, "", v); sub(/"$/, "", v) }
       /^source = "registry\+/ { reg = 1 }
       END { judge() }'
}

failures=0
fail() {
  echo "crate-version-guard: $*" >&2
  failures=$((failures + 1))
}

checked=""
while IFS= read -r manifest; do
  crate="${manifest#crates/}"
  crate="${crate%/Cargo.toml}"
  want="$(git show "$head:$manifest" | package_version)"
  if [[ -z "$want" ]]; then
    fail "$manifest names no version"
    continue
  fi
  # A crate the base does not have yet starts its version line here.
  was="$(git show "$base:$manifest" 2> /dev/null | package_version || true)"
  if [[ -n "$was" && "$was" != "$want" ]]; then
    newest="$(printf '%s\n%s\n' "$was" "$want" | sort -V | tail -1)"
    [[ "$newest" == "$want" ]] || fail "$crate moves backwards, $was to $want"
  fi
  if [[ -n "$was" && "$was" != "0.0.0" ]]; then
    # A dependency either side declares public counts on both: one that stops
    # being public in the same change still moved under its consumers.
    declared="$( (git show "$base:$manifest" | declared_public; git show "$head:$manifest" | declared_public) | LC_ALL=C sort -u)"
    moved="$(moved_lines \
      "$(manifest_requirements <(git show "$base:Cargo.toml") <(git show "$base:$manifest") | public_lines "$declared")" \
      "$(manifest_requirements <(git show "$head:Cargo.toml") <(git show "$head:$manifest") | public_lines "$declared")")"
    if [[ -n "$moved" ]] && ! answers_move "$was" "$want"; then
      if [[ "$(compat_line "$was")" == "$(compat_line "$want")" ]]; then
        released=0
        git ls-remote --exit-code --tags --refs origin "refs/tags/$crate-v$was" > /dev/null || released=$?
        case "$released" in
          0) fail "$crate stays on the line of its release $was at $want while a public dependency moves to another compatibility line ($moved); that breaks its consumers, so it takes the next minor at patch 0" ;;
          2) ;;
          *) fail "cannot read the tags of origin to tell whether $crate $was is released" ;;
        esac
      else
        fail "$crate leaves its line at $want while a public dependency moves ($moved); the next minor starts at patch 0"
      fi
    fi
  fi
  locked="$(git show "$head:Cargo.lock" | locked_version "$crate")"
  [[ "$locked" == "$want" ]] ||
    fail "Cargo.lock holds $crate ${locked:-<none>}, its manifest $want; run cargo update -w"
  changelog="crates/$crate/CHANGELOG.md"
  if [[ "$want" != "0.0.0" ]] && ! git show "$head:$changelog" 2> /dev/null | grep -F "## [$want]" > /dev/null; then
    fail "$changelog has no section for $want"
  fi
  checked="$checked $crate $want;"
done < <(git ls-tree -r --name-only "$head" crates | grep -E '^crates/[^/]+/Cargo\.toml$')

copies="$(git show "$head:Cargo.lock" | registry_copies)"
while read -r name requirement; do
  requirement="${requirement#^}"
  while read -r copy version; do
    [[ "$copy" == "$name" ]] || continue
    [[ "$(compat_line "$version")" == "$(compat_line "$requirement")" ]] || continue
    [[ "$version" != "$requirement" ]] || continue
    [[ "$(printf '%s\n%s\n' "$version" "$requirement" | sort -V | tail -1)" == "$requirement" ]] || continue
    fail "Cargo.lock holds a crates.io copy of $name at $version, below the workspace requirement ^$requirement, which the publish dry run cannot resolve under --locked; run cargo update -p 'registry+https://github.com/rust-lang/crates.io-index#$name@$version' --precise $requirement"
  done <<< "$copies"
done < <(git show "$head:Cargo.toml" | family_requirements)

if [[ "$failures" -gt 0 ]]; then
  exit 1
fi
echo "crate-version-guard: every version, the lock and the changelog agree:${checked:- no crate}"
