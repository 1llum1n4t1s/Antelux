//! ログ。実行ファイルと同じフォルダーの `logs\antelux-YYYY-MM-DD.log` へ追記し、標準出力にも出す。
//! 各行は `[HH:MM:SS.mmm] INFO  ...` / `WARN  ...` / `ERROR ...`（重大度付き）。
//! ログへ書けなくても処理は続ける。

use crate::sys;
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::panic::PanicHookInfo;
use std::path::{Path, PathBuf};

/// 重大度。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    /// 通常の経過。
    Info,
    /// 想定内の残り（使用中で消せなかった項目など。終了コードには影響しない）。
    Warn,
    /// 失敗（設定・引数の誤り、拒否、処理できなかった対象、異常終了）。
    Error,
}

impl Level {
    /// 行に書くラベル（幅をそろえる）。
    fn label(self) -> &'static str {
        match self {
            Level::Info => "INFO ",
            Level::Warn => "WARN ",
            Level::Error => "ERROR",
        }
    }
}

pub struct Logger {
    file: Option<File>,
    /// 標準出力にも出すか。
    echo: bool,
}

/// ログのファイル名（ローカル日付）。
pub fn file_name(t: &[u16; 7]) -> String {
    format!("antelux-{:04}-{:02}-{:02}.log", t[0], t[1], t[2])
}

/// 実行ファイルと同じフォルダーの `logs`。取れなければ空のパス（ログファイルは作らない）。
pub fn default_dir() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.join("logs")))
        .unwrap_or_default()
}

/// 1行にそろえる（改行・連続する空白を1つの空白にする）。
pub fn one_line(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// ログの1行を作る。
fn format_line(t: &[u16; 7], level: Level, msg: &str) -> String {
    format!(
        "[{:02}:{:02}:{:02}.{:03}] {} {msg}\n",
        t[3],
        t[4],
        t[5],
        t[6],
        level.label()
    )
}

impl Logger {
    /// ファイルへ書かない（標準出力だけ）。
    pub fn none() -> Logger {
        Logger {
            file: None,
            echo: true,
        }
    }

    /// `dir` の当日ログを追記で開く。開けなければ標準出力だけになる。
    pub fn open(dir: &Path) -> Logger {
        Logger {
            file: open_file(dir),
            echo: true,
        }
    }

    /// ログファイルだけへ書く（標準出力へは出さない）。
    pub fn open_file_only(dir: &Path) -> Logger {
        Logger {
            file: open_file(dir),
            echo: false,
        }
    }

    pub fn log(&mut self, level: Level, msg: &str) {
        let text = format_line(&sys::local_time(), level, msg);
        if let Some(f) = self.file.as_mut() {
            let _ = f.write_all(text.as_bytes());
        }
        if self.echo {
            // 標準出力が無い（窓なし起動）ときに panic しないよう、結果は捨てる。
            let _ = std::io::stdout().write_all(text.as_bytes());
        }
    }

    pub fn info(&mut self, msg: &str) {
        self.log(Level::Info, msg);
    }

    pub fn warn(&mut self, msg: &str) {
        self.log(Level::Warn, msg);
    }

    pub fn error(&mut self, msg: &str) {
        self.log(Level::Error, msg);
    }
}

fn open_file(dir: &Path) -> Option<File> {
    // 空のパス（実行ファイルの場所が取れなかった）だと作業フォルダー直下に作ってしまうため、開かない。
    if dir.as_os_str().is_empty() {
        return None;
    }
    let t = sys::local_time();
    fs::create_dir_all(dir).ok().and_then(|()| {
        OpenOptions::new()
            .create(true)
            .append(true)
            .open(dir.join(file_name(&t)))
            .ok()
    })
}

/// ログへ ERROR を1行追記する。書けなくても何もしない（panic hook からも呼ぶため、失敗はすべて捨てる）。
pub fn write_error(dir: &Path, msg: &str) {
    Logger::open_file_only(dir).error(&one_line(msg));
}

/// panic の内容（メッセージと場所）を1行にする。
fn panic_text(info: &PanicHookInfo<'_>) -> String {
    let payload = info.payload();
    let msg = payload
        .downcast_ref::<&str>()
        .map(|s| s.to_string())
        .or_else(|| payload.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "（内容なし）".to_string());
    let at = info.location().map_or_else(String::new, |l| {
        format!(" @ {}:{}:{}", l.file(), l.line(), l.column())
    });
    format!("panic: {msg}{at}")
}

/// 起動直後に呼ぶ。panic の内容をログへ ERROR で追記してから、元の動作（abort）へ進む。
pub fn install_panic_hook(dir: PathBuf) {
    let prev = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        write_error(&dir, &panic_text(info));
        prev(info);
    }));
}
