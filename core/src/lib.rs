//! Dustbunny core: rules, scanning, safe deletion. No UI dependencies.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

pub const DEFAULT_RULES: &str = include_str!("../../rules/default.toml");

// ---------------------------------------------------------------- types

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Tier {
    #[default]
    Safe,
    Caution,
    Never,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Kind {
    /// Delete every entry *inside* each listed path.
    #[default]
    Children,
    /// Find directories with one of `names` under `roots`, delete the whole dir.
    Named,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Rule {
    pub id: String,
    pub label: String,
    #[serde(default)]
    pub tier: Tier,
    #[serde(default)]
    pub default_checked: bool,
    #[serde(default)]
    pub kind: Kind,
    #[serde(default)]
    pub paths: Vec<String>,
    #[serde(default)]
    pub names: Vec<String>,
    #[serde(default)]
    pub roots: Vec<String>,
    #[serde(default)]
    pub note: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Item {
    pub path: PathBuf,
    pub bytes: u64,
    pub dir: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RuleResult {
    pub id: String,
    pub label: String,
    pub tier: Tier,
    pub checked: bool,
    pub note: String,
    pub bytes: u64,
    pub items: Vec<Item>,
    pub skipped: usize,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Report {
    pub scanned_at: u64,
    pub scope: String,
    pub rules: Vec<RuleResult>,
    pub skipped: usize,
}

impl Report {
    /// Bytes belonging to the rules the user opted into.
    pub fn cleanable(&self) -> u64 {
        self.rules.iter().filter(|r| r.checked).map(|r| r.bytes).sum()
    }

    pub fn checked_items(&self) -> Vec<Item> {
        self.rules
            .iter()
            .filter(|r| r.checked)
            .flat_map(|r| r.items.iter().cloned())
            .collect()
    }
}

// ---------------------------------------------------------------- rules

#[derive(Deserialize)]
struct RulesFile {
    rule: Vec<Rule>,
}

pub fn parse_rules(text: &str) -> Result<Vec<Rule>, String> {
    let f: RulesFile = toml::from_str(text).map_err(|e| e.to_string())?;
    Ok(f.rule)
}

/// Default rules, plus `%LOCALAPPDATA%\Dustbunny\rules.toml` if the user added one.
pub fn load_rules() -> Vec<Rule> {
    let mut rules = parse_rules(DEFAULT_RULES).unwrap_or_default();
    if let Some(extra) = data_dir().map(|d| d.join("rules.toml")).filter(|p| p.exists())
        && let Ok(text) = std::fs::read_to_string(extra)
        && let Ok(mut more) = parse_rules(&text)
    {
        rules.append(&mut more);
    }
    rules
}

pub fn data_dir() -> Option<PathBuf> {
    dirs::data_local_dir().map(|d| d.join("Dustbunny"))
}

// ---------------------------------------------------------------- paths

/// Expand `%VAR%` sequences. Returns None if a variable is unset.
fn expand_env(s: &str) -> Option<String> {
    let mut out = String::new();
    let mut rest = s;
    while let Some(i) = rest.find('%') {
        out.push_str(&rest[..i]);
        let after = &rest[i + 1..];
        let j = after.find('%')?;
        out.push_str(&std::env::var(&after[..j]).ok()?);
        rest = &after[j + 1..];
    }
    out.push_str(rest);
    Some(out)
}

fn wildcard_match(pat: &str, name: &str) -> bool {
    match pat.split_once('*') {
        None => pat.eq_ignore_ascii_case(name),
        Some((head, tail)) => {
            if !name.to_ascii_lowercase().starts_with(&head.to_ascii_lowercase()) {
                return false;
            }
            if tail.is_empty() {
                return true;
            }
            let name = &name[head.len().min(name.len())..];
            name.to_ascii_lowercase().ends_with(&tail.to_ascii_lowercase())
        }
    }
}

/// Single-level `*` glob over path components.
fn expand_glob(p: &Path) -> Vec<PathBuf> {
    let mut cur = vec![PathBuf::new()];
    for comp in p.components() {
        let s = comp.as_os_str().to_string_lossy().into_owned();
        let mut next = Vec::new();
        for base in &cur {
            if s.contains('*') {
                let parent = if base.as_os_str().is_empty() { Path::new(".") } else { base };
                if let Ok(rd) = std::fs::read_dir(parent) {
                    for e in rd.flatten() {
                        if wildcard_match(&s, &e.file_name().to_string_lossy()) {
                            next.push(e.path());
                        }
                    }
                }
            } else {
                next.push(base.join(comp.as_os_str()));
            }
        }
        cur = next;
        if cur.is_empty() {
            return cur;
        }
    }
    cur
}

fn resolve(s: &str) -> Vec<PathBuf> {
    expand_env(s).map(|e| expand_glob(Path::new(&e))).unwrap_or_default()
}

/// Paths we refuse to touch even if a rule somehow matches them.
pub fn is_forbidden(p: &Path) -> bool {
    const WIN_ALLOWED: [&str; 2] = [
        "c:\\windows\\temp",
        "c:\\windows\\softwaredistribution\\download",
    ];
    let s = p.to_string_lossy().to_ascii_lowercase();
    if s.starts_with("c:\\windows") {
        return !WIN_ALLOWED.iter().any(|a| s.starts_with(a));
    }
    if s.starts_with("c:\\program files") || s.starts_with("c:\\programdata\\microsoft") {
        return true;
    }
    let Some(home) = dirs::home_dir() else { return false };
    let home = home.to_string_lossy().to_ascii_lowercase();
    ["\\documents", "\\desktop", "\\pictures", "\\videos", "\\music", "\\onedrive"]
        .iter()
        .any(|f| s.starts_with(&format!("{home}{f}")))
}

// ---------------------------------------------------------------- scan

/// Recursive size of a directory. Logical length, so treat as an estimate.
/// Plain `std::fs::read_dir` recursion: std converts long paths to `\\?\` form,
/// which `jwalk` does not, so deep `node_modules` trees were silently missed.
/// ponytail: single-threaded. Add parallelism only if a full-drive scan is slow.
fn walk_sum(dir: &Path, progress: &AtomicU64, cancel: &AtomicBool, bytes: &mut u64, skipped: &mut usize) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        *skipped += 1;
        return;
    };
    for e in rd {
        if cancel.load(Ordering::Relaxed) {
            return;
        }
        let Ok(e) = e else {
            *skipped += 1;
            continue;
        };
        progress.fetch_add(1, Ordering::Relaxed);
        // `DirEntry::metadata` reuses the data the directory scan already returned;
        // `fs::symlink_metadata` would be one extra syscall per file (917k on this
        // machine's temp tree). It does not follow symlinks, which is what we want.
        let Ok(md) = e.metadata() else {
            *skipped += 1;
            continue;
        };
        if md.file_type().is_symlink() {
            continue; // junctions/reparse points: never descend, never count
        }
        if md.is_dir() {
            walk_sum(&e.path(), progress, cancel, bytes, skipped);
        } else {
            *bytes += md.len();
        }
    }
}

fn measure(dir: &Path, progress: &AtomicU64, cancel: &AtomicBool) -> (u64, usize) {
    let (mut bytes, mut skipped) = (0u64, 0usize);
    if dir.is_dir() {
        walk_sum(dir, progress, cancel, &mut bytes, &mut skipped);
    }
    (bytes, skipped)
}

fn children_items(dir: &Path, progress: &AtomicU64, cancel: &AtomicBool) -> (u64, usize, Vec<Item>) {
    let mut bytes = 0;
    let mut skipped = 0;
    let mut items = Vec::new();
    let Ok(rd) = std::fs::read_dir(dir) else { return (0, 1, items) };
    for e in rd {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        let Ok(e) = e else {
            skipped += 1;
            continue;
        };
        let path = e.path();
        let Ok(md) = std::fs::symlink_metadata(&path) else {
            skipped += 1;
            continue;
        };
        if md.file_type().is_symlink() {
            continue;
        }
        let (b, s) = if md.is_dir() {
            measure(&path, progress, cancel)
        } else {
            (md.len(), 0)
        };
        skipped += s;
        if is_forbidden(&path) {
            continue;
        }
        bytes += b;
        items.push(Item { path, bytes: b, dir: md.is_dir() });
    }
    (bytes, skipped, items)
}

/// Find directories named in `names` under `roots`, without descending into them.
fn find_named(roots: &[PathBuf], names: &[String], progress: &AtomicU64, cancel: &AtomicBool) -> Vec<PathBuf> {
    let names: Vec<String> = names.iter().map(|n| n.to_ascii_lowercase()).collect();
    let mut found = Vec::new();
    for root in roots {
        if !root.exists() {
            continue;
        }
        seek(root, &names, &mut found, progress, cancel);
    }
    found
}

fn seek(dir: &Path, names: &[String], found: &mut Vec<PathBuf>, progress: &AtomicU64, cancel: &AtomicBool) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        if cancel.load(Ordering::Relaxed) {
            return;
        }
        progress.fetch_add(1, Ordering::Relaxed);
        let Ok(md) = e.metadata() else { continue };
        if md.file_type().is_symlink() || !md.is_dir() {
            continue;
        }
        if names.contains(&e.file_name().to_string_lossy().to_ascii_lowercase()) {
            found.push(e.path()); // matched: do not descend
        } else {
            seek(&e.path(), names, found, progress, cancel);
        }
    }
}

/// Scan every rule. `scope` overrides named-rule roots (e.g. all drives).
pub fn scan(rules: &[Rule], scope: &[PathBuf], progress: &AtomicU64, cancel: &AtomicBool) -> Report {
    let mut out = Report {
        scanned_at: now(),
        scope: String::new(),
        rules: Vec::new(),
        skipped: 0,
    };
    for rule in rules {
        let mut res = RuleResult {
            id: rule.id.clone(),
            label: rule.label.clone(),
            tier: rule.tier,
            checked: rule.default_checked,
            note: rule.note.clone(),
            bytes: 0,
            items: Vec::new(),
            skipped: 0,
        };
        match rule.kind {
            Kind::Children => {
                for target in rule.paths.iter().flat_map(|p| resolve(p)) {
                    if !target.is_dir() || is_forbidden(&target) {
                        continue;
                    }
                    let (b, s, items) = children_items(&target, progress, cancel);
                    res.bytes += b;
                    res.skipped += s;
                    res.items.extend(items);
                }
            }
            Kind::Named => {
                let mut roots: Vec<PathBuf> =
                    rule.roots.iter().flat_map(|p| resolve(p)).collect();
                if !scope.is_empty() {
                    roots = scope.to_vec();
                }
                for dir in find_named(&roots, &rule.names, progress, cancel) {
                    if is_forbidden(&dir) {
                        continue;
                    }
                    let (b, s) = measure(&dir, progress, cancel);
                    res.bytes += b;
                    res.skipped += s;
                    res.items.push(Item { path: dir, bytes: b, dir: true });
                }
            }
        }
        out.skipped += res.skipped;
        out.rules.push(res);
        if cancel.load(Ordering::Relaxed) {
            break;
        }
    }
    out
}

// ---------------------------------------------------------------- clean

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BatchLog {
    pub created: u64,
    pub permanent: bool,
    pub removed: Vec<PathBuf>,
    pub bytes: u64,
    pub failed: Vec<String>,
}

impl BatchLog {
    pub fn path(&self) -> Option<PathBuf> {
        data_dir().map(|d| d.join("batches").join(format!("{}.json", self.created)))
    }
}

/// Move items to the Recycle Bin (or delete outright when `permanent`).
/// Never aborts: a locked or vanished file is recorded and skipped.
pub fn clean(items: &[Item], permanent: bool) -> BatchLog {
    let mut log = BatchLog {
        created: now(),
        permanent,
        removed: Vec::new(),
        bytes: 0,
        failed: Vec::new(),
    };
    for item in items {
        if is_forbidden(&item.path) {
            log.failed.push(format!("refused: {}", item.path.display()));
            continue;
        }
        if !item.path.exists() {
            log.failed.push(format!("gone: {}", item.path.display()));
            continue;
        }
        let r: Result<(), String> = if permanent {
            let inner = if item.dir {
                std::fs::remove_dir_all(&item.path)
            } else {
                std::fs::remove_file(&item.path)
            };
            inner.map_err(|e| e.to_string())
        } else {
            trash::delete(&item.path).map_err(|e| e.to_string())
        };
        match r {
            Ok(()) => {
                log.removed.push(item.path.clone());
                log.bytes += item.bytes;
            }
            Err(e) => log.failed.push(format!("{}: {}", item.path.display(), e)),
        }
    }
    save_batch(&log);
    log
}

pub fn save_batch(log: &BatchLog) {
    let Some(p) = log.path() else { return };
    if let Some(dir) = p.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Ok(text) = serde_json::to_string_pretty(log) {
        let _ = std::fs::write(p, text);
    }
}

pub fn last_batch() -> Option<BatchLog> {
    let dir = data_dir()?.join("batches");
    let mut newest: Option<(u64, PathBuf)> = None;
    for e in std::fs::read_dir(dir).ok()?.flatten() {
        let stem = e.path().file_stem()?.to_string_lossy().into_owned();
        let ts = stem.parse::<u64>().ok()?;
        if newest.as_ref().map(|n| ts > n.0).unwrap_or(true) {
            newest = Some((ts, e.path()));
        }
    }
    serde_json::from_str(&std::fs::read_to_string(newest?.1).ok()?).ok()
}

// ---------------------------------------------------------------- cache

pub fn save_report(r: &Report) {
    let Some(dir) = data_dir() else { return };
    let _ = std::fs::create_dir_all(&dir);
    if let Ok(text) = serde_json::to_string(r) {
        let _ = std::fs::write(dir.join("scan.json"), text);
    }
}

pub fn load_report() -> Option<Report> {
    serde_json::from_str(&std::fs::read_to_string(data_dir()?.join("scan.json")).ok()?).ok()
}

pub fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

// ---------------------------------------------------------------- tests

#[cfg(test)]
mod tests {
    use super::*;

    fn unique(tag: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        std::env::temp_dir().join(format!("dustbunny-{tag}-{nanos}"))
    }

    fn fixture() -> PathBuf {
        let base = unique("fixture");
        std::fs::create_dir_all(base.join("a/b/c")).unwrap();
        std::fs::write(base.join("one.tmp"), vec![0u8; 100]).unwrap();
        std::fs::write(base.join("a/two.tmp"), vec![0u8; 200]).unwrap();
        std::fs::write(base.join("empty.tmp"), []).unwrap();
        // >260 chars
        let mut deep = base.join("a");
        for _ in 0..20 {
            deep = deep.join("0123456789abcdef0123456789abcdef");
        }
        std::fs::create_dir_all(&deep).unwrap();
        std::fs::write(deep.join("deep.bin"), vec![0u8; 40]).unwrap();
        base
    }

    #[test]
    fn measures_nested_tree_including_long_paths() {
        let base = fixture();
        let (bytes, skipped) = measure(&base, &AtomicU64::new(0), &AtomicBool::new(false));
        assert_eq!(bytes, 340, "100 + 200 + 0 + 40 bytes");
        assert_eq!(skipped, 0, "unreadable entries in a tree we just created");
        std::fs::remove_dir_all(&base).ok();
    }

    #[test]
    fn children_rule_counts_and_lists() {
        let base = fixture();
        let rule = Rule {
            id: "t".into(),
            label: "t".into(),
            tier: Tier::Safe,
            default_checked: true,
            kind: Kind::Children,
            paths: vec![base.to_string_lossy().into_owned()],
            names: vec![],
            roots: vec![],
            note: String::new(),
        };
        let r = scan(&[rule], &[], &AtomicU64::new(0), &AtomicBool::new(false));
        assert_eq!(r.cleanable(), 340);
        assert_eq!(r.rules[0].items.len(), 3, "one.tmp, empty.tmp, a/");
        std::fs::remove_dir_all(&base).ok();
    }

    #[test]
    fn forbidden_paths_are_refused() {
        assert!(is_forbidden(Path::new("C:\\Windows\\System32\\drivers\\etc\\hosts")));
        assert!(is_forbidden(Path::new("C:\\Program Files\\x")));
        assert!(!is_forbidden(Path::new("C:\\Windows\\Temp\\x.tmp")));
        assert!(!is_forbidden(Path::new("C:\\Windows\\SoftwareDistribution\\Download\\f.cab")));
    }

    #[test]
    fn trash_moves_file_and_logs_batch() {
        let base = unique("trash");
        std::fs::create_dir_all(&base).unwrap();
        let f = base.join("junk.tmp");
        std::fs::write(&f, b"x").unwrap();
        let item = Item { path: f.clone(), bytes: 1, dir: false };
        let log = clean(&[item], false);
        assert_eq!(log.removed.len(), 1, "failed: {:?}", log.failed);
        assert!(!f.exists());
        assert!(last_batch().is_some());
        std::fs::remove_dir_all(&base).ok();
    }

    #[test]
    fn default_rules_parse() {
        let rules = parse_rules(DEFAULT_RULES).expect("default.toml parses");
        assert!(rules.iter().any(|r| r.id == "windows-temp"));
        assert!(rules.iter().any(|r| r.tier == Tier::Caution && !r.default_checked));
    }

    #[test]
    fn glob_and_env_expand() {
        assert_eq!(expand_env("%FOO%\\bar").is_none() && true, true);
        let ok = expand_env("%TEMP%").unwrap();
        assert!(ok.len() > 3);
        let dir = std::env::temp_dir().join(format!("g{}", now()));
        std::fs::create_dir_all(dir.join("p1")).unwrap();
        std::fs::create_dir_all(dir.join("p2")).unwrap();
        let m = expand_glob(&dir.join("p*"));
        assert_eq!(m.len(), 2);
        std::fs::remove_dir_all(&dir).ok();
    }
}
