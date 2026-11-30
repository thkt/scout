---
status: "accepted"
date: 2026-05-30
decision-makers: thkt (project owner)
---

# Connect-time IP Guard for SSRF DNS Rebinding, with CDP Path Asymmetry

## Context and Problem Statement

`ssrf_check` (`src/fetch/ssrf.rs`) は DNS 解決で private IP を弾いてから `ValidatedUrl` を返すが、`ValidatedUrl(url::Url)` はドメイン名を保持し IP を捨てる。reqwest は connect 時に OS resolver で独自に再解決するため、TTL=0 の DNS rebind で `public→169.254.169.254` (cloud metadata) に到達しうる。critic-evidence で verified。

これは ADR-0001 が定めた SSRF contract「全 fetch 経路で private IP 帯への到達を遮断」に対する実証された穴であり、ADR-0001 の Reassessment Trigger「SSRF contract 違反 incident」に該当する。制定時の fetch 経路には "Local CLI only. TOCTOU gap ... acceptable" というコメントがあったが、scout の主 consumer が AI エージェント (クラウドで検索結果やユーザー指示由来の信頼できない URL を fetch する) である以上、threat model として成立しない。

## Decision Drivers

- OUTCOME Constraint「全 fetch 経路で SSRF 防御を必須とする (private IP 帯への到達を遮断)」を額面通り守る
- AI エージェント consumer はクラウド上で信頼できない URL を踏むため、人間が対話的に使う CLI より rebind リスクが高い
- reqwest 0.13.3 は custom DNS resolver 注入を default API (`ClientBuilder::dns_resolver`) で提供する
- CDP/chromium 経路は chromium が独自に DNS 解決し、起動オプション依存の別アーキになる

## Considered Options

- 方式 Y': reqwest `Resolve` を実装する `SsrfResolver` を redirect-free client に注入し connect 時に検証、`ssrf_check` pre-flight は維持
- 方式 X: 検証済み host→IP をマップ共有する `PinnedResolver`
- 方式 Z: リクエストごとに `resolve_to_addrs` で client を構築
- 方式 B: コード変更せず OUTCOME Constraint に "Local CLI の TOCTOU 許容" を明記

## Decision Outcome

Chosen option: 方式 Y'。`SsrfResolver` (reqwest `Resolve` 実装) を、user URL 用の redirect-free client を組む `build_clients_from` (`src/tools/builder.rs`) で reqwest `ClientBuilder::dns_resolver` により注入する。この client は `Fetcher` (`src/fetch.rs`) の `client` field になる。connect 時に解決→`is_private_ip` 検証→private なら reject する。`ssrf_check` pre-flight は維持し `ValidatedUrl` 型契約と `InternalHost` (sysexits 65) UX を保つ。

この connect 時 guard は、scout 自身が host を解決し dial する Direct 経路の防御である。scout を forward proxy 配下で動かす Proxied 経路 (proxy env 設定時) では guard を外し、名前解決由来の防御を proxy の egress control へ委譲する。この carve-out は ADR-0023 が決定する。literal private/loopback 検査は両経路とも scout 側で維持する。

方式 Y' は connector が実際に dial するアドレスで private 判定するため rebind を原理的に閉じる。方式 X は「検証済みのその IP に connect する」性質に security value がない (constraint が問うのは private か否かだけで、それは dial するアドレスで検証すれば足りる) 一方、マップの lifecycle・並行競合・host-key 不一致による正当 host の誤ブロックを足すため却下。方式 Z は ADR-0001 が記録した単一の redirect-free client という invariant を破壊し、redirect 先 host が client 構築時に未知のため却下。方式 B は OUTCOME Constraint を緩める方向で、クラウド実行の AI エージェントに metadata 露出を残すため却下。

### CDP 経路 (issue #201)

