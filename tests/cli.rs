//! CLI の結合テスト。実バイナリを `--config` で fixture の設定へ向けて動かす。
//! 起動後時間のガードは時刻を注入できないバイナリ越しでは決められないため、実削除は `--force` で行う
//! （ガードそのものは src/tests.rs で注入して確かめる）。

use std::fs::{self, File, OpenOptions};
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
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

fn put(path: &Path, content: &[u8]) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, content).unwrap();
}

/// 直下に dir1\sub\f.txt・top.txt・読み取り専用の ro.txt・空のフォルダーを置いた対象を作る。
fn make_target(base: &Path) -> PathBuf {
    let t = base.join("target");
    put(&t.join("dir1").join("sub").join("f.txt"), b"1");
    put(&t.join("top.txt"), b"2");
    put(&t.join("ro.txt"), b"3");
    let mut perm = fs::metadata(t.join("ro.txt")).unwrap().permissions();
    perm.set_readonly(true);
    fs::set_permissions(t.join("ro.txt"), perm).unwrap();
    fs::create_dir_all(t.join("emptydir")).unwrap();
    t
}

fn write_config(base: &Path, entries: &[(&Path, &str)]) -> PathBuf {
    let mut text = String::new();
    for (p, mode) in entries {
        text += &format!("[[target]]\npath = '{}'\nmode = \"{mode}\"\n", p.display());
    }
    let cfg = base.join("config.toml");
    fs::write(&cfg, text).unwrap();
    cfg
}

fn antelux(cfg: &Path, flags: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_antelux"))
        .arg("sweep")
        .args(flags)
        .arg("--config")
        .arg(cfg)
        .output()
        .unwrap()
}

fn code(o: &Output) -> i32 {
    o.status.code().unwrap()
}

fn stdout(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).into_owned()
}

fn names(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    v.sort();
    v
}

/// 実行ファイルのフォルダーの logs にある全ログのうち、`token` を含む行。
/// ログは他のテストと共有するため、テストごとに一意な語（fixture のパスなど）で絞る。
fn log_lines_with(token: &str) -> Vec<String> {
    let dir = Path::new(env!("CARGO_BIN_EXE_antelux"))
        .parent()
        .unwrap()
        .join("logs");
    let mut out = Vec::new();
    for e in fs::read_dir(dir).into_iter().flatten().flatten() {
        let text = fs::read_to_string(e.path()).unwrap_or_default();
        out.extend(
            text.lines()
                .filter(|l| l.contains(token))
                .map(str::to_string),
        );
    }
    out
}

fn unique(name: &str) -> String {
    let t = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    format!("{name}-{}-{t}", std::process::id())
}

#[test]
fn 拒否と設定の誤りはerror行で残る() {
    let base = fixture("log-error");
    let token = unique("relative");
    let cfg = write_config(&base, &[(Path::new(&token), "contents")]);
    let o = antelux(&cfg, &["--force"]);
    assert_eq!(code(&o), 2, "{}", stdout(&o));
    let lines = log_lines_with(&token);
    assert!(
        lines.iter().any(|l| l.contains(" ERROR 拒否:")),
        "{lines:?}"
    );
    // 設定の誤り（ログ行に設定ファイルのパスが入る）。
    let bad = base.join("bad.toml");
    fs::write(&bad, "[[target]]\npath = 'D:\\x'\nextra = 1\n").unwrap();
    assert_eq!(code(&antelux(&bad, &["--force"])), 2);
    let lines = log_lines_with(&bad.display().to_string());
    // 解析エラーは複数行だが、ログでは1行にまとまり（未知のキー名まで同じ行に入る）、次の行は `[` で始まる。
    assert!(
        lines
            .iter()
            .any(|l| l.contains(" ERROR 設定が不正です") && l.contains("extra")),
        "{lines:?}"
    );
    assert!(lines.iter().all(|l| l.starts_with('[')), "{lines:?}");
}

