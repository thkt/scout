---
status: "accepted"
date: 2026-05-19
decision-makers: thkt (project owner)
---

# Test seam architecture via `Arc<dyn Trait>` fields and `ScoutBuilder`

## Context and Problem Statement

Issue #103 surfaced four overlapping gaps in the dependency graph of `Scout`:

- `github.rs::secs_until_ratelimit_reset` read `SystemTime::now()` directly; tests could not pin the wall clock so `retry_after` arithmetic flaked under load.
- `retry.rs::jittered_backoff` called `fastrand::u64` as a global; deterministic replay was not possible without an env-only `FASTRAND_SEED` knob.
- `github.rs::resolve_token` hard-coded the `GITHUB_TOKEN`/`GH_TOKEN`/`gh auth token` chain; any test that exercised an authenticated path either had to mutate `std::env` (forbidden by `unsafe_code = "forbid"`) or spawn the real `gh` binary.
- `tools.rs::Scout::new` constructed `BraveClient`, `RuntimeConfig`, and the GitHub client eagerly from env vars. The `scout_with_github` test helper reached into private `Scout` fields with a struct literal to point clients at wiremock, coupling test code to the struct layout.

Issue #134 added a fifth gap. `DnsResolver` in `src/fetch/ssrf.rs` was generic-style with a `Clone` bound and an `impl Future` return, so it was not object-safe, and `Scout::fetch` / `Scout::research` passed `&TokioDnsResolver` literals. Every SSRF-path test had to talk to a real resolver and could not script private-IP, NXDOMAIN, or mixed results.

## Decision Drivers

- `unsafe_code = "forbid"` blocks `std::env::set_var` in unit tests, and nothing can shim `/etc/hosts`, so any env- or DNS-dependent seam must accept an injectable source at the type level.
- `Scout::new` is the single production entry point and is called by `lib::run`. Injection must not change what `lib::run` passes.
- Production paths must stay zero-extra-allocation per request. Injection cost should be paid at construction time, not per `get_json` call.
- The `scout` binary is single-runtime (tokio). Type-parameter explosion across its dependencies is not justified.
- `Pin<Box<dyn Future>>` is the only practical way today to put an `async` method behind `dyn Trait` while preserving `Send`, because native `async fn in trait` returns `impl Future` and is not object-safe.
- SSRF defense is a hard project constraint (`.claude/OUTCOME.md` Constraints). Injecting a resolver must not let any fetch path reach a private IP in production.

## Considered Options

- (Chosen) `Arc<dyn Trait>` fields + a `ScoutBuilder` with `from_env` / `for_test` constructors and chainable `with_*` setters.
- Generic `Scout<C: Clock, S: SecretSource, D: DnsResolver>` type parameters for compile-time DI (zero-cost monomorphization).
- Test-only `for_test()` constructor on `Scout` with no `ScoutBuilder`, mutating the resulting `Scout` in place via `with_*` methods on `Scout` itself.
- For DNS only: skip injection, and test SSRF paths against `TokioDnsResolver` with loopback or `example.com` fixtures.

## Decision Outcome

Chosen: `Arc<dyn Trait>` fields with a `ScoutBuilder` test seam.

### Injected dependencies

| Dependency  | Trait and production impl                               | Test double                                          | Where it lives on `Scout`                                     |
| ----------- | ------------------------------------------------------- | ---------------------------------------------------- | ------------------------------------------------------------- |
| Wall clock  | `Clock` / `SystemClock` (`src/clock.rs`)                | `FixedClock(u64)`                                    | `clock`, forwarded to the GitHub, Slack, and Brave clients    |
| Credentials | `SecretSource` / `SystemSecrets` (`src/secret_source.rs`) | `StaticSecretSource(Option<Redacted>)`             | `secret_source`, read when a client's `OnceCell` initializes  |
| DNS         | `DnsResolver` / `TokioDnsResolver` (`src/fetch/ssrf.rs`) | `StaticDnsResolver(Vec<IpAddr>)`, `FailingDnsResolver(String)` | `dns` field of `Fetcher` (`src/fetch.rs`), held as `fetcher` |

Credential resolution order and the Keychain fallback are decided in DR-0018 and DR-0039. This DR only decides that the source is injected.

Randomness is not a `Scout` field. `jittered_backoff` (`src/retry.rs`) takes the sampling function as an argument; production passes `fastrand::u64` and `[T-R007]` (`src/retry/tests.rs`) passes a fixed closure. A trait object would add a field and a setter for one call site.

The Brave, GitHub, and Slack clients are built lazily through their own `OnceCell`s, so a command never resolves a credential it does not use. `ScoutBuilder::build` (`src/tools/builder.rs`) is the only place that writes a `Scout` struct literal.

### Construction paths

`Scout::new(not_found_candidates: bool)` (`src/tools.rs`) is a sync wrapper over `ScoutBuilder::from_env()?.with_not_found_candidates(..).build()`. `ScoutBuilder::for_test()` reads no `SCOUT_*` env and defaults to `StaticSecretSource(None)`, so unit tests never read the real environment, Keychain, or `gh`.

