<!-- SPDX-FileCopyrightText: Cadasto B.V. -->
<!-- SPDX-License-Identifier: BUSL-1.1 -->

# Provenance: the FerroPULSE report envelope v2

- Source: <https://github.com/FerroHEALTH/FerroPULSE> (private; Cadasto B.V., the Licensor
  of this repository too)
- Commit: 798d724fb71b4fb874e39072f6d7b9432b3155ea
- Schema sha256: df975be68676ee6c4373bf21d2825207dafdcec59e2c41c280a7c6a504501446
- Fetched: 2026-12-09 by `scripts/vendor/ferropulse-schemas.sh`
- Licence: upstream declares `LicenseRef-Proprietary` in its `Cargo.toml`
  and ships no LICENSE file; Cadasto B.V. holds the copyright of both
  repositories and publishes this copy under this repository's licence
- Contents: `schemas/report-envelope.v2.json` (JSON Schema 2020-12) and
  `schemas/examples/report-envelope.v2/` (the contract's own valid and
  invalid examples), 68 files, copied verbatim

The ferrohealth-usage-report tests check the validator against the
examples, then validate every report the crate builds against the schema.
Never hand-edit these files; change the pin in `docs/VERSIONS.md` and
re-run the script.