fn junction(link: &Path, to: &Path) {
    let st = Command::new("cmd")
        .args(["/d", "/c", "mklink", "/J"])
        .arg(link)
        .arg(to)
        .output()
        .unwrap();
    assert!(st.status.success(), "mklink に失敗: {}", stdout(&st));
}

#[test]
fn contentsは直下を空にして対象フォルダーを残す() {
    let base = fixture("contents");
    let t = make_target(&base);
    let cfg = write_config(&base, &[(&t, "contents")]);
    let o = antelux(&cfg, &["--force"]);
    assert_eq!(code(&o), 0, "{}", stdout(&o));
    assert!(t.is_dir());
    assert!(names(&t).is_empty(), "残り: {:?}", names(&t));
}

#[test]
fn modeを省くとcontentsになる() {
    let base = fixture("default-mode");
    let t = make_target(&base);
    let cfg = base.join("config.toml");
    fs::write(&cfg, format!("[[target]]\npath = '{}'\n", t.display())).unwrap();
    assert_eq!(code(&antelux(&cfg, &["--force"])), 0);
    assert!(t.is_dir() && names(&t).is_empty());
}

#[test]
fn wholeは対象ごと消し_退避名も残さない() {
    let base = fixture("whole");
    let t = make_target(&base);
    let cfg = write_config(&base, &[(&t, "whole")]);
    let o = antelux(&cfg, &["--force"]);
    assert_eq!(code(&o), 0, "{}", stdout(&o));
    assert!(!t.exists());
    let rest = names(&base);
    assert!(
        rest.iter().all(|n| !n.starts_with("target")),
        "退避名が残った: {rest:?}"
    );
}

#[test]
fn 前回の残りの退避フォルダーも一緒に消える() {
    let base = fixture("leftover");
    let t = make_target(&base);
    put(&t.join(".antelux-1-2").join("old.txt"), b"x");
    let cfg = write_config(&base, &[(&t, "contents")]);
    assert_eq!(code(&antelux(&cfg, &["--force"])), 0);
    assert!(names(&t).is_empty());
}

#[test]
fn 直下のジャンクションは外すだけでリンク先の中身は残る() {
    let base = fixture("junction");
    let outside = base.join("outside");
    put(&outside.join("keep.txt"), b"keep");
    let t = make_target(&base);
    junction(&t.join("link"), &outside);
    let cfg = write_config(&base, &[(&t, "contents")]);
    let o = antelux(&cfg, &["--force"]);
    assert_eq!(code(&o), 0, "{}", stdout(&o));
    assert!(names(&t).is_empty());
    assert_eq!(fs::read(outside.join("keep.txt")).unwrap(), b"keep");
}

#[test]
fn 深い階層のジャンクションも辿らない() {
    let base = fixture("junction-deep");
    let outside = base.join("outside");
    put(&outside.join("keep.txt"), b"keep");
    let t = make_target(&base);
    junction(&t.join("dir1").join("sub").join("link"), &outside);
    let cfg = write_config(&base, &[(&t, "whole")]);
    assert_eq!(code(&antelux(&cfg, &["--force"])), 0);
    assert!(!t.exists());
    assert_eq!(fs::read(outside.join("keep.txt")).unwrap(), b"keep");
}

#[test]
fn 開いたままのファイルがあっても残りは消えて終了コード0() {
    let base = fixture("locked");
    let t = make_target(&base);
    put(&t.join("locked.txt"), b"busy");
    // 共有なしで開き、rename も削除も拒否させる。
    let _held: File = OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(t.join("locked.txt"))
        .unwrap();
    let cfg = write_config(&base, &[(&t, "contents")]);
    let o = antelux(&cfg, &["--force"]);
    assert_eq!(code(&o), 0, "{}", stdout(&o));
    assert_eq!(names(&t), vec!["locked.txt".to_string()]);
    assert!(stdout(&o).contains("消せなかった項目 1"), "{}", stdout(&o));
    // 使用中で残るのは想定内なので、完了行・消せません行は WARN。
    assert!(stdout(&o).contains(" WARN  完了:"), "{}", stdout(&o));
    assert!(
        stdout(&o).contains(" WARN    消せません:"),
        "{}",
        stdout(&o)
    );
    assert!(!stdout(&o).contains(" ERROR "), "{}", stdout(&o));
    let lines = log_lines_with(&t.display().to_string());
    assert!(lines.iter().any(|l| l.contains(" WARN ")), "{lines:?}");
}