Both paths build their two `reqwest::Client`s through `build_clients_from` (`src/tools/builder.rs`). `from_env` reaches it via `build_default_clients` with reqwest's `Client::builder`; `for_test` passes `test_client_builder` (`src/test_support.rs`), which ignores the proxy variables. Every other client setting is shared, so the two graphs cannot drift.

The test-only setters are `#[cfg(test)] pub(super)` so the injection surface never reaches the production crate API. They are `with_secret_source`, `with_clock`, `with_dns`, `with_egress`, `with_fetch_http`, `with_github_timeout`, `with_search_timeout`, `with_slack_timeout`, `with_brave_endpoint`, `with_github_endpoint`, and `with_slack_endpoint`.

Async trait methods return a boxed future behind an alias (`SecretFuture<'_>`, `DnsLookupFuture<'_>`) because object safety is the load-bearing constraint. No `async_trait` crate is added.

### `Arc` at spawn sites, `&dyn` at read-only sites

A site that stores the resolver or hands it to a spawned task takes `Arc<dyn DnsResolver>`, because the holder needs an owned `Send + 'static` handle and `Arc::clone` is cheap. A site that only reads the resolver takes `&dyn DnsResolver`, which costs one indirection and no reference-count traffic. New sites follow the same rule.

| Takes `Arc<dyn DnsResolver>`                                           | Takes `&dyn DnsResolver`                                     |
| ---------------------------------------------------------------------- | ------------------------------------------------------------ |
| `fetch_with_cdp` / `fetch_with_cdp_with` (`src/fetch/cdp.rs`)          | `ssrf_check` (`src/fetch/ssrf.rs`)                           |
| `Connection::connect` (`src/fetch/cdp/connection.rs`)                  | `download` (`src/fetch/download.rs`)                         |
| `spawn_ssrf_proxy` (`src/fetch/cdp/proxy/transport.rs`)                | `check_browser_request` (`src/fetch/cdp/launch.rs`)          |
| `Fetcher::new` (`src/fetch.rs`)                                        | `handle_conn` (`src/fetch/cdp/proxy.rs`)                     |

### Two DNS seams that stay separate

The resolver from `with_dns` reaches only the pre-flight SSRF check: `Fetcher::page` and `Fetcher::image` pass it to `ssrf_check` and `download`, and hand an `Arc` clone to `fetch_with_cdp`. The connect-time guard from DR-0012 is a different resolver. In `EgressMode::Direct`, `build_clients_from` builds `SsrfResolver::new(TokioDnsResolver)` into the fetch client through `ClientBuilder::dns_resolver`, before any `with_dns` value exists.

A test that needs to control connect-time resolution therefore uses the other entry point. At the `ScoutBuilder` level it is `with_fetch_http`. At the `Fetcher` level, `[T-F072]` (`src/fetch/fetch_page_tests.rs`) passes a client built with its own `SsrfResolver` and a separate pre-flight resolver to `Fetcher::new`, and asserts that the connect-time guard blocks the rebind.

Keeping the two resolvers separate is deliberate. Merging them would require `build_clients_from` to wait for the `with_dns` value, and would let a test double weaken the connect-time guard of a client it did not mean to change.

### Consequences

- Good, because tests are isolated from wall clock, random jitter, credentials, and DNS. `FixedClock`, a fixed sample closure, `StaticSecretSource`, and `StaticDnsResolver` produce fully deterministic behavior.
- Good, because `ScoutBuilder::for_test()` reads no `SCOUT_*` env, so a stray `SCOUT_MAX_RETRIES=abc` in the developer environment cannot panic unrelated tests.
- Good, because the `with_*` setters compose: `[T-SB004]` injects `FixedClock` and a wiremock GitHub endpoint in one chain and reaches `secs_until_ratelimit_reset` through `Scout::run`.
- Good, because resolution-strategy scripting is a one-liner: `ScoutBuilder::for_test().with_dns(Arc::new(StaticDnsResolver::single("10.0.0.1"))).build()` plugs the double into the pre-flight check of every fetch path.
- Bad, because `Pin<Box<dyn Future>>` adds visual noise at every `SecretSource::fetch` and `DnsResolver::lookup` implementation. The aliases mitigate but do not erase the cost.
- Bad, because `dyn` dispatch adds one indirection per `Clock::now_secs` and `DnsResolver::lookup` call. Neither is in the request hot path in a way that matters: DNS is I/O-dominant and the clock is read only for retry and rate-limit arithmetic.
- Bad, because the `Arc` versus `&dyn` split and the two DNS seams are judgment calls that new contributors may not recognize. The rule is written here and in the `Fetcher` field docs.

### Confirmation

