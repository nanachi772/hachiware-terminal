# HACHIWARE インストール手順（配布フォルダ）

インストーラはありません。このフォルダをそのまま好きな場所に置いて使います。
（仕様 3.24：exe ＋ タスク登録スクリプト）

## 入手

配布は GitHub の Releases で行います。
[v1.0.0 のリリースページ](https://github.com/nanachi772/hachiware-terminal/releases/tag/v1.0.0) を開き、Assets にある `hachiware-v1.0.0.zip` をダウンロードして展開してください。
展開してできた `hachiware` フォルダの中身が、この手順の対象です。この INSTALL.md 自体も、そのフォルダに含まれています。

## 中身
すべてのファイルは同じフォルダに揃っています。
パスは置き場所の例として `C:\Tools\hachiware\` を書いています。他の場所なら、この部分を置き先に読み替える。

| ファイル | パス（例） | 役目 |
|---|---|---|
| `hachiware.exe` | `C:\Tools\hachiware\hachiware.exe` | 画面。ダブルクリックで起動。ホストが居なければ自動で起動する |
| `hachiware-host.exe` | `C:\Tools\hachiware\hachiware-host.exe` | 常駐側。画面を閉じてもセッションを保持する |
| `hachiware-ctl.exe` | `C:\Tools\hachiware\hachiware-ctl.exe` | 操作・確認用のコマンド（`status` `archive` など） |
| `ghostty-vt.dll` | `C:\Tools\hachiware\ghostty-vt.dll` | 端末表示の部品。exe と同じフォルダに置くこと |
| `install-task.ps1` | `C:\Tools\hachiware\install-task.ps1` | ログオン時にホストを自動起動するタスクの登録／解除 |
| `VERSION.txt` | `C:\Tools\hachiware\VERSION.txt` | 版と各ファイルの SHA256 |

## 手順
1. 配布フォルダを置き場所へコピーする（例 `C:\Tools\hachiware\`）。**フォルダごと**置く。exe だけを動かさない。
2. `C:\Tools\hachiware\hachiware.exe` をダブルクリックして起動できることを確認する。
3. （任意）ログオン時にホストを自動起動したいとき、PowerShell で `C:\Tools\hachiware\install-task.ps1` を実行する。
   ```
   cd C:\Tools\hachiware
   powershell -ExecutionPolicy Bypass -File .\install-task.ps1 -DryRun
   powershell -ExecutionPolicy Bypass -File .\install-task.ps1
   ```
   1行目は何が登録されるかを表示するだけで、何も変えません。2行目が登録です（管理者権限は不要）。
   登録するのは、あなたのログオン時だけ動くタスク `HachiwareHost` 1つです。
4. 解除：`powershell -ExecutionPolicy Bypass -File C:\Tools\hachiware\install-task.ps1 -Remove`
5. 完全に消すとき：タスクを解除してフォルダを削除する。記録は `%LOCALAPPDATA%\hachiware`（設定・アーカイブ・ログ）に残るので、不要ならそれも削除する。

## 更新
実行中のホストが exe を使っているため、上書きできません。ホストを止めてから置き換えます。
止めるには PowerShell 5.1 では `.\hachiware-ctl.exe req '{\"cmd\":\"shutdown\"}'` を使います（外側は単引用符、中の `"` には `\` を付ける。二重引用符で囲むと JSON が壊れて失敗します。2026-11-26 に PowerShell 5.1 で確認）（セッションは終了するので、実行中の作業が無いときに）。そのあと新しいフォルダの中身を上書きします。

## アーカイブ画面（3.4）
- 開く：サイドバー左下の「アーカイブ」ボタン、または `Ctrl+Shift+A`。
- 検索：開いたまま文字を打つ（タイトル・フォルダ・ブランチ・最初の指示・要約・日付が対象。空白で絞り込み）。
- 開く：行をクリック、または ↑↓ で選んで Enter。詳細では、報告書・差分の「開く」と「この場所で新規セッション」が使えます。
- 一覧が画面に収まらないとき：ホイールでスクロール（1回で3行）、`PageUp` / `PageDown` で1画面ぶん。↑↓ で選び進めると、表示は選択に合わせて動きます。
- 戻る／閉じる：`Esc`。
- 表示する文字にはAPIキーなどの秘密を伏せる処理（3.16）を通しています。
- ホストが起動していないときは、「該当する記録がありません」ではなく「ホストに接続できません」と出します（3.13）。

## 通信・データ
テレメトリーや外部送信はありません。データは `%LOCALAPPDATA%\hachiware` だけに保存されます。