chromium 経路 (js-rendering feature) は chromium が独自に解決・connect するため、reqwest の connect 時 guard が届かない。この経路は loopback SOCKS5 proxy で塞ぐ (issue #201)。

scout が `127.0.0.1:0` に SOCKS5 proxy (CONNECT 専用) を立て、chromium を `--proxy-server=socks5://127.0.0.1:{port}` + `--proxy-bypass-list="<-loopback>"` + `--disable-quic` で起動する。proxy は各 CONNECT target を `DnsResolver` で 1 回解決し、解決した全 IP を `is_private_ip` で fail-closed 検証 (1 つでも private なら接続全体を拒否) してから検証済み IP のみ dial する。これは方式 Y' (実 dial アドレスで private 判定) を proxy 層へ再配置したもので、方式 X (共有 host→IP pin マップ) ではない。proxy の実装は `src/fetch/cdp/proxy.rs` の `handle_conn`、起動 flag は `src/fetch/cdp/launch.rs` の `build_launch_args` (ADR-0021) が持つ。

選定理由 (一次ソース: chromium net/docs/proxy.md):

- SOCKS5 を選定。HTTP proxy 利用時の name resolution は常に proxy へ deferred され、https は CONNECT に hostname が乗るため、chromium 側は解決せず rebind が proxy の 1 回解決に閉じる。SOCKSv4 は client 側解決のため rebind 穴が再開し不可。
- `127.0.0.1/8`・`169.254/16` (IMDS)・`localhost`・`[::1]`・`FE80::/10` は chromium の implicit bypass (DIRECT)。`--proxy-bypass-list="<-loopback>"` がこの implicit を subtract し、literal loopback/link-local 直行も proxy 経由を強制する。
- `--disable-quic`: QUIC/HTTP3 は UDP で TCP proxy を bypass するため無効化する。

resolve 時の `check_browser_request` (`src/fetch/cdp/launch.rs`、scheme policy + pre-flight `ssrf_check`) は維持する。reqwest 経路で pre-flight を維持したのと同じく、proxy が connect 時の検証を足す二重防御とする。

### Consequences

- Good, because reqwest 経路の DNS rebind を遮断する (connector が検証済みアドレスのみ dial)
- Good, because CDP 経路の DNS rebind も loopback SOCKS5 proxy の connect 時検証で遮断する
- Good, because 状態を持たない (方式 X のマップを排除し、並行競合・誤ブロックの懸念が消える)
- Good, because `ssrf_check` pre-flight を維持するため通常の private host ブロックは sysexits 65 + warn のまま不変
- Bad, because pre-flight と connect で DNS を 2 回解決する (二重防御の意図的コスト、DNS キャッシュで緩和)

### Confirmation

reqwest 経路の rebind 回帰テスト (`src/fetch/fetch_page_tests.rs` の `[T-F072]`): pre-flight 用に public を、connect 用に private を別 resolver で注入し、`"blocked connect to private IP"` warn が出ることを assert する。guard が壊れていても connect 失敗で `is_err()` は真になるが warn は出ないため、ログ assert が壊れた guard を検出する (非トートロジー)。reqwest 更新時は `Resolve` が新規接続毎に consult され connector が返却アドレスのみ dial する挙動 (本 ADR の前提) を再検証する。

CDP 経路の rebind 回帰テスト (`src/fetch/cdp/proxy/proxy_tests.rs` の `[T-201-1]` と `[T-201-4]`): proxy へ public-at-preflight/private-at-connect を注入し、IMDS や mixed public+private 宛 CONNECT が REP=`0x02` (not allowed) + `"blocked connect to private IP"` warn で fail-closed することを、chromium 起動・js-rendering feature 無しの unit test で assert する。guard を削ると dial 失敗 (REP=`0x01`) へ変わり log も消えるため非トートロジー。

## Pros and Cons of the Options

### 方式 Y' (採用)

reqwest `Resolve` 実装を redirect-free client に注入 + `ssrf_check` pre-flight 維持。

- Good, because connect 時に実 dial アドレスで private 判定し rebind を閉じる
- Good, because 状態を持たず ValidatedUrl 契約と InternalHost UX を保つ
- Bad, because CDP 経路は別アーキで本方式が届かない

### 方式 X (PinnedResolver マップ共有)

`ssrf_check` 検証済み host→IP を `Arc<RwLock<HashMap>>` に記録し reqwest が読む。

- Good, because DNS 解決が 1 回で済む
- Bad, because「検証済みのその IP に connect」は security value ゼロ (private 判定だけが要件)
- Bad, because マップ lifecycle・並行競合・host-key 不一致 (case/trailing-dot/punycode) による正当 host の誤ブロックを足す

### 方式 Z (per-request client)

`ValidatedUrl` に IP を埋め `resolve_to_addrs` で client を都度構築。

- Good, because connect アドレスを明示的に固定できる
- Bad, because ADR-0001 の単一 redirect-free client という invariant を破壊する
- Bad, because redirect 先 host が client 構築時に未知で per-hop 再構築が必要

### 方式 B (OUTCOME に TOCTOU 許容を明記)

コード変更なしで Constraint に例外を書く。

- Good, because 実装コストゼロ
- Bad, because OUTCOME Constraint を緩め、クラウド AI エージェントに metadata 露出を残す

## More Information

### Threat Model

攻撃者が DNS を制御し、scout を実行する AI エージェントがクラウド (AWS/GCP) 上で動く場合、TTL=0 の rebind で fetch 対象を `169.254.169.254` に向け、metadata service から IAM 認証情報を exfiltrate しうる。AI エージェントは検索結果やユーザー指示由来の信頼できない URL を fetch するため、この経路は現実的。

### reqwest 0.13.3 一次ソース確認

- reqwest の `dns::Resolve` trait: `fn resolve(&self, name: Name) -> Resolving`、`Name::as_str()` で host 取得
- reqwest の `HttpConnector<DynResolver>`: (a) 新規接続毎に resolver を consult、(b) IP リテラルは resolver を bypass、(c) connector は返却アドレスのみ dial し OS 再解決しない (HappyEyeballs も検証セット内に束縛)
- reqwest の `ClientBuilder::dns_resolver<R: IntoResolve>`: `Arc::new(resolver)` で注入可

### 参照

- issue #193 (本 ADR の対象)、#184 (親 issue)、#201 (CDP 経路)、#203 (js-rendering を release で有効化)
- ADR-0001 (SSRF contract と dual client invariant)、ADR-0008 (`DnsResolver` trait)、ADR-0021 (chromium の起動 flag)、ADR-0023 (reqwest 経路の Proxied carve-out)
- SOW / Spec: `.claude/workspace/planning/2026-05-30-ssrf-connect-ip-guard/`、`.claude/workspace/planning/2026-06-16-201-cdp-socks5-proxy/`
