# Anteluxの開発

Windows の起動時に、設定したフォルダー（主に TEMP）を最速で消すCLI。利用者向けの説明は[README](README.md)、設計は[DESIGN.md](DESIGN.md)、変更履歴は[CHANGELOG.md](CHANGELOG.md)。Rustの版は[`rust-toolchain.toml`](rust-toolchain.toml)、依存の解決は`Cargo.lock`に従う。

## 共通の規則

- 削除はAntelux自身が直接行う。外部の削除ツールを呼ばない（起動時の速度のため）。ごみ箱を経由しない。消したものは戻せない前提で作る。
- 開発中に実データへ向けてよいのは`sweep --dry-run`だけ。実削除は`%TEMP%\antelux-tests\<pid>-<時刻>-<名前>`のfixtureでだけ確かめる。テストでも、実在のフォルダーを指す設定は`--dry-run`でだけ使う。
- 本番のバイナリに、ガード（起動後600秒・対象の検証）を無効にする設定・環境変数を足さない。`--force`が無視できるのは起動後600秒のガードだけで、対象の検証は無効にできない。
- 保護対象の場所（`%SystemRoot%`・Program Files・ProgramData・ユーザーのフォルダー等）は、環境変数から取らずWin32 APIから取る。
- 保護の例外は、Windowsフォルダー直下の`Prefetch`・`SoftwareDistribution`・`Temp`の「そのもの」だけ（本人の決定）。例外が免れるのはWindowsフォルダー起点のtree判定だけ（Program Files側は通す）。`validate.rs`の定数`EXEMPT_UNDER_WINDOWS`に固定し、設定・環境変数では増やさない。配下・前方一致の別名・Windowsフォルダーのほかの配下は拒否のまま。実在のこの3つは`--dry-run`か純粋な判定（`check_pure`）でだけ確かめる。
- 処理順は「引数・設定の読み込み→全対象の検証→（`--dry-run`ならここで終了）→起動後600秒のガード→削除」。検証は全件を先に行い、1件でも拒否があれば何も消さない（削除の直前の再検証で拒否された対象だけは、その対象を飛ばす）。
- 検証した対象フォルダーと退避フォルダーは、ハンドルで開いて（削除の共有なし）処理が終わるまで持つ。固定が止めるのは改名と削除で、その場でのリンク化は止めない。退避フォルダーは、対象の固定ハンドルを基点にした相対の`NtCreateFile`（`FILE_CREATE`・保護されたDACL）で作成と開くを1回で行い（パスで開き直さない。既存の同名は開かず失敗）、作成後に所有者・実体パス・対象の属性を確かめる。確認が通らなければ作ったハンドル経由で退避フォルダーを消す。作れない・確認が通らないときは、その場での削除に切り替えず、何も消さずに終了コード1にする（`pin::create_stash_in`・`sweep::open_stash`）。退避フォルダー自体の削除もハンドル経由（`Pinned::remove_empty`）で行い、パスでは消さない。`whole`は親フォルダーへ改名せず、退避と削除の後に対象自体を外す。対象自体もパスでは消さず、固定中に得た同じフォルダーのハンドルを基点に消す（`privileged::remove_pinned`。固定を解いた隙の差し替えで別のものを消さないため）。
- 件数・サイズを数える処理を足さない（最速にするため）。
- リンク（ジャンクション等）は外すだけで辿らない。
- 窓を出さない。`#![windows_subsystem = "windows"]`を保つ。
- Cargo target・TEMP/TMP・fixtureはリポジトリ外の絶対パスへ置く。ビルドは`CARGO_TARGET_DIR=%TEMP%\antelux-build\target`（展開した絶対パス）を指定する。TEMP/TMPは上書き・未設定にしない。リポジトリ直下に`target`を作らない。
- テストの疑似データは`%TEMP%\antelux-tests\<pid>-<時刻>-<名前>`に作る。溜まったら、中のリンク（ジャンクション等）を外して0件を確かめてから、PowerShellの`Remove-Item -Recurse`で`%TEMP%\antelux-tests`を削除する（開発者の手作業）。
- コードコメントは日本語。テストを書くかどうかは `refactor-tests` スキルの cccc 基準（同スキルの `scripts/cccc-table.ts` の `low` 列）に従う。
