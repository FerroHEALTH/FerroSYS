#!/usr/bin/env bash
# SPDX-FileCopyrightText: Cadasto B.V.
# SPDX-License-Identifier: BUSL-1.1
# Every CI tool pin, compared with what can replace it (no specification
# governs this: our own design, after FerroBRIDGE's and FerroPIX's lanes of
# the same name). Dependabot's `github-actions` ecosystem reads `uses:`
# references; it does not read a version handed to an installer as an input,
# or the tag of an image named in a `run:` block. The master copy of this file
# lives in FerroHEALTH/FerroSYS; FerroAUDIT vendors it verbatim, pinned in its
# docs/VERSIONS.md (scripts/checks/family-scripts.sh).
#
#   scripts/checks/pin-freshness.sh --tools
#   scripts/checks/pin-freshness.sh --file REPORT [--dry-run]
#   scripts/checks/pin-freshness.sh --self-test
#
# A tool taiki-e/install-action installs is read against the newest version
# the manifest of the pinned action release lists, the newest it installs
# against that manifest's checksum; a pin the manifest does not list installs
# through the action's cargo-binstall fallback, and is stale too (FerroPIX
# #921). A digest-pinned tool image is read against the newest release of the
# project that publishes it. A family script pinned in docs/VERSIONS.md is read
# against its master's newest commit (scripts/checks/family-scripts.sh
# --stale). Needs an authenticated `gh`, awk, curl and jq.
# `--self-test` runs the readers over fixtures and needs no network.
#
# --tools exits 0 when every pin is current, 1 when at least one is behind
# (each such line starts with STALE), 2 when a manifest or a release could not
# be read, so a network failure never reads as a fresh pin.
#
# --file opens or updates one issue per pin behind in REPORT, the output of
# --tools, titled "CI tool pin behind: <tool>" or "Family script pin behind:
# <path>", with the run named by $RUN_URL. --dry-run prints each title and
# body and calls no `gh`, which is what a pull request runs.
set -euo pipefail
# A relative REPORT names a file under the caller's directory, read before the cd.
if [[ "${1:-}" == --file && -n "${2:-}" && "$2" != /* ]]; then
  set -- "$1" "$PWD/$2" "${@:3}"
fi
cd "$(dirname "$0")/../.."

# One "image<TAB>upstream repository" record per line: a CI tool run from its
# official image, pinned by tag and digest, read against the project's newest
# release.
readonly WATCHED_IMAGES="\
rhysd/actionlint	rhysd/actionlint"

stale=0
unreadable=0

# --- CI tool pins (--tools) ----------------------------------------------------

# The workflow and composite-action files whose CI tool pins are read.
tool_files() {
  find .github/workflows .github/actions -type f \( -name '*.yml' -o -name '*.yaml' \) 2>/dev/null | LC_ALL=C sort
}

# install_action_pins FILE...: one "tool<TAB>version<TAB>commit<TAB>files"
# record per literal `tool@version` a taiki-e/install-action step installs,
# with the files that carry it joined by ", ". A version written as a workflow
# expression is read where its value is defined, not here.
install_action_pins() {
  awk '
    FNR == 1 { commit = "" }
    /uses: taiki-e\/install-action@[0-9a-f]+/ {
      commit = $0; sub(/.*install-action@/, "", commit); sub(/[^0-9a-f].*/, "", commit)
    }
    /^[ \t]*tool:/ && commit != "" {
      line = $0; sub(/^[ \t]*tool:[ \t]*/, "", line); n = split(line, tools, /[ ,]+/)
      for (i = 1; i <= n; i++) {
        if (tools[i] !~ /^[A-Za-z0-9_-]+@[0-9][0-9A-Za-z.+-]*$/) continue
        at = index(tools[i], "@")
        key = substr(tools[i], 1, at - 1) "\t" substr(tools[i], at + 1) "\t" commit
        if (!(key in files)) { files[key] = FILENAME; keys[++k] = key }
        else if (index(", " files[key] ", ", ", " FILENAME ", ") == 0) files[key] = files[key] ", " FILENAME
      }
    }
    END { for (i = 1; i <= k; i++) print keys[i] "\t" files[keys[i]] }' "$@" | LC_ALL=C sort
}