#[test]
fn フォルダーの奥に使用中のものがあっても_それ以外は消える() {
    let base = fixture("locked-deep");
    let outside = base.join("outside");
    put(&outside.join("keep.txt"), b"keep");
    let t = make_target(&base);
    let busy = t.join("busy");
    for n in ["a.txt", "m-locked.txt", "z.txt"] {
        put(&busy.join(n), b"x");
        put(&busy.join("m-sub").join(n), b"x");
    }
    junction(&busy.join("link"), &outside);
    // 共有なしで開いたファイルを2階層に置く。名前の並びの前後どちらの兄弟も消えること。
    let _held: Vec<File> = [
        busy.join("m-locked.txt"),
        busy.join("m-sub").join("m-locked.txt"),
    ]
    .iter()
    .map(|p| OpenOptions::new().read(true).share_mode(0).open(p).unwrap())
    .collect();
    // DELETE 付き・削除を共有して開かれているもの（削除予約の一時ファイルなど）は、使用中でも消せる。
    put(&busy.join("n-shared").join("in.txt"), b"x");
    put(&busy.join("n-shared.txt"), b"x");
    let _shared: Vec<File> = [busy.join("n-shared"), busy.join("n-shared.txt")]
        .iter()
        .map(|p| {
            OpenOptions::new()
                .access_mode(0x0001_0000)
                .share_mode(7)
                .custom_flags(0x0200_0000)
                .open(p)
                .unwrap()
        })
        .collect();
    let cfg = write_config(&base, &[(&t, "contents")]);
    let o = antelux(&cfg, &["--force"]);
    assert_eq!(code(&o), 0, "{}", stdout(&o));
    assert_eq!(names(&t), ["busy"]);
    assert_eq!(names(&busy), ["m-locked.txt", "m-sub"]);
    assert_eq!(names(&busy.join("m-sub")), ["m-locked.txt"]);
    assert!(stdout(&o).contains("消せなかった項目 1"), "{}", stdout(&o));
    assert_eq!(fs::read(outside.join("keep.txt")).unwrap(), b"keep");
}

#[test]
fn 作業フォルダーとして使われているフォルダーも_中身は消える() {
    let base = fixture("cwd");
    let t = make_target(&base);
    let busy = t.join("busy");
    let cwd = busy.join("cwd");
    put(&cwd.join("a.txt"), b"x");
    put(&cwd.join("sub").join("b.txt"), b"x");
    put(&busy.join("a.txt"), b"x");
    put(&busy.join("z.txt"), b"x");
    // DELETE を共有しないで開いたフォルダー（プロセスの作業フォルダーと同じ）は、それ自体は消せない。
    let _held = OpenOptions::new()
        .read(true)
        .share_mode(3)
        .custom_flags(0x0200_0000)
        .open(&cwd)
        .unwrap();
    // 先に別の使用中のファイルで失敗しても、その先のフォルダーまで進むこと。
    put(&busy.join("b-locked.txt"), b"x");
    let _file = OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(busy.join("b-locked.txt"))
        .unwrap();
    let cfg = write_config(&base, &[(&t, "contents")]);
    let o = antelux(&cfg, &["--force"]);
    assert_eq!(code(&o), 0, "{}", stdout(&o));
    assert_eq!(names(&t), ["busy"]);
    assert_eq!(names(&busy), ["b-locked.txt", "cwd"]);
    assert!(names(&cwd).is_empty(), "残り: {:?}", names(&cwd));
}

