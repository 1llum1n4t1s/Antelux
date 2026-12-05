//! 単体テスト。パス判定（ファイルシステムを触らない部分）、時刻を注入した起動後時間のガード、
//! 固定・退避フォルダー、保護の例外の実削除。

use crate::app::{Ctx, SweepArgs, run};
use crate::pin;
use crate::validate::{Protected, check_pure, validate};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};
use windows_sys::Win32::Storage::FileSystem::READ_CONTROL;

fn fixture(name: &str) -> PathBuf {
    let t = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir()
        .join("antelux-tests")
        .join(format!("{}-{t}-{name}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn prot() -> Protected {
    Protected::new(
        &[
            PathBuf::from(r"C:\Windows"),
            PathBuf::from(r"C:\Program Files"),
        ],
        &[
            PathBuf::from(r"C:\Users"),
            PathBuf::from(r"C:\Users\IMT"),
            PathBuf::from(r"D:\tools\antelux"),
        ],
    )
}

#[test]
fn 拒否されるパスの各種() {
    let p = prot();
    let bad = [
        r"foo\bar",
        r"C:",
        r"C:foo",
        r"C:\",
        r"\\server\share\x",
        r"\\.\C:\x",
        r"C:\a\..\b",
        r"\\?\C:\a\..\b",
        r"C:\Windows",
        r"c:\WINDOWS\System32",
        r"C:\Windows\",
        r"C:\Program Files",
        r"C:\Program Files\App\x",
        r"C:\Users",
        r"C:\Users\IMT",
        r"c:\users\imt",
        r"D:\tools\antelux",
        r"D:\tools",
        r"D:\",
        r"\\?\C:\Windows\Temp",
        r"D:\data\x.",
        r"D:\data\x ",
        r"D:\data\x...\y",
        r"D:\data \y",
        r"D:\data. \y",
    ];
    for s in bad {
        assert!(check_pure(Path::new(s), &p).is_err(), "拒否されるべき: {s}");
    }
}

#[test]
fn 許可されるパスの各種() {
    let p = prot();
    let ok = [
        r"C:\Users\IMT\AppData\Local\Temp",
        r"C:\Users\Other",
        r"D:\data\tmp",
        r"C:\Program Files Foo",
        r"D:\tools\antelux\sub",
        r"\\?\D:\data",
    ];
    for s in ok {
        assert!(check_pure(Path::new(s), &p).is_ok(), "許可されるべき: {s}");
    }
}

fn ctx(uptime: fn() -> u64, base: &Path) -> Ctx {
    Ctx {
        uptime_ms: uptime,
        exe_dir: base.join("exe"),
        log_dir: base.join("logs"),
        protected: Protected::new(&[], &[]),
    }
}

/// target に1ファイルを置き、そのパスと設定ファイルのパスを返す。
fn setup(base: &Path) -> (PathBuf, PathBuf) {
    let target = base.join("target");
    fs::create_dir_all(&target).unwrap();
    let file = target.join("a.txt");
    fs::write(&file, b"x").unwrap();
    let cfg = base.join("config.toml");
    fs::write(&cfg, format!("[[target]]\npath = '{}'\n", target.display())).unwrap();
    (file, cfg)
}

fn args(cfg: &Path, dry_run: bool, force: bool) -> SweepArgs {
    SweepArgs {
        dry_run,
        force,
        config: Some(cfg.to_path_buf()),
    }
}

#[test]
fn 起動後600秒を超えると拒否して何も消さず_forceなら通る() {
    let base = fixture("guard");
    let (file, cfg) = setup(&base);
    let late = ctx(|| 600_001, &base);
    assert_eq!(run(&args(&cfg, false, false), &late), 2);
    assert!(file.exists());
    assert_eq!(run(&args(&cfg, false, true), &late), 0);
    assert!(!file.exists());
}

#[test]
fn 起動後600秒以内なら通り_dry_runは超えていても何も変えない() {
    let base = fixture("guard-ok");
    let (file, cfg) = setup(&base);
    let late = ctx(|| 9_999_999, &base);
    assert_eq!(run(&args(&cfg, true, false), &late), 0);
    assert!(file.exists());
    assert!(!base.join("logs").exists());
    let early = ctx(|| 600_000, &base);
    assert_eq!(run(&args(&cfg, false, false), &early), 0);
    assert!(!file.exists());
    assert!(base.join("target").exists());
}

fn prot_with_exceptions() -> Protected {
    prot().with_windows_exceptions(Path::new(r"C:\Windows"))
}

#[test]
fn 例外の3つはそのものだけ許可し_それ以外は拒否のまま() {
    let p = prot_with_exceptions();
    for s in [
        r"C:\Windows\Prefetch",
        r"c:\WINDOWS\prefetch",
        r"C:\Windows\SoftwareDistribution",
        r"\\?\C:\Windows\SOFTWAREDISTRIBUTION",
        r"C:\Windows\Prefetch\",
        r"C:\Windows\Temp",
        r"c:\windows\TEMP",
        r"\\?\C:\Windows\Temp",
    ] {
        assert!(check_pure(Path::new(s), &p).is_ok(), "許可されるべき: {s}");
    }
    for s in [
        r"C:\Windows\Temp\sub",
        r"C:\Windows\Temp2",
        r"C:\Windows\Temporary",
        r"C:\Windows\SoftwareDistribution\Download",
        r"C:\Windows\Prefetch\sub",
        r"C:\Windows\Prefetch2",
        r"C:\Windows\PrefetchX\a",
        r"C:\Windows\SoftwareDistributionOld",
        r"C:\Windows",
        r"C:\Windows\System32",
        r"C:\Windows\x\Prefetch",
        r"C:\",
    ] {
        assert!(check_pure(Path::new(s), &p).is_err(), "拒否されるべき: {s}");
    }
    // 例外を足さない保護では、3つとも拒否のまま。
    for s in [
        r"C:\Windows\Prefetch",
        r"C:\Windows\SoftwareDistribution",
        r"C:\Windows\Temp",
    ] {
        assert!(check_pure(Path::new(s), &prot()).is_err(), "{s}");
    }
    // 例外が免れるのは Windows フォルダー起点の判定だけ。別の保護（ここでは Windows\Temp 自身）は通さない。
    let other = Protected::new(
        &[
            PathBuf::from(r"C:\Windows"),
            PathBuf::from(r"C:\Windows\Temp"),
        ],
        &[],
    )
    .with_windows_exceptions(Path::new(r"C:\Windows"));
    assert!(check_pure(Path::new(r"C:\Windows\Prefetch"), &other).is_ok());
    assert!(check_pure(Path::new(r"C:\Windows\Temp"), &other).is_err());
}

#[test]
fn 例外のフォルダーは_fixtureのwindowsで実際に消え_隣と配下は拒否される() {
    let base = fixture("exempt");
    let win = base.join("Windows");
    let target = win.join("Prefetch");
    fs::create_dir_all(target.join("sub")).unwrap();
    fs::write(target.join("a.pf"), b"x").unwrap();
    fs::create_dir_all(win.join("Prefetch2")).unwrap();
    fs::write(win.join("Prefetch2").join("keep"), b"k").unwrap();
    let ctx = Ctx {
        uptime_ms: || 0,
        exe_dir: base.join("exe"),
        log_dir: base.join("logs"),
        protected: Protected::new(std::slice::from_ref(&win), &[]).with_windows_exceptions(&win),
    };
    let cfg = base.join("config.toml");
    // 隣のフォルダーと配下を混ぜると、そのものも消えず終了コード2。
    for bad in [win.join("Prefetch2"), target.join("sub")] {
        let text = format!(
            "[[target]]\npath = '{}'\nmode = \"whole\"\n[[target]]\npath = '{}'\nmode = \"whole\"\n",
            target.display(),
            bad.display()
        );
        fs::write(&cfg, text).unwrap();
        assert_eq!(run(&args(&cfg, false, true), &ctx), 2, "{}", bad.display());
        assert!(target.join("a.pf").exists());
        assert!(win.join("Prefetch2").join("keep").exists());
    }
    // そのものだけなら、whole で対象ごと消える。
    let text = format!(
        "[[target]]\npath = '{}'\nmode = \"whole\"\n",
        target.display()
    );
    fs::write(&cfg, text).unwrap();
    assert_eq!(run(&args(&cfg, false, true), &ctx), 0);
    assert!(!target.exists());
    assert!(win.join("Prefetch2").join("keep").exists());
}

fn junction(link: &Path, to: &Path) {
    let st = std::process::Command::new("cmd")
        .args(["/d", "/c", "mklink", "/J"])
        .arg(link)
        .arg(to)
        .output()
        .unwrap();
    assert!(st.status.success(), "mklink に失敗");
}

#[test]
fn 差し替えられたリンクへの_remove_dir_はリンクを外すだけ() {
    let base = fixture("rmdir-link");
    let outside = base.join("outside");
    fs::create_dir(&outside).unwrap();
    fs::write(outside.join("keep.txt"), b"keep").unwrap();
    let link = base.join("t");
    junction(&link, &outside);
    fs::remove_dir(&link).unwrap();
    assert!(!link.exists());
    assert_eq!(fs::read(outside.join("keep.txt")).unwrap(), b"keep");
}

#[test]
fn 退避フォルダーは新規に作って確認でき_既存の名前は流用しない() {
    let base = fixture("stash-ok");
    let t = pin::open_dir(&base).unwrap();
    let stash = t.real.join(".antelux-a");
    let sp = crate::sweep::open_stash(&t, ".antelux-a").unwrap();
    // 固定中は改名も削除もできない。
    assert!(fs::rename(&stash, t.real.join("x")).is_err());
    assert!(fs::remove_dir(&stash).is_err());
    // 同じ名前は流用せず失敗する。
    assert!(crate::sweep::open_stash(&t, ".antelux-a").is_err());
    drop(sp);
    fs::remove_dir(&stash).unwrap();
}

/// 空のフォルダー `dir` をその場でジャンクション（リンク先 `to`）に変える（FSCTL_SET_REPARSE_POINT）。
fn make_junction_in_place(dir: &Path, to: &Path) {
    use std::os::windows::fs::OpenOptionsExt;
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_DELETE,
        FILE_SHARE_READ, FILE_SHARE_WRITE,
    };
    use windows_sys::Win32::System::IO::DeviceIoControl;
    const FSCTL_SET_REPARSE_POINT: u32 = 0x0009_00A4;
    const IO_REPARSE_TAG_MOUNT_POINT: u32 = 0xA000_0003;
    let sub: Vec<u16> = format!(r"\??\{}", to.display()).encode_utf16().collect();
    let sub_bytes = (sub.len() * 2) as u16;
    let mut buf: Vec<u8> = Vec::new();
    buf.extend(IO_REPARSE_TAG_MOUNT_POINT.to_le_bytes());
    buf.extend((8 + sub_bytes + 2 + 2).to_le_bytes()); // ReparseDataLength
    buf.extend(0u16.to_le_bytes()); // Reserved
    buf.extend(0u16.to_le_bytes()); // SubstituteNameOffset
    buf.extend(sub_bytes.to_le_bytes());
    buf.extend((sub_bytes + 2).to_le_bytes()); // PrintNameOffset
    buf.extend(0u16.to_le_bytes()); // PrintNameLength
    for c in &sub {
        buf.extend(c.to_le_bytes());
    }
    buf.extend([0u8; 4]); // 置換名と表示名の終端
    let f = fs::OpenOptions::new()
        .write(true)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(dir)
        .unwrap();
    let mut ret = 0u32;
    // SAFETY: 有効なハンドルと、大きさを正しく伝えたバッファを渡す。
    let ok = unsafe {
        DeviceIoControl(
            f.as_raw_handle(),
            FSCTL_SET_REPARSE_POINT,
            buf.as_ptr().cast(),
            buf.len() as u32,
            std::ptr::null_mut(),
            0,
            &mut ret,
            std::ptr::null_mut(),
        )
    };
    assert_ne!(ok, 0, "{}", std::io::Error::last_os_error());
}

#[test]
fn 退避名に既存のフォルダーがあると_何も消さず処理できず_既存の中身は無傷() {
    use crate::config::Mode;
    let base = fixture("sweep-exist-dir");
    let t = base.join("t");
    fs::create_dir(&t).unwrap();
    fs::write(t.join("a.txt"), b"a").unwrap();
    let ex = t.join(".antelux-e");
    fs::create_dir(&ex).unwrap();
    fs::write(ex.join("keep.txt"), b"keep").unwrap();
    let out = crate::sweep::sweep_target(pin::open_dir(&t).unwrap(), Mode::Contents, "e");
    assert!(out.fatal.is_some());
    assert!(out.failures.is_empty());
    assert!(t.join("a.txt").exists());
    assert_eq!(fs::read(ex.join("keep.txt")).unwrap(), b"keep");
}

#[test]
fn 退避名に既存のジャンクションがあると_何も消さず処理できず_リンクもリンク先も無傷() {
    use crate::config::Mode;
    let base = fixture("sweep-exist-link");
    let outside = base.join("outside");
    fs::create_dir(&outside).unwrap();
    fs::write(outside.join("keep.txt"), b"keep").unwrap();
    let t = base.join("t");
    fs::create_dir(&t).unwrap();
    fs::write(t.join("a.txt"), b"a").unwrap();
    junction(&t.join(".antelux-l"), &outside);
    let out = crate::sweep::sweep_target(pin::open_dir(&t).unwrap(), Mode::Contents, "l");
    assert!(out.fatal.is_some());
    assert!(out.failures.is_empty());
    assert!(t.join("a.txt").exists());
    let meta = fs::symlink_metadata(t.join(".antelux-l")).unwrap();
    assert!(meta.file_type().is_symlink());
    assert_eq!(fs::read(outside.join("keep.txt")).unwrap(), b"keep");
    assert_eq!(fs::read_dir(&outside).unwrap().count(), 1);
}

#[test]
fn 固定した対象がその場でリンクに変わっても_処理できず_リンク先に退避フォルダーを残さない() {
    use crate::config::Mode;
    let base = fixture("sweep-swap");
    let outside = base.join("outside");
    fs::create_dir(&outside).unwrap();
    fs::write(outside.join("keep.txt"), b"keep").unwrap();
    let t = base.join("t");
    fs::create_dir(&t).unwrap();
    let pinned = pin::open_dir(&t).unwrap();
    make_junction_in_place(&t, &outside);
    assert!(pinned.is_reparse().unwrap());
    let out = crate::sweep::sweep_target(pinned, Mode::Contents, "s");
    let fatal = out.fatal.expect("fatal になるはず");
    assert!(fatal.starts_with("退避フォルダーを作れません"), "{fatal}");
    assert_eq!(fs::read_dir(&outside).unwrap().count(), 1);
    assert_eq!(fs::read(outside.join("keep.txt")).unwrap(), b"keep");
}

#[test]
fn 退避フォルダーの確認は_所有者_実体パス_対象の属性の不一致で失敗する() {
    let base = fixture("stash-verify");
    let t = pin::open_dir(&base).unwrap();
    let stash = t.real.join(".antelux-b");
    let sp = pin::create_stash_in(&t, ".antelux-b").unwrap();
    assert!(pin::verify_stash(&t, &sp, &stash).is_ok());
    // (ii) 期待する実体のパスと違う。
    let other = t.real.join(".antelux-other");
    assert!(pin::verify_stash(&t, &sp, &other).is_err());
    // (iii) 固定している対象がリンクに変わっている（リンク自身を開いて代用）。
    let outside = base.join("outside");
    fs::create_dir(&outside).unwrap();
    let link = base.join("link");
    junction(&link, &outside);
    let as_link = pin::open_raw(&link, 0).unwrap();
    assert!(as_link.is_reparse().unwrap());
    let err = pin::verify_stash(&as_link, &sp, &stash).unwrap_err();
    assert!(err.contains("リンク"), "{err}");
    // (i) 他人（TrustedInstaller など）が所有するフォルダーは所有者が一致しない。
    let sys = pin::open_raw(Path::new(r"C:\Windows"), READ_CONTROL).unwrap();
    assert!(!sys.owner_is_self().unwrap());
    assert!(pin::verify_stash(&t, &sys, &sys.real).is_err());
}

#[test]
fn 退避名にリンクやファイルが置かれていたら_何も消さず処理できない() {
    use crate::config::Mode;
    let base = fixture("stash-planted");
    let t = base.join("t");
    fs::create_dir(&t).unwrap();
    let outside = base.join("outside");
    fs::create_dir(&outside).unwrap();
    fs::write(outside.join("keep.txt"), b"keep").unwrap();
    fs::write(t.join("a.txt"), b"a").unwrap();
    junction(&t.join(".antelux-j"), &outside);
    fs::write(t.join(".antelux-f"), b"f").unwrap();
    for tag in ["j", "f"] {
        for mode in [Mode::Contents, Mode::Whole] {
            let out = crate::sweep::sweep_target(pin::open_dir(&t).unwrap(), mode, tag);
            assert!(out.fatal.is_some(), "{tag}");
            assert!(out.failures.is_empty());
            assert!(t.join("a.txt").exists(), "{tag}: 何も消えないはず");
            assert_eq!(fs::read(outside.join("keep.txt")).unwrap(), b"keep");
        }
    }
    assert!(t.exists());
}

#[test]
fn 保護対象を取得できないときは全対象を拒否する() {
    let base = fixture("deny");
    let p = Protected::denying("テスト".to_string());
    assert!(check_pure(&base, &p).is_err());
    assert!(validate(&base, &p).is_err());
    // 本番の取得は成功し、Windows フォルダーを保護する。
    let real = Protected::from_system(Path::new(r"D:\tools\antelux"));
    assert!(check_pure(Path::new(r"C:\Windows\System32"), &real).is_err());
    assert!(check_pure(&base, &real).is_ok());
}

#[test]
fn 設定の誤りは終了コード2() {
    let base = fixture("badcfg");
    let c = ctx(|| 0, &base);
    let cfg = base.join("config.toml");
    // 存在しない設定・未知のキー・target が0件。
    assert_eq!(run(&args(&cfg, true, false), &c), 2);
    fs::write(&cfg, "[[target]]\npath = 'D:\\x'\nbogus = 1\n").unwrap();
    assert_eq!(run(&args(&cfg, true, false), &c), 2);
    fs::write(&cfg, "[[target]]\npath = 'D:\\x'\nmode = \"bad\"\n").unwrap();
    assert_eq!(run(&args(&cfg, true, false), &c), 2);
    fs::write(&cfg, "").unwrap();
    assert_eq!(run(&args(&cfg, true, false), &c), 2);
}

#[test]
fn 特権削除は読み取り専用を含む木を消し_リンク先には入らない() {
    let base = fixture("priv-tree");
    let outside = base.join("outside");
    fs::create_dir_all(&outside).unwrap();
    fs::write(outside.join("keep.txt"), b"keep").unwrap();
    let root = base.join("root");
    fs::create_dir_all(root.join("a").join("b")).unwrap();
    let ro = root.join("a").join("b").join("ro.txt");
    fs::write(&ro, b"x").unwrap();
    let mut perm = fs::metadata(&ro).unwrap().permissions();
    perm.set_readonly(true);
    fs::set_permissions(&ro, perm).unwrap();
    junction(&root.join("a").join("link"), &outside);
    crate::privileged::remove_tree(&root).unwrap();
    assert!(!root.exists());
    assert!(outside.join("keep.txt").exists());
    let _ = fs::remove_dir_all(&base);
}
