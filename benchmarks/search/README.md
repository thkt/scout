# 検索品質の測り方

[既知資料10問と探索4課題](cases.json)は [#779](https://github.com/thkt/scout/issues/779) と
[nareji の測定データ](https://github.com/thkt/nareji/blob/9aed0b0bdb0cd22847730b03c60495b71c099a98/knowledge/scout-search-results.json)
の Parallel 単一検索（既知資料）と3語句＋目的指定（探索）を引き継いだ。
過去と同じ入力で再測定するため、増減の方向を含む語句も原文のまま固定している。
言語は auto、モードは fast。検索結果は変動するため、通常の CI では実行しない。

## 初回の結果

2026-12-30 JST、Scout 6.1.4、各条件1回。[順位・URL・判定理由](baseline.json)。
既知資料は1位が8/10、上位5件が9/10。Transformer 原論文は2位。
SWE-bench は ICLR 版が1位だったが、指定した arXiv / OpenReview は上位5件にない。

| 探索課題 | 本文取得 / 候補 | 候補不足 | 論点ごとの独立した一次資料数（定義順） |
| --- | ---: | ---: | --- |
| AI 支援と生産性 | 2/5 | 0 | 0, 1, 0, 1 |
| 不安定なテスト | 5/5 | 0 | 4, 2, 4, 3 |
| リモートキャッシュ | 5/5 | 0 | 2, 2, 3, 2 |
| 日本語 RAG | 5/5 | 0 | 3, 4, 2, 4 |

20枠中17件を読めた。残る3件は ACM の HTTP 403（個別に再取得してステータスを確認）。
16論点中14論点で一次資料を確認できた。以前は先行研究の紹介も得点に含めたため、
以前の16点との差を品質の低下とは判断できない。PR 作成数は作業の完了件数に含めなかった。

## 再測定

Python 3.10 以上の標準ライブラリを使用。リポジトリ直下で実行する。
最初のコマンドは保存済みの結果をオフラインで再集計する。

```sh
python3 benchmarks/search/score.py benchmarks/search/baseline.json
```

新規計測には Parallel の認証情報と PDF 用の Poppler が必要。
14回の検索と最大20回の本文取得を行い、検索には API 料金が発生し得る。
出力先には未作成のディレクトリを指定する。

```sh
cargo build --locked --all-features
python3 benchmarks/search/collect.py target/debug/scout target/search-run
```

保存した cases.json と各「課題番号-順位.md」を読み、同じディレクトリの run.json を採点する。
検索結果の抜粋は使わない。本文ファイルはローカルにだけ残す。

1. 既知資料は各 target を満たす最初の順位を rank に1〜5で記入する。該当なしは null。
   言語・版・掲載先の指定も守る。検索自体が失敗した場合は計測を中止する。
2. 探索でエラーや空本文は failure に記録される。無効ページやナビゲーションだけの場合も
   source と criteria を削除し、failure に理由を書く。返らなかった枠は追加しない。
3. 読めた資料には元の調査・発表を識別する source と、直接裏付けた論点の番号を
   criteria に1始まりの配列で記す。根拠を note に残す。読めても紹介だけなら空配列にする。
   同一発表の転載・HTML・PDF、同じ実験データの再利用には同じ source を付ける。
   例えば同一論文の HTML が [2, 4]、PDF が [2] なら取得は2件、論点2と4の根拠は各1件。
   これは出典単位の重複除去で、研究間の統計的独立性までは判定しない。

```sh
python3 benchmarks/search/score.py target/search-run/run.json
```

比較時は cases.json が同一であることを確認し、実行日時と版を添えて各指標を並べる。
