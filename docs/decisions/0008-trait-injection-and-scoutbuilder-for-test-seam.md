---
status: "accepted"
date: 2026-05-19
decision-makers: thkt (project owner)
---

# Test seam architecture via `Arc<dyn Trait>` fields and `ScoutBuilder`

> 2026-11-29追記：#577 で、2 つのグラフが共有するヘルパーは `build_default_clients()` (`src/tools/builder.rs`) から `build_clients_from` (`src/tools/builder.rs`) へ移った。`from_env` (`src/tools/builder.rs`) は `build_default_clients` (`src/tools/builder.rs`) を経由して `build_clients_from` (`src/tools/builder.rs`) に reqwest の `Client::builder` を渡す。`for_test` (`src/tools/builder.rs`) は `build_clients_from` (`src/tools/builder.rs`) を直接呼んで、プロキシ変数を読まない `test_client_builder` (`src/test_support.rs`) を渡す。base の builder 以外の設定は、両者が `build_clients_from` (`src/tools/builder.rs`) を通して共有する。以下の本文にある「`build_default_clients()` を共有する」という記述は、#577 より前の実装を記録したものである。

## Context and Problem Statement

Issue #103 surfaced four overlapping gaps in the dependency graph of `Scout`:

- `github.rs::secs_until_ratelimit_reset` read `SystemTime::now()` directly; tests could not pin the wall clock so `retry_after` arithmetic flaked under load.
- `retry.rs::jittered_backoff` called `fastrand::u64` as a global; deterministic replay (same seed → same backoff) was not possible without an env-only `FASTRAND_SEED` knob.
- `github.rs::resolve_token` hard-coded the `GITHUB_TOKEN`/`GH_TOKEN`/`gh auth token` chain; any test that exercised an authenticated path either had to mutate `std::env` (forbidden by `unsafe_code = "forbid"`) or spawn the real `gh` binary.
- `tools.rs::Scout::new` constructed `BraveClient`, `RuntimeConfig`, and the GitHub client eagerly from env vars. The `scout_with_github` test helper reached into private `Scout` fields with a struct literal to point clients at wiremock, coupling test code to the struct layout.

The acceptance criteria asked for: `ScoutBuilder` + the four trait abstractions, with at least one existing test migrated through the new seam, while keeping `Scout::new()` callable from `lib::run` (production entry point).

## Decision Drivers

- `unsafe_code = "forbid"` blocks `std::env::set_var` in unit tests, so any env-dependent seam must accept an injectable source rather than monkey-patch the global env.
- `Scout::new()` is the single production entry point and is called by `lib::run` (and indirectly by integration tests). Its signature (`pub async fn new() -> Result<Self, ScoutError>`) must stay stable to avoid a ripple-edit across the CLI surface.
- Production paths must stay zero-extra-allocation per request. Injection cost should be paid at construction time, not per `get_json` call.
- The `scout` binary is single-runtime (tokio) and single-backend (Brave + GitHub REST). Type-parameter explosion across these is not justified.
- MSRV is `rust-version = "1.95"`; `Pin<Box<dyn Future>>` is the only practical way today to put an `async` method behind `dyn Trait` while preserving `Send`, because native `async fn in trait` returns `impl Future` and is not object-safe.

## Considered Options

- (Chosen) `Arc<dyn Trait>` field on `Scout` and `GitHubClient` + a `ScoutBuilder` with `from_env` / `for_test` constructors and chainable `with_*` setters.
- Generic `Scout<C: Clock, R: Rng, T: TokenSource>` type parameters for compile-time DI (zero-cost monomorphization).
- Test-only `for_test()` constructor on `Scout` with no `ScoutBuilder`, mutating the resulting `Scout` in place via `with_*` methods on `Scout` itself.

## Decision Outcome

Chosen: `Arc<dyn Trait>` fields with a `ScoutBuilder` test seam.

Three of the four proposed traits live in dedicated modules: `clock::Clock` (`SystemClock` / `FixedClock(u64)`), `rng::Rng` (`FastrandRng` / `SeededRng(Mutex<fastrand::Rng>)`), and `token_source::TokenSource` (`GhCliSource` / `StaticTokenSource(Option<Redacted>)`). The fourth, `DnsResolver`, is deferred (see _Deferred concerns_ below).

