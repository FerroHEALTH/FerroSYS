<!-- SPDX-FileCopyrightText: Cadasto B.V. -->
<!-- SPDX-License-Identifier: BUSL-1.1 -->

# Changelog of ferrohealth-config

Every change a product sees is recorded here, following
[Keep a Changelog 1.1.0](https://keepachangelog.com/en/1.1.0/). The crate
follows [Semantic Versioning](https://semver.org/spec/v2.0.0.html) and is
released by the tag `ferrohealth-config-vX.Y.Z`.

## [Unreleased]

### Changed

- The crate builds with Rust 1.100.1 and declares Rust 1.99 as its minimum
  supported version (`rust-version`), the toolchain minus one minor release
  as every FerroHEALTH crate does; it was 1.98. The manifest no longer sets
  `homepage`, which repeated the `repository` URL and which Cargo 1.100
  reports as redundant.

## [0.5.3] - 2026-12-09

### Added

- `libpq::judge_transport_strict(key, url)`: the PostgreSQL transport rule
  with no exception, for a product that connects only over verified TLS
  (#623). It passes a URL only with `sslmode=verify-full`, whatever host it
  reaches, and refuses `disable`, `allow`, `prefer`, `require`, `verify-ca`
  and no `sslmode` to a host on the network, a loopback host (IPv4, IPv6,
  `localhost`) and a Unix socket alike, with the new
  `libpq::TransportError::NotVerifyFull` naming the key and the mode. It
  takes no profile and no escape hatch, reads both connection string forms
  through the reader `judge_transport` uses, and never quotes the URL.
  `judge_transport` is unchanged.

## [0.5.2] - 2026-12-06

### Fixed

- `libpq::TransportError::Unverified` states only the key, the `sslmode`
  and that a host on the network asks for `sslmode=verify-full`. It no
  longer names the production profile or an escape hatch, which a product
  that judges under every profile, or has no escape hatch, does not have;
  the product adds that context when it wraps the error (#577).

## [0.5.1] - 2026-12-06

### Added

- `libpq::judge_transport(key, url, profile, unverified_transport)`: the
  PostgreSQL transport rule every product holds its database URL to. Under
  `libpq::Profile::Production` it refuses a host on the network reached
  with `sslmode` `disable`, `allow`, `prefer`, `require`, `verify-ca` or
  none, with `libpq::TransportError::Unverified` naming the key and the
  mode, and passes `verify-full`, a loopback host (IPv4, IPv6,
  `localhost`) and a Unix socket. It reads the URL form and the
  keyword/value form, judges a `hostaddr` in place of its `host`, and
  never quotes the URL. `unverified_transport`, the operator's escape
  hatch, accepts a weaker mode as `libpq::Transport::Accepted`, whose
  `warn()` writes one warning line naming the key and the mode (#575).

## [0.5.0] - 2026-11-28

### Added

- Breaking: `tls::TlsClientSection::trust_roots_without_revocation_file`,
  a PEM bundle of trust roots whose PKI publishes no CRL and no OCSP
  responder. `ferrohealth-server` trusts a chain to one of them with no
  revocation check and names it, while a chain to a root of
  `trust_roots_file` must clear a revocation check before a connection
  opens. A struct literal of the table adds the field or ends in
  `..Default::default()` (#470).

## [0.4.5] - 2026-11-15

### Fixed

- `provenance::Provenance::default()` equals the provenance of a load that
  read no file, no environment and no `--set`, by `PartialEq` and `Debug`.
  Since 0.4.3 the default held no record of the written keys while such a
  load held an empty one, so a product that compared its loaded
  configuration with its `Default` saw the two differ although both report
  every key as `Source::Default` (#395).

## [0.4.4] - 2026-11-10

### Changed

- With the `schema` feature, `tls::TlsClientSection::client_identity` takes
  the `Secret` schema of ferrohealth-secret 0.2.1, a `writeOnly` string that
  names its `<key>_file` form, in place of a plain string; the `schema`
  feature now enables `ferrohealth-secret/schema`, and the crate requires
  ferrohealth-secret 0.2.1 (#368).

## [0.4.3] - 2026-11-10

### Added

- `Loader::defaults_if_written(table, key, value)`: a product's defaults
  for `key` inside the table at `table`, applied only when a source writes
  that table, so an optional table such as FerroFED's `[pdqm]`, `[pmir]`,
  `[registry.mcsd]`, `[nl_gf.mitz]` and `[nl_gf.nvi]` stays absent until
  the operator writes it, and takes the product's endpoint defaults when
  they do (#353).
- `Loader::defaults_each(array, key, value)`: the same defaults inside every
  element of an array of tables a source writes, such as FerroFED's
  `[[pixm.manager]]` and `[[xcpd.gateway]]` (#353). Both keep the source
  precedence, `deny_unknown_fields`, the secret pairs and the redaction
  marker handling of `Loader::defaults`, and a scoped default wins over a
  `Loader::defaults` default of the same key.

### Fixed

- `Provenance::source` reports `Default` for a key no source wrote inside
  an element of an array of tables, or inside a table an environment
  variable or a `--set` pair wrote whole. It used to report the layer that
  wrote the array or the table (#353).

## [0.4.2] - 2026-11-10

### Fixed

- `Loader::defaults` drops a secret of a product's defaults: a secret
  serializes as its redaction marker, and the marker used to stand as the
  secret's value, a password of `***`. The tree's `Default` now stands for
  it, as the documentation said. A default that holds the marker among
  other text, such as a URL whose userinfo or query serialized masked, is
  refused with the dotted key, where it used to stand as the masked URL. A
  default of a secret or of its `<key>_file` sibling is left out where a
  source sets the other half, so a partial table never holds both (#345).
- A product's defaults for a shared section it embeds, such as the
  `EndpointSection` of `ferrohealth-smart`, are kept key by key under an
  operator's partial table when the product passes them to
  `Loader::defaults`
  (`.defaults("server_admin", &Config::default().server_admin)`), which
  every release since 0.2.6 offers; the tests now hold it for a section of
  that shape. FerroTERM's `ferroterm-sync` should pass its
  `[server_admin]` defaults this way and drop the guidance in its book and
  scripts that tells an operator to write `timeout = "30min"` and
  `retry.max_attempts = 1` out in full (#345).

## [0.4.1] - 2026-11-09

### Changed

- `removed::stale` takes `preparing`, the release being prepared, and its
  documentation names the two ways a version moves: a crate whose version
  moves early passes `env!("CARGO_PKG_VERSION")`, and a product whose
  workspace version moves only at the release cut (FerroFED, FerroEHR)
  passes the release it prepares, so it calls `stale` directly and needs no
  test of its own that accepts the current or the next version. The
  signature is unchanged (#339).

## [0.4.0] - 2026-11-09

### Added

- `removed::Retired`: a retired key as a section declares it, with what
  took its place and `since`, the crate release that retired it
  (`Retired::replaced`, `Retired::removed`), and `Removals::check` and
  `Removals::check_under`, which refuse a set key through its declaration.
- `removed::stale`: the declarations whose release is not the crate's
  version. One unit test per crate runs it, so the pull request that moves
  a version past a refusal's release fails until the refusal is deleted:
  a removal aid lives for one release (the owner's rule of 2026-11-09)
  (#329).

### Removed

- Breaking: `Loader::rename`, `loader::Deprecation`, `Loaded::deprecations`,
  `ConfigError::Renamed` and the `# deprecated:` line of `check_report`.
  Reading a retired key under its new name is legacy support the
  one-release rule forbids, and no product called it; an old name is now
  an unknown key (#329).
- Breaking: `Removals::replaced` and `Removals::retired`; a refusal goes
  through its `Retired` declaration (#329).

## [0.3.0] - 2026-11-09

### Added

- `units::Duration`, one span of time written as a whole number and a
  UCUM unit with no space (`"500ms"`, `"30s"`, `"10min"`, `"12h"`, `"7d"`),
  and `units::ByteSize`, one amount of data written with an IEC 80000-13
  binary unit (`"64MiB"`). A bare number is refused, `m` (the metre in
  UCUM) is refused naming `min`, and a decimal unit (`MB`) is refused
  naming the binary one. Each renders in the largest exact unit, so
  `config check` shows `"1h"` for `"3600s"`, and the environment and
  `--set` carry the same strings (#310).
- `removed::Removed`, a field that reads a retired key and keeps none of
  its value, and `removed::Removals`, which gathers every retired key a
  configuration set and refuses them at once, each naming its replacement
  (`removed::RemovedKeys`). It is the shared form of the refusal
  `ferrohealth-smart` carried for itself (#310).
- `tls::TlsClientSection` and `tls::TlsVersion`, the outbound TLS keys of a
  table that names a remote service and the oldest TLS version spoken,
  with `TlsClientSection::names_material`. `TlsVersion` orders oldest
  first, so the higher of two minimums is their `max` (#310).
- Feature `schema`: `schemars::JsonSchema` on each type above, for a
  product that generates its configuration reference from its types
  (#310).

### Changed

- Breaking: the crate moves to 0.3.0 with the `ferrohealth-server` 0.7
  move of `TlsClientSection` and `TlsVersion` to this crate. A product
  names them as `ferrohealth_config::tls::*` (#310).

### Fixed

- The refusals of a `min_version` of `"1.0"`, `"1.1"` or no TLS version
  quote the versions in backticks, so the loader's masking of quoted values
  no longer hides them (#310).

## [0.2.10] - 2026-11-06

### Added

- An array of tables, such as `[[auth.issuer]]`, is set from the
  environment by element index: `<PREFIX>__AUTH__ISSUER__0__URL` sets
  `url` of the first element, and `--set auth.issuer.0.url=…` or
  `--set auth.issuer[0].url=…` does the same. An index overrides the
  file's element key by key and the next index past the end adds one, so a
  deployment configured only through the environment can declare its
  issuers. An index with a leading zero, one that skips an element and one
  under a key that holds no array of tables are refused as
  `ConfigError::OverrideIndex`, `ConfigError::OverrideGap` and
  `ConfigError::OverrideArray`; every element keeps
  `deny_unknown_fields` and its `<key>_file` secrets (#246).
- `Provenance::source` and `Provenance::variable` read a key set by element
  index as set there, and an array of tables as set by the strongest layer
  that set it or one of its elements (#246).

## [0.2.9] - 2026-11-05

### Changed

- The configuration loader splits by concern into private modules,
  with the public API and the behaviour unchanged (#216, #217).

## [0.2.8] - 2026-10-29

### Fixed

- A refusal of a value of the wrong type no longer echoes the value when
  it is not a string. serde renders a refused integer, float, boolean or
  character in backticks (``invalid type: integer `73194426`, expected a
  string``), which the masking of double-quoted values let through, so a
  secret written unquoted in the file reached the refusal's `reason`, its
  `Display` and every log line that rendered it. The refused value of every
  `invalid type` and `invalid value` message is now masked whatever its
  quoting; the key and the expected type still show, and so do the field
  and variant names of `unknown field`, `missing field` and `unknown
  variant` (#186).
- A refusal inside an array of tables, such as `[[pixm.manager]]`, names
  its key with the element's index (`pixm.manager[1].method`), where it
  named no key; an unknown key there names its suggestion the same way,
  and the variable that set the array is named when an override set it.
  `Provenance::source` and `Provenance::variable` read such a key as the
  key of its array (#187).

## [0.2.7] - 2026-10-28

### Added

- `Loaded::table_with_secrets` returns the table the file, the environment
  and the `--set` pairs set, with every renamed key under its new name and
  every override typed as the tree took it. The defaults are left out, so
  the table read again as the file gives the same tree. It holds secrets as
  read, and the `Debug` rendering of `Loaded` leaves it out, so a product
  that keeps configuration revisions takes the table from the loader in
  place of placing the overrides a second time (#156).
- `Provenance::secret_source` answers where a secret's setting came from,
  counting the secret and its `<key>_file` sibling as one setting: either
  name gives the stronger source of the two, so a settings page reads one
  source for both (#157).

## [0.2.6] - 2026-10-27

### Added

- `Loader::defaults` layers a product's defaults for a dotted key, from any
  `Serialize` value such as a shared crate's section, under the file, the
  environment and the `--set` pairs. A key no source sets takes the
  product's value in place of the section type's `Default`, so a partial
  table keeps every product default it does not name, and the provenance
  reports the key as `default` (#140).

## [0.2.5] - 2026-10-26

### Fixed

- The loader no longer refuses a variable under the prefix outside the
  override form. Product prefixes nest (`FERROTERM`, `FERROTERM_CONSOLE`,
  `FERROTERM_SYNC`), so a shell that set one binary's variables stopped
  another from starting. Only an unknown key named by a `<PREFIX>__…`
  override is refused; `strict::sweep` stays for a binary whose prefix no
  other extends (#114).

### Added

- `Loader::reserved` returns the names `Loader::reserve` recorded.

## [0.2.4] - 2026-10-26

### Changed

- Requires `ferrohealth-secret` as `0.2.0`, a caret requirement in place of the exact pin, so a product takes a patch of that crate without waiting for a release of this one.

## [0.2.3] - 2026-10-26

### Fixed

- A refusal of an unknown section that a `<PREFIX>__SECTION__KEY` override
  created names that variable, as a refusal of an unknown key already did
  (#104).

## [0.2.2] - 2026-10-26

### Added

- `loader::Loader::fallback_composed`, a fallback whose value is composed
  from several environment variables, ordered with the other fallbacks and
  below the canonical override (#88).
- `libpq::url`, the `postgres://` URL composed from PostgreSQL's client
  environment (`PGHOST_UNPOOLED` or `PGHOST`, `PGPORT`, `PGDATABASE`,
  `PGUSER`, `PGPASSWORD`, `PGSSLMODE`), its userinfo percent-encoded (#88).

## [0.2.1] - 2026-10-26

### Fixed

- An invalid value in a nested table is refused once: the loader no longer
  adds a `missing field` refusal for the table it dropped the value from to
  look for further refusals (#84).

## [0.2.0] - 2026-10-26

### Added

- A top-level key through the environment: `<PREFIX>__KEY` (#58).
- `Loader::load_with` and `Loader::load_sources_with`, the `--set key=value`
  layer above the environment, reported as the `set` source (#59).
- Comma-separated environment values for a key that wants a sequence (#60).
- `Loader::fallback`, a variable such as `DATABASE_URL` or `PORT` that sits
  below the canonical override and may transform its value (#61).
- `Loader::rename`, a renamed key read under its old name until a release,
  reported in `Loaded::deprecations`, in the log and in `check_report`; both
  names set at once is refused as `ConfigError::Renamed` (#62).
- Up to `MAX_REFUSALS` invalid keys reported at once as
  `ConfigError::Refusals` (#63).

### Changed

- It builds on `ferrohealth-secret` 0.2.0.
- `Loader` no longer implements `PartialEq` and `Eq`, since an alias may
  carry a transform function; `provenance::Source` gains `Set` (#59, #61).

## [0.1.0] - 2026-10-26

### Added

- `loader::Loader`, the one configuration loader of the family: the tree's
  defaults, an optional TOML file named by the caller or by
  `<PREFIX>_CONFIG`, and the environment, where `<PREFIX>__SECTION__KEY`
  sets a key and an alias such as `RUST_LOG` sets the key it names; an
  override is placed typed only where the tree wants a value that is not a
  string (#14).
- Strict loading: an unknown key and a value of the wrong type are refused
  with the dotted key, the variable that set it and the closest known key,
  and every variable under the prefix that is neither an override, an alias
  nor reserved is refused with the spelling it probably meant; no refusal
  quotes a value (#14).
- `provenance::Provenance`, where each key came from: the default, the file
  or the environment with its variable (#14).
- `report::check_report`, the `config check` rendering: every key with its
  value and source, secrets shown as `***` through the types of
  `ferrohealth-secret` (#14).

[Unreleased]: https://github.com/FerroHEALTH/FerroSYS/compare/ferrohealth-config-v0.5.3...HEAD
[0.5.3]: https://github.com/FerroHEALTH/FerroSYS/compare/ferrohealth-config-v0.5.2...ferrohealth-config-v0.5.3
[0.5.2]: https://github.com/FerroHEALTH/FerroSYS/compare/ferrohealth-config-v0.5.1...ferrohealth-config-v0.5.2
[0.5.1]: https://github.com/FerroHEALTH/FerroSYS/compare/ferrohealth-config-v0.5.0...ferrohealth-config-v0.5.1
[0.5.0]: https://github.com/FerroHEALTH/FerroSYS/compare/ferrohealth-config-v0.4.5...ferrohealth-config-v0.5.0
[0.4.5]: https://github.com/FerroHEALTH/FerroSYS/compare/ferrohealth-config-v0.4.4...ferrohealth-config-v0.4.5
[0.4.4]: https://github.com/FerroHEALTH/FerroSYS/compare/ferrohealth-config-v0.4.3...ferrohealth-config-v0.4.4
[0.4.3]: https://github.com/FerroHEALTH/FerroSYS/compare/ferrohealth-config-v0.4.2...ferrohealth-config-v0.4.3
[0.4.2]: https://github.com/FerroHEALTH/FerroSYS/compare/ferrohealth-config-v0.4.1...ferrohealth-config-v0.4.2
[0.4.1]: https://github.com/FerroHEALTH/FerroSYS/compare/ferrohealth-config-v0.4.0...ferrohealth-config-v0.4.1
[0.4.0]: https://github.com/FerroHEALTH/FerroSYS/compare/ferrohealth-config-v0.3.0...ferrohealth-config-v0.4.0
[0.3.0]: https://github.com/FerroHEALTH/FerroSYS/compare/ferrohealth-config-v0.2.10...ferrohealth-config-v0.3.0
[0.2.10]: https://github.com/FerroHEALTH/FerroSYS/compare/ferrohealth-config-v0.2.9...ferrohealth-config-v0.2.10
[0.2.9]: https://github.com/FerroHEALTH/FerroSYS/compare/ferrohealth-config-v0.2.8...ferrohealth-config-v0.2.9
[0.2.8]: https://github.com/FerroHEALTH/FerroSYS/compare/ferrohealth-config-v0.2.7...ferrohealth-config-v0.2.8
[0.2.7]: https://github.com/FerroHEALTH/FerroSYS/compare/ferrohealth-config-v0.2.6...ferrohealth-config-v0.2.7
[0.2.6]: https://github.com/FerroHEALTH/FerroSYS/compare/ferrohealth-config-v0.2.5...ferrohealth-config-v0.2.6
[0.2.5]: https://github.com/FerroHEALTH/FerroSYS/compare/ferrohealth-config-v0.2.4...ferrohealth-config-v0.2.5
[0.2.4]: https://github.com/FerroHEALTH/FerroSYS/compare/ferrohealth-config-v0.2.3...ferrohealth-config-v0.2.4
[0.2.3]: https://github.com/FerroHEALTH/FerroSYS/compare/ferrohealth-config-v0.2.2...ferrohealth-config-v0.2.3
[0.2.2]: https://github.com/FerroHEALTH/FerroSYS/compare/ferrohealth-config-v0.2.1...ferrohealth-config-v0.2.2
[0.2.1]: https://github.com/FerroHEALTH/FerroSYS/compare/ferrohealth-config-v0.2.0...ferrohealth-config-v0.2.1
[0.2.0]: https://github.com/FerroHEALTH/FerroSYS/compare/ferrohealth-config-v0.1.0...ferrohealth-config-v0.2.0
[0.1.0]: https://github.com/FerroHEALTH/FerroSYS/releases/tag/ferrohealth-config-v0.1.0
