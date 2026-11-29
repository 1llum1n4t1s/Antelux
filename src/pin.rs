//! ハンドルによるフォルダーの固定と、退避フォルダーの安全な作成・確認。
//! SYSTEM が一般ユーザーの書けるフォルダーの中でパスを辿り直すと、検証後にジャンクションへ差し替えられて
//! リンク先（例: System32）を消しかねない。そこで、フォルダーを「DELETE を共有しない」ハンドルで開いたまま持つ。
//! 固定が止めるのは、そのフォルダー自体の改名と削除。空のフォルダーをその場でリンクに変える操作
//! （FSCTL_SET_REPARSE_POINT）は止めないため、退避フォルダーは保護された DACL で作り、
//! 開いた後に所有者・実体のパス・対象の属性を確かめる（`create_dir_protected`・`verify_stash`）。

use std::ffi::OsString;
use std::fs::{File, OpenOptions};
use std::io;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};
use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, LocalFree};
use windows_sys::Win32::Security::Authorization::{
    ConvertStringSecurityDescriptorToSecurityDescriptorW, GetSecurityInfo, SDDL_REVISION_1,
    SE_FILE_OBJECT,
};
use windows_sys::Win32::Security::{
    EqualSid, GetTokenInformation, OWNER_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR,
    SECURITY_ATTRIBUTES, TOKEN_OWNER, TOKEN_QUERY, TokenOwner,
};
use windows_sys::Win32::Storage::FileSystem::{
    CreateDirectoryW, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
    FILE_LIST_DIRECTORY, FILE_NAME_NORMALIZED, FILE_READ_ATTRIBUTES, FILE_SHARE_READ,
    FILE_SHARE_WRITE, GetFinalPathNameByHandleW, READ_CONTROL, VOLUME_NAME_DOS,
};
use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

const FILE_ATTRIBUTE_DIRECTORY: u32 = 0x10;
const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;

/// 退避フォルダーの DACL。継承なし・保護あり。SYSTEM・Administrators・所有者にだけ全権を与える。
const STASH_SDDL: &str = "D:P(A;;FA;;;SY)(A;;FA;;;BA)(A;;FA;;;OW)";

/// 固定したフォルダー。値を持っている間は、そのフォルダー自体を改名・削除できない。
pub struct Pinned {
    /// 固定用のハンドル（閉じるまで固定が続く）。
    handle: File,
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
    /// アクセス権が無くて開けない（`open_raw` だけが返す。`open_dir`・`open_stash_dir` が `Rejected` に直す）。
    Denied(String),
}

/// 種類を確かめずに開く（リンク自身も開く）。`extra` は追加のアクセス権。
pub(crate) fn open_raw(path: &Path, extra: u32) -> Result<Pinned, OpenError> {
    let file = OpenOptions::new()
        // 属性だけのアクセスは共有モードの判定に加わらず固定にならないため、一覧の読み取り権も要求する。
        .access_mode(FILE_LIST_DIRECTORY | FILE_READ_ATTRIBUTES | extra)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
        .map_err(|e| match e.kind() {
            io::ErrorKind::NotFound => OpenError::Missing,
            io::ErrorKind::PermissionDenied => OpenError::Denied(e.to_string()),
            _ => OpenError::Rejected(format!("開けません: {e}")),
        })?;
    let real = final_path(&file)
        .map_err(|e| OpenError::Rejected(format!("実体のパスを取得できません: {e}")))?;
    Ok(Pinned { handle: file, real })
}

impl Pinned {
    /// ハンドルが今も reparse point（リンク）か。
    pub fn is_reparse(&self) -> io::Result<bool> {
        let attrs = self.handle.metadata()?.file_attributes();
        Ok(attrs & FILE_ATTRIBUTE_REPARSE_POINT != 0)
    }

    /// 所有者が、自プロセスのトークンの既定の所有者（TokenOwner）と一致するか。
    /// `READ_CONTROL` 付きで開いたハンドルだけが対象。
    pub fn owner_is_self(&self) -> io::Result<bool> {
        let mut owner = std::ptr::null_mut();
        let mut sd: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
        // SAFETY: 有効なハンドルと出力先を渡す。返ったセキュリティ記述子は LocalFree で解放する。
        let rc = unsafe {
            GetSecurityInfo(
                self.handle.as_raw_handle(),
                SE_FILE_OBJECT,
                OWNER_SECURITY_INFORMATION,
                &mut owner,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                &mut sd,
            )
        };
        if rc != 0 {
            return Err(io::Error::from_raw_os_error(rc as i32));
        }
        let same = process_owner_equals(owner);
        // SAFETY: GetSecurityInfo が確保したメモリを1回だけ解放する。
        unsafe { LocalFree(sd) };
        same
    }
}