`Scout` holds `clock: Arc<dyn Clock>`, `rng: Arc<dyn Rng>`, and `token_source: Arc<dyn TokenSource>`. `token_source` is forwarded into `GitHubClient` on first `Scout::github()` call (`OnceCell` lazy init), so non-GitHub commands (`search`, `fetch`, `research`) never pay the `gh auth token` cost. `clock` and `rng` are Scout-wide rather than GitHub-specific, and reach their three destinations on different schedules: `GitHubClient` and `SlackClient` lazily through their own `OnceCell`s, `BraveClient` eagerly inside `ScoutBuilder::build`. All three client types carry `with_clock` / `with_rng` setters.

`ScoutBuilder::from_env()` is the production entry point; `Scout::new()` is now a thin `Ok(ScoutBuilder::from_env()?.build())` wrapper that preserves the async signature. `ScoutBuilder::for_test()` is the env-isolated test entry point; `with_clock` / `with_rng` / `with_token_source` / `with_brave_endpoint` / `with_github_endpoint` chain setters compose freely.

`TokenSource::fetch` returns `Pin<Box<dyn Future<Output = Option<Redacted>> + Send + '_>>` (aliased as `TokenFuture<'_>`) because object-safety of the trait is the load-bearing constraint — `Arc<dyn TokenSource>` would not compile with a native `async fn in trait` (returns `impl Future`, not object-safe). No `async_trait` crate is added.

### Consequences

- Good, because tests are isolated from wall clock, global RNG, and the `gh auth token` subprocess. `FixedClock(1000)` + `SeededRng::new(7)` + `StaticTokenSource(Some(Redacted::new("token")))` produces fully deterministic behavior.
- Good, because `Scout::new()` is signature-stable; `lib::run` and integration tests compiled unchanged across all six PRs.
- Good, because `ScoutBuilder::for_test()` reads no `SCOUT_*` env, so a stray `SCOUT_MAX_RETRIES=abc` in the developer environment cannot panic unrelated tests (problem first reported by Codex P2 during PR 5 review).
- Good, because the `with_*` setters compose: `T-SB004` injects `FixedClock` and a wiremock GitHub endpoint in a single chain, exercising the full `Scout::github()` plumbing through to `secs_until_ratelimit_reset`.
- Bad, because `Scout` gains three new fields, growing API surface even though the fields are private. Field doc comments now carry their own WHY (lazy-init plumbing) load.
- Bad, because `Pin<Box<dyn Future>>` adds visual noise at every `TokenSource::fetch` implementation. The alias mitigates but does not erase the cost.
- Bad, because issue #103 produced six PRs (#127–#132) all merged in a single afternoon (2026-05-18), each kept reviewable in isolation; the cumulative diff is the documentation lookup cost.

### Confirmation

- PRs #127 (tracing `try_init`), #128 (`Clock` trait), #129 (`Rng` trait), #130 (`TokenSource` trait), #131 (`ScoutBuilder`), #132 (test helper migration) are all merged.
- `cargo test --offline` reports 392 lib + 11 integration tests passing.
- `SCOUT_MAX_RETRIES=abc cargo test --lib --offline github_lazy_init_from_empty_cell` passes, confirming `for_test()` env isolation.
- `grep -n 'Scout {' src/tools/builder.rs | grep -v 'pub struct\|impl Scout\|-> Scout'` returns the single private struct literal inside `ScoutBuilder::build` (`src/tools/builder.rs`); no reach-in literal remains elsewhere.
- `T-SB001`/`T-SB002`/`T-SB003` assert `Arc::ptr_eq` between the injected `Arc<dyn Trait>` and `Scout.{clock,rng,token_source}`. `T-SB004` exercises the full seam end-to-end (`ScoutBuilder::for_test().with_clock(FixedClock(1000)).with_github_endpoint(wiremock_uri).build()` → `Scout::github().get_repo("owner","repo")` → asserts `RateLimited { retry_after: Some(600) }` derived from `x-ratelimit-reset=1600 − clock=1000`).

## Pros and Cons of the Options

### `Arc<dyn Trait>` + `ScoutBuilder` (chosen)

`Scout` holds `Arc<dyn Trait>` fields; `ScoutBuilder` constructs both the production graph (`from_env`) and the test graph (`for_test`) with shared `build_default_clients()` helper to prevent drift.

