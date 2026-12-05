//! アクセス拒否になった項目だけの、バックアップ・復元特権を使った削除。
//! 一般ユーザー（例: サンドボックス）が、SYSTEM・Administrators を含まない DACL で作った項目は、
//! SYSTEM でも通常の権限では開けず消せない。SYSTEM のトークンが持つ `SeBackupPrivilege`・`SeRestorePrivilege`
//! を、削除の間だけ有効にして（終わったら元に戻す）、バックアップ意図で開いて消す。
//! 呼ぶのは、全対象の検証と起動後のガードを通った後の削除で、通常の削除が os error 5 になった項目だけ。
//! 子は、保持している親のハンドル基点の相対オープン（名前1要素・共有に DELETE を含めない）で開く。
//! パスを辿り直さないので、途中のフォルダーをジャンクションへ差し替えられても、リンクの先には入らない。
//! リンクは辿らず、リンク自身だけを外す。最上位の項目だけは、固定済みの親（退避フォルダー・対象）の
//! 直下のパスで開く（親は DELETE を共有しない固定ハンドルがあり、改名・差し替えができない）。

use crate::pin::mark_delete;
use std::fs::{File, OpenOptions};
use std::io;
use std::os::windows::ffi::OsStringExt;
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::os::windows::io::{AsRawHandle, FromRawHandle};
use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use windows_sys::Wdk::Foundation::OBJECT_ATTRIBUTES;
use windows_sys::Wdk::Storage::FileSystem::{
    FILE_OPEN, FILE_OPEN_FOR_BACKUP_INTENT, FILE_OPEN_REPARSE_POINT, FILE_SYNCHRONOUS_IO_NONALERT,
    NtCreateFile,
};
use windows_sys::Win32::Foundation::{
    CloseHandle, ERROR_NOT_ALL_ASSIGNED, HANDLE, LUID, OBJ_CASE_INSENSITIVE, RtlNtStatusToDosError,
    UNICODE_STRING,
};
use windows_sys::Win32::Security::{
    AdjustTokenPrivileges, LUID_AND_ATTRIBUTES, LookupPrivilegeValueW, SE_BACKUP_NAME,
    SE_PRIVILEGE_ENABLED, SE_RESTORE_NAME, TOKEN_ADJUST_PRIVILEGES, TOKEN_PRIVILEGES, TOKEN_QUERY,
};
use windows_sys::Win32::Storage::FileSystem::{
    DELETE, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_READONLY, FILE_ATTRIBUTE_REPARSE_POINT,
    FILE_BASIC_INFO, FILE_DISPOSITION_FLAG_DELETE, FILE_DISPOSITION_FLAG_IGNORE_READONLY_ATTRIBUTE,
    FILE_DISPOSITION_FLAG_POSIX_SEMANTICS, FILE_DISPOSITION_INFO_EX, FILE_FLAG_BACKUP_SEMANTICS,
    FILE_FLAG_OPEN_REPARSE_POINT, FILE_FULL_DIR_INFO, FILE_LIST_DIRECTORY, FILE_READ_ATTRIBUTES,
    FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, FILE_WRITE_ATTRIBUTES, FileBasicInfo,
    FileDispositionInfoEx, FileFullDirectoryInfo, FileFullDirectoryRestartInfo,
    GetFileInformationByHandleEx, SYNCHRONIZE, SetFileInformationByHandle,
};
use windows_sys::Win32::System::IO::IO_STATUS_BLOCK;
use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

/// 項目を開くアクセス権（読み取りは含めない）。DELETE は共有に含めない。
const ACCESS: u32 = DELETE | FILE_READ_ATTRIBUTES | FILE_WRITE_ATTRIBUTES | SYNCHRONIZE;
/// 実フォルダーの列挙用に開き直すときのアクセス権。
const LIST_ACCESS: u32 = FILE_LIST_DIRECTORY | FILE_READ_ATTRIBUTES | SYNCHRONIZE;

/// 子を `ACCESS` で開く。
fn open_rel(parent: &File, name: &[u16]) -> io::Result<File> {
    open_rel_access(parent, name, ACCESS)
}

/// 特権の有効化の状態（複数スレッドから使うため、使用中の数で数える）。
struct PrivState {
    users: usize,
    /// 有効にする前の状態（もとから有効だったものは含まない）。最後の利用者が戻す。
    prev: Vec<TOKEN_PRIVILEGES>,
}

static STATE: Mutex<PrivState> = Mutex::new(PrivState {
    users: 0,
    prev: Vec::new(),
});
/// 特権を持たない（有効にできない）と分かったら true。以後は試さない。
static UNAVAILABLE: AtomicBool = AtomicBool::new(false);

