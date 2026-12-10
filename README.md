# usage-bars

Claude と agy（Gemini）の 5h 枠・7d 枠を、8本の横棒で常に表示する Windows 常駐アプリ。
Rust + Win32（GDI）で書いてあり、exe は約370KB。

## 必要なもの

- Windows 10/11 と WSL
- WSL 内の `claude`（Claude Code。使用量の枠は Pro などの契約者のみ）と `agy`（Antigravity CLI）。`~/.local/bin` か PATH の通った場所にあること

## 入れ方

1. [Releases](https://github.com/i-tatte/usage-bars/releases) から `usage-bars.exe` を取り、好きな場所（例: `%LOCALAPPDATA%\usage-bars\`）に置いて起動する。署名していないので、初回は SmartScreen の警告が出ることがある。
2. ウィンドウを右クリックして「ログイン時に起動」を選ぶと、次のサインインから自動で起動する。
3. 任意: Claude Code の statusline を使った補助取得を設定する（下の「statusline」）。

## 読み方

![表示例](screenshot.png)

```
5h  ███████████░░░░|░░░░░░░   17:00    ← 使用量。縦線は枠の経過位置
    ███████░░░░░░░░░░░░░░░░   2h26m    ← 経過時間。塗られていない部分がリセットまでの時間
7d  ...                      水 12:00   ← 7d のリセット時刻には曜日を付ける
```

- 上半分（暗いオレンジの帯）が Claude、下半分（暗いブルーの帯）が Gemini（agy）。
- 上の棒が縦線を越えていれば、今のペースではリセット前に使い切る。
- 使用量の棒の中央に百分率を書く。縦線と重なるときは縦線の脇（棒の中央寄り）へずらす。字は白一色に黒い縁取り。
- 使用量の棒はふだん緑。「経過 + 5%」を超えるか、使い切った（99.5%以上）枠は赤になる。棒は帯より暗い溝の中に描く。
- 判定は枠の開始からの平均ペースによる線形予測で、直近の勢いは見ていない。
- 最後の取得が「取得間隔 + 2分」より古いと、その枠を薄く描く（WSL が止まっている、取得に失敗した、など）。
- 枠が未開始、またはリセット時刻を過ぎた枠は空の棒にし、時刻の欄に `–` を出す。
- トレイアイコンは4枠の小さな棒で、ツールチップにも百分率が出る。

操作: ウィンドウのどこをドラッグしても動かせる（位置は保存される）。右クリックかトレイの右クリックでメニュー（表示、最前面、今すぐ更新、画面OFF、ログイン時に起動、終了）。「画面OFF」は、電源設定の「ディスプレイの電源を切る」時間を一時的に2秒にして Windows 自身に画面を消させ、画面が戻ったら元の時間に戻す（無操作タイムアウトと同じ経路。マウスかキーで戻る）。15秒たっても消えなければ（他のアプリが画面を点けたままにしているなど）元に戻して諦める。途中でアプリが落ちても、次の起動で元に戻す。`SC_MONITORPOWER` でモニターを直接切る方法は、Windows が消灯を認識せず、しばらくしてバックライトだけ点いた黒い画面になったので使っていない。トレイの左クリックで表示と非表示を切り替える。

「ログイン時に起動」は、スタートアップフォルダ（`%APPDATA%\Microsoft\Windows\Start Menu\Programs\Startup`）に `usage-bars.lnk` を置く・消す。ショートカットなので、そのフォルダを開けば登録されているか目で確かめられる。

## データの取り方

どの方法もモデルを呼ばないので、枠は消費しない（実機で `num_turns` 0、トークン 0、`total_cost_usd` 0 を確認）。

| 対象 | 方法 | 頻度 |
|---|---|---|
| agy | `agy -p "/usage" --output-format json` の `gemini-5h` / `gemini-weekly` | 5分ごと |
| Claude（主） | `claude -p --input-format stream-json` に `get_usage` 制御リクエストを送る | 5分ごと |
| Claude（補助） | statusline スクリプトが書く `%LOCALAPPDATA%\usage-bars\claude-statusline.json` | 書かれたらすぐ（60秒ごとに確認） |

- WSL への問い合わせは `wsl.exe -d <既定のディストリ> -e bash -l -s` に [wsl/fetch.sh](wsl/fetch.sh)（exe に埋め込み）を流し込む。
- その前に `wsl.exe -l -q --running` を見て、WSL が止まっていれば何もしない（WSL を起こさない）。メニューの「今すぐ更新」だけは止まっていても起こす。
- Claude の2つの取得元は枠ごとに突き合わせ、リセット時刻が新しいほう、同じ枠なら使用率が高いほうを採る。
- `get_usage` は SDK 上で `usage_EXPERIMENTAL_MAY_CHANGE_DO_NOT_RELY_ON_THIS_API_YET` という名前の実験的な API。使えなくなっても statusline 側で表示は続く（ただし Claude Code を使っていない間は更新されない）。
- `~/.claude` の認証情報は読まない。

## ファイル

| 場所 | 内容 |
|---|---|
| `%LOCALAPPDATA%\usage-bars\config.txt` | 設定（下記） |
| `%LOCALAPPDATA%\usage-bars\claude-statusline.json` | statusline スクリプトの出力 |
| `%APPDATA%\Microsoft\Windows\Start Menu\Programs\Startup\usage-bars.lnk` | 「ログイン時に起動」がオンのときだけある |

`config.txt`（`キー=値`。編集したらアプリを再起動する）:

| キー | 既定 | 意味 |
|---|---|---|
| `x`, `y` | 作業領域の右下 | ウィンドウ位置（ドラッグで保存される） |
| `topmost` | 1 | 最前面 |
| `visible` | 1 | 起動時に表示する |
| `interval` | 300 | WSL から取得する間隔（秒、最小60） |
| `margin` | 0.05 | 使いすぎとみなすまでの余裕 |
| `distro` | 空 | 空なら既定のディストリビューション |
| `alpha` | 255 | 不透明度（64〜255）。下げると背後の文字が透ける |

## statusline

任意。`get_usage` が使えなくなったときの補助で、Claude Code が応答するたびに使用量を書き出す。
[wsl/usage-bars-statusline.py](wsl/usage-bars-statusline.py) を Claude Code の statusLine に登録する。ステータス行には何も表示せず、`rate_limits` をファイルに書くだけ。
複数のセッションが古い値で上書きしないよう、リセット時刻が新しいか、同じ枠で使用率が高いときだけ書き換える。

WSL 内でスクリプトを置き、`~/.claude/settings.json` に次を足す。`<Windowsのユーザー名>` は自分のものにする。既存の `statusLine` があれば上書きせず、そのコマンドに処理を足す。

```bash
cp wsl/usage-bars-statusline.py ~/.claude/
```

```json
"statusLine": {
  "type": "command",
  "command": "python3 ~/.claude/usage-bars-statusline.py /mnt/c/Users/<Windowsのユーザー名>/AppData/Local/usage-bars/claude-statusline.json"
}
```

外すときは `settings.json` から `statusLine` の項目を消す。

## 実測（2026-12-08、リリース版、96 DPI）

| 項目 | 値 |
|---|---|
| exe | 約365KB |
| 常駐中の CPU | 約8分で累計0.34秒（平均で1コアの約0.07%）。30秒ごとの再描画と5分ごとの取得を含む |
| メモリ | プライベート 2.6MB、ワーキングセット 17MB（大半は共有のシステム DLL）。7分間で増え続けない |
| GDI オブジェクト / スレッド | 14 / 3 |
| 1回の取得（WSL 側） | 実時間6秒、CPU 1.2秒、一時的に最大約250MB（`claude -p` のプロセス）。5分ごと |

## ビルド

Windows 側で、MSVC ツールチェーン（Visual Studio の C++ ビルドツール）を使う。

```powershell
$env:CARGO_TARGET_DIR = "C:\b\usage-bars"   # 深いフォルダの下だと MAX_PATH を超えてリンクに失敗する
cargo test
cargo build --release
```

statusline スクリプトのテストは WSL で `python3 wsl/test_statusline.py`。

## 構成

| ファイル | 役割 |
|---|---|
| [src/model.rs](src/model.rs) | 判定（純粋関数）: 経過率、使いすぎ、古さ、取得元の突き合わせ |
| [src/parse.rs](src/parse.rs) | agy・get_usage・statusline ファイルの JSON を読む |
| [src/timefmt.rs](src/timefmt.rs) | ISO 8601 の解析、`3h12m` などの書式 |
| [src/worker.rs](src/worker.rs) | 取得スレッド |
| [src/fetch.rs](src/fetch.rs) | `wsl.exe` の呼び出し |
| [src/draw.rs](src/draw.rs) | GDI の描画、トレイアイコン |
| [src/main.rs](src/main.rs) | ウィンドウ、トレイ、メニュー |
| [src/config.rs](src/config.rs), [src/autostart.rs](src/autostart.rs) | 設定ファイル、自動起動（スタートアップフォルダのショートカット） |
| [testdata/](testdata/) | 実機で取った JSON（個人情報なし） |

`usage-bars.exe --demo` でダミー値を表示する（取得しない）。