# manifest_verdict TOOL PINNED COMMIT FILES: the line one install-action pin
# gets against the manifest of taiki-e/install-action at COMMIT read on stdin.
manifest_verdict() {
  local tool="$1" pinned="$2" commit="$3" files="$4" manifest latest listed
  manifest="$(cat)"
  if ! latest="$(jq -er '.latest.version | select(type == "string" and length > 0)' <<< "$manifest" 2>/dev/null)"; then
    printf 'UNREADABLE %s: the manifest of taiki-e/install-action@%s names no latest version\n' "$tool" "$commit"
    return
  fi
  listed="$(jq -r --arg v "$pinned" 'has($v)' <<< "$manifest")"
  if [[ "$listed" != true ]]; then
    printf 'STALE      %s: pinned %s, which the manifest of taiki-e/install-action@%s does not list, so the action installs it through its cargo-binstall fallback (%s)\n' \
      "$tool" "$pinned" "$commit" "$files"
  elif [[ "$pinned" != "$latest" ]]; then
    printf 'STALE      %s: pinned %s, the manifest of taiki-e/install-action@%s lists %s (%s)\n' "$tool" "$pinned" "$commit" "$latest" "$files"
  else
    printf 'current    %s %s (the manifest of taiki-e/install-action@%s; %s)\n' "$tool" "$pinned" "$commit" "$files"
  fi
}

# image_tags IMAGE FILE...: every tag a digest-pinned reference to IMAGE
# carries in FILE, one per line, sorted and unique.
image_tags() {
  local image="$1"
  shift
  grep -ohE "(^|[^A-Za-z0-9./-])${image//./\\.}:[A-Za-z0-9._-]+@sha256:[0-9a-f]{64}" "$@" 2>/dev/null \
    | sed -E "s|.*${image//./\\.}:([^@]+)@.*|\1|" | LC_ALL=C sort -u
}

# The newest release tag of the GitHub repository $1.
newest_release() {
  local repository="$1"
  gh api "repos/$repository/releases/latest" --jq '.tag_name'
}

# Reads every CI tool pin: a tool taiki-e/install-action installs against the
# newest version the manifest of the pinned action release lists (FerroPIX
# #921), and a digest-pinned tool image against the newest release of the
# project that publishes it. Sets stale and unreadable.
tools_check() {
  local tool pinned commit files manifest code image repo tag newest line f
  local -a scanned=()
  while IFS= read -r f; do scanned+=("$f"); done < <(tool_files)
  while IFS=$'\t' read -r tool pinned commit files; do
    [[ -n "$tool" ]] || continue
    manifest="$(mktemp)"
    code="$(curl --proto '=https' --tlsv1.2 -sS -o "$manifest" -w '%{http_code}' \
      "https://raw.githubusercontent.com/taiki-e/install-action/$commit/manifests/$tool.json" 2>&1)" || true
    case "$code" in
      200) line="$(manifest_verdict "$tool" "$pinned" "$commit" "$files" < "$manifest")" ;;
      # NOTE: install-action README, "Supported tools": a tool without a manifest installs through the fallback.
      404) line="$(printf 'STALE      %s: pinned %s, but taiki-e/install-action@%s has no manifest for it, so the action installs it through its cargo-binstall fallback (%s)' \
        "$tool" "$pinned" "$commit" "$files")" ;;
      *) line="$(printf 'UNREADABLE %s: could not read its manifest at taiki-e/install-action@%s (%s)' "$tool" "$commit" "$code")" ;;
    esac
    rm "$manifest"
    printf '%s\n' "$line"
    case "$line" in
      STALE*) stale=1 ;;
      UNREADABLE*) unreadable=1 ;;
      *) ;;
    esac
  done < <(install_action_pins "${scanned[@]}")
  while IFS=$'\t' read -r image repo; do
    [[ -n "$image" ]] || continue
    while read -r tag; do
      [[ -n "$tag" ]] || continue
      if ! newest="$(newest_release "$repo" 2>&1)"; then
        printf 'UNREADABLE %s: could not read the newest release of %s (%s)\n' "$image" "$repo" "$newest"
        unreadable=1
        continue
      fi
      if [[ "${tag#v}" = "${newest#v}" ]]; then
        printf 'current    %s %s (https://github.com/%s/releases)\n' "$image" "$tag" "$repo"
      else
        printf 'STALE      %s: pinned %s, newest upstream release %s (https://github.com/%s/releases/tag/%s)\n' "$image" "$tag" "$newest" "$repo" "$newest"
        stale=1
      fi
    done < <(image_tags "$image" "${scanned[@]}")
  done <<< "$WATCHED_IMAGES"
}

# --- Filing (--file) -----------------------------------------------------------

# stale_keys REPORT: the tool, image or path of each STALE line, sorted and
# unique.
stale_keys() {
  awk '$1 == "STALE" { key = $2; sub(/:$/, "", key); print key }' "$1" | LC_ALL=C sort -u
}

