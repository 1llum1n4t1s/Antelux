//! ハンドルによるフォルダーの固定。
//! SYSTEM が一般ユーザーの書けるフォルダーの中でパスを辿り直すと、検証後にジャンクションへ差し替えられて
//! リンク先（例: System32）を消しかねない。そこで、フォルダーを「DELETE を共有しない」ハンドルで開いたまま持つ。
//! 持っている間は、そのフォルダー自体を改名・削除・差し替えできない。

use std::ffi::OsString;
use std::fs::{File, OpenOptions};
use std::io;
use std::os::windows::ffi::OsStringExt;
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_LIST_DIRECTORY,
    FILE_NAME_NORMALIZED, FILE_READ_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE,
    GetFinalPathNameByHandleW, VOLUME_NAME_DOS,
};

const FILE_ATTRIBUTE_DIRECTORY: u32 = 0x10;
const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;

/// 固定したフォルダー。値を持っている間は、対象自体を改名・削除・差し替えできない。
pub struct Pinned {
    /// 固定用のハンドル（閉じるまで固定が続く）。
    _handle: File,
    /// ハンドルから得た実体のパス（`\\?\C:\...`）。以後の列挙・作成はこのパスで行う。
    pub real: PathBuf,
}

/// 開けなかった理由。
#[derive(Debug, PartialEq, Eq)]
pub enum OpenError {
    /// 存在しない（誤りではない）。
    Missing,
    /// リンク・フォルダー以外・開けないなど、使ってはいけない。
    Rejected(String),
}

/// `path` をフォルダーとして開いて固定する。最後の要素がリンクなら、辿らずにリンク自身を開いて拒否する。
pub fn open_dir(path: &Path) -> Result<Pinned, OpenError> {
    let file = OpenOptions::new()
        // 属性だけのアクセスは共有モードの判定に加わらず固定にならないため、一覧の読み取り権も要求する。
        .access_mode(FILE_LIST_DIRECTORY | FILE_READ_ATTRIBUTES)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
        .map_err(|e| match e.kind() {
            io::ErrorKind::NotFound => OpenError::Missing,
            _ => OpenError::Rejected(format!("開けません: {e}")),
        })?;
    let attrs = file
        .metadata()
        .map_err(|e| OpenError::Rejected(format!("状態を取得できません: {e}")))?
        .file_attributes();
    if attrs & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(OpenError::Rejected(
            "reparse point（リンク）です".to_string(),
        ));
    }
    if attrs & FILE_ATTRIBUTE_DIRECTORY == 0 {
        return Err(OpenError::Rejected("フォルダーではありません".to_string()));
    }
    let real = final_path(&file)
        .map_err(|e| OpenError::Rejected(format!("実体のパスを取得できません: {e}")))?;
    Ok(Pinned {
        _handle: file,
        real,
    })
}

/// ハンドルが指す実体のパス。
fn final_path(file: &File) -> io::Result<PathBuf> {
    let mut buf = vec![0u16; 512];
    loop {
        // SAFETY: 有効なハンドルと、長さを正しく伝えたバッファを渡す。
        let n = unsafe {
            GetFinalPathNameByHandleW(
                file.as_raw_handle(),
                buf.as_mut_ptr(),
                buf.len() as u32,
                FILE_NAME_NORMALIZED | VOLUME_NAME_DOS,
            )
        } as usize;
        if n == 0 {
            return Err(io::Error::last_os_error());
        }
        if n < buf.len() {
            buf.truncate(n);
            return Ok(PathBuf::from(OsString::from_wide(&buf)));
        }
        // 足りないときは、必要な長さ（終端を含む）が返る。
        buf.resize(n + 1, 0);
    }
}
