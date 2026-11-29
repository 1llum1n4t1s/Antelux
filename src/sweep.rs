//! 削除の実装。件数・サイズは数えず、進捗も出さない。
//! 項目を同一ボリューム内の退避フォルダーへ `rename`（一瞬）してから、複数スレッドで消す。
//! 対象と退避フォルダーはハンドルで固定し、持っている間はリンクへ差し替えられない（`pin`）。
//! リンク（ジャンクション・シンボリックリンク）は辿らず、リンクだけを外す。

use crate::config::Mode;
use crate::pin::{self, Pinned};
use std::fs;
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;

const FILE_ATTRIBUTE_DIRECTORY: u32 = 0x10;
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
    let md = fs::symlink_metadata(path)?;
    let is_dir = md.file_attributes() & FILE_ATTRIBUTE_DIRECTORY != 0;
    if md.file_type().is_symlink() {
        if is_dir {
            fs::remove_dir(path)
        } else {
            fs::remove_file(path)
        }
    } else if is_dir {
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

/// 退避フォルダーを、保護された DACL で新規に作り、開いて固定して確かめる。
/// 既存のものは流用しない。作れない・開けない・確認が通らないときは理由を返す
/// （作成済みで確認を通らなかったものには触らない）。
pub(crate) fn open_stash(target: &Pinned, stash: &Path) -> Result<Pinned, String> {
    pin::create_dir_protected(stash).map_err(|e| format!("退避フォルダーを作れません: {e}"))?;
    let sp =
        pin::open_stash_dir(stash).map_err(|e| format!("退避フォルダーを開けません: {e:?}"))?;
    pin::verify_stash(target, &sp, stash)
        .map_err(|e| format!("退避フォルダーの確認に失敗: {e}"))?;
    Ok(sp)
}

/// 中身だけ消す。`pin` は固定済みの対象。直下は一度だけ列挙し、列挙後に作られたものには触らない。
/// 退避フォルダーを使えないときは、何も消さず fatal にする。
fn sweep_contents(pin: &Pinned, tag: &str) -> Outcome {
    let mut out = Outcome::default();
    let target = pin.real.as_path();
    let stash = target.join(format!(".antelux-{tag}"));
    let stash_pin = match open_stash(pin, &stash) {
        Ok(sp) => sp,
        Err(e) => {
            out.fatal = Some(e);
            return out;
        }
    };
    let entries = match fs::read_dir(target) {
        Ok(rd) => rd,
        Err(e) => {
            drop(stash_pin);
            let _ = fs::remove_dir(&stash);
            out.fatal = Some(format!("直下を列挙できません: {e}"));
            return out;
        }
    };
    let mut direct = Vec::new();
    for entry in entries {
        match entry {
            Ok(e) if e.path() != stash => direct.push(e.path()),
            Ok(_) => {}
            Err(e) => out.failures.push((target.to_path_buf(), e.to_string())),
        }
    }
    for p in &direct {
        let Some(name) = p.file_name() else { continue };
        if fs::rename(p, stash.join(name)).is_err() {
            // 退避できない項目はその場で消し、それも失敗したら記録して飛ばす。
            if let Err(e) = remove_item(p) {
                out.failures.push((p.clone(), e.to_string()));
            }
        }
    }
    // 子を消し終えるまで固定を保ち、閉じてから退避フォルダー自体を消す。
    match fs::read_dir(&stash) {
        Ok(rd) => {
            let items: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
            out.failures.extend(delete_all(&items));
        }
        Err(e) => out.failures.push((stash.clone(), e.to_string())),
    }
    drop(stash_pin);
    if let Err(e) = fs::remove_dir(&stash) {
        out.failures.push((stash, e.to_string()));
    }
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
