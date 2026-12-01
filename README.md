# HACHIWARE

Claude Code などの CLI エージェントを Windows で運用するためのターミナルです。
端末エミュレーションのコアには libghostty（ghostty-vt）を使い、その上に
複数セッションの管理、状態の見える化、アーカイブを薄く載せています。

## 構成

| ファイル | 役目 |
|---|---|
| `hachiware.exe` | 画面。起動時にホストが居なければ自動で起動する |
| `hachiware-host.exe` | 常駐ホスト。画面を閉じてもセッションを保持し、後から再接続できる |
| `hachiware-ctl.exe` | 状態確認・操作用の CLI（`status`、`archive` など） |
| `ghostty-vt.dll` | 端末表示のコア。exe と同じフォルダに置く |

データは `%LOCALAPPDATA%\hachiware`（設定・セッション・アーカイブ・ログ）だけに保存されます。

## 特徴

- 複数セッションの一覧管理。各セッションの状態（実行中／入力・承認待ち／完了／使用制限で停止）が一覧で分かる
- Board 表示: セッションを状態別の列に並べ、判断待ちをカードからその場で捌ける
- セッションのアーカイブと検索（タイトル・作業フォルダ・ブランチ・要約・日付が対象）。終了したセッションの再開と分岐も可能
- セッションタイトルの自動生成
- 使用量の表示: 公式 API による直近5時間／週間の利用率と、ローカル記録から集計したセッション別のトークン内訳
- プロジェクトごとの起動テンプレート（作業フォルダと起動条件を揃えて起動）
- チャット入力欄のキー操作（readline 風の既定割り当て。設定画面から変更・追加が可能）
- 音声入力（内蔵の音声認識。軽量モデルと高精度モデルを切り替え可能）
- 秘密情報のマスク: 画面表示と保存記録には、API キーなどのパターンを伏せる処理を通す
- テレメトリーなし

## 動作環境

- Windows 10 / 11（64bit）
- セッションで使う CLI エージェント（Claude Code など）は別途インストールが必要です

## インストール

配布は GitHub の Releases で行います。

1. [Releases](https://github.com/nanachi772/hachiware-terminal/releases) から最新版を開きます（v1.0.0 は [v1.0.0 のリリースページ](https://github.com/nanachi772/hachiware-terminal/releases/tag/v1.0.0) です）
2. Assets にある `hachiware-v1.0.0.zip` をダウンロードして展開します
3. 展開してできた `hachiware` フォルダを、好きな場所に置きます

インストーラーはありません。配布フォルダをそのまま好きな場所に置いて使います。
手順は [dist-src/INSTALL.md](dist-src/INSTALL.md) を参照してください。

## ビルド

Rust で書かれています。

```
cargo build --release
```

配布フォルダ（exe 3本＋DLL＋インストール手順＋ライセンス）は `scripts/package.sh` で作成します。

## セキュリティとプライバシー

- テレメトリーはありません。HACHIWARE 自身が利用状況を外部へ送ることはありません。
- 使用量の％取得のためだけに、公式 API（`api.anthropic.com`）へ Claude Code の OAuth トークンで問い合わせます。トークンをログ・画面・記録に出すことはありません。
- タイトルと要約の生成では、会話の抜粋（マスク処理済み）を `claude` コマンドに渡します。
- 画面・ホスト間の通信は利用者の SID を含む名前付きパイプを使い、同じ Windows ユーザーのプロセスに限られます。ただし、同じユーザーで動く悪意あるプログラムまでを防ぐ設計ではありません。

## ライセンス

MIT License（[LICENSE](LICENSE) を参照）。

`ghostty-vt.dll` は Ghostty プロジェクトの成果物で、MIT ライセンスです
（Copyright (c) 2024 Mitchell Hashimoto and Ghostty contributors）。
条文は [vendor/ghostty-vt/LICENSE](vendor/ghostty-vt/LICENSE) にあり、
配布フォルダには `LICENSE-ghostty-vt.txt` として同梱されます。