# is_family_pin KEY: whether KEY is a family script pin. Such a pin names a
# path in this tree (family-scripts.sh --check fails on a pinned path that is
# missing); a tool or an image names none.
is_family_pin() {
  [[ "$1" == */* && -e "$1" ]]
}

# issue_title KEY: the title of the issue for the pin KEY.
issue_title() {
  if is_family_pin "$1"; then
    printf 'Family script pin behind: %s\n' "$1"
  else
    printf 'CI tool pin behind: %s\n' "$1"
  fi
}

# issue_body KEY REPORT: the body of the issue for the pin KEY.
issue_body() {
  local key="$1" report="$2"
  echo "\`scripts/checks/pin-freshness.sh --tools\` found \`$key\` pinned behind."
  echo
  echo '```text'
  awk -v key="$key:" '$1 == "STALE" && $2 == key' "$report"
  echo '```'
  echo
  if is_family_pin "$key"; then
    echo "This repository vendors \`$key\` from its master. Run"
    echo "\`scripts/checks/family-scripts.sh $key\` to re-vendor it and move its pin in"
    echo "docs/VERSIONS.md, then re-run the gates."
  else
    echo "A tool taiki-e/install-action installs moves to the newest version the manifest"
    echo "of the pinned action lists, or the action moves first; a digest-pinned image"
    echo "moves to the release's tag and digest. Then re-run the gates."
  fi
  if [[ -n "${RUN_URL:-}" ]]; then
    echo
    echo "Reported by [this run]($RUN_URL)."
  fi
}

# file_issues REPORT DRY_RUN: opens or updates one issue per pin behind in
# REPORT, or with DRY_RUN 1 prints what it would file.
file_issues() {
  local report="$1" dry_run="$2" key title body number
  [[ -r "$report" ]] || { echo "pin-freshness: cannot read the report $report" >&2; return 2; }
  body="$(mktemp)"
  while IFS= read -r key; do
    if ! [[ "$key" =~ ^[A-Za-z0-9._/-]+$ ]]; then
      echo "pin-freshness: not a tool, image or path: $key" >&2
      rm "$body"
      return 2
    fi
    title="$(issue_title "$key")"
    issue_body "$key" "$report" > "$body"
    if [[ "$dry_run" -eq 1 ]]; then
      printf 'would open or update: %s\n' "$title"
      sed 's/^/  /' "$body"
      continue
    fi
    number="$(gh issue list --state open --limit 500 --json number,title \
      --jq "[.[] | select(.title == \"$title\")][0].number // empty")"
    if [[ -n "$number" ]]; then
      gh issue edit "$number" --body-file "$body"
      echo "updated #$number: $title"
    else
      # A scheduled job's default token may not read the organisation's issue
      # types, and then the issue lands with its label alone.
      bash scripts/gh/fields.sh new task medium low --title "$title" --body-file "$body" --label ci
    fi
  done < <(stale_keys "$report")
  rm "$body"
}

# Runs the tool-pin readers over fixtures, with no network.
tools_self_test() {
  local failures=0 scratch got
  check() {
    local want="$1" actual="$2" label="$3"
    if [[ "$actual" != "$want" ]]; then
      printf 'pin-freshness: self-test: %s gave "%s", wanted "%s"\n' "$label" "$actual" "$want" >&2
      failures=$((failures + 1))
    fi
  }
  scratch="$(mktemp -d)"
  # shellcheck disable=SC2016 # the fixture holds a workflow expression, unexpanded on purpose
  printf '%s\n' '      - uses: taiki-e/install-action@1111111111111111111111111111111111111111 # v2.0.0' \
    '        with:' '          tool: zizmor@1.2.3,shellcheck@0.11.0' \
    '      - uses: taiki-e/install-action@2222222222222222222222222222222222222222 # v2.0.1' \
    '        with:' '          tool: cargo-deny@0.22.1' '          fallback: none' \
    '      - uses: taiki-e/install-action@2222222222222222222222222222222222222222 # v2.0.1' \
    '        with:' '          tool: cargo-nextest,cargo-semver-checks@${{ steps.pin.outputs.version }}' \
    '        run: docker run --rm rhysd/actionlint:1.7.12@sha256:0000000000000000000000000000000000000000000000000000000000000000' \
    >"$scratch/a.yml"
  printf '%s\n' '      - uses: taiki-e/install-action@2222222222222222222222222222222222222222 # v2.0.1' \
    '        with:' '          tool: cargo-deny@0.22.1' >"$scratch/b.yml"
  got="$(install_action_pins "$scratch/a.yml" "$scratch/b.yml" | cut -f1-3 | paste -sd ' ' -)"
  check "cargo-deny	0.22.1	2222222222222222222222222222222222222222 shellcheck	0.11.0	1111111111111111111111111111111111111111 zizmor	1.2.3	1111111111111111111111111111111111111111" \
    "$got" "the literal pins of two workflows"
  got="$(install_action_pins "$scratch/a.yml" "$scratch/b.yml" | awk -F'\t' '$1 == "cargo-deny" { print $4 }')"
  check "$scratch/a.yml, $scratch/b.yml" "$got" "the files of one pin"
  check 1.7.12 "$(image_tags rhysd/actionlint "$scratch/a.yml")" "the tag of a digest-pinned image"
  local manifest='{"latest":{"version":"0.22.1"},"0.22":{"version":"0.22.1"},"0.22.1":{},"0.22.0":{}}'
  got="$(manifest_verdict cargo-deny 0.22.1 c f <<< "$manifest")"
  check current "${got%% *}" "a pin at the manifest's latest version"
  got="$(manifest_verdict cargo-deny 0.22.0 c f <<< "$manifest")"
  check STALE "${got%% *}" "a pin behind the manifest's latest version"
  got="$(manifest_verdict cargo-deny 0.22.3 c f <<< "$manifest")"
  case "$got" in *"does not list"*) ;; *) check "a pin the manifest does not list" "$got" "a pin outside the manifest" ;; esac
  got="$(manifest_verdict cargo-deny 0.22.1 c f <<< 'not json')"
  check UNREADABLE "${got%% *}" "a manifest that is no JSON"
  printf '%s\n' 'STALE      zizmor: pinned 1.2.3, the manifest of taiki-e/install-action@c lists 1.2.4 (f)' \
    'current    shellcheck 0.11.0 (f)' \
    'STALE      rhysd/actionlint: pinned 1.7.11, newest upstream release v1.7.12 (u)' \
    'STALE      scripts/checks/pin-freshness.sh: pinned FerroHEALTH/FerroSYS@a, the master has b (u); run scripts/checks/family-scripts.sh' \
    >"$scratch/report.txt"
  got="$(stale_keys "$scratch/report.txt" | paste -sd ' ' -)"
  check "rhysd/actionlint scripts/checks/pin-freshness.sh zizmor" "$got" "the pins behind in a report"
  check "CI tool pin behind: zizmor" "$(issue_title zizmor)" "the title for a tool"
  check "CI tool pin behind: rhysd/actionlint" "$(issue_title rhysd/actionlint)" "the title for an image"
  check "Family script pin behind: scripts/checks/pin-freshness.sh" \
    "$(issue_title scripts/checks/pin-freshness.sh)" "the title for a family script"
  got="$(file_issues "$scratch/report.txt" 1 | grep -c '^would open or update: ')"
  check 3 "$got" "the issues a dry run would file"
  got="$(issue_body scripts/checks/pin-freshness.sh "$scratch/report.txt" | grep -c 'family-scripts.sh scripts/checks/pin-freshness.sh')"
  check 1 "$got" "the re-vendor advice for a family script"
  got="$(issue_body zizmor "$scratch/report.txt" | grep -c '^STALE      zizmor: ')"
  check 1 "$got" "the STALE line in a tool's body"
  rm "$scratch/a.yml" "$scratch/b.yml" "$scratch/report.txt"
  rmdir "$scratch"
  [[ "$failures" -eq 0 ]]
}

# Each family script pinned in docs/VERSIONS.md, against the newest commit of
# its master for that path.
family_scripts_check() {
  local out code=0
  out="$(bash scripts/checks/family-scripts.sh --stale)" || code=$?
  [[ -z "$out" ]] || printf '%s\n' "$out"
  case "$code" in
    0) ;;
    1) stale=1 ;;
    *) unreadable=1 ;;
  esac
}

case "${1:-}" in
  --tools)
    tools_check
    family_scripts_check
    [[ "$unreadable" -eq 0 ]] || exit 2
    exit "$stale"
    ;;
  --file)
    [[ -n "${2:-}" ]] || { echo "usage: scripts/checks/pin-freshness.sh --file REPORT [--dry-run]" >&2; exit 2; }
    case "${3:-}" in
      "") file_issues "$2" 0 ;;
      --dry-run) file_issues "$2" 1 ;;
      *) echo "usage: scripts/checks/pin-freshness.sh --file REPORT [--dry-run]" >&2; exit 2 ;;
    esac
    ;;
  --self-test)
    tools_self_test || exit 1
    echo "pin-freshness: self-test passed"
    ;;
  *)
    echo "usage: scripts/checks/pin-freshness.sh --tools | --file REPORT [--dry-run] | --self-test" >&2
    exit 2
    ;;
esac