- Good, because `Scout::new()` stays signature-stable so the CLI entry point never recompiles its callers across the rollout.
- Good, because each trait can grow new implementations (e.g. a future `RecordingRng` for fuzz seeds) without touching `Scout`'s public type.
- Good, because `Arc::ptr_eq`-based seam assertions become trivially writable (`T-SB001`/`002`/`003`), separating "did the slot wire" from "does the wired thing behave" (`T-SB004`).
- Bad, because the `Pin<Box<dyn Future>>` for `TokenSource` will look outdated once `async fn in dyn Trait` ships, requiring a follow-up rewrite. Documented as a reassessment trigger.
- Bad, because `dyn` dispatch adds one indirection per `Clock::now_secs` and `Rng::u64_below` call. These are not in the request hot path (retry construction and rate-limit arithmetic only), so the cost is acceptable.

### Generic `Scout<C: Clock, R: Rng, T: TokenSource>`

Type parameters propagate through `Scout`'s methods; production is `Scout<SystemClock, FastrandRng, GhCliSource>`, tests pick test doubles at the type level.

- Good, because dispatch is fully static (zero-cost monomorphization) and `async fn in trait` works directly without `Pin<Box>` boilerplate.
- Good, because the compiler enforces seam wiring at the type level (cannot construct a `Scout` with a missing dependency).
- Bad, because every caller of `Scout` (`lib::run`, integration tests, future subcommand modules) has to either name the concrete type or be generic itself. The CLI surface bloats with `impl Clock` / `impl Rng` parameters that have no business being there.
- Bad, because monomorphization compiles `Scout::run` once per `(Clock, Rng, TokenSource)` tuple. With three traits and two implementations each, that is up to 8 specializations — measurable compile-time hit on a CLI binary that ships a single concrete production combination.
- Bad, because `Scout::new()` cannot return a single named type without `impl Trait` in return position, which is a breaking-change lock for the public API.

### Test-only `for_test()` on `Scout` with `with_*` setters on `Scout` itself

Skip `ScoutBuilder` entirely; add `#[cfg(test)] fn for_test()` and `#[cfg(test)] fn with_clock(self, ...)` directly on `Scout`.

- Good, because the type surface stays at one struct.
- Good, because the test-time API looks identical to what `ScoutBuilder` would offer.
- Bad, because production and test construction paths diverge inside the same struct. Future production-side seams (e.g. config-file overrides per ADR-0007) would either need a separate path or end up sharing logic with the test-only branch, inviting drift.
- Bad, because `with_*` on `Scout` consumes-and-returns `self` chains. Combined with `OnceCell<GitHubClient>` initialization, the ordering of `with_clock` (changes `Scout.clock`) versus pre-setting the github cell (needs the final `clock`) becomes implicit. A separate `Builder` makes the staging explicit: configure, then `build()` finalizes.
- Bad, because env-isolation requires a parallel `for_test()` that mirrors `from_env`'s `Client::builder()` chain. The shared `build_default_clients()` helper (chosen design) still applies, but the lack of a `Builder` means the test code path looks asymmetric — a private constructor for one purpose, a public chain API for another.

## More Information

### Deferred concerns

