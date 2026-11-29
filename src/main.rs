//! Antelux: Windows 起動時に、設定で指定したフォルダーを他のプロセスが触る前に最速で消す CLI。
//!
//! 設計:
//!   - タスクスケジューラの「起動時」（SYSTEM）から `antelux sweep` を実行する想定。
//!   - 設定で指定できるのはフォルダーのパスと、中身だけ／フォルダーごとの選択だけ。
//!   - 最速にするため件数・サイズは数えない。項目を退避フォルダーへ rename してから並列に消す。
//!   - 消したものは戻せない。検証（validate）と、起動後 600 秒を超えた実行の拒否で事故を防ぐ。
//!   - 終了コード: 0 全対象を処理 / 1 処理できなかった対象あり / 2 設定・引数・検証の誤りまたはガード拒否。
//!   - 窓を出さない GUI サブシステム。コンソールから起動したときだけ親のコンソールへ出力する。

#![windows_subsystem = "windows"]

mod app;
mod config;
mod console;
mod log;
mod pin;
mod sweep;
mod sys;
mod validate;

#[cfg(test)]
mod tests;

use clap::{Parser, Subcommand};
use std::process::ExitCode;

#[derive(Parser)]
#[command(
    name = "antelux",
    version,
    about = "起動時に指定フォルダーを最速で削除する"
)]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// 設定の対象フォルダーを削除する。
    Sweep(app::SweepArgs),
}

fn main() -> ExitCode {
    console::attach_parent_console();
    let cli = match Cli::try_parse() {
        Ok(c) => c,
        Err(e) => {
            let _ = e.print();
            return ExitCode::from(if e.use_stderr() { 2 } else { 0 });
        }
    };
    let Cmd::Sweep(args) = cli.cmd;
    let code = app::run(&args, &app::system_ctx());
    ExitCode::from(code as u8)
}