#[test]
fn wholeは読み取り専用の属性が付いた対象も消す() {
    let base = fixture("whole-readonly");
    let t = make_target(&base);
    let mut perm = fs::metadata(&t).unwrap().permissions();
    perm.set_readonly(true);
    fs::set_permissions(&t, perm).unwrap();
    let cfg = write_config(&base, &[(&t, "whole")]);
    let o = antelux(&cfg, &["--force"]);
    assert_eq!(code(&o), 0, "{}", stdout(&o));
    assert!(!t.exists(), "{}", stdout(&o));
}

#[test]
fn dry_runは何も変えず検証結果とモードを出す() {
    let base = fixture("dry");
    let t = make_target(&base);
    let missing = base.join("missing");
    let cfg = write_config(&base, &[(&t, "whole"), (&missing, "contents")]);
    let o = antelux(&cfg, &["--dry-run"]);
    assert_eq!(code(&o), 0, "{}", stdout(&o));
    let out = stdout(&o);
    assert!(out.contains("検証OK") && out.contains("(whole)"), "{out}");
    assert!(out.contains("対象なし"), "{out}");
    assert!(t.join("dir1").join("sub").join("f.txt").exists());
    assert!(t.join("ro.txt").exists() && t.join("emptydir").exists());
    assert!(!missing.exists());
    assert!(!base.join("logs").exists());
}

#[test]
fn 存在しない対象は何もせず終了コード0() {
    let base = fixture("missing");
    let cfg = write_config(&base, &[(&base.join("none"), "contents")]);
    assert_eq!(code(&antelux(&cfg, &["--force"])), 0);
}