- `[T-SB004]` (`src/tools/builder_tests.rs`) runs `ScoutBuilder::for_test().with_clock(Arc::new(FixedClock(1000))).with_github_endpoint(..)` against a 403 with `x-ratelimit-reset=1600` and asserts a single request and `TempFailure`.
- `[T-SB007]` (same file) asserts that the injected `SecretSource` is resolved once by the lazy `Scout::github()` initialization and that only the resolved bearer reaches the wire.
- `[T-DNS001]` (same file) injects `StaticDnsResolver::single("10.0.0.1")` and asserts that `Command::Fetch` fails with `DataError` from the SSRF check. `[T-DNS002]` injects `FailingDnsResolver` and asserts the `FetchError::DnsResolution` path.
- `[T-F072]` (`src/fetch/fetch_page_tests.rs`) asserts the connect-time guard blocks a rebind that the pre-flight resolver allowed.
- `cargo test --features js-rendering` and `cargo clippy --all-targets --features js-rendering` must also pass, because the `Arc<dyn DnsResolver>` flow through `fetch_with_cdp` is compiled only with that feature.

## Pros and Cons of the Options

### `Arc<dyn Trait>` + `ScoutBuilder` (chosen)

- Good, because `Scout::new` keeps the same caller in `lib::run` across every seam added later.
- Good, because each trait can grow new implementations without touching `Scout`'s type.
- Good, because tests inject through the same path production uses, so a seam test also exercises production wiring.
- Bad, because the boxed-future shape will look outdated once `async fn in dyn Trait` ships in stable Rust. Documented as a reassessment trigger.

### Generic `Scout<C: Clock, S: SecretSource, D: DnsResolver>`

- Good, because dispatch is fully static (zero-cost monomorphization) and `async fn in trait` works directly without `Pin<Box>` boilerplate.
- Good, because the compiler enforces seam wiring at the type level.
- Bad, because every caller of `Scout` (`lib::run`, integration tests, future subcommand modules) has to either name the concrete type or be generic itself.
- Bad, because monomorphization compiles `Scout::run` once per type tuple, a measurable compile-time hit on a CLI binary that ships a single production combination.
- Bad, because mixing one generic parameter with `Arc<dyn Trait>` fields for the rest would give `Scout` two injection styles.

### Test-only `for_test()` on `Scout` with `with_*` setters on `Scout` itself

- Good, because the type surface stays at one struct.
- Bad, because production and test construction paths diverge inside the same struct, inviting drift.
- Bad, because with `OnceCell` client initialization, the ordering of `with_clock` versus pre-setting a client cell becomes implicit. A separate builder makes the staging explicit: configure, then `build()` finalizes.

### Skip DNS injection

- Good, because the diff is zero.
- Bad, because NXDOMAIN, partial failure, or mixed public/private results cannot be scripted, so coverage of `ssrf_check`'s "any private IP in the address set" branch stays accidental.

## More Information

### Deferred concerns

- `with_brave` / `with_github` that inject pre-built `BraveClient` / `GitHubClient` instances are not added. The `with_*_endpoint(&str)` setters cover every existing test by reusing the builder's `http` client. If a test needs a fully custom client (e.g. a recording proxy), add the setter then.

### Reassessment Triggers

- `async fn in dyn Trait` becomes idiomatic in stable Rust without the `Send` auto-bound workaround. At that point, replace `SecretFuture<'_>` and `DnsLookupFuture<'_>` with native `async fn`.
- A second async runtime besides tokio is added. The `Send + Sync` bounds on the traits were chosen for tokio.
- A second SSRF strategy is added (e.g. a per-request resolver for proxy-aware fetches). Re-evaluate whether one `Fetcher.dns` slot is enough, and whether the pre-flight and connect-time resolvers should merge.
- `Scout` accumulates more `Arc<dyn Trait>` fields beyond `clock` and `secret_source` plus `Fetcher.dns`. At that point a default-derived collection of dependencies may pay for itself.

### References

- DR-0009 (superseded by this DR; the original `DnsResolver` decision)
- DR-0012 (connect-time IP guard)
- DR-0018 and DR-0039 (credential resolution behind `SecretSource`)

## Positional arguments from stdin

This section records a separate decision that shares no design with the test seam above. No other DR covers it.

`resolve` in `src/tools/input.rs` decides, for every command, whether a positional argument comes from the command line or from standard input.

| Argument state                                 | Value used                                                        |
| ---------------------------------------------- | ----------------------------------------------------------------- |
| An explicit value other than `-`               | The argument as given, whitespace included                        |
| `-`, or omitted while stdin is a pipe          | Standard input with leading and trailing whitespace trimmed       |
| Omitted while stdin is a terminal              | Print the required argument name and how to supply it; exit 64    |
| The value read is empty                        | Print the required argument name and how to supply it; exit 64    |

Standard input is read once, before any value is assigned, and only when some argument needs it. Values are then assigned left to right. `repo-read - README.md` reads the repository from stdin and uses `README.md` as the path. `repo-read - -` consumes stdin for the repository, so resolving the path exits 64.
