# Antelux 設計

## 目的

Windows の起動直後は、他のプロセスが TEMP を使い始める前なので、溜まった一時ファイルを最も安く消せる。Antelux は設定で指定したフォルダー（主に `%LOCALAPPDATA%\Temp`）を、起動時のタスクから最速で消す Windows 専用 CLI である。開発の規則は [AGENTS.md](AGENTS.md)、利用者向けの説明は [README.md](README.md)。

## 主要部品

| モジュール | 責務 |
| --- | --- |
| `src/main.rs` | 入口。`antelux sweep [--dry-run] [--force] [--config <path>]` を `app.rs` へ渡す |
| `src/app.rs` | 処理の流れ、終了コード、起動後600秒のガード |
| `src/config.rs` | 実行ファイルと同じフォルダーの `config.toml`（`[[target]]` の `path`・`mode`）の読み取り |
| `src/validate.rs` | 対象の検証（パスの形・保護対象・reparse point）。`open_checked` で対象を開いて固定し、実体のパスを検証する |
| `src/pin.rs` | フォルダーをハンドルで開いて固定する（削除を共有しない。リンクとフォルダー以外は拒否し、実体のパスを得る）、退避フォルダーの、対象のハンドルを基点にした相対 `NtCreateFile`（保護された DACL・新規作成と開くを1回で行う）と、作成後の確認（所有者・実体パス・対象の属性）、ハンドル経由の空フォルダー削除 |
| `src/sweep.rs` | 直下の列挙、退避フォルダーへの rename、複数スレッドでの削除、`whole` の最後の取り外し |
| `src/privileged.rs` | 通常の削除が失敗した項目をたどり直し、兄弟の失敗では止めずに消せるものを消し切る。アクセス拒否のときだけ、削除の間に限り Backup/Restore 特権を有効にする。子は親ハンドル基点の相対 `NtCreateFile` で開き、リンクは辿らず外す。深さ上限1024の繰り返し。`whole` の対象自体も、固定していたハンドルを基点に消す |
| `src/log.rs` | `logs\antelux-YYYY-MM-DD.log`（重大度付きの行）、引数の誤りと panic の ERROR 記録 |
| `src/sys.rs` | Win32 API の薄い呼び出し（起動からの経過時間、ローカル時刻、保護対象の場所） |
| `src/console.rs` | コンソールから起動されたときだけ、未接続の標準出力・標準エラーをつなぐ（リダイレクト済みのものは変えない） |
| `src/tests.rs`・`tests/cli.rs` | 単体テスト、実行ファイルを起動する CLI テスト |
| `scripts\Install-Antelux.ps1` | 導入（ビルド・複製・設定作成・dry-run での確認・起動時タスクの登録） |

## 詳細

- [処理の流れ](docs/design/sweep-flow.md): 読み込み→全件検証→（dry-run で終了）→起動後600秒のガード→退避フォルダーへの rename→複数スレッドでの削除→終了コード（0/1/2）。
- [不変条件](docs/design/invariants.md): 拒否するパスと保護の例外、ハンドルでの固定、スナップショットの単位、ログの書式と重大度。
- [設計判断](docs/design/design-decisions.md): Prunlet を使わない・数えない・rename で退避する理由、例外3つ、SYSTEM で動かす理由と信頼の前提、600秒のガード。
