//! 対象パスの検証。削除の前に必ず通す。
//! `check_pure` は文字列だけで決まる。`Protected` の構築は、実体のパスの解決と列挙でファイルシステムを見る。

use crate::pin::{self, OpenError, Pinned};
use crate::sys;
use std::fs;
use std::path::{Component, Path, PathBuf, Prefix};

/// 正規化したパス（小文字のドライブ名 `c:` と、小文字の各要素）。
type Norm = Vec<String>;

/// 触ってはいけないフォルダーの一覧。
pub struct Protected {
    /// そのものも祖先も、配下も拒否する（Windows・Program Files）。
    tree: Vec<Norm>,
    /// そのものと祖先だけを拒否する（ProgramData・Users・プロファイル・実行ファイルのフォルダー）。
    node: Vec<Norm>,
    /// 保護対象の起点を取得できなかった理由。あれば全対象を拒否する。
    deny_all: Option<String>,
    /// 保護対象の配下でも、そのものだけは許可するフォルダー（完全一致）。
    exempt: Vec<Norm>,
    /// 例外の起点の Windows フォルダー（tree のうち、例外で判定を飛ばす対象）。
    windows: Vec<Norm>,
}

/// 検証後の対象の状態。
#[derive(Debug, PartialEq, Eq)]
pub enum Found {
    Missing,
    Dir,
}

/// パスを正規化する。ドライブ文字付きの絶対パス以外・`..`・`.` を含むものは理由を返す。
fn normalize(path: &Path) -> Result<Norm, String> {
    let mut out = Norm::new();
    let mut rooted = false;
    for c in path.components() {
        match c {
            Component::Prefix(p) => match p.kind() {
                Prefix::Disk(d) | Prefix::VerbatimDisk(d) => {
                    out.push(format!("{}:", (d as char).to_ascii_lowercase()));
                }
                _ => return Err("ドライブ文字付きの絶対パスではありません".to_string()),
            },
            Component::RootDir => rooted = true,
            Component::ParentDir | Component::CurDir => {
                return Err("`.` または `..` を含みます".to_string());
            }
            Component::Normal(s) => {
                let s = s.to_string_lossy().to_lowercase();
                if s == ".." || s == "." {
                    return Err("`.` または `..` を含みます".to_string());
                }
                // Win32 は末尾の `.`・空白を無視するため、検証と実行で別のパスを指しかねない。
                if s.ends_with('.') || s.ends_with(' ') {
                    return Err("末尾が `.` または空白の要素を含みます".to_string());
                }
                out.push(s);
            }
        }
    }
    if out.is_empty() || !out[0].ends_with(':') || !rooted {
        return Err("ドライブ文字付きの絶対パスではありません".to_string());
    }
    Ok(out)
}

/// `base` が `p` と同じか、その祖先か。
fn is_prefix(base: &[String], p: &[String]) -> bool {
    p.len() >= base.len() && p[..base.len()] == *base
}

impl Protected {
    /// 与えたパスを保護対象にする。実在するものは実体のパスも加える。
    pub fn new(tree: &[PathBuf], node: &[PathBuf]) -> Protected {
        Protected {
            tree: Self::collect(tree),
            node: Self::collect(node),
            deny_all: None,
            exempt: Vec::new(),
            windows: Vec::new(),
        }
    }

    /// すべての対象を拒否する保護対象（起点を取得できなかったときの安全側）。
    pub fn denying(reason: String) -> Protected {
        Protected {
            tree: Vec::new(),
            node: Vec::new(),
            deny_all: Some(reason),
            exempt: Vec::new(),
            windows: Vec::new(),
        }
    }

    fn collect(paths: &[PathBuf]) -> Vec<Norm> {
        let mut out = Vec::new();
        for p in paths {
            out.extend(normalize(p).ok());
            if let Some(n) = fs::canonicalize(p).ok().and_then(|c| normalize(&c).ok()) {
                out.push(n);
            }
        }
        out
    }

