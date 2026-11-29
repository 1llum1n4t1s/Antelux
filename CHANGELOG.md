# Changelog

このプロジェクトの利用者に見える変更を記録します。
形式は Keep a Changelog（https://keepachangelog.com/ja/1.1.0/）に、版番号は Semantic Versioning（https://semver.org/lang/ja/）に従います。

## [Unreleased]

### Added

- Windows の起動時に、設定したフォルダー（主に TEMP）を最速で消す CLI `antelux sweep` を追加（`--dry-run`・`--force`・`--config` に対応）。Prunlet を使わず直接削除し、件数・サイズは数えない。
- `config.toml` の `[[target]]` で、対象フォルダーと `contents`（中身だけ・既定）・`whole`（フォルダーごと）のモードを指定できる。
- 対象の中身を退避フォルダー `.antelux-<pid>-<ms>` へ一括で移してから、複数スレッドで削除する方式を追加。リンクは外すだけで辿らない。`whole` は同じ処理の後に対象フォルダー自体を外し、使用中のファイルが残れば対象を残して次回の起動で片付ける。
- 全対象の検証（相対・UNC・ドライブのルート・`..`・末尾が `.` か空白の要素・reparse point・システムとユーザープロファイルの保護パス）を削除の前に行い、1件でも拒否があれば何も消さずに終了コード2とする。あわせて、OS の起動から600秒を超えた実削除の拒否（`--force` で無視）を追加。
- 検証した対象フォルダーと退避フォルダーをハンドルで固定し、処理中のリンク差し替えを防ぐ。
- 終了コード（0 全対象を処理 / 1 処理できなかった対象あり / 2 設定・引数・検証の誤りまたはガードによる拒否）と、`logs\antelux-YYYY-MM-DD.log` への記録を追加。
- ビルド・複製・設定の作成・インストールした exe での `sweep --dry-run` の確認・起動時タスク（SYSTEM）の登録を行う導入スクリプト `scripts\Install-Antelux.ps1` を追加（`-DryRun`・`-Remove` に対応）。
