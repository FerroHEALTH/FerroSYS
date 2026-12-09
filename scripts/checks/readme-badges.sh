#!/usr/bin/env bash
# SPDX-FileCopyrightText: Cadasto B.V.
# SPDX-License-Identifier: BUSL-1.1
# scripts/checks/readme-badges.sh: every README badge shows a logo and a
# label, through the family badge-logo library vendored verbatim under
# scripts/checks/badge-logos/ (master copy in FerroHEALTH/FerroSMART).
#
#   scripts/checks/readme-badges.sh [FILE...]   check each FILE (README.md
#                                               by default)
#   scripts/checks/readme-badges.sh --self-test the library's README cases
#
# No specification governs the badges: our own design. Needs jq.
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
# shellcheck source=scripts/checks/badge-logos/logo.sh
source "$root/scripts/checks/badge-logos/logo.sh"

if [[ "${1:-}" == --self-test ]]; then
  badge_length_self_test
  exit 0
fi

cd "$root"
[[ "$#" -gt 0 ]] || set -- README.md
failed=0
for readme in "$@"; do
  badge_logo_readme "$readme" || failed=1
  badge_length_readme "$readme" || failed=1
  badge_render_check "$readme" || failed=1
done
[[ "$failed" -eq 0 ]] && echo "readme badges: OK"
exit "$failed"
