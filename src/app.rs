//! `sweep` の実行本体。終了コード: 0 全対象を処理 / 1 処理できなかった対象あり /
//! 2 設定・引数・検証の誤り、または起動後時間のガードによる拒否。
//! 順序: 設定の読み込み → 全対象の検証（拒否が1件でもあれば何も消さず終了コード2）→
//! （dry-run ならここで終了）→ 起動後時間のガード → 削除。

use crate::config;
use crate::log::Logger;
use crate::sweep;
use crate::validate::{self, Found, Protected};
use clap::Args;
use std::path::PathBuf;
use std::time::Instant;

/// 実削除を許す OS 起動後の上限（ミリ秒）。ログオン後に手で走らせる事故を防ぐ。
pub const BOOT_WINDOW_MS: u64 = 600_000;
/// ログに書く削除失敗の行数の上限。
const MAX_FAILURE_LINES: usize = 100;

#[derive(Args, Debug)]
pub struct SweepArgs {
    /// 検証結果とモードを出すだけで、何も変えない。
    #[arg(long)]
    pub dry_run: bool,
    /// 起動後時間のガードを無視する。
    #[arg(long)]
    pub force: bool,
    /// 設定ファイル（既定は実行ファイルと同じフォルダーの config.toml）。
    #[arg(long)]
    pub config: Option<PathBuf>,
}

/// 実行環境。テストから差し替えられる。
pub struct Ctx {
    pub uptime_ms: fn() -> u64,
    pub exe_dir: PathBuf,
    pub log_dir: PathBuf,
    pub protected: Protected,
}

fn report_failures(log: &mut Logger, failures: &[(PathBuf, String)]) {
    for (p, e) in failures.iter().take(MAX_FAILURE_LINES) {
        log.warn(&format!("  消せません: {}: {e}", p.display()));
    }
    if failures.len() > MAX_FAILURE_LINES {
        log.warn(&format!(
            "  （上限のため残り {} 件の記録を省略）",
            failures.len() - MAX_FAILURE_LINES
        ));
    }
}

/// 存在しない対象のログ文言（検証と削除直前の再検証で共通）。
fn missing_msg(t: &config::Target) -> String {
    format!(
        "対象なし: {} ({}): 存在しないので何もしません",
        t.path.display(),
        t.mode.name()
    )
}

/// 全対象を検証し、すべて通れば true。拒否の理由は全件ぶん出す。存在しない対象は拒否ではない。
/// dry-run のときだけ、対象ごとの結果（検証OK・対象なし）も出す。
fn validate_all(cfg: &config::Config, args: &SweepArgs, ctx: &Ctx, log: &mut Logger) -> bool {
    let mut all_ok = true;
    for t in &cfg.target {
        let shown = t.path.display();
        let mode = t.mode.name();
        match validate::validate(&t.path, &ctx.protected) {
            Err(e) => {
                log.error(&format!("拒否: {shown} ({mode}): {e}"));
                all_ok = false;
            }
            Ok(Found::Missing) if args.dry_run => log.info(&missing_msg(t)),
            Ok(Found::Dir) if args.dry_run => log.info(&format!("検証OK: {shown} ({mode})")),
            Ok(_) => {}
        }
    }
    all_ok
}

pub fn run(args: &SweepArgs, ctx: &Ctx) -> i32 {
    let mut log = if args.dry_run {
        Logger::none()
    } else {
        Logger::open(&ctx.log_dir)
    };
    let code = run_inner(args, ctx, &mut log);
    if !args.dry_run {
        let msg = format!("終了コード {code}");
        if code == 0 {
            log.info(&msg);
        } else {
            log.error(&msg);
        }
    }
    code
}

/// 起動後時間のガードで実削除を拒否するなら true（理由をログに出す）。`--force` なら通す。
fn boot_guard_rejects(args: &SweepArgs, ctx: &Ctx, log: &mut Logger) -> bool {
    let up = (ctx.uptime_ms)();
    if up > BOOT_WINDOW_MS && !args.force {
        log.error(&format!(
            "起動後 {} 秒が上限 {} 秒を超えているため拒否します（--force で無視）",
            // 超えた直後に「600 秒が上限 600 秒を超えている」とならないよう切り上げる。
            up.div_ceil(1000),
            BOOT_WINDOW_MS / 1000
        ));
        return true;
    }
    false
}

