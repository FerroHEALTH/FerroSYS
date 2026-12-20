<!-- SPDX-FileCopyrightText: Cadasto B.V. -->
<!-- SPDX-License-Identifier: BUSL-1.1 -->

# ferrohealth-perf

The performance gate of the FerroHEALTH servers, part of
[FerroSYS](https://github.com/FerroHEALTH/FerroSYS). A product's CI job
starts its server and its PostgreSQL, then runs `ferrohealth-perf` against
them. The run fails when the server is busy at rest, or slower, heavier or
busier under load than the base of the change, measured beside it on the
same host ([A/B](#judging-a-change-against-its-base)), or than the
baseline the product committed.

## What it measures

1. **Idle phase** (60 s by default, no requests). The server's CPU time, as
   a percentage of one core, and the database's transactions per second
   are held to absolute limits, 2 % and 5/s by default. The memory at the
   start and the end is reported. The transactions per second are the
   larger of two counts over the window, each of which can miss
   transactions but never counts one that did not happen:
   - the committed and rolled-back transactions of `pg_stat_database`
     (`xact_commit` plus `xact_rollback`). PostgreSQL reports a backend's
     transactions together with its other pending statistics, so a loop
     that polls a table, such as an outbox sender, is counted within a
     second, and a loop of transactions that touch no relation, such as a
     bare `SELECT 1`, is not counted while its backend lives;
   - the transactions the database's other client backends are seen to
     start in `pg_stat_activity` (`xact_start` and `query_start`), sampled
     every 50 ms. This count includes the transactions that touch no
     relation, at most one per backend per sample, so a `SELECT 1` loop
     shows as about 20/s per backend. Reading the server's backends takes
     its role, a superuser or `pg_read_all_stats`; for any other role
     PostgreSQL hides their times, and only the first count remains.
2. **Load phase.** The request set is sent open-loop at a fixed rate, after
   a warm-up. Each latency is timed from the instant the request was due,
   so a stalled server raises the latency of every request it held back. A
   run whose own generator lagged by more than its bound is refused (see
   [The generator's lag](#the-generators-lag)). It records per request group
   the p50, p95 and p99 with their 95 % rank intervals (a quantile with too
   few samples is withheld: p99 needs 100), and overall the throughput,
   the peak memory, the CPU time per request and the transactions per
   request. In every group, the second half of the window is compared with
   the first on p50 and p95, each ratio with the interval the halves' rank
   intervals bound it to. A group whose interval lies wholly outside 0.8 to
   1.25 makes the run not steady, and it cannot be judged. A ratio wider
   than that band says nothing, so the run is steady only when no group
   refuses and a group carrying the most samples is judged steady. A half
   whose interval is open above (its upper rank past its slowest sample)
   gives the ratio no bound from that end, so it cannot refuse the run on
   its own. Each
   group is held to the band on its own, so a plan's weights cannot decide
   it: the median of an even mix of fast and slow groups falls between them
   and moves from half to half while each group holds steady.
   A phase where every route's p99 is over `stall_ratio` (10 by default)
   times its p50 at once marks a stalled runner: it is reported, never
   judged, and the run exits 2.
3. **Confirmation.** When a load metric breaches its entry, the tool runs
   the load phase again, each time after its own warm-up, up to two more
   times, and fails the metric only when it breaches in most of the runs
   (two of three). A one-off stall or a noisy runner clears on a fresh run,
   and a real regression repeats in every run. The report keeps every run
   under `confirmations`, and the check names in how many runs it
   breached.

CPU and memory come from `/proc/<pid>` (`--pid`) or from a cgroup v2
directory (`--cgroup`, or `--container` with a container id). The Docker
socket is never asked. A host without `/proc` reports both as unavailable.

## Use

```sh
cargo install ferrohealth-perf --version =0.33.3 --locked
```

Pin the version exactly, as every FerroHEALTH product does.

```sh
ferrohealth-perf run --pid "$SERVER_PID" --base-url http://127.0.0.1:8080 \
  --database-url "$DATABASE_URL"
ferrohealth-perf run ... --update      # write or lower this host shape's entry
ferrohealth-perf compare --report target/perf/latest.json
```

| Flag | Default | Meaning |
|---|---|---|
| `--plan` | `perf/plan.toml` | the limits, the load and the request set |
| `--baseline` | `perf/baseline.toml` | the committed baseline, one entry per host shape |
| `--pid`, `--cgroup`, `--container` | one is required | the server's process, cgroup or container |
| `--cgroup-root` | `/sys/fs/cgroup` | where `--container` looks |
| `--base-url` | required | the server's base URL |
| `--database-url` | `FERROHEALTH_PERF_DATABASE_URL` | the database whose transactions are counted |
| `--out-dir` | `target/perf` | where the JSON reports go |
| `--summary` | none | a file the Markdown summary is also written to |
| `--mllp-address` | the plan's `[mllp] address` | the server's MLLP listener, `host:port` |
| `--update` | off | write the entry of the runner's host shape from a run that passes |
| `--runs` | `5` | the load phases `--update` measures, at least 2 |

A database URL holds the strict family transport rule
(`ferrohealth_config::libpq::judge_transport_strict`): every host, a
loopback host, `localhost` and a Unix socket included, is reached only
with `sslmode=verify-full`. That mode is spoken over
TLS 1.3 alone, the server's chain verified against the CA certificates of
`sslrootcert` (a PEM file; `system` takes the platform's roots, and a URL
that names none reads libpq's `~/.postgresql/root.crt`) and its
certificate against the host, so name it in a `postgres://` URL:

```sh
--database-url "postgres://perf@db.internal/records?sslmode=verify-full&sslrootcert=/etc/perf/db-ca.pem"
```

`ferrohealth-perf ab ...` measures the base and the head of a change side
by side ([Judging a change against its base](#judging-a-change-against-its-base)).
`ferrohealth-perf merge --baseline perf/baseline.toml JOB...` merges the
baseline files several `--update` jobs wrote into the committed one and
contacts no server (see [Merging jobs](#merging-jobs)).

Exit codes, for `run`, `ab` and `compare` alike: **0** the run passed,
**1** a limit or tolerance was breached or a request was answered other
than expected, **2** the run cannot be judged (no baseline, no entry for the runner's host shape, a baseline of
another plan, a metric the baseline holds and the run lacks, a lagging
generator, an unsteady window, a stalled runner) or a harness error. The idle limits judge
every run, so a busy server fails with 1 even where the load phase cannot
be judged. Every credential in a URL is redacted in the output.

## The plan, `perf/plan.toml`

```toml
[idle]
duration_secs = 60                 # the idle window
max_cpu_percent = 2.0              # of one core
max_transactions_per_second = 5.0
settle_secs = 11                   # wait before it, so earlier statistics land

[load]
rate = 50.0                        # requests per second, open loop
warmup_secs = 10
duration_secs = 60                 # the measured window
max_in_flight = 256
saturation_ms = 5000               # a wait this long for a slot fails the run
timeout_ms = 10000
# max_lag_ms = 10                  # the generator's lag p99 limit; half an interval, 500 / rate ms, when unset
sample_ms = 100                    # how often memory is sampled
settle_secs = 11                   # wait after it, before the transaction count
stall_ratio = 10.0                 # p99 over this times p50 on every route marks a stall
# client_identity_file = "perf/client.pem"  # a certificate chain and its key, for mTLS
# trust_roots_file = "perf/ca.pem"          # roots that verify an https target, cleared for revocation
# trust_roots_without_revocation_file = "perf/test-ca.pem"  # roots of a PKI with no CRL or OCSP
min_version = "1.3"                # the oldest TLS version spoken; "1.2" lowers it
seed = 0                           # the seed of the per-arrival variables

[tolerance]                        # how far the head may stray from the base, in ab
latency = 0.25
throughput = 0.2                   # the share throughput may fall
memory = 0.2
cpu = 0.25
transactions = 0.1

[[requests]]
group = "metadata"
method = "GET"
path = "/fhir/metadata"
status = 200

[[requests]]
group = "create"
method = "POST"
path = "/fhir/Patient"
status = 201
body = '{"resourceType":"Patient"}'
headers = { content-type = "application/fhir+json" }
```

Every key has the default shown; an unknown key is refused. A plan holds
at least one request or message.

### Per-arrival variables

A request sent the same way on every arrival revises one record each time,
so every write queues on that record's lock and the run measures the lock,
not the server. A variable gives each arrival values of its own. Declare it
under `[vars.<name>]` and name it as `{{name}}`, or `{{name.field}}` for a
row of a data file, in a request's path, header values or body, or in an
HL7 v2 message file:

```toml
[load]
seed = 7                           # one seed sends the same values again

[vars.patient]
kind = "file"                      # a row of a data file
path = "perf/patients.jsonl"       # .jsonl or .csv, read with the plan
order = "random"                   # or "cycle", the default: row after row

[vars.n]
kind = "counter"                   # start, start + step, ...
start = 1                          # 0 by default
step = 1                           # 1 by default
width = 7                          # zero-padded to seven digits; none by default

[vars.mrn]
kind = "random"                    # an integer drawn evenly from min to max
min = 1
max = 999999

[vars.message_id]
kind = "uuid"                      # a version 4 UUID

[vars.system]
kind = "list"                      # one of the values
values = ["urn:oid:2.999.1.1", "urn:oid:2.999.1.2"]
order = "cycle"

[[requests]]
group = "feed"
method = "PUT"
path = "/fhir/Patient?identifier=urn%3Aoid%3A2.999.1.1%7C{{patient.id}}"
status = 200
body = '{"resourceType":"Patient","identifier":[{"system":"urn:oid:2.999.1.1","value":"{{patient.id}}"}],"name":[{"family":"{{patient.family}}"}]}'
headers = { authorization = "Bearer @TOKEN@", x-request-id = "{{message_id}}" }
```

A JSON Lines file holds one object a line, each value a string, a number or
a boolean, and every line the same fields. A CSV file follows RFC 4180: a
header row naming the fields, then one record a line, a field in double
quotes holding commas or doubled quotes. No value may hold a control
character.

Each arrival draws one value of every variable its request names, so two
places of one request that name a variable carry the same value: the
identifier in the path above is the one in the body. A variable's sequence
is fixed by `[load] seed` (0 by default) and its own name, so the same plan
and seed send the same requests in the same order, and the report records
the seed under `plan.seed`. The sequences continue across the phases sent
to one server: a confirmation or calibration phase sends the values after
those of the phase before it, and in an A/B run each arm draws its own
sequence from the same seed, so the two servers receive the same requests.
A counter and the `cycle` order ignore the seed; the `random` and `uuid`
kinds and the `random` order draw from it.

The values are drawn on the schedule's thread before each arrival's
intended instant, where a `DPoP` proof is signed, so drawing them moves no
send and the generator's lag holds the bound below. A value is inserted as
written, so a data file holds each value in the form its place needs (an
identifier percent-encoded for a query, say). A name is a lower-case letter
followed by lower-case letters, digits and `_`, and a field is letters,
digits, `_` and `-`. Every `{{` opens a placeholder, and a placeholder that
names no variable, names a field of a variable without one, or a field the
data file lacks refuses the plan before any phase, as does a variable no
request or message names. A plan without `[vars]` is sent as written.
Per-arm values (`@NAME@`, [Values per arm](#values-per-arm)) are filled
first, then the variables.

A data file is read once with the plan, so both arms of an A/B run draw the
same rows. When the server assigns the ids of the records a request names,
each arm holds other ids, and one shared file cannot list them. A data
file's `path` may then hold a per-arm value, and each arm reads its own
file under the one variable:

```toml
[vars.execution]
kind = "file"
path = "target/perf/executions-@ARM@.jsonl"   # --base-var ARM=base, --head-var ARM=head
```

Such a file is read when the arm's values fill the plan, before any phase,
and the checks above hold for each arm's file.

### HL7 v2 over MLLP

A product that takes HL7 v2 messages, such as an ITI-8 feed, sends them as
load beside the HTTP requests:

```toml
[mllp]
address = "127.0.0.1:2575"         # host:port; --mllp-address names another
# tls = true                       # with [load] client_identity_file and trust_roots_file
# server_name = "pix.example"      # the name the certificate is verified against

[[messages]]
group = "iti-8"
file = "perf/messages/a01.hl7"     # one HL7 v2 message, segments ended by CR or LF
```

Each round sends the requests, then the messages, so arrival `i` takes
entry `i` modulo the requests and the messages together. A send is framed by
the Minimal Lower Layer Protocol, Release 1 (a start block `0x0B`, the
message, an end block `0x1C` and a carriage return `0x0D`) and waits for the
acknowledgment on the same connection; its latency runs to the
acknowledgment from the instant the send was due, as for a request.
Connections are kept and reused, one message at a time each, and a kept
connection the listener closed is replaced once.

A receiver answers a repeated MSH-10 from what it stored, so every send
carries a fresh MSH-10 of 20 characters and the acknowledgment must echo
it in MSA-2. MSA-1 `AA` or `CA` answers the message; `AE`, `AR`, `CE`, `CR`
or the echo of another MSH-10 counts as a failed request, named by the code
in the report. A message file that cannot be read or holds no MSH-10
refuses the plan before any phase runs. Under `tls = true` the listener is
verified against the platform's roots and the plan's trust roots, a
listener whose chain reaches a root of `trust_roots_file` is cleared for
revocation at the first connection (a failed check counts every send as a
`revocation` failure), and the connection presents the plan's
`client_identity_file`.

### Sender-constrained tokens

A route whose token is bound to its sender takes one of the two bindings of
RFC 9700 §2.2, and the load phase presents either:

- `[load] client_identity_file`: a PEM file holding a certificate chain and
  its private key, presented on every TLS connection to the target, for a
  certificate-bound token (RFC 8705 §3). `[load] trust_roots_file` holds the
  roots that verify an `https` target, beside the platform's; before the
  load phase each target whose chain reaches one is cleared for revocation,
  and a target that cannot be cleared refuses the run. Roots of a test PKI
  that publishes no CRL or OCSP go in `[load]
  trust_roots_without_revocation_file` instead. Both are read
  by `ferrohealth-server`'s `TlsClient`, the reader every FerroHEALTH
  product uses for its outbound TLS keys, so a file that holds no
  certificate refuses the plan. The load client and the MLLP sender speak
  TLS 1.3 unless `[load] min_version` lowers it to `"1.2"`.
- `dpop_key_file` on a request: a private key in PEM, read by
  `ferrohealth-smart`'s `DpopKey`. A P-256 or P-384 key signs ES256 or ES384,
  and an ML-DSA-44, ML-DSA-65 or ML-DSA-87 key in PKCS#8 signs with its
  parameter set (RFC 9964), so an ML-DSA key puts the server's ML-DSA
  verification under load. Every send of that request carries a fresh `DPoP` proof (RFC 9449 §4.2) with a new
  `jti`, `htm` and `htu` from the request, `iat` now, and `ath` over the
  bearer token of its `authorization` header, which goes out under the
  `DPoP` scheme. The proof is signed before the request's intended instant,
  so a route's latency is the server's. A `401` asking for a `DPoP-Nonce`
  counts as a failed request.

The token itself stays the product's: mint it bound to the identity's
thumbprint (`cnf."x5t#S256"`) or to the key (`cnf.jkt`). A relative path is
read from the working directory, and a file that cannot be read or parsed
refuses the plan before any phase runs.

### Client assertions

A token endpoint request of a client that authenticates with
`private_key_jwt` carries a client assertion its server takes once (RFC
7523 §3). A request's `client_assertion` table signs a fresh one for every
send and appends `client_assertion_type` and `client_assertion` to its form
body:

```toml
[[requests]]
group = "token"
method = "POST"
path = "/token"
status = 200
body = "grant_type=client_credentials&scope=system%2FPatient.rs"
headers = { content-type = "application/x-www-form-urlencoded" }
client_assertion = { client_id = "perf-backend", key_file = "target/perf/client.pem" }
# audience = "https://as.example/token"  # the request's URL without query, by default
# kid = "client-1"                        # the key's RFC 7638 thumbprint, by default
# algorithm = "RS384"                     # the key's own, by default
# typ = "JWT"                             # the default, as SMART App Launch 2.2.0 has it
```

The key is read by `ferrohealth-smart`'s `AssertionKey`, the family's
client assertion key: an EC key signs ES256 or ES384, an RSA key RS384 or
the `algorithm` named, an Ed25519 key `EdDSA`, and an ML-DSA key its
parameter set (RFC 9964). Each assertion carries `iss` and `sub` the client
id, `aud`, a new `jti`, `iat` now and an `exp` a minute ahead. It is signed
before the request's intended instant, as a `DPoP` proof is, so the latency
stays the server's. A request whose `content-type` is not
`application/x-www-form-urlencoded`, an empty client id, a key that cannot
be read and an algorithm the key cannot sign refuse the plan before any
phase runs.

A CDS Hooks 2.0 service authenticates its client by a JWT the client signs
for every call and sends as `Authorization: Bearer <JWT>`, with an `aud`
naming the service's URL and a `jti` the service spends once (CDS Hooks
2.0, Trusting CDS Clients). The table's `header` sends the assertion in
that header field in place of the form body, so a request needs no form
`content-type`; the field must not also be one of the request's `headers`:

```toml
[[requests]]
group = "cds"
method = "POST"
path = "/cds-services/patient-greeting"
status = 200
body = '{"hook": "patient-view", "hookInstance": "d1577c69-dfbe-44ad-ba6d-3e05e953b2ea", "context": {"userId": "Practitioner/1", "patientId": "1"}}'
headers = { content-type = "application/json" }
client_assertion = { client_id = "https://ehr.example/", key_file = "target/perf/client.pem", kid = "ehr-1", header = "authorization" }
```

The `client_id` is the JWT's `iss` and `sub`, and the `kid` names the key
in the client's JWK Set, which CDS Hooks requires in the header.

A product that generates each arm's client key when its arm starts, as a
test that commits no key does, writes a per-arm value in `key_file`
([Values per arm](#values-per-arm)): `key_file = "target/perf/client-@ARM@.pem"`
with `--base-var ARM=base --head-var ARM=head`. Each arm's key is read once
its values fill the plan, and a key file that is missing or holds no usable
key after filling refuses the run before any phase, naming
`client_assertion.key_file` and printing no key material.
Arrival `i` sends request `i` modulo the set, so repeat an entry to weight
it.

## Judging a change against its base

Machines of one shape differ: on GitHub's hosted runners, two runners that
report the same CPU model and memory measured one commit 25 to 45 % apart
in p50 latency and CPU per request. A baseline stored on one machine then
fails unchanged code on another. The `ab` mode measures the base of the
change, built from `main`, and its head on the same runner in the same
job, so the difference between machines cancels.

The product starts both servers side by side, each with its own database,
and hands them to the tool:

```sh
ferrohealth-perf ab --plan perf/plan.toml \
  --base-url http://127.0.0.1:8081 --base-pid "$BASE_PID" \
  --base-database-url "$BASE_DATABASE_URL" \
  --head-url http://127.0.0.1:8080 --head-pid "$HEAD_PID" \
  --head-database-url "$HEAD_DATABASE_URL"
```

| Flag | Default | Meaning |
|---|---|---|
| `--plan` | `perf/plan.toml` | the head's plan: limits, load, tolerances and request set |
| `--base-url`, `--head-url` | required | each instance's base URL, repeated per instance ([Instances](#instances)) |
| `--base-pid`, `--base-cgroup`, `--base-container` | one is required | each base instance's process, cgroup or container, one kind, in the order of `--base-url` |
| `--head-pid`, `--head-cgroup`, `--head-container` | one is required | each head instance's |
| `--base-database-url` | `FERROHEALTH_PERF_BASE_DATABASE_URL` | each base instance's database: none, or one per instance |
| `--head-database-url` | `FERROHEALTH_PERF_HEAD_DATABASE_URL` | each head instance's database; the first is also held to the idle limit |
| `--base-mllp-address`, `--head-mllp-address` | the plan's `[mllp] address` | each instance's MLLP listener: none, or one per instance |
| `--pairs` | `4` | the pairs of load phases, an even count of at least 2 |
| `--base-var`, `--head-var` | none | a plan value of that arm, `NAME=VALUE` for every instance or `N:NAME=VALUE` for instance `N`, repeated per name |
| `--cgroup-root`, `--out-dir`, `--summary` | as for `run` | |

1. **Idle.** The head's idle phase, on its first instance, is held to the
   plan's absolute limits, as in `run`. The base is not judged at rest.
2. **Load, side by side.** Each pair runs one load phase against each
   server, each after its own warm-up, and the two phases run at once:
   each arm at the plan's rate, the arrivals of one arm half an interval
   after the other's, so the servers take turns and the runner's state at
   every moment reaches both. Phases run one after the other did not
   cancel it: on GitHub's hosted runners the latency of unchanged code
   moved by up to a third from one phase to the next, and four phases an
   arm put the head of an unchanged change 0.66 to 1.27 of its base in p50. The
   base leads in the first pair, the head in the second, and so on, with
   an even count of pairs, and the report records the arm that leads
   each pair as its `first`. Both arms cycle through the plan's requests
   and messages in order, and the follower starts `(n + 1) / 2` items in
   for `n` items, recorded as the pair's `follower_start`: with `n` odd,
   each request of either arm then lands half an interval after the other
   arm's request of the same relative item, so a slow item weighs on both
   arms alike, whichever leads. An even `n` has no such start; the
   follower starts where the leader does and the verdict warns to give the
   plan an odd count.
3. **Judgement.** Each load metric is judged on the median over the pairs
   of the head's value over the base's in that pair; the summary also
   shows each arm's median over its phases. Its noise floor is the widest
   of the two arms' spread, how far an arm's worst phase strayed from its
   median, and the spread of the pair ratios, how far the worst pair's
   ratio strayed from their median. A metric breaches when that median
   ratio is worse than the larger of the plan's `[tolerance]` and that
   floor, and it fails only when the head also breaches against the base
   in most of the pairs, so a stall in one phase clears and a regression,
   which repeats, fails. A latency quantile breaches in a pair only when
   the head's 95 % interval lies wholly above the base's, scaled by that
   limit: the head's lower bound over the base's upper bound is past it.
   Two 95 % intervals that do not overlap show a difference at the 5 %
   level or stronger (Schenker and Gentleman, "On Judging the Significance
   of Differences by Examining the Overlap Between Confidence Intervals",
   The American Statistician 55(3), 2001); a pair whose point estimates
   differ while the intervals overlap shows no breach, and the check's rule
   names those pairs. An interval is open above when its upper rank lies
   past the slowest sample (a p99 over fewer than about 1,000 samples a
   window): its upper bound is then that one sample. A base interval open
   above shows no breach in its pair, and every open interval is a warning
   that asks for a longer phase.
4. **What cannot be judged.** A pair cannot be judged when a phase of it
   stalled or its generator lagged past the bound, or when the comparison
   moved within the window: in some group, the head's second half over its
   first, over the base's, outside 0.8 to 1.25 on p50 or p95. Each arm's window is not
   held to that band on its own, because the two run at once and a drift
   of the runner reaches both: in FerroFED's gate on 4-vCPU runners 31 of
   72 phases moved on their own while the comparison moved in 6 of 36
   pairs (#358). The run then measures one more pair, led by the arm whose
   judgeable pairs fall short, up to two beyond `--pairs`, and judges the
   pairs it wanted, half led by each arm; each left-out pair is a warning.
   A run that still lacks them judges every pair and exits 2, so the
   product's job can retry it on a fresh runner, unless a metric breaches;
   a stalled phase is left out of the medians and the pairs. A base that falls behind the schedule exits 2
   too, while a head that falls behind where the base kept up fails.
   Requests the head answered other than expected fail the run when the
   base answered every request as expected. A group the base answered
   only 404, with no request answered as expected, is a route the change
   adds: it is named as new and held to the plan's absolute budgets
   alone, its expected status and its timeout, so a head failure on it
   fails the run and its latencies are not compared. Give a new route a
   group of its own. A base that answered any other request other than
   expected (a timeout, or a 404 on a route it also served)
   exits 2 and names each of its failures by group and kind, unless a
   metric breaches: a failure on the base shows the runner or its shared
   services failed, so the head is not judged against it, and its own
   failures beside it are warnings. A metric only one arm measured is
   noted and not judged.

### Instances

Two instances of one build on one runner can differ for a whole run. In
FerroEHR's gate on GitHub's 4-vCPU runners, with base and head built from
one commit, one instance answered some groups 20 to 30 % slower than the
other in all ten pairs while each instance's phases agreed within a few
per cent, and the slower one was the base in one run and the head in
another. The spread of one arm's phases never shows such an offset, so on
one instance per arm it reads as a change of the code and fails it.

Give each arm two instances or more, each a server with everything only
it uses, such as its own database, and the pairs take them in turn: two
pairs in a row on an arm's first instance, one led by each arm, then two
on its second, and so on. An offset of one instance then reaches some of
the pairs and not the others, so each arm's spread and the spread of the
pair ratios carry it into the noise floor, and a breach in half of the
pairs is no majority. A regression of the code reaches every instance of
the head, so every pair, and still fails.

```sh
ferrohealth-perf ab --plan perf/plan.toml --pairs 4 \
  --base-url http://127.0.0.1:8081 --base-pid "$BASE_PID_1" \
  --base-url http://127.0.0.1:8083 --base-pid "$BASE_PID_2" \
  --base-var "1:READ_ID=$BASE_READ_ID_1" --base-var "2:READ_ID=$BASE_READ_ID_2" \
  --head-url http://127.0.0.1:8080 --head-pid "$HEAD_PID_1" \
  --head-url http://127.0.0.1:8082 --head-pid "$HEAD_PID_2" \
  --head-var "1:READ_ID=$HEAD_READ_ID_1" --head-var "2:READ_ID=$HEAD_READ_ID_2"
```

Every per-instance flag of an arm names as many instances as its
`--base-url` or `--head-url` does, in the same order, or none where none is
needed; another count refuses the run with exit 2 before any phase. The
report lists each arm's instances under `base` and `head`, and each pair
records the instances it took as `base_instance` and `head_instance`, from
0. An arm on one instance still runs, and the verdict notes that the
spread between instances is not in its floor. No specification governs
this: our own design (#489).

### The generator's lag

The generator waits until each arrival's intended instant and sends it;
its lag is how late the send starts, and the report holds its p50
(`lag_p50_ms`), its p99 (`lag_p99_ms`) and its largest value
(`lag_max_ms`) over the measured window, so a run shows how much of each
latency the generator itself added. The schedule runs on a thread of its
own: it sleeps on the operating system until a margin before the instant,
then yields until the instant passes, and the margin follows how late the
host's sleeps wake. Up to 0.12.0 the generator woke on tokio's timer,
which rounds a deadline up to its next millisecond tick, so every latency
carried up to a millisecond of wake lag (#400). Every latency is timed from the intended instant, so a
lag is charged to the server as latency and hides nothing from it (the
coordinated-omission correction). What the lag can change is the arrival
process: the bound keeps it the plan's. It is the plan's `max_lag_ms` or,
when the plan names none, half the interval between two arrivals of one
arm, `500 / rate` ms in whole milliseconds and at least 1: 10 ms at the
default 50 per second, 25 ms at 20. An arrival less than half an interval
late still comes after the one before it and before the next, at least
half an interval from each, and in an A/B pair, whose arms are half an
interval apart, before the other arm's next arrival, so the servers keep
taking turns. A generator that falls further behind is refused.

The bound assumes nothing of the host's size, and that is the point: the
lag a host adds depends on what else runs on it. On GitHub's 4-vCPU
`ubuntu-24.04` runners, with the servers of a product's quickstart on the
same host, the generator's lag p99 over FerroFED's 72 phases of
2026-11-10 at 20 per second ran from 5.4 to 16.8 ms, median 11.8 ms. The
lag is the wake-up of the generator's thread on a host whose CPUs the
servers keep busy; the generator's own work is under a millisecond an
arrival. It reached both arms of each pair alike, since they share one
generator, and the throughput held the plan's rate in every phase. The
fixed 10 ms of 0.8.0 refused two thirds of those phases while their
schedule held. No specification governs this: our own design (#357).

### Values per arm

A request can name what each server assigned on its own, such as the id of
a record the product seeded into each arm. Write the value in the plan as
an upper-case name between at signs, and give each arm its own value:

```toml
[[requests]]
group = "read"
method = "GET"
path = "/fhir/Condition/@READ_ID@"
status = 200
```

```sh
ferrohealth-perf ab --plan perf/plan.toml ... \
  --base-var "READ_ID=$BASE_READ_ID" --head-var "READ_ID=$HEAD_READ_ID"
```

A name is an upper-case letter followed by upper-case letters, digits and
`_`. A value given as `N:NAME=VALUE` fills instance `N` of the arm alone,
from 1, and one given as `NAME=VALUE` fills every instance; a name given
both ways is refused. The tool fills each instance's copy of the plan in request paths, header
values and bodies, the `key_file` of a `client_assertion`, and in the HL7 v2 message files, inserting each value
as written. Every placeholder needs a value for every instance and every
value a placeholder, so a missing or misspelt name refuses the run with
exit 2 before any phase, naming the placeholder, the arm and the instance.
The report records each instance's values under `values` and the summary
names them, so pass ids, never a secret.

The JSON report, `report-<UTC time>.json` and `latest.json`, holds the
head's idle phase, every pair with its order, the tolerances and the
verdict, and `compare --report` judges it again offline. The Markdown
summary shows, per metric, the base, the head, their ratio, the tolerance,
the floor, the threshold and in how many pairs the head breached.

A pair takes about one load window with its warm-up and settle, so four
pairs of a 60-second window with a 10-second warm-up add about six minutes
to the idle phase. Both servers are under load at once, so the runner
carries twice the plan's rate during a pair.

### The whole gate around an arm command

`gate` runs the steps every product would otherwise write around `ab`.
The product keeps only its plan and one arm command, the script that
prepares and serves one arm:

```sh
ferrohealth-perf gate --plan perf/plan.toml \
  --base-ref origin/main --contract perf/plan.toml \
  --build 'cd "$FERROHEALTH_PERF_DIR" && cargo build --release --locked' \
  --arm scripts/perf/arm.sh
```

1. **Base:** with `--base-dir`, the base's tree is that directory.
   Otherwise the gate resolves the base as `base` does (`--base-ref`,
   `--contract`, [Wiring it into CI](#wiring-it-into-ci)) and extracts that
   commit with `git archive` into `--work-dir` (`target/perf-gate` by
   default). The head's tree is `--head-dir`, the checkout by default.
2. **Build:** `--build`, if given, runs once per tree, the base first.
3. **Start:** `--arm` runs once per arm. It starts the arm's server and
   what the server needs, waits until the server takes load, writes the
   values file and exits 0, leaving the server running.
4. **Run:** the gate reads both values files and runs `ab` over the two
   arms with their values. It prints the summary and the report as `ab`
   does, and exits with its code.
5. **Stop:** both arms are stopped on every way out: a verdict, a refused
   plan, a failed or timed-out command, an unreadable values file, and
   `SIGINT` or `SIGTERM`. An arm whose command failed after it wrote its
   values file is stopped too.

Each command runs under `sh -c` in the gate's working directory, with
`FERROHEALTH_PERF_ARM` (`base` or `head`) and `FERROHEALTH_PERF_DIR` (the
arm's tree) set; the arm command also gets `FERROHEALTH_PERF_VALUES`, the
file it writes. A command that runs past `--command-secs` (1800 by default)
is killed and ends the gate with exit 2. The values file holds one
`KEY=VALUE` a line. A blank line or one starting with `#` is skipped, and
an unknown key refuses the file:

| Key | Holds |
|---|---|
| `URL` | the base URL of an instance, once per instance |
| `PID` or `CGROUP` | each instance's process id or cgroup v2 directory |
| `DATABASE_URL` | each instance's database, or none |
| `MLLP_ADDRESS` | each instance's MLLP listener, or none |
| `VAR` | a plan value, `NAME=VALUE` or `N:NAME=VALUE`, as `--base-var` takes it |
| `STOP` | a command that stops the arm, run under `sh -c` |

With no `STOP` line, the gate sends `SIGTERM` to each `PID`. A process
still running 30 seconds later gets `SIGKILL`, and the gate then exits 2.

## The baseline, `perf/baseline.toml`

Shared CI runners mix host shapes: on GitHub's hosted ubuntu runners the
same commit measured 25 to 45 % slower on an AMD EPYC 7763 than on an EPYC
9V45, and about 35 % slower on one EPYC 9V45 than on another with a
different memory size. A latency or a CPU time is comparable only on a like
host, so the file holds one `[[baseline]]` entry per host shape, keyed by
the `cpu_model` and the `total_memory_bytes` of the host fingerprint
(`model name` in `/proc/cpuinfo`, `MemTotal` in `/proc/meminfo`), the memory
rounded to the nearest GiB, since machines of one size report a `MemTotal`
a few KiB apart. A run is
judged against the entry for its own shape. A shape with no entry cannot be
judged: the run exits 2, naming the shape and the shapes the file holds,
and the idle limits still judge it.

`--update` writes the entry of the runner's shape from `--runs` load phases
(5 by default), each after its own warm-up. The first is judged like any
run, and only a run that passes is written. Each metric of the entry is the
median of the phases, and its noise floor is how far the worst phase strayed
from that median. A p99 tail moves from run to run far more than a p50: on
FerroPIX one commit measured a p99 30 to 96 % apart on the same CPU model,
and a floor taken across runs is what lets the gate tell that noise from a
regression. Every other entry is left as it was. On the same plan each
metric of the entry moves only to the better of the entry and the new
median, so the entry is a ratchet that one lucky phase cannot tighten; a
raise is a hand edit in a change that says why. A plan with another rate,
window or request set writes the entry afresh. An update takes about
`--runs` times the load window, so five phases of a 60-second window with a
10-second warm-up add about six minutes to the job.

```toml
schema = 3

[[baseline]]
tool = "0.3.0"
written = "2026-11-07T10:00:00Z"

[baseline.plan]          # the plan it was measured with
rate = 50.0
warmup_secs = 10
duration_secs = 60
requests = 2
groups = ["create", "metadata"]

[baseline.host]          # the host fingerprint; cpu_model keys the entry
arch = "x86_64"
os = "linux"
available_parallelism = 4
cpu_model = "AMD EPYC 7763 64-Core Processor"

[baseline.tolerance]     # the product's, kept by every update
latency = 0.25
throughput = 0.2
memory = 0.2
cpu = 0.25
transactions = 0.1

[baseline.metrics]
throughput_rps = 49.9
peak_memory_bytes = 104857600.0
cpu_per_request_ms = 0.8
transactions_per_request = 2.0
"metadata.p50_ms" = 1.9
"metadata.p95_ms" = 4.1
"metadata.p99_ms" = 7.3

[baseline.noise]         # the floor across the update's phases, a ratio per metric
"metadata.p95_ms" = 1.31

[[baseline]]             # the next model, with its own values
# ...
```

A metric fails when it is worse than its entry by more than the larger of
its tolerance and its noise floor. The `schema` key lets a later version
migrate an older file before it reads it: a schema-1 file, the single
baseline of 0.1, is read as one entry of the model its host names. An entry
of schema 2 or older was measured within one run, so it is kept marked
`remeasure = true`: it judges no load phase, the run exits 2 asking for an
update, and the next `--update` on that model measures it afresh.

### Merging jobs

The phases of one update all run on one virtual machine, and machines of one
shape still differ from each other. To fold that spread into the floor, run
the update in several jobs, take each job's `perf/baseline.toml` from its
artifact, and merge them:

```sh
ferrohealth-perf merge --baseline perf/baseline.toml job-1.toml job-2.toml job-3.toml
```

For each host shape the jobs hold an entry of, the merged entry takes per
metric the median over the jobs and the committed entry, and as its noise
floor the larger of their spread and the largest floor any of them
recorded. The tolerances of the committed entry are kept, every other entry
is left as it was, and entries of one shape measured with different plans
are refused. A merge is a reviewed change to the committed file.

## The report

Each run writes `report-<UTC time>.json` into `--out-dir` and replaces
`latest.json` there through a rename. The report holds every measurement,
the host fingerprint and each group's latency histograms in the
`HdrHistogram` V2 encoding, base64-wrapped, so `compare` re-derives every
quantile from the report and contacts no server. The Markdown summary goes
to stdout, to `--summary`, and is appended to `$GITHUB_STEP_SUMMARY` when
that is set.

## Wiring it into CI

### A product's A/B gate

A product's A/B gate is its plan, its arm command and one job that calls
the reusable workflow of this repository, which installs the pinned tool,
runs `gate` and uploads `target/perf/`:

```yaml
jobs:
  perf:
    permissions:
      contents: read
    uses: FerroHEALTH/FerroSYS/.github/workflows/perf-gate.yml@<sha>
    with:
      perf-version: 0.33.3
      arm: scripts/perf/arm.sh
      build: cd "$FERROHEALTH_PERF_DIR" && cargo build --release --locked
      base-ref: ${{ github.base_ref && format('origin/{0}', github.base_ref) || '' }}
      contract: perf/plan.toml
```

The inputs are `perf-version` (required, the exact version), `arm`
(required), `build`, `plan` (`perf/plan.toml` by default), `base-ref`
(empty for the previous `v*` release), `contract` (one path a line),
`pairs`, `runs-on` (`ubuntu-24.04` by default) and `timeout-minutes` (90 by
default). The job checks out the full history and exits as `gate` does: 0
for a pass, 1 for a breach and 2 for a run that cannot be judged. The arm
command is the product's own:

```sh
#!/usr/bin/env bash
# scripts/perf/arm.sh: serve one arm of the gate from $FERROHEALTH_PERF_DIR.
set -euo pipefail
port=$([ "$FERROHEALTH_PERF_ARM" = base ] && echo 18080 || echo 28080)
"$FERROHEALTH_PERF_DIR/target/release/<server>" serve --port "$port" > "target/perf-gate/$FERROHEALTH_PERF_ARM.log" 2>&1 &
pid=$!
timeout 60 sh -c "until curl -fsS http://127.0.0.1:$port/health/ready; do sleep 1; done"
printf 'URL=http://127.0.0.1:%s\nPID=%s\n' "$port" "$pid" > "$FERROHEALTH_PERF_VALUES"
```

### A run against a baseline

```yaml
perf:
  runs-on: ubuntu-24.04
  env:
    FERROHEALTH_PERF_DATABASE_URL: postgres://postgres@localhost:5432/postgres?sslmode=verify-full&sslrootcert=${{ runner.temp }}/postgres-tls/ca.crt
  steps:
    - uses: actions/checkout@<sha>
    # PostgreSQL over TLS 1.3 with a localhost certificate of a CA made for
    # the job, written to $RUNNER_TEMP/postgres-tls/ca.crt.
    - name: Start PostgreSQL over verified TLS
      run: <start script, as .github/actions/postgres-tls/start.sh in FerroSYS>
    - run: cargo install ferrohealth-perf --version =0.33.3 --locked
    - run: cargo build --release --locked
    - name: Start the server
      run: |
        ./target/release/<server> serve &
        echo "SERVER_PID=$!" >> "$GITHUB_ENV"
        timeout 60 sh -c 'until curl -fsS http://127.0.0.1:8080/health/ready; do sleep 1; done'
    - name: Gate the performance
      run: ferrohealth-perf run --pid "$SERVER_PID" --base-url http://127.0.0.1:8080
    - uses: actions/upload-artifact@<sha>
      if: always()
      with:
        name: perf-report
        path: |
          target/perf/
          perf/baseline.toml
```

For the A/B mode, the job builds the base beside the head, starts both,
and runs `ferrohealth-perf ab` in place of `run`; it needs no baseline
file. `ferrohealth-perf base` names the commit to build the base from and
prints why on a second line, so a product keeps no copy of the rule:

```yaml
    - uses: actions/checkout@<sha>
      with:
        fetch-depth: 0              # the rule reads the history and refuses a shallow clone
    - name: Resolve the base
      env:
        BASE_REF: ${{ github.base_ref && format('origin/{0}', github.base_ref) || '' }}
      run: |
        ferrohealth-perf base $BASE_REF --contract perf/plan.toml > "$RUNNER_TEMP/base"
        echo "BASE=$(head -n 1 "$RUNNER_TEMP/base")" >> "$GITHUB_ENV"
        tail -n 1 "$RUNNER_TEMP/base"
    - run: git worktree add "$RUNNER_TEMP/base-tree" "$BASE"
```

With a ref, such as a pull request's `origin/main`, the base is the merge
base of `HEAD` with it. With none, it is the newest `v*` tag before `HEAD`,
the previous release; when that release lacks a `--contract` path, the
oldest later commit on the first-parent path that carries every one, since
the base must be served the way the gate serves it; with no tag, the first
parent of `HEAD`. A ref of all zeros, the `before` of a push that created
a branch, counts as none. A release followed by no commit that carries the
contract, a shallow clone and a ref git cannot resolve exit with 2.

For a server in a container, pass `--container "$(docker inspect -f
'{{.Id}}' <name>)"` in place of `--pid`. Commit `perf/plan.toml` first. To
write or lower an entry, run the job with `--update` on the runner pool the
gate runs on, take `perf/baseline.toml` from the uploaded artifact, and
commit it; the file holds the committed entries and the run's own. Commit
an entry for every host shape the pool serves: re-run the job until each
shape has its entry, and merge the jobs of one shape (see [Merging
jobs](#merging-jobs)). A pool that later brings a new shape fails with exit
2 and names it, and that shape's entry is added the same way.

## Licence

Business Source License 1.1, with Apache License 2.0 as the Change License
four years after each version; see the repository's `LICENSE`. The design
of the load phase and the comparison follows Veredictum (Apache License
2.0); see the repository's `NOTICE`.