/// 特権を有効にしている間だけ持つ。最後の1つが落ちたとき、有効化前の状態に戻す。
struct PrivGuard;

impl Drop for PrivGuard {
    fn drop(&mut self) {
        let mut st = STATE.lock().unwrap_or_else(|e| e.into_inner());
        st.users -= 1;
        if st.users == 0 {
            let prev = std::mem::take(&mut st.prev);
            adjust_all(&prev);
        }
    }
}

/// 自プロセスのトークンを調整用に開く。
fn open_token() -> Option<HANDLE> {
    let mut token: HANDLE = std::ptr::null_mut();
    // SAFETY: 自プロセスのトークンを開く。呼び出し側が閉じる。
    let ok = unsafe {
        OpenProcessToken(
            GetCurrentProcess(),
            TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY,
            &mut token,
        )
    };
    (ok != 0).then_some(token)
}

/// 保存しておいた状態へ戻す。
fn adjust_all(prev: &[TOKEN_PRIVILEGES]) {
    let Some(token) = open_token() else { return };
    for p in prev {
        // SAFETY: 有効なトークンと、有効な構造体を渡す。
        unsafe {
            AdjustTokenPrivileges(token, 0, p, 0, std::ptr::null_mut(), std::ptr::null_mut());
        }
    }
    // SAFETY: 上で開いた自分のハンドル。
    unsafe { CloseHandle(token) };
}

/// 特権1つを有効にする。成功なら有効化前の状態（もとから有効なら None）を返す。
fn enable_one(token: HANDLE, name: *const u16) -> Result<Option<TOKEN_PRIVILEGES>, ()> {
    let mut luid = LUID {
        LowPart: 0,
        HighPart: 0,
    };
    // SAFETY: 終端付きの特権名と、有効なトークン・出力先を渡す。
    unsafe {
        if LookupPrivilegeValueW(std::ptr::null(), name, &mut luid) == 0 {
            return Err(());
        }
        let tp = TOKEN_PRIVILEGES {
            PrivilegeCount: 1,
            Privileges: [LUID_AND_ATTRIBUTES {
                Luid: luid,
                Attributes: SE_PRIVILEGE_ENABLED,
            }],
        };
        let mut prev = std::mem::zeroed::<TOKEN_PRIVILEGES>();
        let mut ret = 0u32;
        let ok = AdjustTokenPrivileges(
            token,
            0,
            &tp,
            std::mem::size_of::<TOKEN_PRIVILEGES>() as u32,
            &mut prev,
            &mut ret,
        );
        // トークンに無い特権は、成功扱いでも GetLastError が ERROR_NOT_ALL_ASSIGNED になる。
        if ok == 0
            || io::Error::last_os_error().raw_os_error() == Some(ERROR_NOT_ALL_ASSIGNED as i32)
        {
            return Err(());
        }
        Ok((prev.PrivilegeCount == 1).then_some(prev))
    }
}

/// 復元・バックアップ特権を有効にして、戻すための持ち物を返す。復元特権を有効にできなければ None。
fn acquire() -> Option<PrivGuard> {
    if UNAVAILABLE.load(Ordering::Relaxed) {
        return None;
    }
    let mut st = STATE.lock().unwrap_or_else(|e| e.into_inner());
    if st.users == 0 {
        let token = open_token()?;
        let mut prevs = Vec::new();
        // 復元特権は必須。バックアップ特権（列挙）は、有効にできなくても続ける。
        let restore = enable_one(token, SE_RESTORE_NAME);
        let backup = enable_one(token, SE_BACKUP_NAME);
        // SAFETY: 上で開いた自分のハンドル。
        unsafe { CloseHandle(token) };
        match restore {
            Ok(p) => prevs.extend(p),
            Err(()) => {
                prevs.extend(backup.into_iter().flatten());
                adjust_all(&prevs);
                UNAVAILABLE.store(true, Ordering::Relaxed);
                return None;
            }
        }
        prevs.extend(backup.into_iter().flatten());
        st.prev = prevs;
    }
    st.users += 1;
    Some(PrivGuard)
}

/// 通常の削除がアクセス拒否だった `path` を、特権を有効にして消す。
/// 特権が無い（有効にできない）ときは `orig` をそのまま返す。失敗時は、元のエラーも文面に残す。
pub fn remove_after_denied(path: &Path, orig: io::Error) -> io::Result<()> {
    let Some(_guard) = acquire() else {
        return Err(orig);
    };
    remove_tree(path).map_err(|e| io::Error::new(e.kind(), format!("{e}（通常の削除: {orig}）")))
}

