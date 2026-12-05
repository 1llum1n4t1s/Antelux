//! 削除の実装。件数・サイズは数えず、進捗も出さない。
//! 項目を同一ボリューム内の退避フォルダーへ `rename`（一瞬）してから、複数スレッドで消す。
//! 対象と退避フォルダーはハンドルで固定し、持っている間はリンクへ差し替えられない（`pin`）。
//! リンク（ジャンクション・シンボリックリンク）は辿らず、リンクだけを外す。

use crate::config::Mode;
use crate::pin::{self, Pinned};
use std::fs;
use std::os::windows::fs::FileTypeExt;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;

/// 削除に使うスレッド数の上限。
const MAX_THREADS: usize = 8;

/// 1つの対象の結果。
#[derive(Default)]
pub struct Outcome {
    /// 消せなかった項目とエラー（使用中など。終了コードには影響しない）。
    pub failures: Vec<(PathBuf, String)>,
    /// 処理そのものができなかった理由（終了コード1）。
    pub fatal: Option<String>,
}

/// 項目を1つ消す。リンクならリンクだけを外し、中身には入らない。
fn remove_item(path: &Path) -> std::io::Result<()> {
    // アクセス拒否のときだけ、バックアップ・復元特権を有効にして消し直す（`privileged`）。
    match remove_item_plain(path) {
        Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {
            crate::privileged::remove_after_denied(path, e)
        }
        other => other,
    }
}

/// 通常の権限での削除（`remove_item` の本体）。
fn remove_item_plain(path: &Path) -> std::io::Result<()> {
    // 標準ライブラリは名前代理の reparse point（ジャンクション・シンボリックリンク）を symlink とみなす。
    // フォルダー型のリンクは remove_dir でリンクだけを外し、中身には入らない。
    let ft = fs::symlink_metadata(path)?.file_type();
    if ft.is_symlink_dir() {
        fs::remove_dir(path)
    } else if ft.is_dir() {
        // 標準ライブラリはリンクを辿らず、読み取り専用も無視して消す。
        fs::remove_dir_all(path)
    } else {
        fs::remove_file(path)
    }
}

/// 項目を複数スレッドで分担して消す。消せなかったものを返す。
fn delete_all(items: &[PathBuf]) -> Vec<(PathBuf, String)> {
    let threads = thread::available_parallelism()
        .map_or(4, |n| n.get())
        .min(MAX_THREADS)
        .min(items.len())
        .max(1);
    let next = AtomicUsize::new(0);
    let failures = Mutex::new(Vec::new());
    thread::scope(|s| {
        for _ in 0..threads {
            s.spawn(|| {
                while let Some(p) = items.get(next.fetch_add(1, Ordering::Relaxed)) {
                    if let Err(e) = remove_item(p) {
                        failures.lock().unwrap().push((p.clone(), e.to_string()));
                    }
                }
            });
        }
    });
    failures.into_inner().unwrap()
}

/// 退避フォルダー `name`（区切りを含まない1要素）を、対象の直下に保護された DACL で新規に作って固定し、確かめる。
/// 作成と開くは1回で、既存の同名は流用せず（開かず触らず）失敗する。作れないときは理由を返す。
/// 作成後の確認が通らなかったときは、作ったハンドル経由で削除し（リンク先に空のフォルダーを残さない）、
/// その削除の結果も理由に足す。
pub(crate) fn open_stash(target: &Pinned, name: &str) -> Result<Pinned, String> {
    let sp = pin::create_stash_in(target, name)
        .map_err(|e| format!("退避フォルダーを作れません: {e}"))?;
    let Err(why) = pin::verify_stash(target, &sp, &target.real.join(name)) else {
        return Ok(sp);
    };
    Err(match sp.remove_empty() {
        Ok(()) => format!("退避フォルダーの確認に失敗: {why}（作ったフォルダーは削除しました）"),
        Err(e) => {
            format!("退避フォルダーの確認に失敗: {why}（作ったフォルダーを削除できません: {e}）")
        }
    })
}

/// 中身だけ消す。`pin` は固定済みの対象。直下は一度だけ列挙し、列挙後に作られたものには触らない。
/// 退避フォルダーを使えないときは、何も消さず fatal にする。
fn sweep_contents(pin: &Pinned, tag: &str) -> Outcome {
    let mut out = Outcome::default();
    let target = pin.real.as_path();
    let name = format!(".antelux-{tag}");
    let stash = target.join(&name);
    let stash_pin = match open_stash(pin, &name) {
        Ok(sp) => sp,
        Err(e) => {
            out.fatal = Some(e);
            return out;
        }
    };
    let entries = match fs::read_dir(target) {
        Ok(rd) => rd,
        Err(e) => {
            // パスを辿り直さず、作ったハンドル経由で消す（POSIX 意味で、ハンドルを閉じた時点で名前が外れる）。
            let removed = match stash_pin.remove_empty() {
                Ok(()) => String::new(),
                Err(re) => format!("（退避フォルダーを削除できません: {re}）"),
            };
            drop(stash_pin);
            out.fatal = Some(format!("直下を列挙できません: {e}{removed}"));
            return out;
        }
    };
    let mut direct = Vec::new();
    for entry in entries {
        match entry {
            Ok(e) => direct.push(e.path()),
            Err(e) => out.failures.push((target.to_path_buf(), e.to_string())),
        }
    }
    direct.retain(|p| *p != stash);
    for p in &direct {
        let Some(name) = p.file_name() else { continue };
        if fs::rename(p, stash.join(name)).is_err() {
            // 退避できない項目はその場で消し、それも失敗したら記録して飛ばす。
            if let Err(e) = remove_item(p) {
                out.failures.push((p.clone(), e.to_string()));
            }
        }
    }
    // 子を消し終えるまで固定を保ち、最後にハンドル経由で退避フォルダー自体を消す（POSIX 意味で、ハンドルを閉じた時点で名前が外れる）。
    match fs::read_dir(&stash) {
        Ok(rd) => {
            let items: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
            out.failures.extend(delete_all(&items));
        }
        Err(e) => out.failures.push((stash.clone(), e.to_string())),
    }
    if let Err(e) = stash_pin.remove_empty() {
        out.failures.push((stash, e.to_string()));
    }
    drop(stash_pin);
    out
}

/// 検証済みの対象を消す。`tag` は退避フォルダー名に使う `<pid>-<起動後ミリ秒>`。
/// `pin` を持っている間は対象を改名・削除できない。列挙・作成は固定時に得た実体のパスで行う。
/// `Whole` は中身を消した後、ハンドルを閉じて対象自体を `remove_dir` する
/// （この時点でリンクに差し替わっていても、`remove_dir` はリンクを外すだけで中には入らない）。
pub fn sweep_target(pin: Pinned, mode: Mode, tag: &str) -> Outcome {
    let real = pin.real.clone();
    let mut out = sweep_contents(&pin, tag);
    drop(pin);
    if mode == Mode::Whole
        && out.fatal.is_none()
        && let Err(e) = fs::remove_dir(&real)
    {
        out.failures.push((real, e.to_string()));
    }
    out
}
