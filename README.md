# Antelux

Windows の起動時に、設定で指定したフォルダー（主に `%LOCALAPPDATA%\Temp`）を、他のプロセスが触る前に最速で消す Windows 専用の CLI です。名前はラテン語の ante lucem（夜明け前）から。削除は Prunlet を使わず、Antelux 自身が直接行います。

## 導入

配布バイナリはありません。管理者の PowerShell 7（Claude デスクトップアプリの中ではなく通常の窓）でリポジトリの導入スクリプトを実行します。

```powershell
.\scripts\Install-Antelux.ps1 -DryRun   # 内容だけを表示
.\scripts\Install-Antelux.ps1           # ビルド・複製・設定の作成・タスク登録
.\scripts\Install-Antelux.ps1 -Remove   # タスクの登録だけを解除
```

- `-InstallDirectory`（既定 `%USERPROFILE%\.local\Antelux`）に exe・`config.toml`・`logs` を置き、`-CargoTargetDirectory`（既定 `%TEMP%\antelux-build\target`）でビルドします。`config.toml` が無いときだけ、実行したユーザーの `%LOCALAPPDATA%\Temp` を `contents` モードで指す設定を作ります。既存の `config.toml` は上書きしません。
- 複製と設定の作成の後、タスクの登録の前に、インストールした exe で `sweep --dry-run` を実行し、終了コードが0でなければ登録せずに止めます（`-DryRun` 指定時は表示だけです）。TEMP のパスに `'` が含まれるときは設定の雛形を作れないので、案内に従って `config.toml` を手で書いてください。
- タスク `Antelux` を Windows 起動時に SYSTEM で登録します。上限1時間、優先度4、多重起動は無視です。遅れた実行（StartWhenAvailable）は付けません。
- 登録してもタスクは開始しません（開始すると実削除が走るため）。
- `-Remove` はタスクの登録だけを解除し、インストール先のファイルは消しません。フォルダーは不要になったら Prunlet などで削除します。
- CI は `windows-latest` で fmt・clippy・test を流します。手でビルドするときは `CARGO_TARGET_DIR` をリポジトリ外に置きます。

## 使い方

```powershell
antelux sweep --dry-run                 # 設定の検証結果だけを表示（何も消さない）
antelux sweep                           # 掃除
antelux sweep --force                   # 起動から600秒を超えていても実行
antelux sweep --config D:\x\config.toml # 設定ファイルを指定
```

- 実削除は OS の起動から600秒を超えると拒否します（終了コード2）。`--force` で無視できます。`--dry-run` はいつでも実行できます。
- 窓を出さないため、手で実行するときは `| more` か `Start-Process -Wait -NoNewWindow` で終了を待ってください。

## 何を消すか

設定した対象フォルダーだけです。最速にするため、件数・サイズは数えません。

- `contents`（既定）: 対象の中に退避フォルダー `.antelux-<pid>-<ms>` を作り、直下を1回だけ列挙して全部そこへ移し、その後に複数スレッドで削除します。対象は一瞬で空になります。列挙より後に作られたものには触りません。
- `whole`: `contents` と同じ処理（退避→削除）をした後、対象フォルダー自体を外します。親フォルダーへの改名はしません。使用中のファイルが残ると対象フォルダーは残り（終了コード0、ログに記録）、残りは次回の起動で片付きます。
- 移せない項目は、その場で削除を試み、だめならログに記録して飛ばします（再試行はしません）。
- リンク（ジャンクション等）は外すだけで、中は辿りません。
- 存在しない対象は何もしません（拒否ではありません）。

設定は全件を先に検証し、1件でも拒否があれば何も消さずに終了コード2で終わります。次の対象は拒否します。

- 相対パス・UNC・`\\.\`、ドライブのルート、`..` を含むパス、いずれかの要素の末尾が `.` か空白のパス
- 対象自身が reparse point
- `%SystemRoot%` と Program Files（2種）の、そのもの・祖先・配下すべて（`C:\Windows\Temp` も不可）
- ProgramData・`C:\Users`・各ユーザーのプロファイル直下・実行ファイルのあるフォルダーの、そのもの・祖先

保護対象の場所は環境変数ではなく Windows の API から取ります。

### 注意

- 再起動後に続きを実行するインストーラー（RunOnce が TEMP 内を指すもの等）の展開物も消えます。除外の仕組みはありません。
- 高速スタートアップが有効だと、シャットダウン→起動では「起動時」のタスクが発火しないことがあります（再起動では発火します）。
- 起動時タスクとログオンの前後は保証されません。ログオン後に走ると、他のプロセスが TEMP を使い始めた後になることがあります。

## 戻せるか（重要）

ごみ箱を経由せず直接削除します。**消したものは戻せません**。使用中で消せなかったものは残り、ログに記録します。

## 設定・記録

設定は実行ファイルと同じフォルダーの `config.toml` です。指定できるのは対象フォルダーとモードだけです。

```toml
[[target]]
path = 'C:\Users\IMT\AppData\Local\Temp'
mode = "contents"   # "contents"（中身だけ・既定）か "whole"（フォルダーごと）
```

ログは実行ファイルと同じフォルダーの `logs\antelux-YYYY-MM-DD.log` です。終了コードは `0` 全対象を処理（使用中で残ったものはログに記録）/ `1` 処理できなかった対象がある / `2` 設定・引数・検証の誤り、またはガードによる拒否、です。

設計は [DESIGN.md](DESIGN.md)、変更履歴は [CHANGELOG.md](CHANGELOG.md)、開発の規則は [AGENTS.md](AGENTS.md)。ライセンスは MIT（[LICENSE](LICENSE)）。
