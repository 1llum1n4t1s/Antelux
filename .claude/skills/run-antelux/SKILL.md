---
name: run-antelux
description: Antelux（起動時に指定フォルダーを削除する Windows 専用 Rust CLI）のビルド・起動・実行・テスト・動作確認・dry-run。設定の検証や拒否の挙動を何も消さずに確かめるときに使う。
---

Windows の CLI（画面なし）。`smoke.mjs` がビルドし、一時フォルダーの専用設定で `sweep --dry-run` を実行して照合する。
パスはリポジトリ直下から。

**消したものは戻せない。** 手で実行するときも必ず `--dry-run` と `--config`（自分で作った設定）を付け、`--force` は使わない。
`scripts/Install-Antelux.ps1` はタスク登録をするので実行しない。

## 実行（driver）

```bash
bun --no-env-file .claude/skills/run-antelux/smoke.mjs
```

すべて `OK` で終了コード0。対象あり（検証OK）・対象なし・保護対象（拒否、2）・空の設定（2）を確かめ、ファイルが残ることを照合する。
成功すると作業フォルダー（`%TEMP%\antelux-smoke-*`）は消え、失敗すると残る。

## 単発の実行

ビルド先は AGENTS.md の指定で `%TEMP%\antelux-build\target`（driver も同じ場所を使う）。

```bash
CARGO_TARGET_DIR="$TEMP/antelux-build/target" cargo build --locked
"$TEMP/antelux-build/target/debug/antelux.exe" sweep --help
```

## テスト（dry-run の2件だけ）

```bash
CARGO_TARGET_DIR="$TEMP/antelux-build/target" cargo test --locked --test cli dry_run
```

`2 passed`。疑似データは `%TEMP%\antelux-tests` に残る（片付け方は AGENTS.md）。
