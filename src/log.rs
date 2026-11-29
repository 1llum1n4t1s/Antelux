//! ログ。実行ファイルと同じフォルダーの `logs\antelux-YYYY-MM-DD.log` へ追記し、標準出力にも出す。
//! ログへ書けなくても処理は続ける。

use crate::sys;
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::Path;

pub struct Logger {
    file: Option<File>,
}

/// ログのファイル名（ローカル日付）。
pub fn file_name(t: &[u16; 7]) -> String {
    format!("antelux-{:04}-{:02}-{:02}.log", t[0], t[1], t[2])
}

impl Logger {
    /// ファイルへ書かない（標準出力だけ）。
    pub fn none() -> Logger {
        Logger { file: None }
    }

    /// `dir` の当日ログを追記で開く。開けなければ標準出力だけになる。
    pub fn open(dir: &Path) -> Logger {
        let t = sys::local_time();
        let file = fs::create_dir_all(dir).ok().and_then(|()| {
            OpenOptions::new()
                .create(true)
                .append(true)
                .open(dir.join(file_name(&t)))
                .ok()
        });
        Logger { file }
    }

    pub fn line(&mut self, msg: &str) {
        let t = sys::local_time();
        let text = format!("[{:02}:{:02}:{:02}.{:03}] {msg}\n", t[3], t[4], t[5], t[6]);
        if let Some(f) = self.file.as_mut() {
            let _ = f.write_all(text.as_bytes());
        }
        // 標準出力が無い（窓なし起動）ときに panic しないよう、結果は捨てる。
        let _ = std::io::stdout().write_all(text.as_bytes());
    }
}