/// 1対象を処理した結果。
enum TargetResult {
    /// 存在しないので何もしなかった。
    Missing,
    /// 削除直前の再検証で拒否された。
    Rejected,
    /// 処理できなかった（致命）。
    Failed,
    /// 処理した（消せなかった項目があってもここに含む）。
    Done,
}

/// 1対象を開き直して固定し（検証もやり直す）、消して、結果をログに出す。
fn sweep_one(t: &config::Target, ctx: &Ctx, log: &mut Logger) -> TargetResult {
    let shown = t.path.display();
    let mode = t.mode.name();
    let pin = match validate::open_checked(&t.path, &ctx.protected) {
        Ok(Some(p)) => p,
        Ok(None) => {
            log.info(&missing_msg(t));
            return TargetResult::Missing;
        }
        Err(e) => {
            log.error(&format!("拒否: {shown} ({mode}): 削除直前の再検証: {e}"));
            return TargetResult::Rejected;
        }
    };
    let tag = format!("{}-{}", std::process::id(), (ctx.uptime_ms)());
    let started = Instant::now();
    let out = sweep::sweep_target(pin, t.mode, &tag);
    let ms = started.elapsed().as_millis();
    let result = match &out.fatal {
        Some(e) => {
            log.error(&format!(
                "失敗: {shown} ({mode}) {ms}ms: 処理できません: {e}"
            ));
            TargetResult::Failed
        }
        None => {
            let msg = format!(
                "完了: {shown} ({mode}) {ms}ms 消せなかった項目 {}",
                out.failures.len()
            );
            // 使用中で残るのは想定内（終了コード0）なので WARN。
            if out.failures.is_empty() {
                log.info(&msg);
            } else {
                log.warn(&msg);
            }
            TargetResult::Done
        }
    };
    report_failures(log, &out.failures);
    result
}

fn run_inner(args: &SweepArgs, ctx: &Ctx, log: &mut Logger) -> i32 {
    let cfg_path = args
        .config
        .clone()
        .unwrap_or_else(|| ctx.exe_dir.join("config.toml"));
    let cfg = match config::load(&cfg_path) {
        Ok(c) => c,
        Err(e) => {
            // toml の解析エラーは複数行なので、1行1レコードにそろえる。
            log.error(&crate::log::one_line(&e));
            return 2;
        }
    };
    if !args.dry_run {
        log.info(&format!(
            "開始（起動後 {} 秒、対象 {} 件）",
            (ctx.uptime_ms)() / 1000,
            cfg.target.len()
        ));
    }
    // 1段階目: 全対象を検証する。1件でも拒否があれば何も消さない。
    if !validate_all(&cfg, args, ctx, log) {
        if !args.dry_run {
            log.error("拒否された対象があるため、何も消しません");
        }
        return 2;
    }
    if args.dry_run {
        return 0;
    }
    if boot_guard_rejects(args, ctx, log) {
        return 2;
    }
    // 2段階目: 対象ごとに開き直して固定し（検証もやり直す）、消す。
    let (mut rejected, mut failed) = (false, false);
    for t in &cfg.target {
        match sweep_one(t, ctx, log) {
            TargetResult::Rejected => rejected = true,
            TargetResult::Failed => failed = true,
            TargetResult::Missing | TargetResult::Done => {}
        }
    }
    match (rejected, failed) {
        (true, _) => 2,
        (false, true) => 1,
        _ => 0,
    }
}

/// 既定の実行環境（本番）。
pub fn system_ctx() -> Ctx {
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.to_path_buf()))
        .unwrap_or_default();
    Ctx {
        uptime_ms: crate::sys::uptime_ms,
        log_dir: crate::log::default_dir(),
        protected: Protected::from_system(&exe_dir),
        exe_dir,
    }
}