- **`DnsResolver` `Arc<dyn ...>`-ification**: Resolved by ADR-0009 (issue #134). The trait now returns `Pin<Box<dyn Future + Send + '_>>`, the `Clone` bound is dropped, and `Scout.dns: Arc<dyn DnsResolver>` is injected via `ScoutBuilder::with_dns`. See `docs/decisions/0009-object-safe-dns-resolver-and-arc-injection.md` for the full rationale.
- **`with_brave` / `with_github`** that inject pre-built `BraveClient` / `GitHubClient` instances: not added. The `with_*_endpoint(&str)` setters cover every existing test case by re-using the builder's `http` client to construct the test double. If a future test needs a fully custom client (e.g. a recording proxy), the precedent is to add the setter then, not now.

### Reassessment Triggers

- `async fn in dyn Trait` becomes idiomatic in stable Rust without the `Send` auto-bound dance (currently requires `trait_alias` or returning `Pin<Box<...>>` to make the future `Send`). At that point, simplify `TokenSource::fetch` from `TokenFuture<'_>` to a native `async fn`.
- The `DnsResolver` follow-up issue lands. Re-evaluate whether to keep generic-style traits for "always single-implementation in production" cases or push everything to `Arc<dyn ...>` for uniformity.
- A second async runtime besides tokio is added (currently unforeseen). The `Send + Sync` bounds on `Clock` / `Rng` / `TokenSource` were chosen for tokio compatibility; another runtime may require revisiting `Send` strategy.
- `Scout` accumulates a fifth `Arc<dyn Trait>` field beyond `clock` / `rng` / `token_source` / future `dns`. At that point, default-derived `ScoutBuilder` (e.g. via a private `Default` impl on the trait collection) may pay for itself.

## Addendum (2026-06-24): arg-vs-stdin 解決順と stdin の単一消費

ADR ギャップ監査 (`docs/audit/2026-06-24-020601-adr-gaps.md`、downgrade 候補 12) で、CLI positional の値解決 (引数優先・stdin fallback・stdin の単一消費) が `resolve_input` / `StdinResolver` の docstring とテストにのみ pin され ADR 化されていないと判定された。本 ADR が扱う Scout 構築層の入力 seam に隣接するため、ADR-0012 の Addendum 方針に倣い決定本文は変えずここに転記する。実装は `src/tools/params.rs` の `resolve_input` と `src/tools.rs` の `StdinResolver` が真実源。

### per-arg 解決順 (`resolve_input`)

各 positional は次の優先で確定する。

| 入力                             | 結果                                                       |
| -------------------------------- | ---------------------------------------------------------- |
| 明示引数 (値が `-` 以外)         | その引数値を採用 (stdin は読まない)                        |
| 引数省略 または `-` + stdin あり | stdin を trim して採用 (空・whitespace のみは「無し」扱い) |
| 引数省略 + stdin が TTY          | `Missing {label}` の usage error (exit 64、ADR-0002)       |
| `-` または引数省略 + stdin が空  | `No {label} provided` の usage error                       |

### stdin の単一消費 (`StdinResolver`)

stdin は 1 回だけ読み、最初に stdin を要する引数が内容を消費する (`StdinState`: `NotPiped` / `Available` / `Consumed`)。消費後に別の引数が stdin を要求すると `Consumed` 分岐で usage error にする (例: `repo-read - README.md` で repository を stdin から取った後に path も `-` を要求するケース)。これにより「1 つの pipe 入力が複数引数へ二重供給される」曖昧さを排し、どの引数が stdin を受けたかを決定的にする。テストは `[T-S002]` (引数が stdin に優先)、`[T-S003]` (引数省略で stdin 採用)、`[T-S004]` (`-` は TTY でも stdin)、`[T-S005]` (TTY + 引数無しで fail-fast)、`[T-S006]`/`[T-S007]` (空 stdin で error)、`[T-S008]` (stdin は trim) が pin する。

## Addendum (2026-11-10): 現行の入口と setter

本文の Decision Outcome と Confirmation は、次の 4 点で現行コードと食い違う。決定そのもの (`Arc<dyn Trait>` の field と `ScoutBuilder`) は変わらない。

| 本文の記述 | 現行 |
| --- | --- |
| `Scout::new()` は `pub async fn new()` で、signature を保つ | `src/tools.rs` の `Scout::new(not_found_candidates: bool)` は sync で引数を取る |
| setter は `with_clock` / `with_rng` / `with_token_source` / `with_brave_endpoint` / `with_github_endpoint` | `with_rng` は無い。`with_token_source` は 2026-11-10 の時点で無く、同日に追加した。ほかに `with_dns`、`with_egress`、`with_fetch_http`、`with_github_timeout`、`with_slack_timeout`、`with_slack_endpoint` がある (`src/tools/builder.rs`) |
| `T-SB001`〜`T-SB003` が `Arc::ptr_eq` を assert する。`github_lazy_init_from_empty_cell` が env 分離を確かめる | どちらも存在しない。注入した `TokenSource` が `Scout::github()` の遅延初期化で 1 回だけ解決されることは `[T-SB007]` が、clock の注入は `[T-SB004]` が確かめる |
| MSRV は `rust-version = "1.95"` | `Cargo.toml` の `rust-version` が一次ソースで、Renovate が更新する |

## Addendum (2026-11-28): `SeededRng` の削除

本文が `rng::Rng` の test double に挙げる `SeededRng(Mutex<fastrand::Rng>)` は削除した。使っていたのは `[T-R007]` だけで、同じ seed を 2 回引いて結果を比べる assert は、`jittered_backoff` が Rng を使わなくても通っていた。`[T-R007]` は `src/retry/tests.rs` の固定値の `FixedRng` で、backoff が基数の半分と Rng の値の和になることを確かめる。`rng::Rng` の trait と `FastrandRng` は変わらない。