/// `sid` が自プロセスのトークンの TokenOwner と等しいか。
fn process_owner_equals(sid: *mut std::ffi::c_void) -> io::Result<bool> {
    let mut token: HANDLE = std::ptr::null_mut();
    // SAFETY: 自プロセスのトークンを問い合わせ専用で開き、最後に閉じる。
    unsafe {
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return Err(io::Error::last_os_error());
        }
        let mut buf = vec![0u64; 64];
        let mut ret = 0u32;
        let ok = GetTokenInformation(
            token,
            TokenOwner,
            buf.as_mut_ptr().cast(),
            (buf.len() * 8) as u32,
            &mut ret,
        );
        let res = if ok == 0 {
            Err(io::Error::last_os_error())
        } else {
            let tok_owner = (*buf.as_ptr().cast::<TOKEN_OWNER>()).Owner;
            Ok(EqualSid(sid, tok_owner) != 0)
        };
        CloseHandle(token);
        res
    }
}

/// 最後の要素がリンク・フォルダー以外なら拒否する。
fn require_plain_dir(p: Pinned) -> Result<Pinned, OpenError> {
    let attrs = p
        .handle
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
    Ok(p)
}

/// `path` をフォルダーとして開いて固定する。最後の要素がリンクなら、辿らずにリンク自身を開いて拒否する。
pub fn open_dir(path: &Path) -> Result<Pinned, OpenError> {
    let p = open_raw(path, 0).map_err(|e| match e {
        // 対象を開く場面だけ、保護対象の拒否との違いを説明する。
        OpenError::Denied(m) => OpenError::Rejected(format!(
            "開けません（アクセス拒否）: {m}。保護対象としての拒否ではありません。管理者または SYSTEM で実行すると結果が変わり得ます"
        )),
        other => other,
    })?;
    require_plain_dir(p)
}

/// 退避フォルダーを開いて固定する（所有者を確かめるため `READ_CONTROL` 付き）。
pub fn open_stash_dir(path: &Path) -> Result<Pinned, OpenError> {
    let p = open_raw(path, READ_CONTROL).map_err(|e| match e {
        OpenError::Denied(m) => OpenError::Rejected(format!("開けません（アクセス拒否）: {m}")),
        other => other,
    })?;
    require_plain_dir(p)
}

/// 保護された DACL（`STASH_SDDL`）で新規にフォルダーを作る。既存なら失敗する。
pub fn create_dir_protected(path: &Path) -> io::Result<()> {
    let sddl: Vec<u16> = STASH_SDDL.encode_utf16().chain(Some(0)).collect();
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    let mut sd: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
    // SAFETY: 終端付きの UTF-16 を渡す。確保された記述子は作成後に LocalFree で解放する。
    unsafe {
        if ConvertStringSecurityDescriptorToSecurityDescriptorW(
            sddl.as_ptr(),
            SDDL_REVISION_1,
            &mut sd,
            std::ptr::null_mut(),
        ) == 0
        {
            return Err(io::Error::last_os_error());
        }
        let sa = SECURITY_ATTRIBUTES {
            nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: sd,
            bInheritHandle: 0,
        };
        let ok = CreateDirectoryW(wide.as_ptr(), &sa);
        let err = io::Error::last_os_error();
        LocalFree(sd);
        if ok == 0 { Err(err) } else { Ok(()) }
    }
}

/// 開いた直後の退避フォルダーを確かめる。通らなければ理由を返す。
/// (i) 所有者が自プロセスと一致する（作り直されたものを弾く）、(ii) 実体のパスが期待どおり、
/// (iii) 固定している対象が今もリンクでない。
pub fn verify_stash(target: &Pinned, stash: &Pinned, expected: &Path) -> Result<(), String> {
    match stash.owner_is_self() {
        Ok(true) => {}
        Ok(false) => return Err("所有者が自プロセスと一致しません".to_string()),
        Err(e) => return Err(format!("所有者を取得できません: {e}")),
    }
    let a = stash.real.to_string_lossy().to_lowercase();
    let b = expected.to_string_lossy().to_lowercase();
    if a != b {
        return Err(format!(
            "実体のパスが一致しません: {}",
            stash.real.display()
        ));
    }
    match target.is_reparse() {
        Ok(false) => Ok(()),
        Ok(true) => Err("対象がリンクに変わっています".to_string()),
        Err(e) => Err(format!("対象の属性を取得できません: {e}")),
    }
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
