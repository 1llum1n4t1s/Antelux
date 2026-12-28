// Antelux をビルドし、自分で作った一時フォルダーと専用の設定で `sweep --dry-run` だけを実行して照合する。
// 使い方: bun --no-env-file .claude/skills/run-antelux/smoke.mjs
// 安全: sweep は常に --dry-run と --config 付き。--force は使わない。
import { spawnSync } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";

const root = fileURLToPath(new URL("../../../", import.meta.url));
// AGENTS.md の指定どおり、target はリポジトリの外に置く。
const targetDir = join(tmpdir(), "antelux-build", "target");
const build = spawnSync("cargo", ["build", "--locked"], {
  cwd: root,
  stdio: "inherit",
  env: { ...process.env, CARGO_TARGET_DIR: targetDir },
});
if (build.status !== 0) process.exit(build.status ?? 1);
const exe = join(targetDir, "debug", "antelux.exe");

const base = mkdtempSync(join(tmpdir(), "antelux-smoke-"));
const victim = join(base, "victim");
mkdirSync(victim);
writeFileSync(join(victim, "keep.txt"), "x");

function config(name, path, mode) {
  const p = join(base, name);
  writeFileSync(p, path ? `[[target]]\npath = '${path}'\nmode = "${mode}"\n` : "");
  return p;
}

let failed = 0;
function run(args, code, pattern) {
  const r = spawnSync(exe, args, { encoding: "utf8", timeout: 60000 });
  const out = `${r.stdout ?? ""}${r.stderr ?? ""}`;
  const ok = r.status === code && pattern.test(out);
  if (!ok) failed++;
  console.log(`\n${ok ? "OK" : "NG"} antelux ${args.join(" ")} -> exit ${r.status} (期待 ${code})\n${out.trimEnd()}`);
}
const dry = (cfg) => ["sweep", "--dry-run", "--config", cfg];

run(["--version"], 0, /^antelux \d/);
run(dry(config("ok.toml", victim, "contents")), 0, /検証OK: .*victim \(contents\)/);
run(dry(config("missing.toml", join(base, "none"), "whole")), 0, /対象なし: .*none \(whole\)/);
// 保護対象は dry-run で拒否だけを確かめる。
run(dry(config("protected.toml", "C:\\Windows", "contents")), 2, /拒否: C:\\Windows/);
run(dry(config("empty.toml")), 2, /\[\[target\]\] が1件もありません/);

const kept = existsSync(join(victim, "keep.txt"));
if (!kept) failed++;
console.log(`\n${kept ? "OK" : "NG"} dry-run 後もファイルが残っている`);
// 成功したら自分で作った作業フォルダーだけを消し、失敗したら調査用に残す。
if (failed) console.log(`作業フォルダー: ${base}`);
else rmSync(base, { recursive: true });
process.exit(failed ? 1 : 0);