    /// 実行環境の保護対象。SYSTEM で動くため、ユーザー別の環境変数には頼らない。
    /// 起点は環境変数ではなく Win32 API から取る（環境変数を変えて保護を外せないようにするため）。
    /// 取得に失敗したときは、安全側として全対象を拒否する。
    pub fn from_system(exe_dir: &Path) -> Protected {
        let f = match sys::system_folders() {
            Ok(f) => f,
            Err(e) => return Protected::denying(e),
        };
        // 起点が正規化できないと保護から漏れるため、安全側として全対象を拒否する。
        let origins = [
            ("Windows フォルダー", &f.windows),
            ("Program Files", &f.program_files),
            ("Program Files (x86)", &f.program_files_x86),
            ("ProgramData", &f.program_data),
            ("Users フォルダー", &f.users),
            ("実行ファイルのフォルダー", &exe_dir.to_path_buf()),
        ];
        for (name, p) in origins {
            if let Err(e) = normalize(p) {
                return Protected::denying(format!("{name}を正規化できません: {e}"));
            }
        }
        let rd = match fs::read_dir(&f.users) {
            Ok(rd) => rd,
            Err(e) => {
                return Protected::denying(format!("Users フォルダーを列挙できません: {e}"));
            }
        };
        let tree = vec![f.windows, f.program_files, f.program_files_x86];
        let mut node = vec![f.program_data, f.users.clone(), exe_dir.to_path_buf()];
        // 列挙の途中で読めないエントリーは飛ばして続ける（壊れた1件で掃除全体を止めない。本人の決定）。
        node.extend(rd.flatten().map(|e| e.path()));
        let windows = tree[0].clone();
        Protected::new(&tree, &node).with_windows_exceptions(&windows)
    }

    /// Windows フォルダー直下の `EXEMPT_UNDER_WINDOWS` の各フォルダー「そのもの」だけを許可する例外を足す。
    /// 設定や環境変数では増やせない（定数の一覧だけ）。配下・ほかの配下・Windows フォルダー自身と祖先は拒否のまま。
    pub fn with_windows_exceptions(mut self, windows: &Path) -> Protected {
        let mut bases = Self::collect(&[windows.to_path_buf()]);
        bases.dedup();
        for base in bases {
            self.windows.push(base.clone());
            for name in EXEMPT_UNDER_WINDOWS {
                let mut n = base.clone();
                n.push(name.to_string());
                self.exempt.push(n);
            }
        }
        self
    }
}

/// 本人の決定で、Windows フォルダー直下のうち「そのもの」だけ消せるフォルダー（小文字）。
const EXEMPT_UNDER_WINDOWS: [&str; 3] = ["prefetch", "softwaredistribution", "temp"];

/// 文字列だけで決まる検証。通ればパスの正規化形を返す。
pub fn check_pure(path: &Path, prot: &Protected) -> Result<Norm, String> {
    if let Some(reason) = &prot.deny_all {
        return Err(format!("保護対象を取得できないため拒否します: {reason}"));
    }
    let n = normalize(path)?;
    if n.len() < 2 {
        return Err("ドライブのルートです".to_string());
    }
    // 例外のフォルダー「そのもの」だけは、Windows フォルダー配下の拒否を免れる（完全一致のみ）。
    // 免れるのは Windows フォルダーを起点にした tree の判定だけで、Program Files 側の判定は例外でも通す。
    let exempt = prot.exempt.contains(&n);
    for t in &prot.tree {
        if exempt && prot.windows.contains(t) {
            continue;
        }
        if is_prefix(&n, t) || is_prefix(t, &n) {
            return Err("保護されたフォルダーそのもの・祖先・配下です".to_string());
        }
    }
    for t in &prot.node {
        if is_prefix(&n, t) {
            return Err("保護されたフォルダーそのもの・祖先です".to_string());
        }
    }
    Ok(n)
}

/// 対象を開いて固定し、ハンドルから得た実体のパスにも検証をかける。存在しなければ `None`（誤りではない）。
/// 返した `Pinned` を持っている間は、対象を差し替えられない。
pub fn open_checked(path: &Path, prot: &Protected) -> Result<Option<Pinned>, String> {
    check_pure(path, prot)?;
    let pin = match pin::open_dir(path) {
        Ok(p) => p,
        Err(OpenError::Missing) => return Ok(None),
        Err(OpenError::Rejected(e) | OpenError::Denied(e)) => return Err(e),
    };
    // 親のリンクや短い名前を解決した実体でも、保護対象でないことを確かめる。
    check_pure(&pin.real, prot).map_err(|e| format!("実体 {}: {e}", pin.real.display()))?;
    Ok(Some(pin))
}

/// 削除の前に通す検証（ハンドルはすぐ閉じる）。存在しなければ `Found::Missing`（誤りではない）。
pub fn validate(path: &Path, prot: &Protected) -> Result<Found, String> {
    Ok(match open_checked(path, prot)? {
        Some(_) => Found::Dir,
        None => Found::Missing,
    })
}