#[test]
fn 実在のパスを含む拒否は_dry_runだけで確かめる() {
    // 実在のフォルダー（Windows・ドライブのルート・Users）を指す設定は、必ず --dry-run で動かす。
    let base = fixture("reject-real");
    let win = std::env::var("SystemRoot").unwrap();
    let cases: Vec<PathBuf> = vec![
        PathBuf::from(win),
        PathBuf::from(r"C:\"),
        PathBuf::from(r"C:\Users"),
        PathBuf::from(r"\\server\share\x"),
        PathBuf::from("relative"),
    ];
    for c in cases {
        let cfg = write_config(&base, &[(&c, "contents")]);
        let o = antelux(&cfg, &["--dry-run"]);
        assert_eq!(code(&o), 2, "{}: {}", c.display(), stdout(&o));
        assert!(stdout(&o).contains("拒否"), "{}", stdout(&o));
    }
}

#[test]
fn 末尾がドットか空白の要素は拒否する() {
    let base = fixture("reject-dot");
    let t = make_target(&base);
    let mut dotted = t.clone().into_os_string();
    dotted.push(".");
    let mut spaced = t.clone().into_os_string();
    spaced.push(" ");
    for c in [PathBuf::from(dotted), PathBuf::from(spaced)] {
        let cfg = write_config(&base, &[(&c, "contents")]);
        let o = antelux(&cfg, &["--dry-run"]);
        assert_eq!(code(&o), 2, "{}: {}", c.display(), stdout(&o));
        assert!(stdout(&o).contains("拒否"), "{}", stdout(&o));
    }
    assert!(t.join("top.txt").exists());
}

#[test]
fn 拒否が1件でもあれば正常な対象も消さず終了コード2() {
    let base = fixture("reject-mix");
    let outside = base.join("outside");
    put(&outside.join("keep.txt"), b"keep");
    let link = base.join("link");
    junction(&link, &outside);
    let file = base.join("file.txt");
    put(&file, b"x");
    let t = make_target(&base);
    let cases: Vec<PathBuf> = vec![link, file, base.join("a").join("..").join("outside")];
    for c in cases {
        // 拒否される対象が前でも後ろでも、正常な対象は消えない。
        for entries in [
            [(&c, "contents"), (&t, "contents")],
            [(&t, "whole"), (&c, "contents")],
        ] {
            let cfg = write_config(&base, &entries.map(|(p, m)| (p.as_path(), m)));
            let o = antelux(&cfg, &["--force"]);
            assert_eq!(code(&o), 2, "{}: {}", c.display(), stdout(&o));
            assert!(stdout(&o).contains("拒否"), "{}", stdout(&o));
            assert!(stdout(&o).contains("何も消しません"), "{}", stdout(&o));
            assert!(t.join("dir1").join("sub").join("f.txt").exists());
            assert!(t.join("top.txt").exists() && t.join("emptydir").exists());
            assert_eq!(fs::read(outside.join("keep.txt")).unwrap(), b"keep");
        }
    }
}

#[test]
fn 拒否の理由は全件ぶん出る() {
    let base = fixture("reject-all");
    let file = base.join("file.txt");
    put(&file, b"x");
    let rel = PathBuf::from("relative");
    let cfg = write_config(&base, &[(&file, "contents"), (&rel, "whole")]);
    // 相対パスは実行時のカレントに依存するため、必ず --dry-run で確かめる。
    let o = antelux(&cfg, &["--dry-run"]);
    assert_eq!(code(&o), 2, "{}", stdout(&o));
    assert_eq!(stdout(&o).matches("拒否:").count(), 2, "{}", stdout(&o));
}

#[test]
fn wholeで使用中のファイルがあると対象は残り終了コード0() {
    let base = fixture("whole-locked");
    let t = make_target(&base);
    put(&t.join("locked.txt"), b"busy");
    let _held: File = OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(t.join("locked.txt"))
        .unwrap();
    let cfg = write_config(&base, &[(&t, "whole")]);
    let o = antelux(&cfg, &["--force"]);
    assert_eq!(code(&o), 0, "{}", stdout(&o));
    assert_eq!(names(&t), vec!["locked.txt".to_string()]);
    assert!(stdout(&o).contains("消せません"), "{}", stdout(&o));
}

#[test]
fn 対象が親ごとリンクの先にあっても実体の保護を確かめる() {
    // fixture 内のジャンクション経由の対象は、リンクの先の実体を処理し、リンク先の外へは出ない。
    let base = fixture("via-parent-link");
    let real_parent = base.join("real");
    let t = make_target(&real_parent);
    let via = base.join("via");
    junction(&via, &real_parent);
    let cfg = write_config(&base, &[(&via.join("target"), "contents")]);
    let o = antelux(&cfg, &["--force"]);
    assert_eq!(code(&o), 0, "{}", stdout(&o));
    assert!(names(&t).is_empty());
    assert!(real_parent.exists() && via.exists());
}

#[test]
fn ガードは起動後600秒を超えていれば拒否し_以内なら通る() {
    // バイナリ越しでは時刻を注入できないため、実機の起動後時間に合う結果を必ず確かめる。
    // 実行の前後で測り、同じ側のときだけ assert する。600秒をまたいだときは、
    // （またいだ後は以後ずっと超過側なので）作り直してもう一度実行する。
    for attempt in 0..3 {
        let base = fixture(&format!("guard-{attempt}"));
        let t = make_target(&base);
        let cfg = write_config(&base, &[(&t, "contents")]);
        // SAFETY: 引数なしの Win32 API。
        let before = unsafe { windows_sys_tick() } > 600_000;
        let o = antelux(&cfg, &[]);
        let after = unsafe { windows_sys_tick() } > 600_000;
        if before != after {
            continue;
        }
        if after {
            assert_eq!(code(&o), 2, "{}", stdout(&o));
            assert!(t.join("top.txt").exists());
        } else {
            assert_eq!(code(&o), 0, "{}", stdout(&o));
            assert!(names(&t).is_empty());
        }
        return;
    }
    panic!("3回続けて起動後600秒をまたいだ");
}

#[link(name = "kernel32")]
unsafe extern "system" {
    #[link_name = "GetTickCount64"]
    fn windows_sys_tick() -> u64;
}
