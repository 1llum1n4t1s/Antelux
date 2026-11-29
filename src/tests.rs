//! 単体テスト。パス判定（ファイルシステムを触らない部分）と、時刻を注入した起動後時間のガード。

use crate::app::{Ctx, SweepArgs, run};
use crate::pin;
use crate::validate::{Found, Protected, check_pure, validate};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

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

#[test]
fn 実在の検証は存在しなければ何もせず_ファイルは拒否する() {
    let base = fixture("validate");
    let p = Protected::new(&[], &[]);
    assert_eq!(validate(&base.join("none"), &p), Ok(Found::Missing));
    assert_eq!(validate(&base, &p), Ok(Found::Dir));
    let f = base.join("file.txt");
    fs::write(&f, b"x").unwrap();
    assert!(validate(&f, &p).is_err());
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
fn 例外の2つはそのものだけ許可し_それ以外は拒否のまま() {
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
fn 固定中のフォルダーは改名も削除もできず_閉じれば可能() {
    let base = fixture("pin");
    let d = base.join("d");
    fs::create_dir(&d).unwrap();
    let pin = pin::open_dir(&d).unwrap();
    assert!(
        fs::rename(&d, base.join("moved")).is_err(),
        "改名できてしまった"
    );
    assert!(fs::remove_dir(&d).is_err(), "削除できてしまった");
    // 固定中でも、中の作成・削除はできる（退避フォルダーの子の削除を妨げない）。
    fs::write(d.join("x"), b"1").unwrap();
    fs::remove_file(d.join("x")).unwrap();
    // 実体のパスはハンドルから得る。
    assert!(
        pin.real
            .to_string_lossy()
            .to_lowercase()
            .ends_with("-pin\\d"),
        "{}",
        pin.real.display()
    );
    drop(pin);
    fs::rename(&d, base.join("moved")).unwrap();
}

#[test]
fn 固定はリンク_ファイル_不在を区別する() {
    let base = fixture("pin-kinds");
    let outside = base.join("outside");
    fs::create_dir(&outside).unwrap();
    let link = base.join("link");
    junction(&link, &outside);
    assert!(matches!(
        pin::open_dir(&link),
        Err(pin::OpenError::Rejected(_))
    ));
    let f = base.join("f.txt");
    fs::write(&f, b"x").unwrap();
    assert!(matches!(
        pin::open_dir(&f),
        Err(pin::OpenError::Rejected(_))
    ));
    assert!(matches!(
        pin::open_dir(&base.join("none")),
        Err(pin::OpenError::Missing)
    ));
    // 親がリンクでも、実体のパスはリンク先になる。
    let via = base.join("link2");
    junction(&via, &base);
    let p = pin::open_dir(&via.join("outside")).unwrap();
    assert!(!p.real.to_string_lossy().to_lowercase().contains("link2"));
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
    let sp = crate::sweep::open_stash(&t, &stash).unwrap();
    // 固定中は改名も削除もできない。
    assert!(fs::rename(&stash, t.real.join("x")).is_err());
    assert!(fs::remove_dir(&stash).is_err());
    // 同じ名前は流用せず失敗する。
    assert!(crate::sweep::open_stash(&t, &stash).is_err());
    drop(sp);
    fs::remove_dir(&stash).unwrap();
}

#[test]
fn 退避フォルダーの確認は_所有者_実体パス_対象の属性の不一致で失敗する() {
    let base = fixture("stash-verify");
    let t = pin::open_dir(&base).unwrap();
    let stash = t.real.join(".antelux-b");
    pin::create_dir_protected(&stash).unwrap();
    let sp = pin::open_stash_dir(&stash).unwrap();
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
    let sys = pin::open_raw(Path::new(r"C:\Windows"), 0x20000).unwrap();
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
    fs::write(&cfg, "").unwrap();
    assert_eq!(run(&args(&cfg, true, false), &c), 2);
}