/// 親のハンドル基点で、名前1要素 `name`（空なら親自身）を開く。リンクは辿らず、リンク自身を開く。
fn open_rel_access(parent: &File, name: &[u16], access: u32) -> io::Result<File> {
    let bytes = u16::try_from(name.len() * 2)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "名前が長すぎます"))?;
    let mut buf = name.to_vec();
    let us = UNICODE_STRING {
        Length: bytes,
        MaximumLength: bytes,
        Buffer: buf.as_mut_ptr(),
    };
    let oa = OBJECT_ATTRIBUTES {
        Length: std::mem::size_of::<OBJECT_ATTRIBUTES>() as u32,
        RootDirectory: parent.as_raw_handle(),
        ObjectName: &us,
        Attributes: OBJ_CASE_INSENSITIVE,
        SecurityDescriptor: std::ptr::null(),
        SecurityQualityOfService: std::ptr::null(),
    };
    let mut h: HANDLE = std::ptr::null_mut();
    let mut iosb = IO_STATUS_BLOCK::default();
    // SAFETY: 有効な親ハンドルと、生きている名前・出力先を渡す。
    let st = unsafe {
        NtCreateFile(
            &mut h,
            access,
            &oa,
            &mut iosb,
            std::ptr::null(),
            0,
            // 列挙用の開き直し（空名）は、自分の DELETE 付きハンドルと両立させるため DELETE も共有する。
            // 子の取得は DELETE を共有しない。
            if name.is_empty() {
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE
            } else {
                FILE_SHARE_READ | FILE_SHARE_WRITE
            },
            FILE_OPEN,
            FILE_OPEN_REPARSE_POINT | FILE_OPEN_FOR_BACKUP_INTENT | FILE_SYNCHRONOUS_IO_NONALERT,
            std::ptr::null(),
            0,
        )
    };
    if st != 0 {
        // SAFETY: NTSTATUS を渡す。
        let code = unsafe { RtlNtStatusToDosError(st) };
        return Err(io::Error::from_raw_os_error(code as i32));
    }
    // SAFETY: NtCreateFile が返した、自分だけが持つ有効なハンドル。
    Ok(unsafe { File::from_raw_handle(h) })
}

/// 開いたフォルダーの直下の名前（`.`・`..` を除く）を、ハンドルから列挙する。
fn list_names(dir: &File) -> io::Result<Vec<Vec<u16>>> {
    let mut names = Vec::new();
    let mut buf = vec![0u64; 8192];
    let mut class = FileFullDirectoryRestartInfo;
    loop {
        // SAFETY: 有効なハンドルと、長さを正しく伝えた8バイト整列のバッファを渡す。
        let ok = unsafe {
            GetFileInformationByHandleEx(
                dir.as_raw_handle(),
                class,
                buf.as_mut_ptr().cast(),
                (buf.len() * 8) as u32,
            )
        };
        if ok == 0 {
            let e = io::Error::last_os_error();
            // ERROR_NO_MORE_FILES で終わり。
            return if e.raw_os_error() == Some(18) {
                Ok(names)
            } else {
                Err(e)
            };
        }
        class = FileFullDirectoryInfo;
        let mut p = buf.as_ptr().cast::<u8>();
        loop {
            // SAFETY: カーネルが書いた FILE_FULL_DIR_INFO の並び。名前の長さはバッファ内に収まる。
            unsafe {
                let info = p.cast::<FILE_FULL_DIR_INFO>();
                let len = (*info).FileNameLength as usize / 2;
                let name = std::slice::from_raw_parts(
                    std::ptr::addr_of!((*info).FileName).cast::<u16>(),
                    len,
                );
                if name != [b'.' as u16] && name != [b'.' as u16, b'.' as u16] {
                    names.push(name.to_vec());
                }
                let next = (*info).NextEntryOffset as usize;
                if next == 0 {
                    break;
                }
                p = p.add(next);
            }
        }
    }
}

/// 削除を指定する。読み取り専用は無視する指定を先に試し、使えなければ属性を外して消し、失敗したら戻す。
fn dispose(file: &File, attrs: u32) -> io::Result<()> {
    let ex = FILE_DISPOSITION_INFO_EX {
        Flags: FILE_DISPOSITION_FLAG_DELETE
            | FILE_DISPOSITION_FLAG_POSIX_SEMANTICS
            | FILE_DISPOSITION_FLAG_IGNORE_READONLY_ATTRIBUTE,
    };
    // SAFETY: 有効なハンドルと、大きさを正しく伝えた構造体を渡す。
    let ok = unsafe {
        SetFileInformationByHandle(
            file.as_raw_handle(),
            FileDispositionInfoEx,
            (&raw const ex).cast(),
            std::mem::size_of::<FILE_DISPOSITION_INFO_EX>() as u32,
        )
    };
    if ok != 0 {
        return Ok(());
    }
    if attrs & FILE_ATTRIBUTE_READONLY == 0 {
        return mark_delete(file);
    }
    set_attrs(file, attrs & !FILE_ATTRIBUTE_READONLY)?;
    mark_delete(file).inspect_err(|_| {
        let _ = set_attrs(file, attrs);
    })
}

