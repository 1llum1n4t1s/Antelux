//! Win32 の時刻取得と、保護対象の場所（Windows フォルダー・既知のフォルダー）の取得。時刻はテストから差し替えられるよう、呼び出し側は関数ポインタで受け取る。

use std::ffi::OsString;
use std::os::windows::ffi::OsStringExt;
use std::path::PathBuf;
use windows_sys::Win32::System::Com::CoTaskMemFree;
use windows_sys::Win32::System::SystemInformation::{
    GetLocalTime, GetSystemWindowsDirectoryW, GetTickCount64,
};
use windows_sys::Win32::UI::Shell::{
    FOLDERID_ProgramData, FOLDERID_ProgramFiles, FOLDERID_ProgramFilesX86, FOLDERID_UserProfiles,
    SHGetKnownFolderPath,
};
use windows_sys::core::GUID;

/// システムの Windows フォルダー（環境変数ではなく API から取る）。
pub fn windows_dir() -> Result<PathBuf, String> {
    let mut buf = vec![0u16; 512];
    loop {
        // SAFETY: バッファの先頭と長さを正しく渡す。
        let n = unsafe { GetSystemWindowsDirectoryW(buf.as_mut_ptr(), buf.len() as u32) } as usize;
        if n == 0 {
            return Err("Windows フォルダーを取得できません".to_string());
        }
        if n < buf.len() {
            buf.truncate(n);
            return Ok(PathBuf::from(OsString::from_wide(&buf)));
        }
        buf.resize(n + 1, 0);
    }
}

/// 既知のフォルダー（環境変数ではなく Shell API から取る）。
fn known_folder(id: &GUID, name: &str) -> Result<PathBuf, String> {
    let mut p: *mut u16 = std::ptr::null_mut();
    // SAFETY: 有効な GUID と出力先を渡す。成功時に返るメモリは直後に CoTaskMemFree で解放する。
    unsafe {
        let hr = SHGetKnownFolderPath(id, 0, std::ptr::null_mut(), &mut p);
        if hr < 0 || p.is_null() {
            if !p.is_null() {
                CoTaskMemFree(p.cast());
            }
            return Err(format!("{name} フォルダーを取得できません"));
        }
        let mut len = 0;
        while *p.add(len) != 0 {
            len += 1;
        }
        let path = PathBuf::from(OsString::from_wide(std::slice::from_raw_parts(p, len)));
        CoTaskMemFree(p.cast());
        Ok(path)
    }
}

/// 保護対象の起点（Windows・Program Files・Program Files (x86)・ProgramData・Users）。
pub struct SystemFolders {
    pub windows: PathBuf,
    pub program_files: PathBuf,
    pub program_files_x86: PathBuf,
    pub program_data: PathBuf,
    pub users: PathBuf,
}

/// 保護対象の起点をまとめて取る。1つでも取れなければエラー。
pub fn system_folders() -> Result<SystemFolders, String> {
    Ok(SystemFolders {
        windows: windows_dir()?,
        program_files: known_folder(&FOLDERID_ProgramFiles, "Program Files")?,
        program_files_x86: known_folder(&FOLDERID_ProgramFilesX86, "Program Files (x86)")?,
        program_data: known_folder(&FOLDERID_ProgramData, "ProgramData")?,
        users: known_folder(&FOLDERID_UserProfiles, "Users")?,
    })
}

/// OS の起動からの経過ミリ秒。
pub fn uptime_ms() -> u64 {
    // SAFETY: 引数なしの Win32 API を呼ぶだけ。
    unsafe { GetTickCount64() }
}

/// ローカル時刻（年・月・日・時・分・秒・ミリ秒）。
pub fn local_time() -> [u16; 7] {
    // SAFETY: 0 初期化した SYSTEMTIME へ書き込ませるだけ。
    let st = unsafe {
        let mut st = std::mem::zeroed();
        GetLocalTime(&mut st);
        st
    };
    [
        st.wYear,
        st.wMonth,
        st.wDay,
        st.wHour,
        st.wMinute,
        st.wSecond,
        st.wMilliseconds,
    ]
}
