<!-- SPDX-FileCopyrightText: Cadasto B.V. -->
<!-- SPDX-License-Identifier: BUSL-1.1 -->

# Changelog of ferrohealth-perf

Every change a product sees is recorded here, following
[Keep a Changelog 1.1.0](https://keepachangelog.com/en/1.1.0/). The crate
follows [Semantic Versioning](https://semver.org/spec/v2.0.0.html) and is
released by the tag `ferrohealth-perf-vX.Y.Z`.

## [Unreleased]

## [0.33.4] - 2026-12-21

### Changed

- An A/B group the base answered only 404, with no request answered as
  expected, is a route the change adds (#693). The verdict names it as
  new and holds it to the plan's absolute budgets alone, its expected
  status and its timeout: a head failure on it fails the run, and its
  latencies are not compared. Any other base failure still exits 2.

## [0.33.3] - 2026-12-20

### Changed

- An A/B run whose base answered any request other than expected cannot
  be judged and exits 2, naming each of the base's failures by group and
  kind, unless a metric breaches (#690). The head's failures beside it are
  warnings. A run where only the head answered other than expected still
  fails with exit 1.

## [0.33.2] - 2026-12-16

### Added

- A request's `client_assertion.key_file` takes a per-arm value, `@NAME@`,
  filled with the arm's other values, so each arm of an A/B run signs its
  assertions with a key generated when the arm starts and none is committed
  (#680). Each arm's key is read once its values fill the plan; a key file
  that is missing or holds no usable key after filling refuses the run
  before any phase, naming the arm, the instance and
  `client_assertion.key_file`, and printing no key material. The library
  form is `Credentials::transport`, the TLS material alone, and
  `Credentials::signing`, the request signers of one filled plan beside it.

## [0.33.1] - 2026-12-14

### Added

- `ferrohealth-perf gate` runs a whole A/B gate around a product's arm
  command, so no product keeps a copy of the mechanics (#660). It resolves
  the base as `base` does and extracts it with `git archive`, or takes
  `--base-dir`. It runs `--build` in each tree and `--arm` once per arm,
  reads the values file each arm writes (`URL`, `PID` or `CGROUP`,
  `DATABASE_URL`, `MLLP_ADDRESS`, `VAR`, `STOP`) and runs `ab` over both.
  It stops both arms on every way out, `SIGINT` and `SIGTERM` included. The
  library form is `gate::run`, and `ab::arm::servers` builds an arm's
  instances for both `ab` and `gate`.
- `.github/workflows/perf-gate.yml` in FerroSYS, the reusable workflow a
  product calls to run `gate` with the version it pins: it checks out the
  full history, installs the tool, runs the gate over the product's arm
  and build commands and uploads `target/perf/` (#660). The README's
  "A product's A/B gate" shows a product's job reduced to that call, its
  plan and its arm command.

## [0.33.0] - 2026-12-14

### Added

- A request's `client_assertion` table takes `header`: the assertion is
  signed fresh for every send as before and goes in that header field as
  `Bearer <JWT>` in place of the form body, as a CDS Hooks 2.0 client
  authenticates every call to a service (Trusting CDS Clients) (#659). Its
  `aud` is the request's URL without query by default, the service
  endpoint CDS Hooks names. A request with a header assertion needs no
  form `content-type`; a `header` that is no field name, or that is also
  one of the request's `headers`, refuses the plan.
- The `path` of a `[vars.<name>]` data file may hold a per-arm value
  (`@NAME@`), so each arm of an A/B run reads its own rows under one
  variable, for records whose ids each arm's server assigns (#658). Such a
  file is read and checked when the arm's values fill the plan, before any
  phase, and its placeholder needs a value as any other does.
- `ferrohealth-perf base [REF] --contract <path>` prints the commit an A/B
  run's base arm is built from and, on a second line, why (#657): the
  merge base of `HEAD` with `REF`, else the newest `v*` tag before `HEAD`
  moved to the oldest later first-parent commit that carries every
  `--contract` path when the tag lacks one, else the first parent of
  `HEAD`. A shallow clone, a release followed by no commit with the
  contract and a ref git cannot resolve exit with 2. The library form is
  `base::resolve`.

### Changed

- Breaking: `plan::ClientAssertion` has the field `header`, and
  `credentials::Credentials::assertion` returns a
  `credentials::Assertion`, the form fields or the header field and its
  value, in place of the form fields as a `String` (#659). A consumer of
  the library that builds a `ClientAssertion` sets `header: None`, and one
  that calls `assertion` matches `Assertion::Form` for what it returned
  before.
- The crate builds with Rust 1.100.1 and declares Rust 1.99 as its minimum
  supported version (`rust-version`), the toolchain minus one minor release
  as every FerroHEALTH crate does; it was 1.98. The manifest no longer sets
  `homepage`, which repeated the `repository` URL and which Cargo 1.100
  reports as redundant.

## [0.32.0] - 2026-12-14

### Changed

- Breaking: `ferrohealth-server` is required at 0.17 (#655), another
  compatibility line than 0.16, so a product that names its types beside
  this crate moves to `ferrohealth-server` 0.17 with it.

## [0.31.0] - 2026-12-10

### Changed

- Breaking: `ferrohealth-smart` is required at 0.41 (#638), another
  compatibility line than 0.39, so a product that names its types beside
  this crate moves to `ferrohealth-smart` 0.41 with it.

## [0.30.1] - 2026-12-10

### Changed

- rustls is required at 0.23.48 or newer, without the `prefer-post-quantum`
  feature, which has no effect from that release on (#635).

## [0.30.0] - 2026-12-09

### Changed

- Breaking: every database is reached only with `sslmode=verify-full`, a
  loopback host, `localhost` and a Unix socket included (#627). The tool
  judges its database URL with `ferrohealth-config`'s
  `libpq::judge_transport_strict` and has no plaintext path left; a URL
  that reached a local PostgreSQL in the clear is refused with
  `DatabaseError::Transport` naming the key and the mode. A CI job gives
  its PostgreSQL a certificate for `localhost` from a CA made for the job
  and names that CA in `sslrootcert`. It requires `ferrohealth-config`
  0.5.3.

### Added

- `database::connect(url)` opens a `tokio_postgres::Client` to a database
  over the same verified TLS as `database::Transactions`.

## [0.29.0] - 2026-12-07

### Changed

- Breaking: `load::drive` takes the item of the plan's cycle the schedule
  starts at, and `ab::Pair` records `follower_start`, the item the pair's
  follower started at (0 in a report written before 0.29.0). A consumer of
  the library passes 0 to `drive` to keep the plan's order, and sets the
  field when it builds a `Pair`. A reader before 0.29.0 refuses a report
  that carries it, as it refuses any unknown field.

### Fixed

- `ab` no longer biases a pair's latencies by which arm leads (#611). Both
  arms started their cycle at the plan's first item, so the leader's
  request of each item landed half an interval after the follower's
  request of the item before it, and the follower's after the leader's
  request of the same item; an item longer than half an interval slowed
  the leader's next request in every pair it led. The follower now starts
  `(n + 1) / 2` items in for `n` requests and messages, and with `n` odd
  each arm meets the other's requests in the same order. No start makes an
  even count symmetric, so for one the follower starts where the leader
  does and the verdict warns to give the plan an odd count.

## [0.28.0] - 2026-12-07

### Added

- `ferrohealth-perf run --no-process` runs against a server whose process
  the runner cannot see, such as one in a Podman machine's virtual machine
  or on another host (#588). The load phases and their latencies are
  measured as before; the server's CPU and memory are not read, the report
  and the summary name the target as one whose CPU and memory are not
  read, and the verdict notes each reading it lacks, never a zero. The flag
  cannot be combined with `--pid`, `--cgroup`, `--container` or `--update`.
- The verdict notes a load phase whose CPU or memory was not read, whatever
  the target.

### Changed

- Breaking: `process::Target` gains the variant `Unseen`, which reads as a
  sample with neither value; a consumer of the library that matches it
  exhaustively adds it.

## [0.27.0] - 2026-12-07

### Added

- The database client reaches a host on the network over verified TLS
  (#590). A URL with `sslmode=verify-full` is spoken over rustls with the
  family provider and TLS 1.3 alone, the server's chain verified against
  the roots of `sslrootcert` (a PEM file, `system` for the platform's
  roots, libpq's `~/.postgresql/root.crt` when the URL names none) and its
  certificate against the host. `verify-full` is read from a `postgres://`
  URL; the same mode in a keyword/value string is refused with
  `DatabaseError::KeywordForm`.

### Changed

- Breaking: a database URL is held to the transport rule of
  `ferrohealth_config::libpq::judge_transport` under the production
  profile, with no escape hatch (#590). A host on the network named with
  any `sslmode` short of `verify-full`, or with none, is refused before a
  connection is tried, where it was connected to in the clear. A loopback
  host, `localhost` and a Unix socket are reached as their URL is written,
  as before. `DatabaseError` gains the variants `Transport`,
  `KeywordForm`, `Home`, `Pem`, `Anchor`, `NoCertificate`, `Verifier` and
  `Tls`; a consumer of the library that matches it exhaustively adds them.

## [0.26.1] - 2026-12-04

### Fixed

- A stalled phase's answers other than expected are left out of the
  judgement, as its latencies already were: `ab` and `compare` no longer
  fail a run (exit 1) on the failures of a phase they declared stalled and
  do not judge. Each such failure is a warning naming the phase, and the
  stall keeps the run one that cannot be judged (exit 2) unless the A/B run
  has enough other pairs to judge. A failure in a phase that did not stall
  still fails the run (#548).

## [0.26.0] - 2026-12-03

### Changed

- Breaking: the gate builds on `ferrohealth-server` 0.16, whose stack
  answers its refusals as RFC 9457 problem details by default (#514). The
  CLI, its flags and its report are unchanged; a consumer of the library
  moves to `ferrohealth-server` 0.16 with it.
- Breaking: `steadiness::Ratio::high` is an `Option<f64>`, none when the
  later half's interval is open above, and `Ratio::low` is 0 when the
  earlier half's is. A window's steadiness takes no bound from the upper
  end of an interval open above, so a short window's p95 can no longer
  refuse the window on its slowest sample. A consumer of the library reads
  `high` as an `Option` (#531).

### Fixed

- `ab` counts a latency quantile as breached in a pair only when the
  head's 95 % interval lies wholly above the base's, scaled by the
  tolerance and the noise floor; a pair worse on the point estimate whose
  intervals overlap, or whose base interval is open above, shows no breach
  and the check's rule names it. Every interval open above (its upper rank
  past the slowest sample) is a warning, and `quantile::open_above` reports
  it (#522).

## [0.25.0] - 2026-12-02

### Changed

- Breaking: the gate builds on `ferrohealth-server` 0.15, which answers a
  handler that runs past the request timeout `503` where it answered `408`
  (RFC 9110 §15.5.9). The CLI, its flags and its report are unchanged; a
  consumer of the library moves to `ferrohealth-server` 0.15 with it
  (#511).

## [0.24.1] - 2026-12-01

The tag `ferrohealth-perf-v0.24.0` was cut without the release edits of this
section and was never published; 0.24.1 is the first release of this change.

### Added

- Each load phase of a report records when the two halves of its measured
  window ran, by the wall clock: `halves`, with `first` and `second`, each
  with `from` and `to` in RFC 3339 UTC, split where the arrivals are
  split. A product can now set a half that a pair was refused on beside
  its own logs, such as a database's autovacuum entries. A report written
  before 0.24.1 still reads, with the field absent; a reader before 0.24.1
  refuses a report that carries it, as it refuses any unknown field.
  Breaking for a library consumer that builds a `LoadReport`, which now
  sets `halves` (#507).

## [0.23.0] - 2026-11-30

### Changed

- Breaking: the gate builds on `ferrohealth-smart` 0.39 and jiff 1.0, so a
  workspace that links the gate's library resolves one jiff. The CLI, its
  flags and its report are unchanged; a consumer of the library moves to
  `ferrohealth-smart` 0.39 with it (#500).

## [0.22.0] - 2026-11-29

### Fixed

- Breaking: each arm of an A/B run can run on two instances or more,
  which the pairs take in turn, two pairs in a row per instance. Two
  instances of one build on one runner can differ by 20 to 30 % on some
  groups for a whole run, which the spread of one arm's phases never
  showed, so identical builds breached. Each load metric is now judged on
  the median over the pairs of the head's value over the base's, and its
  noise floor is the widest of the two arms' spread and the spread of
  those pair ratios, so the spread between instances is in it. An arm on
  one instance still runs, and the verdict notes that the floor lacks
  that spread (#489).
- Breaking: `--base-url`, `--head-url` and every per-instance flag take
  one value per instance, and a plan value given as `N:NAME=VALUE` fills
  instance `N` alone. `AbOptions` takes `Instances<Server>` per arm
  (`ab::instances`), `AbReport` lists each arm's instances, `Pair`
  records `base_instance` and `head_instance`, `ArmValues` holds the
  values of each instance, `ab::judge` moves to `ab::judge::judge`, and
  the A/B report's schema is 2; a report of schema 1 still reads, as one
  instance per arm (#489).

## [0.21.0] - 2026-11-29

### Fixed

- Breaking: a group is judged steady on the interval of each ratio, which
  the halves' 95 % rank intervals bound, and no longer on its point alone.
  A group refuses the window only when an interval lies wholly outside 0.8
  to 1.25. A ratio wider than that band says nothing, and a window is
  steady only when no group refuses and a group carrying the most samples
  is judged steady, so the p95 of a few dozen samples can no longer refuse
  a window on noise, and a window too sparse to judge cannot be judged.
  `Steadiness` and `STEADY` move from `report` to the new `steadiness`
  module, `Ratios` is replaced by `GroupSteadiness`, which holds its
  `samples` and a `Ratio` with `low` and `high` per quantile, and
  `Steadiness::unsteady` by `refusing`, `largest` and
  `GroupSteadiness::judgement` (#486).

## [0.20.0] - 2026-11-28

### Changed

- Breaking: a load phase, and in A/B mode the head over the base, is judged
  steady per group. Every group whose halves resolve a p50 or p95 must hold
  its second half over its first within 0.8 to 1.25, and a refusal names
  each group out of range. The median of the whole mix decided before, so a
  plan whose fast and slow groups stood in about equal shares was refused
  though each group held steady. `Steadiness` holds `groups` of the new
  `Ratios`, gains `unsteady`, and `LoadReport::overall_halves` is removed
  (#483).

## [0.19.0] - 2026-11-28

### Added

- Breaking: a request's `client_assertion` table signs a fresh
  `private_key_jwt` client assertion (RFC 7523 §2.2) for every send and
  appends it to the form body, so a plan can put a token endpoint's client
  credentials grant under load. The key is read by `ferrohealth-smart`'s
  `AssertionKey`; each assertion carries a new `jti` and `iat` now, and its
  `aud` is the request's URL unless the table names one. `Request` gains
  `client_assertion`, `CredentialError` gains `Assertion`, and
  `Credentials::assertion` signs one (#480).

## [0.18.0] - 2026-11-28

### Changed

- Breaking: the load client and the MLLP sender verify through
  `ferrohealth-server` 0.14's platform configuration. A target whose chain
  reaches a root of `[load] trust_roots_file` is cleared for revocation
  before the load phase, and the run is refused when it cannot be; an MLLP
  listener is cleared at its first connection, and a failed check counts
  each send as a `revocation` failure. `[load]
  trust_roots_without_revocation_file` takes the roots of a PKI that
  publishes no CRL or OCSP. `Credentials::apply` returns the builder
  itself, and `Credentials::keep_cleared` clears the targets
  (#470).

## [0.17.0] - 2026-11-28

### Changed

- Breaking: a request's `dpop_key_file` is read by `ferrohealth-smart`'s
  `DpopKey`, the family's client key. A P-256 or P-384 key signs ES256 or
  ES384, and an ML-DSA-44, ML-DSA-65 or ML-DSA-87 key in PKCS#8 signs ML-DSA
  proofs (RFC 9964), so a plan can put a server's ML-DSA verification under
  load. `credentials::DpopKey` is removed, `Credentials::dpop` gives way to
  `Credentials::proof`, and `CredentialError::Parse` and
  `CredentialError::Sign` carry their cause (#450).

## [0.16.0] - 2026-11-22

### Added

- Breaking: per-arrival variables. A plan declares `[vars.<name>]` tables
  of a `counter`, a seeded `random` integer, a `uuid`, a `list` pick or a
  row of a JSON Lines or CSV `file`, and names them as `{{name}}` or
  `{{name.field}}` in a request's path, header values and body and in an
  HL7 v2 message file, so each arrival sends values of its own and a feed
  at rate revises many records instead of queueing on one. The sequences
  are fixed by the new `[load] seed` (0 by default) and continue across
  the phases sent to one server; the report records the seed as
  `plan.seed`. The values are drawn before each arrival's intended instant,
  so the schedule is unchanged. A plan without `[vars]` is sent as before.
  `Plan` gains `vars`, `LoadSettings` gains `seed`, `PlanIdentity` gains
  `seed`, `Endpoints::new` and `Endpoints::filled` return the new
  `EndpointsError`, which takes the place of `RunError::Mllp` as
  `RunError::Endpoints`, and `PlanError` and `LoadError` gain a `Template`
  variant (#412).

## [0.15.0] - 2026-11-21

### Changed

- The gate builds on ferrohealth-server 0.12, which can decode a gzip or
  Brotli request body; the CLI, its flags and its report are unchanged
  (#408).

## [0.14.0] - 2026-11-17

### Changed

- The gate builds on ferrohealth-server 0.11, whose overload bound lets a
  request wait briefly for a slot; the CLI, its flags and its report are
  unchanged (#403).

## [0.13.0] - 2026-11-17

### Added

- Breaking: the load report gives the generator's lag at p50
  (`lag_p50_ms`) and its largest value (`lag_max_ms`) beside its p99, so a
  run shows how much of each latency the generator itself added and
  whether it kept up. `LoadReport` gains both fields, and
  `quantile::max_ms` reads a histogram's largest sample (#400).

### Fixed

- The open-loop schedule woke on tokio's timer, which rounds a deadline up
  to its next millisecond tick, so every latency carried up to a
  millisecond of the generator's own wake lag. The schedule now runs on a
  thread of its own that sleeps on the operating system until a margin
  before each intended instant and yields through the rest; the margin
  follows how late the host's sleeps wake. Every latency is still timed
  from the intended instant, so a late send is still charged in full. The
  lag is now measured where the send starts, after the hand-off to the
  runtime. Dropping a phase's future stops its schedule at the next
  arrival (#400).

## [0.12.0] - 2026-11-15

### Changed

- The gate builds on ferrohealth-server 0.10, whose overload bound is always
  on; the CLI, its flags and its report are unchanged (#398).

## [0.11.0] - 2026-11-15

### Changed

- The gate builds on ferrohealth-server 0.9, which builds on
  ferrohealth-telemetry 0.5; the CLI, its flags and its report are unchanged
  (#391).

## [0.10.0] - 2026-11-12

### Changed

- Breaking: `HistogramError::Base64` carries `histogram::NotBase64`, the
  crate's own type, in place of `base64::DecodeError`. Its `Display` is the
  decoder's account of the offending symbol or length, as before, and the
  crate's API names no `base64` type, so a later move of that dependency's
  line is no break. The crate takes base64 0.23.1 (#383).

## [0.9.0] - 2026-11-10

### Changed

- Breaking: the plan's `[load] max_lag_ms` is optional
  (`LoadSettings::max_lag_ms` is an `Option<u64>`), and when a plan names
  none the generator's lag bound is half the interval between two
  arrivals, `500 / rate` ms (`LoadSettings::lag_bound_ms`): 10 ms at the
  default 50 per second as before, 25 ms at 20. Every latency is timed
  from the intended instant, so the lag hides nothing; the bound keeps
  each arrival between its neighbours and an A/B pair's arms taking
  turns. A plan that names `max_lag_ms` keeps it. On 4-vCPU hosted
  runners the fixed 10 ms refused two thirds of FerroFED's phases while
  their schedule held (#357).
- Breaking: an A/B pair is judged steady when the head's second half over
  its first, over the base's, lies within 0.8 to 1.25 on p50 and p95; a
  drift of the runner that reaches both arms no longer makes the run one
  that cannot be judged. `AbReport` gains `wanted`, the judgeable pairs
  the run set out to measure: a pair that cannot be judged is left out
  with a warning and one more pair, led by the same arm, is measured in
  its place, up to `ab::EXTRA_PAIRS` (two) beyond `--pairs`, so one such
  pair no longer costs the product a whole retry on a fresh runner. A
  report without `wanted` judges every pair, as before (#358).
## [0.8.0] - 2026-11-09

### Changed

- Breaking: the load plan builds on `ferrohealth-config` 0.4 (its
  `min_version` is that release's `TlsVersion`) and `ferrohealth-server`
  0.8 (#329).
- The load plan links `ferrohealth-server` 0.8, which deletes the named
  refusals of the `[server]` keys 0.7.0 retired (#328).

## [0.7.0] - 2026-11-09

### Changed

- Breaking: the load plan's `min_version` is
  `ferrohealth_config::tls::TlsVersion` and `LoadSettings::tls` returns
  `ferrohealth_config::tls::TlsClientSection`, which moved there from
  `ferrohealth-server` 0.7. The plan's keys and behaviour are unchanged
  (#313).

## [0.6.0] - 2026-11-08

### Changed

- Breaking: the load client and the MLLP sender read `[load]
  client_identity_file` and `trust_roots_file` through
  `ferrohealth-server`'s `tls_client::TlsClient`, the reader of every
  FerroHEALTH product's outbound TLS keys. The HTTP client takes them
  through `TlsClient::apply`, and the MLLP connector through
  `TlsClient::platform_config`, which verifies through the platform's
  verifier with the extra roots, as the HTTP client does. Both speak TLS 1.3
  unless the new `[load] min_version` lowers it to `"1.2"`. Until now the
  MLLP sender also spoke TLS 1.2 by default, so a plan against a TLS 1.2
  peer sets `min_version = "1.2"`. A refused identity or roots file names
  the `load.client_identity` or `load.trust_roots_file` key. In the library,
  `credentials::Credentials::apply` returns a `Result`,
  `credentials::CredentialError` gains `Tls` with the family's
  `TlsClientError`, and `plan::LoadSettings` gains `min_version` and
  `tls()` (#295).

## [0.5.2] - 2026-11-08

### Added

- `ferrohealth-perf ab` takes plan values per arm, `--base-var NAME=VALUE`
  and `--head-var NAME=VALUE`, each repeatable (#286). A product whose
  seeded record gets a server-assigned id, such as an id derived from the
  uid each arm's CDR assigns, names it as `@NAME@` in a request path,
  header value or body, or in an HL7 v2 message file, and each arm's copy
  of the plan is filled with that arm's value. A placeholder with no value
  for an arm, or a value that fills no placeholder, refuses the run with
  exit 2 before any phase, naming the placeholder and the arm. The report
  records both arms' values under `values`, `compare` reads them back, and
  the summary names them. In the library, `ab::run_with` takes the values
  as `ab::ArmValues` of `values::Values`, and `ab::run` sends the plan as
  written, as before.

### Fixed

- `ferrohealth-perf ab` runs the two load phases of a pair at once, each
  arm at the plan's rate with its arrivals half an interval after the
  other's (#287). On unchanged code, phases run one after the other put
  the head 0.66 to 1.27 of its base in p50 over eight GitHub runners
  (AMD EPYC 9V74, 9V45 and 7763, Intel Xeon 8370C and 8573C), because the
  runner's speed moved by up to a third from one phase to the next; side by
  side on the same runners, the same builds measured 0.95 to 1.03 in p50
  and 0.96 to 1.02 in CPU per request.
  The arm that leads alternates by pair and is recorded as the pair's
  `first`. A run takes about half as long, and the runner carries twice
  the plan's rate during a pair.

## [0.5.1] - 2026-11-08

### Fixed

- `ferrohealth-perf ab` measures 4 pairs by default and refuses an odd
  `--pairs` (#283). The pairs alternate (base first, then head first), so
  with an odd count the head ran second in one pair more than it ran first,
  and a drift that grows over the job (a runner warming up, a neighbour
  arriving) leaned against the head in most of the pairs, which is the
  count the judge fails on. With an even count the head's phases and the
  base's sit symmetrically in the job, so a linear drift moves both arms
  alike. `ab::run` raises an odd count to the next even one. Upgrade: a
  product that passes an odd `--pairs` passes an even one. A run of four
  pairs takes about a third longer than one of three.

## [0.5.0] - 2026-11-08

### Added

- `ferrohealth-perf ab` judges the head of a change against its base,
  both servers measured on one host in one job (#278). Runners that report
  the same CPU model and memory differ by 25 to 45 % in latency and CPU
  per request, so a baseline stored on one machine failed unchanged code
  on another. The product starts the base and the head side by side and
  names both (`--base-url` with `--base-pid`, `--base-cgroup` or
  `--base-container`, the same for `--head-*`, and an optional database
  per arm). The run holds the head's idle phase to the plan's absolute
  limits, then measures `--pairs` pairs of load phases (3 by default) in
  alternating order, base first in the first pair and head first in the
  next. Each load metric fails when the head's median over its phases is
  worse than the base's by more than the larger of the plan's tolerance
  and the noise floor measured within the two arms, and the head breaches
  in most of the pairs. A phase that stalled, lagged or was not steady
  still makes the run one that cannot be judged, exit 2. The JSON report
  and the Markdown summary show the base, the head, their ratio, the
  tolerance and the floor of every metric, and the order of every pair;
  `compare` judges a saved A/B report again.
- `[tolerance]` in the plan, the tolerance of each metric kind an A/B run
  judges with (#278). A run against a baseline keeps the entry's own.
- HL7 v2 messages over MLLP as load, beside the HTTP requests, in `run` and
  in `ab` (#279). `[[messages]]` names each message file and its group,
  and `[mllp]` the listener (`address`, `tls`, `server_name`); the command
  line's `--mllp-address`, `--base-mllp-address` and `--head-mllp-address`
  name it per server. Each send is framed by MLLP Release 1, carries a
  fresh MSH-10 and waits for its acknowledgment on the same connection,
  and its latency runs to the acknowledgment from the instant the send was
  due. An acknowledgment other than `AA` or `CA`, or one that echoes
  another MSH-10, counts as a failed request. Connections are kept, and a
  TLS listener takes the plan's client identity and trust roots.

### Changed

- Breaking: `compare::Check` gains `ratio`, `tolerance` and `floor`, set
  by an A/B run, and `plan::Plan` gains `tolerance` (#278), `mllp` and
  `messages` (#279). A report that 0.4 wrote still reads, and a plan with
  no requests is accepted when it sends messages.
- Breaking: `load::drive` takes `load::Endpoints`, the server's URL and its
  MLLP listener, in place of the base URL, and `run::RunOptions` gains
  `mllp_address` (#279).
- Breaking: `Report::write` is now the free function `report::write`,
  which writes an A/B report too (#278).

## [0.4.2] - 2026-11-07

### Fixed

- A run whose first load phase stalled names the stall alone and says to
  re-run the job on a fresh runner (#272); 0.4.0 and 0.4.1 also said "there
  is no baseline" although the file held the runner's entry.
- The host comparison treats two memory sizes of one rounded GiB as one
  host, so a run no longer warns of a memory difference from its own
  entry (#272).

## [0.4.1] - 2026-11-07

### Fixed

- A host shape keys its memory by the host's `MemTotal` rounded to the
  nearest GiB (#269). Runners of one size report a `MemTotal` a few KiB
  apart, so 0.4.0 split one runner size into several shapes and most fresh
  runners had no entry. An entry 0.4.0 wrote with an exact byte count is
  found by every host of its rounded size, and the message names the size
  in GiB.

## [0.4.0] - 2026-11-07

### Changed

- Breaking: a load breach is confirmed on fresh runs before it fails the
  gate (#265). When a load metric breaches its entry, `run` measures the
  load phase again, each time after its own warm-up, up to two more times,
  and fails the metric only when it breaches in most of the runs. A one-off
  stall or a noisy runner clears, and a real regression fails in every run.
  The JSON report moves to schema 3 with the further phases under
  `confirmations`, each check carries `runs` and `breached`, and its rule
  names in how many runs it breached; `compare` still reads schemas 1 and 2.
  No tolerance moves.
- Breaking: a baseline entry is keyed by the host shape, the CPU model and
  the total memory of the fingerprint together, so hosts of one CPU model
  and another memory size never share an entry (#265; one EPYC 9V45 ran
  about 35 % slower on another memory size). An entry committed by 0.3.0 is
  found only by a host of the memory size it recorded, and a host of
  another size exits 2 naming its shape. In the library `Baselines::entry`
  takes a `Shape`, `Baseline::model` is replaced by `Baseline::shape`, and
  `model_name` by the `Display` of `Shape`.

### Added

- A load phase where every route's p99 is over `[load] stall_ratio` (10 by
  default) times its p50 at once marks a stalled runner: it is reported,
  never judged, and the run exits 2; a stalled confirmation is not counted
  (#265).
- `ferrohealth-perf merge --baseline <file> <job>...` merges the baselines
  several `--update` jobs wrote into the committed one, per host shape: the
  median over the jobs and the committed entry, and as the noise floor the
  larger of their spread and every job's own floor, so the floor holds the
  spread between runners and not only within one (#265).
- A load phase presents the bindings of a sender-constrained token (#264):
  `[load] client_identity_file`, a certificate chain and key presented on
  every TLS connection (RFC 8705 §3), with `[load] trust_roots_file` for an
  `https` target, and per request `dpop_key_file`, a P-256 key that signs a
  fresh `DPoP` proof for every send (RFC 9449 §4.2), with `ath` over the
  request's bearer token and the token under the `DPoP` scheme. A credential
  file that cannot be read or parsed refuses the plan. In the library,
  `load::drive` takes the `credentials::Credentials` it presents.

## [0.3.0] - 2026-11-07

### Changed

- Breaking: `--update` measures the noise floor across runs (#261). It runs
  `--runs` load phases (5 by default, at least 2), each after its own
  warm-up, writes each metric as their median, and writes as its noise
  floor how far the worst phase strayed from that median. The ratchet
  tightens a metric only when a new update's median is better, never from
  one lucky phase. A metric still fails past the larger of its tolerance
  and that floor, so no tolerance is loosened: a p99 tail that moves within
  what the runs showed passes, and a regression past it fails. The baseline
  file moves to schema 3. A schema-2 or older entry keeps its values marked
  `remeasure = true`; it judges no load phase (the run exits 2 asking for
  an update, the idle limits still judging), and the next `--update` on its
  model measures it afresh. Re-measure every committed entry after the
  upgrade. The JSON report moves to schema 2, with `calibration` a list of
  the update's further phases, and `compare` still reads a schema-1 report.
  In the library, `baseline::noise_floor` is replaced by `baseline::across`,
  `Baseline` gains `remeasure`, `Change` gains `Remeasured`, and
  `RunOptions` gains `runs`.

## [0.2.0] - 2026-11-07

### Changed

- Breaking: `perf/baseline.toml` holds one `[[baseline]]` entry per CPU
  model, keyed by the model string of the host fingerprint, because shared
  CI runners mix CPU generations and a load metric is comparable only on a
  like CPU (#258). `run` and `compare` judge the load phase against the
  entry for the runner's model. A model with no entry cannot be judged and
  exits 2, naming the model, the models the file holds and how to add the
  entry; the idle limits and the failed requests still judge that run, and
  a breach still exits 1. `--update` writes or tightens the entry for the
  runner's model alone and leaves every other entry as it was. The file
  moves to schema 2, and a schema-1 file is read as one entry of the model
  its host names, so a committed baseline keeps working. In the library,
  `baseline::Baselines` is the file with `read`, `parse`, `entry`, `with`
  and `write`; `Baseline` is one entry and loses `schema`, `read`, `parse`,
  `to_toml` and `write`; `compare::judge_file` judges against a file, and
  `run::conclude` takes the file.

## [0.1.1] - 2026-11-06

### Fixed

- The idle phase also counts the transactions that touch no relation, such
  as a loop of `SELECT 1`, which `pg_stat_database` leaves uncounted while
  their backend lives (#252). It samples the database's other client
  backends in `pg_stat_activity` every 50 ms on a connection of its own,
  and the idle transactions per second are the larger of that count and
  the `pg_stat_database` one. Reading the server's backends takes its
  role, a superuser or `pg_read_all_stats`.

## [0.1.0] - 2026-11-06

### Added

- The `ferrohealth-perf` binary, the performance gate a product's CI job
  runs against its server: `run`, with `--update`, and the offline
  `compare`, exiting 0 for a pass, 1 for a breach and 2 for a run that
  cannot be judged or a harness error (#249).
- The idle phase: the server's CPU time from `/proc/<pid>` or its cgroup
  v2 directory, and the database's transactions per second from
  `pg_stat_database`, each held to an absolute limit the product sets
  (#249).
- The load phase: the request set of `perf/plan.toml` sent open-loop at a
  fixed rate after a warm-up, latency timed from the intended instant, the
  generator's lag checked, per-group `HdrHistogram` latencies with p50, p95
  and p99 carrying 95 % rank intervals and withheld below their minimum
  samples, the steadiness check, peak memory, CPU per request and
  transactions per request (#249).
- `perf/baseline.toml`: a versioned baseline with per-metric tolerances
  and an A/A noise floor, which `--update` writes only from a run that
  passes and only lowers on the same plan (#249).
- The JSON report with the encoded histograms, written dated and as
  `latest.json` through a rename, the Markdown summary for
  `$GITHUB_STEP_SUMMARY`, and the host fingerprint with a warning when it
  differs from the baseline's (#249).

[Unreleased]: https://github.com/FerroHEALTH/FerroSYS/compare/ferrohealth-perf-v0.33.4...HEAD
[0.33.4]: https://github.com/FerroHEALTH/FerroSYS/compare/ferrohealth-perf-v0.33.3...ferrohealth-perf-v0.33.4
[0.33.3]: https://github.com/FerroHEALTH/FerroSYS/compare/ferrohealth-perf-v0.33.2...ferrohealth-perf-v0.33.3
[0.33.2]: https://github.com/FerroHEALTH/FerroSYS/compare/ferrohealth-perf-v0.33.1...ferrohealth-perf-v0.33.2
[0.33.1]: https://github.com/FerroHEALTH/FerroSYS/compare/ferrohealth-perf-v0.33.0...ferrohealth-perf-v0.33.1
[0.33.0]: https://github.com/FerroHEALTH/FerroSYS/compare/ferrohealth-perf-v0.32.0...ferrohealth-perf-v0.33.0
[0.32.0]: https://github.com/FerroHEALTH/FerroSYS/compare/ferrohealth-perf-v0.31.0...ferrohealth-perf-v0.32.0
[0.31.0]: https://github.com/FerroHEALTH/FerroSYS/compare/ferrohealth-perf-v0.30.1...ferrohealth-perf-v0.31.0
[0.30.1]: https://github.com/FerroHEALTH/FerroSYS/compare/ferrohealth-perf-v0.30.0...ferrohealth-perf-v0.30.1
[0.30.0]: https://github.com/FerroHEALTH/FerroSYS/compare/ferrohealth-perf-v0.29.0...ferrohealth-perf-v0.30.0
[0.29.0]: https://github.com/FerroHEALTH/FerroSYS/compare/ferrohealth-perf-v0.28.0...ferrohealth-perf-v0.29.0
[0.28.0]: https://github.com/FerroHEALTH/FerroSYS/compare/ferrohealth-perf-v0.27.0...ferrohealth-perf-v0.28.0
[0.27.0]: https://github.com/FerroHEALTH/FerroSYS/compare/ferrohealth-perf-v0.26.1...ferrohealth-perf-v0.27.0
[0.26.1]: https://github.com/FerroHEALTH/FerroSYS/compare/ferrohealth-perf-v0.26.0...ferrohealth-perf-v0.26.1
[0.26.0]: https://github.com/FerroHEALTH/FerroSYS/compare/ferrohealth-perf-v0.25.0...ferrohealth-perf-v0.26.0
[0.25.0]: https://github.com/FerroHEALTH/FerroSYS/compare/ferrohealth-perf-v0.24.1...ferrohealth-perf-v0.25.0
[0.24.1]: https://github.com/FerroHEALTH/FerroSYS/compare/ferrohealth-perf-v0.23.0...ferrohealth-perf-v0.24.1
[0.23.0]: https://github.com/FerroHEALTH/FerroSYS/compare/ferrohealth-perf-v0.22.0...ferrohealth-perf-v0.23.0
[0.22.0]: https://github.com/FerroHEALTH/FerroSYS/compare/ferrohealth-perf-v0.21.0...ferrohealth-perf-v0.22.0
[0.21.0]: https://github.com/FerroHEALTH/FerroSYS/compare/ferrohealth-perf-v0.20.0...ferrohealth-perf-v0.21.0
[0.20.0]: https://github.com/FerroHEALTH/FerroSYS/compare/ferrohealth-perf-v0.19.0...ferrohealth-perf-v0.20.0
[0.19.0]: https://github.com/FerroHEALTH/FerroSYS/compare/ferrohealth-perf-v0.18.0...ferrohealth-perf-v0.19.0
[0.18.0]: https://github.com/FerroHEALTH/FerroSYS/compare/ferrohealth-perf-v0.17.0...ferrohealth-perf-v0.18.0
[0.17.0]: https://github.com/FerroHEALTH/FerroSYS/compare/ferrohealth-perf-v0.16.0...ferrohealth-perf-v0.17.0
[0.16.0]: https://github.com/FerroHEALTH/FerroSYS/compare/ferrohealth-perf-v0.15.0...ferrohealth-perf-v0.16.0
[0.15.0]: https://github.com/FerroHEALTH/FerroSYS/compare/ferrohealth-perf-v0.14.0...ferrohealth-perf-v0.15.0
[0.14.0]: https://github.com/FerroHEALTH/FerroSYS/compare/ferrohealth-perf-v0.13.0...ferrohealth-perf-v0.14.0
[0.13.0]: https://github.com/FerroHEALTH/FerroSYS/compare/ferrohealth-perf-v0.12.0...ferrohealth-perf-v0.13.0
[0.12.0]: https://github.com/FerroHEALTH/FerroSYS/compare/ferrohealth-perf-v0.11.0...ferrohealth-perf-v0.12.0
[0.11.0]: https://github.com/FerroHEALTH/FerroSYS/compare/ferrohealth-perf-v0.10.0...ferrohealth-perf-v0.11.0
[0.10.0]: https://github.com/FerroHEALTH/FerroSYS/compare/ferrohealth-perf-v0.9.0...ferrohealth-perf-v0.10.0
[0.9.0]: https://github.com/FerroHEALTH/FerroSYS/compare/ferrohealth-perf-v0.8.0...ferrohealth-perf-v0.9.0
[0.8.0]: https://github.com/FerroHEALTH/FerroSYS/compare/ferrohealth-perf-v0.7.0...ferrohealth-perf-v0.8.0
[0.7.0]: https://github.com/FerroHEALTH/FerroSYS/compare/ferrohealth-perf-v0.6.0...ferrohealth-perf-v0.7.0
[0.6.0]: https://github.com/FerroHEALTH/FerroSYS/compare/ferrohealth-perf-v0.5.2...ferrohealth-perf-v0.6.0
[0.5.2]: https://github.com/FerroHEALTH/FerroSYS/compare/ferrohealth-perf-v0.5.1...ferrohealth-perf-v0.5.2
[0.5.1]: https://github.com/FerroHEALTH/FerroSYS/compare/ferrohealth-perf-v0.5.0...ferrohealth-perf-v0.5.1
[0.5.0]: https://github.com/FerroHEALTH/FerroSYS/compare/ferrohealth-perf-v0.4.2...ferrohealth-perf-v0.5.0
[0.4.2]: https://github.com/FerroHEALTH/FerroSYS/compare/ferrohealth-perf-v0.4.1...ferrohealth-perf-v0.4.2
[0.4.1]: https://github.com/FerroHEALTH/FerroSYS/compare/ferrohealth-perf-v0.4.0...ferrohealth-perf-v0.4.1
[0.4.0]: https://github.com/FerroHEALTH/FerroSYS/compare/ferrohealth-perf-v0.3.0...ferrohealth-perf-v0.4.0
[0.3.0]: https://github.com/FerroHEALTH/FerroSYS/compare/ferrohealth-perf-v0.2.0...ferrohealth-perf-v0.3.0
[0.2.0]: https://github.com/FerroHEALTH/FerroSYS/compare/ferrohealth-perf-v0.1.1...ferrohealth-perf-v0.2.0
[0.1.1]: https://github.com/FerroHEALTH/FerroSYS/compare/ferrohealth-perf-v0.1.0...ferrohealth-perf-v0.1.1
[0.1.0]: https://github.com/FerroHEALTH/FerroSYS/releases/tag/ferrohealth-perf-v0.1.0
