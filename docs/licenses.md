# ライセンスの記録

最終更新:2026-12-31(段階3)

## 方針
- 許可リスト方式。`deny.toml` にないライセンスが入ると、CIの検査が失敗する。
- GPL系や条件不明のものは、承認なしに組み込まない。**現在は1つも含まれていない。**
- 実行ファイルを渡すときは、`tools/third_party_licenses.py` が作る次の2つを必ず一緒に渡す。本文が用意できないライブラリがあると、スクリプトが止まる。
  - `THIRD-PARTY-LICENSES.txt`:使っているライブラリのライセンス本文
  - `RUST-STANDARD-LIBRARY-LICENSES.html`:Rust標準ライブラリの分

## 直接使っているライブラリ

| 名前 | 版 | ライセンス | 用途 |
|---|---|---|---|
| ebur128 | 0.1.11 | MIT | 聞こえる大きさの測定 |
| rtrb | 0.4.1 | MIT または Apache-2.0 | スレッド間の音の受け渡し |
| rubato | 5.1.1 | MIT または Apache-2.0 | クロックのずれの補正、周波数の変換 |
| serde、serde_json | 1系 | MIT または Apache-2.0 | 設定の読み書き |
| symphonia | 0.6.1 | **MPL-2.0** | 音声ファイルのデコード |
| tauri | 2.13.1 | MIT または Apache-2.0 | デスクトップアプリの枠 |
| tauri-plugin-dialog | 2.9.0 | MIT または Apache-2.0 | ファイルを選ぶ画面 |
| tauri-plugin-single-instance | 2.5.5 | MIT または Apache-2.0 | 二重起動の防止 |
| wasapi | 0.28.0 | MIT | 録音と再生 |
| windows | 0.62.2 | MIT または Apache-2.0 | Windows API |
| svelte | 5.64.0 | MIT | 画面 |
| @tauri-apps/api | 2.13.0 | MIT または Apache-2.0 | 画面とアプリ本体の連絡 |

## MPL-2.0のライブラリ
MPLのファイルを改変して配る場合に、そのファイルのソース公開が求められる。アプリ全体の公開義務はない。**どれも改変していない。** 配布時は、ライセンス本文とソースコードの入手先を `THIRD-PARTY-LICENSES.txt` に載せる。

| ライブラリ | 理由 | 承認 |
|---|---|---|
| symphonia とその構成部品(10個) | 音声ファイルのデコード | 2026-12-26に承認済み |
| cssparser、cssparser-macros、dtoa-short、option-ext、selectors | Tauriが内部で使う。Tauriを使う限り外せない | **段階3で追加。利用者の確認待ち** |

`deny.toml` では、MPL-2.0を全体には許可せず、上のものだけを名前で指定している。

## 試用版だけに含まれるもの
2026-12-31に、GitHubのビルドを待つ間の試用版を、利用者1人に渡した。Linux上でビルドしたため、GCCのランタイム(GPL-3.0、**GCC Runtime Library Exception**付き)とmingw-w64のランタイムを含む。GCCのランタイムは、利用者の承認を得て、この試用版に限って含めた。ライセンス文を添付した。

GitHubで作る正式版はMicrosoftのビルド環境を使うため、どちらも含まない。

## 間接的に使っているライブラリ
約260個。MIT、Apache-2.0、BSD-3-Clause、Zlib、Unicode-3.0などの、著作権表示とライセンス文を添えれば使えるもの。全件は `THIRD-PARTY-LICENSES.txt` に載る。

配布物にライセンス本文がないものは、次のように扱った。

| 名前 | 扱い |
|---|---|
| dasp_frame、dasp_sample、tauri-plugin | Apache-2.0を選び、その本文を添付 |
| alloc-stdlib、selectors | 同じライセンスの関連ライブラリの本文を添付 |
| **webview2-com、webview2-com-macros、webview2-com-sys** | 登録情報はMIT。本文も著作権者の表示もないため、MITの標準文とリポジトリの場所を添付。**著作権者の行は未確認。他人に配る前に、リポジトリの原文を確かめて差し替えること** |

## Microsoft WebView2 SDK
`webview2-com-sys` に含まれるMicrosoftの部品(WebView2Loader)が実行ファイルに入る。BSD-3-Clauseで、公式のNuGetパッケージから取得したライセンスとNOTICEを添付する。

## ビルドにだけ使うもの
配布物には入らない。typescript(Apache-2.0)、vite(MIT)、lightningcss(MPL-2.0)など。

## 同梱しないソフトウェア

| 名前 | 条件 |
|---|---|
| VB-CABLE | VB-Audio社の寄付型ソフト。利用者が公式サイトから導入する。業務や組織での利用は有償。ライセンスの原文は、作業環境から接続できず未確認 |
| Chrome、Edge、WebView2ランタイム | 利用者のPCにあるものを使うだけ |
| Visual C++ ランタイム | 実行ファイルに静的に組み込む。再配布の条件はVisual Studioのライセンスに従う |

## このリポジトリ自身
ライセンスは未定。リポジトリは公開されているが、`LICENSE` がないため、第三者に利用を許可した状態ではない。