/// 属性だけを書き換える（時刻は変えない）。
fn set_attrs(file: &File, attrs: u32) -> io::Result<()> {
    let info = FILE_BASIC_INFO {
        CreationTime: 0,
        LastAccessTime: 0,
        LastWriteTime: 0,
        ChangeTime: 0,
        FileAttributes: if attrs == 0 { 0x80 } else { attrs },
    };
    // SAFETY: 有効なハンドルと、大きさを正しく伝えた構造体を渡す。
    let ok = unsafe {
        SetFileInformationByHandle(
            file.as_raw_handle(),
            FileBasicInfo,
            (&raw const info).cast(),
            std::mem::size_of::<FILE_BASIC_INFO>() as u32,
        )
    };
    if ok == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

/// `path` を、中身ごと（リンクは辿らず）バックアップ意図で開いて消す。
pub(crate) fn remove_tree(path: &Path) -> io::Result<()> {
    let file = OpenOptions::new()
        .access_mode(ACCESS)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    remove_handle(file)
}

/// 木の深さの上限。超えたら、その枝は失敗として扱う（再帰せず、スタックを使い切らない）。
const MAX_DEPTH: usize = 1024;

/// 消している途中のフォルダー（または項目）。
struct Frame {
    file: File,
    attrs: u32,
    /// まだ消していない子の名前。
    names: Vec<Vec<u16>>,
    /// 子で最初に起きたエラー。
    err: Option<io::Error>,
}

/// 開いた項目を、子の列挙つきの枠にする。実フォルダーのときだけ、そのハンドル基点・空名で
/// `FILE_LIST_DIRECTORY` 付きに開き直して列挙する（ファイルやバックアップ特権なしでも開けるように）。
fn enter(file: File) -> io::Result<Frame> {
    let attrs = file.metadata()?.file_attributes();
    let is_real_dir =
        attrs & FILE_ATTRIBUTE_DIRECTORY != 0 && attrs & FILE_ATTRIBUTE_REPARSE_POINT == 0;
    let names = if is_real_dir {
        let lister = open_rel_access(&file, &[], LIST_ACCESS)?;
        list_names(&lister)?
    } else {
        Vec::new()
    };
    Ok(Frame {
        file,
        attrs,
        names,
        err: None,
    })
}

/// 子のエラーを、名前つきで記録する（最初の1件だけ）。
fn note(slot: &mut Option<io::Error>, name: &[u16], e: io::Error) {
    let n = std::ffi::OsString::from_wide(name);
    slot.get_or_insert_with(|| io::Error::new(e.kind(), format!("{}: {e}", n.to_string_lossy())));
}

/// 開いた項目を消す。フォルダーなら、保持した親のハンドル基点で子を先に消す。
/// 明示的なスタックで繰り返す。兄弟の失敗では止めず、最初のエラーを返す（失敗があれば、そのフォルダーは消さない）。
fn remove_handle(root: File) -> io::Result<()> {
    let mut stack = vec![enter(root)?];
    // 子の名前を持たせるための組。最上位の名前は使わない。
    let mut names: Vec<Vec<u16>> = vec![Vec::new()];
    loop {
        let too_deep = stack.len() >= MAX_DEPTH;
        let top = stack.last_mut().expect("スタックは空にならない");
        if let Some(name) = top.names.pop() {
            if too_deep {
                let e = io::Error::other("木が深すぎます");
                note(&mut top.err, &name, e);
                continue;
            }
            match open_rel(&top.file, &name).and_then(enter) {
                Ok(child) => {
                    stack.push(child);
                    names.push(name);
                }
                Err(e) => note(&mut top.err, &name, e),
            }
            continue;
        }
        let frame = stack.pop().expect("非空");
        let name = names.pop().expect("非空");
        let res = match frame.err {
            Some(e) => Err(e),
            None => dispose(&frame.file, frame.attrs),
        };
        match stack.last_mut() {
            None => return res,
            Some(parent) => {
                if let Err(e) = res {
                    note(&mut parent.err, &name, e);
                }
            }
        }
    }
}
