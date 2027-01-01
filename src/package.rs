//! Bone package manager: `bone.toml` manifests, `bone.lock`, path and git
//! dependencies. Hand-rolled (no new crates): a small TOML subset parser and
//! a from-scratch SHA-256 for lockfile checksums.
//!
//! Conventions (see docs/package-manager.md):
//! - A package is a directory with `bone.toml`.
//! - Library entry point, in order: `src/lib.bone`, `lib.bone`,
//!   `src/main.bone`, `main.bone`.
//! - App entry point, in order: `[package] entry = "..."`, `src/main.bone`,
//!   `main.bone`.
//! - Dependency modules are namespaced `depname` / `depname.module`, so two
//!   packages can both have a `helper.bone` without colliding.
//! - There is no registry yet: `name = "1.0"` is a clear error, not a fetch.

use crate::diag::{BResult, Diagnostic, Span};
use crate::loader::DepRoot;
use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};
use std::process::Command;

pub const EDITION: &str = "2027";
pub const MANIFEST: &str = "bone.toml";
pub const LOCKFILE: &str = "bone.lock";

fn err_at(file: &Path, line: u32, code: &'static str, msg: impl Into<String>) -> Diagnostic {
    Diagnostic::new(Span::new(&file.display().to_string(), line.max(1), 1), code, msg)
}
fn err(code: &'static str, msg: impl Into<String>) -> Diagnostic {
    Diagnostic::new(Span::dummy(), code, msg)
}

// ---------------------------------------------------------------- manifest

#[derive(Clone, Debug, PartialEq)]
pub enum Dependency {
    Path { path: String },
    Git { url: String, rev: Option<String>, tag: Option<String>, branch: Option<String> },
    /// `name = "1.0"` — parsed so the error can be honest: no registry yet.
    VersionOnly { version: String },
}

impl Dependency {
    pub fn to_toml(&self) -> String {
        match self {
            Dependency::Path { path } => format!("{{ path = {} }}", quote(path)),
            Dependency::Git { url, rev, tag, branch } => {
                let mut parts = vec![format!("git = {}", quote(url))];
                if let Some(r) = rev { parts.push(format!("rev = {}", quote(r))); }
                if let Some(t) = tag { parts.push(format!("tag = {}", quote(t))); }
                if let Some(b) = branch { parts.push(format!("branch = {}", quote(b))); }
                format!("{{ {} }}", parts.join(", "))
            }
            Dependency::VersionOnly { version } => quote(version),
        }
    }
    fn describe(&self) -> String {
        match self {
            Dependency::Path { path } => format!("path {}", path),
            Dependency::Git { url, rev, tag, branch } => {
                let r = rev.as_deref().map(|s| format!(" rev {}", s))
                    .or_else(|| tag.as_deref().map(|s| format!(" tag {}", s)))
                    .or_else(|| branch.as_deref().map(|s| format!(" branch {}", s)))
                    .unwrap_or_default();
                format!("git {}{}", url, r)
            }
            Dependency::VersionOnly { version } => format!("version {}", version),
        }
    }
}

#[derive(Clone, Debug)]
pub struct Manifest {
    pub name: String,
    pub version: String,
    #[allow(dead_code)] // validated at parse time; reserved for edition-gated syntax
    pub edition: String,
    pub entry: Option<String>,
    pub dependencies: BTreeMap<String, Dependency>,
    /// Directory containing bone.toml.
    pub dir: PathBuf,
}

pub fn valid_package_name(name: &str) -> bool {
    let mut chars = name.chars();
    match chars.next() {
        Some(c) if c.is_ascii_alphabetic() || c == '_' => {}
        _ => return false,
    }
    name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn quote(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            _ => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Strip a `#` comment that is outside a string.
fn strip_comment(line: &str) -> &str {
    let mut in_str = false;
    let mut escaped = false;
    for (i, c) in line.char_indices() {
        if escaped { escaped = false; continue; }
        match c {
            '\\' if in_str => escaped = true,
            '"' => in_str = !in_str,
            '#' if !in_str => return &line[..i],
            _ => {}
        }
    }
    line
}

/// Parse a `"..."` string at the start of `s`; returns (value, rest).
fn parse_string<'a>(s: &'a str, file: &Path, line: u32) -> BResult<(String, &'a str)> {
    let s = s.trim_start();
    if !s.starts_with('"') {
        return Err(err_at(file, line, "E7001", format!("expected a quoted string, got `{}`", s.trim())));
    }
    let mut out = String::new();
    let mut chars = s[1..].char_indices();
    while let Some((i, c)) = chars.next() {
        match c {
            '"' => return Ok((out, &s[1 + i + 1..])),
            '\\' => match chars.next() {
                Some((_, 'n')) => out.push('\n'),
                Some((_, 't')) => out.push('\t'),
                Some((_, '"')) => out.push('"'),
                Some((_, '\\')) => out.push('\\'),
                Some((_, other)) => {
                    return Err(err_at(file, line, "E7001", format!("unknown escape `\\{}` in string", other)))
                }
                None => break,
            },
            _ => out.push(c),
        }
    }
    Err(err_at(file, line, "E7001", "unterminated string"))
}

fn parse_inline_table(s: &str, file: &Path, line: u32) -> BResult<BTreeMap<String, String>> {
    let s = s.trim();
    let inner = s.strip_prefix('{').and_then(|t| t.strip_suffix('}')).ok_or_else(|| {
        err_at(file, line, "E7001", format!("expected `{{ key = \"value\", ... }}`, got `{}`", s))
    })?;
    let mut map = BTreeMap::new();
    let mut rest = inner.trim();
    while !rest.is_empty() {
        let eq = rest.find('=').ok_or_else(|| err_at(file, line, "E7001", format!("expected `key = \"value\"` in `{}`", rest)))?;
        let key = rest[..eq].trim().to_string();
        if key.is_empty() || !key.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-') {
            return Err(err_at(file, line, "E7001", format!("invalid key `{}`", key)));
        }
        let (value, after) = parse_string(&rest[eq + 1..], file, line)?;
        if map.insert(key.clone(), value).is_some() {
            return Err(err_at(file, line, "E7001", format!("duplicate key `{}`", key)));
        }
        let after = after.trim_start();
        rest = match after.strip_prefix(',') {
            Some(r) => r.trim_start(),
            None if after.is_empty() => "",
            None => return Err(err_at(file, line, "E7001", format!("expected `,` between entries, got `{}`", after))),
        };
    }
    Ok(map)
}

pub fn parse_manifest(text: &str, dir: &Path) -> BResult<Manifest> {
    let file = dir.join(MANIFEST);
    let mut section = String::new();
    let mut name: Option<(String, u32)> = None;
    let mut version: Option<String> = None;
    let mut edition: Option<String> = None;
    let mut entry: Option<String> = None;
    let mut dependencies: BTreeMap<String, Dependency> = BTreeMap::new();
    let mut seen_package = false;

    for (idx, raw) in text.lines().enumerate() {
        let line_no = (idx + 1) as u32;
        let line = strip_comment(raw).trim();
        if line.is_empty() { continue; }
        if line.starts_with('[') {
            if line.starts_with("[[") || !line.ends_with(']') {
                return Err(err_at(&file, line_no, "E7001", format!("invalid section header `{}`", line)));
            }
            section = line[1..line.len() - 1].trim().to_string();
            match section.as_str() {
                "package" => seen_package = true,
                "dependencies" => {}
                other => {
                    return Err(err_at(&file, line_no, "E7001",
                        format!("unknown section [{}] (expected [package] or [dependencies])", other)))
                }
            }
            continue;
        }
        let eq = line.find('=').ok_or_else(|| {
            err_at(&file, line_no, "E7001", format!("expected `key = value`, got `{}`", line))
        })?;
        let key = line[..eq].trim().trim_matches('"').to_string();
        let value = line[eq + 1..].trim();
        if key.is_empty() {
            return Err(err_at(&file, line_no, "E7001", "missing key before `=`"));
        }
        match section.as_str() {
            "package" => {
                let (v, rest) = parse_string(value, &file, line_no)?;
                if !rest.trim().is_empty() {
                    return Err(err_at(&file, line_no, "E7001", format!("unexpected text after value: `{}`", rest.trim())));
                }
                let slot = match key.as_str() {
                    "name" => {
                        if name.is_some() {
                            return Err(err_at(&file, line_no, "E7001", "duplicate [package] key `name`"));
                        }
                        name = Some((v, line_no));
                        continue;
                    }
                    "version" => &mut version,
                    "edition" => &mut edition,
                    "entry" => &mut entry,
                    other => return Err(err_at(&file, line_no, "E7001",
                        format!("unknown [package] key `{}` (name, version, edition, entry)", other))),
                };
                if slot.is_some() {
                    return Err(err_at(&file, line_no, "E7001", format!("duplicate [package] key `{}`", key)));
                }
                *slot = Some(v);
            }
            "dependencies" => {
                if !valid_package_name(&key) {
                    return Err(err_at(&file, line_no, "E7002",
                        format!("invalid dependency name `{}` (letters, digits, `_`; must start with a letter or `_` so `import {}` works)", key, key.replace('-', "_")))
                        .hint("rename the dependency, e.g. use `_` instead of `-`"));
                }
                if dependencies.contains_key(&key) {
                    return Err(err_at(&file, line_no, "E7001", format!("duplicate dependency `{}`", key)));
                }
                let dep = if value.starts_with('"') {
                    let (v, rest) = parse_string(value, &file, line_no)?;
                    if !rest.trim().is_empty() {
                        return Err(err_at(&file, line_no, "E7001", format!("unexpected text after value: `{}`", rest.trim())));
                    }
                    Dependency::VersionOnly { version: v }
                } else {
                    let table = parse_inline_table(value, &file, line_no)?;
                    parse_dependency_table(&key, &table, &file, line_no)?
                };
                dependencies.insert(key, dep);
            }
            _ => {
                return Err(err_at(&file, line_no, "E7001",
                    format!("`{}` is outside any section (put it under [package] or [dependencies])", key)))
            }
        }
    }
    if !seen_package {
        return Err(err_at(&file, 1, "E7003", "manifest has no [package] section")
            .hint("add:\n[package]\nname = \"my_package\"\nversion = \"0.1.0\""));
    }
    let (name, name_line) = name.ok_or_else(|| {
        err_at(&file, 1, "E7003", "manifest [package] is missing `name`")
            .hint("add `name = \"my_package\"` under [package]")
    })?;
    if !valid_package_name(&name) {
        return Err(err_at(&file, name_line, "E7002",
            format!("invalid package name `{}` (letters, digits, `_`; must start with a letter or `_`)", name)));
    }
    let edition = edition.unwrap_or_else(|| EDITION.to_string());
    if edition != EDITION {
        return Err(err_at(&file, 1, "E7004",
            format!("unsupported edition `{}` (this Bone supports edition \"{}\")", edition, EDITION)));
    }
    Ok(Manifest {
        name,
        version: version.unwrap_or_else(|| "0.1.0".to_string()),
        edition,
        entry,
        dependencies,
        dir: dir.to_path_buf(),
    })
}

fn parse_dependency_table(name: &str, t: &BTreeMap<String, String>, file: &Path, line: u32) -> BResult<Dependency> {
    for k in t.keys() {
        if !matches!(k.as_str(), "path" | "git" | "rev" | "tag" | "branch" | "version") {
            return Err(err_at(file, line, "E7001",
                format!("unknown key `{}` for dependency `{}` (path, git, rev, tag, branch)", k, name)));
        }
    }
    let refs = ["rev", "tag", "branch"].iter().filter(|k| t.contains_key(**k)).count();
    if refs > 1 {
        return Err(err_at(file, line, "E7001",
            format!("dependency `{}` sets more than one of rev/tag/branch; pick one", name)));
    }
    match (t.get("path"), t.get("git")) {
        (Some(_), Some(_)) => Err(err_at(file, line, "E7001",
            format!("dependency `{}` sets both path and git; pick one", name))),
        (Some(p), None) => {
            if refs > 0 {
                return Err(err_at(file, line, "E7001",
                    format!("dependency `{}` is a path dependency; rev/tag/branch only apply to git", name)));
            }
            Ok(Dependency::Path { path: p.clone() })
        }
        (None, Some(url)) => Ok(Dependency::Git {
            url: url.clone(),
            rev: t.get("rev").cloned(),
            tag: t.get("tag").cloned(),
            branch: t.get("branch").cloned(),
        }),
        (None, None) => match t.get("version") {
            Some(v) => Ok(Dependency::VersionOnly { version: v.clone() }),
            None => Err(err_at(file, line, "E7001",
                format!("dependency `{}` needs `path = \"...\"` or `git = \"...\"`", name))),
        },
    }
}

pub fn read_manifest(dir: &Path) -> BResult<Manifest> {
    let file = dir.join(MANIFEST);
    let text = std::fs::read_to_string(&file).map_err(|e| {
        err_at(&file, 1, "E7005", format!("cannot read {}: {}", file.display(), e))
            .hint("run `bone init` to create a manifest here")
    })?;
    parse_manifest(&text, dir)
}

/// Walk up from `start` (a directory) looking for bone.toml.
pub fn find_manifest_dir(start: &Path) -> Option<PathBuf> {
    let mut cur: Option<PathBuf> = Some(
        start.canonicalize().unwrap_or_else(|_| start.to_path_buf()),
    );
    while let Some(d) = cur {
        if d.join(MANIFEST).is_file() { return Some(d); }
        cur = d.parent().map(|p| p.to_path_buf());
    }
    None
}

pub fn manifest_text(name: &str) -> String {
    format!(
        "[package]\nname = {}\nversion = \"0.1.0\"\nedition = \"{}\"\n\n[dependencies]\n",
        quote(name), EDITION
    )
}

/// App entry file for a manifest.
pub fn app_entry(m: &Manifest) -> BResult<PathBuf> {
    if let Some(entry) = &m.entry {
        let p = m.dir.join(entry);
        if p.is_file() { return Ok(p); }
        return Err(err_at(&m.dir.join(MANIFEST), 1, "E7006",
            format!("manifest entry `{}` does not exist ({})", entry, p.display())));
    }
    for cand in ["src/main.bone", "main.bone"] {
        let p = m.dir.join(cand);
        if p.is_file() { return Ok(p); }
    }
    Err(err_at(&m.dir.join(MANIFEST), 1, "E7006",
        format!("package `{}` has no entry file (expected src/main.bone or main.bone, or set `entry` in [package])", m.name)))
}

/// Library entry file inside a dependency directory.
fn lib_entry(dir: &Path, dep_name: &str) -> BResult<PathBuf> {
    for cand in ["src/lib.bone", "lib.bone", "src/main.bone", "main.bone"] {
        let p = dir.join(cand);
        if p.is_file() { return Ok(p); }
    }
    Err(err("E7006", format!(
        "dependency `{}` at {} has no library entry (expected src/lib.bone, lib.bone, src/main.bone, or main.bone)",
        dep_name, dir.display())))
}

// ---------------------------------------------------------------- resolution

#[derive(Clone, Debug)]
pub struct ResolvedPackage {
    pub name: String,
    pub version: String,
    /// Lockfile source string: `path+<rel>` or `git+<url>#<commit>`.
    pub source: String,
    pub is_git: bool,
    pub root: PathBuf,
    pub entry: PathBuf,
    pub checksum: String,
    pub dependencies: Vec<String>,
    /// Identity used for conflict detection.
    identity: String,
}

#[derive(Clone, Debug)]
pub struct Resolution {
    pub root: Manifest,
    pub packages: BTreeMap<String, ResolvedPackage>,
}

impl Resolution {
    pub fn dep_roots(&self) -> Vec<DepRoot> {
        self.packages.values().map(|p| DepRoot {
            name: p.name.clone(),
            root: p.root.clone(),
            entry: p.entry.clone(),
            dependencies: p.dependencies.clone(),
        }).collect()
    }
    pub fn root_dependencies(&self) -> Vec<String> {
        self.root.dependencies.keys().cloned().collect()
    }
}

pub fn cache_dir() -> PathBuf {
    if let Ok(v) = std::env::var("BONE_CACHE") {
        if !v.is_empty() { return PathBuf::from(v); }
    }
    if let Ok(home) = std::env::var("HOME") {
        if !home.is_empty() { return PathBuf::from(home).join(".cache").join("bone"); }
    }
    std::env::temp_dir().join("bone-cache")
}

fn run_git(args: &[&str], cwd: Option<&Path>) -> BResult<String> {
    let mut cmd = Command::new("git");
    cmd.args(args);
    if let Some(d) = cwd { cmd.current_dir(d); }
    let out = cmd.output().map_err(|e| {
        err("E7007", format!("cannot run `git` ({}); git dependencies need git installed", e))
    })?;
    if !out.status.success() {
        return Err(err("E7007", format!(
            "`git {}` failed: {}", args.join(" "),
            String::from_utf8_lossy(&out.stderr).trim())));
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

/// Clone/fetch a git dependency into the cache and check out the requested
/// ref. Returns (checkout dir, resolved commit hash).
fn fetch_git(name: &str, url: &str, rev: &Option<String>, tag: &Option<String>, branch: &Option<String>)
    -> BResult<(PathBuf, String)>
{
    // Reject option-like values so a manifest cannot smuggle git flags
    // (e.g. --upload-pack=...) through the URL or ref fields.
    for (what, v) in [("git url", Some(url)), ("rev", rev.as_deref()),
                      ("tag", tag.as_deref()), ("branch", branch.as_deref())] {
        if let Some(v) = v {
            if v.starts_with('-') || v.contains(char::is_whitespace) {
                return Err(err("E7007", format!(
                    "invalid {} `{}` for dependency `{}`: must not start with '-' or contain whitespace",
                    what, v, name)));
            }
        }
    }
    let hash = &sha256_hex(url.as_bytes())[..16];
    let dir = cache_dir().join("git").join(format!("{}-{}", name, hash));
    if dir.join(".git").exists() {
        // Best-effort fetch: a cached checkout of an exact rev still works
        // offline. A fresh clone below is a hard error instead.
        let _ = run_git(&["fetch", "--tags", "origin"], Some(&dir));
    } else {
        if let Some(parent) = dir.parent() {
            std::fs::create_dir_all(parent).map_err(|e| err("E7007", e.to_string()))?;
        }
        if dir.exists() { let _ = std::fs::remove_dir_all(&dir); }
        run_git(&["clone", "--quiet", url, &dir.display().to_string()], None)
            .map_err(|e| err("E7007", format!("cannot clone dependency `{}` from {}: {}", name, url, e.message)))?;
    }
    let target = if let Some(r) = rev {
        r.clone()
    } else if let Some(t) = tag {
        t.clone()
    } else if let Some(b) = branch {
        format!("origin/{}", b)
    } else {
        "origin/HEAD".to_string()
    };
    if run_git(&["checkout", "--quiet", "--detach", &target], Some(&dir)).is_err() {
        // Fallbacks: local branch name, then plain HEAD for default.
        let fallback = branch.clone().unwrap_or_else(|| "HEAD".to_string());
        run_git(&["checkout", "--quiet", "--detach", &fallback], Some(&dir)).map_err(|e| {
            err("E7007", format!("dependency `{}`: cannot check out `{}` from {}: {}", name, target, url, e.message))
        })?;
    }
    let commit = run_git(&["rev-parse", "HEAD"], Some(&dir))?;
    Ok((dir, commit))
}

/// Relative path from `from` to `to` (both canonical), for stable lockfiles.
fn relative_path(from: &Path, to: &Path) -> PathBuf {
    let from_c: Vec<Component> = from.components().collect();
    let to_c: Vec<Component> = to.components().collect();
    let mut i = 0;
    while i < from_c.len() && i < to_c.len() && from_c[i] == to_c[i] { i += 1; }
    let mut out = PathBuf::new();
    for _ in i..from_c.len() { out.push(".."); }
    for c in &to_c[i..] { out.push(c.as_os_str()); }
    if out.as_os_str().is_empty() { out.push("."); }
    out
}

/// SHA-256 over every .bone file + bone.toml under `root` (sorted, skipping
/// .git/target), hashing `relpath\0len\0contents` per file.
pub fn checksum_dir(root: &Path) -> BResult<String> {
    let mut files: Vec<PathBuf> = Vec::new();
    collect_source_files(root, root, &mut files);
    files.sort();
    let mut hasher = Sha256::new();
    for f in &files {
        let rel = f.strip_prefix(root).unwrap_or(f).display().to_string().replace('\\', "/");
        let bytes = std::fs::read(f).map_err(|e| err("E7008", format!("cannot read {}: {}", f.display(), e)))?;
        hasher.update(rel.as_bytes());
        hasher.update(&[0]);
        hasher.update(bytes.len().to_string().as_bytes());
        hasher.update(&[0]);
        hasher.update(&bytes);
    }
    Ok(format!("sha256:{}", hex(&hasher.finish())))
}

fn collect_source_files(dir: &Path, root: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for e in entries.flatten() {
        let p = e.path();
        let fname = e.file_name().to_string_lossy().to_string();
        if p.is_dir() {
            if fname == ".git" || fname == "target" { continue; }
            collect_source_files(&p, root, out);
        } else if fname.ends_with(".bone") || (fname == MANIFEST && dir == root) {
            out.push(p);
        }
    }
}

struct Resolver {
    root_dir: PathBuf,
    packages: BTreeMap<String, ResolvedPackage>,
}

impl Resolver {
    fn resolve_deps(&mut self, owner: &str, owner_dir: &Path, deps: &BTreeMap<String, Dependency>, stack: &mut Vec<String>)
        -> BResult<Vec<String>>
    {
        let mut names = Vec::new();
        for (name, dep) in deps {
            self.resolve_one(owner, owner_dir, name, dep, stack)?;
            names.push(name.clone());
        }
        Ok(names)
    }

    fn resolve_one(&mut self, owner: &str, owner_dir: &Path, name: &str, dep: &Dependency, stack: &mut Vec<String>)
        -> BResult<()>
    {
        if stack.iter().any(|n| n == name) {
            let mut cycle = stack.clone();
            cycle.push(name.to_string());
            return Err(err("E7009", format!("dependency cycle: {}", cycle.join(" -> ")))
                .hint("break the cycle: move the shared code into a third package"));
        }
        // Locate the dependency directory (fetching git deps into cache).
        let (dir, source, is_git, identity) = match dep {
            Dependency::VersionOnly { version } => {
                return Err(err("E7010", format!(
                    "dependency `{}` = \"{}\": Bone has no package registry yet, so version-only dependencies cannot be fetched",
                    name, version))
                    .hint(format!("use a path or git dependency instead, e.g. {} = {{ path = \"../{}\" }} or {} = {{ git = \"https://...\" }}", name, name, name)));
            }
            Dependency::Path { path } => {
                let joined = owner_dir.join(path);
                let canon = joined.canonicalize().map_err(|_| {
                    err("E7011", format!(
                        "dependency `{}` of `{}` not found: {} (path = \"{}\")",
                        name, owner, joined.display(), path))
                        .hint("check the path in bone.toml, relative to the manifest")
                })?;
                if !canon.is_dir() {
                    return Err(err("E7011", format!("dependency `{}` path {} is not a directory", name, canon.display())));
                }
                let rel = relative_path(&self.root_dir, &canon);
                (canon.clone(), format!("path+{}", rel.display()), false,
                 format!("path:{}", canon.display()))
            }
            Dependency::Git { url, rev, tag, branch } => {
                let (dir, commit) = fetch_git(name, url, rev, tag, branch)?;
                let canon = dir.canonicalize().unwrap_or(dir);
                (canon, format!("git+{}#{}", url, commit), true,
                 format!("git:{}#{}", url, commit))
            }
        };
        // Conflict / already resolved?
        if let Some(existing) = self.packages.get(name) {
            if existing.identity != identity {
                return Err(err("E7012", format!(
                    "dependency conflict for `{}`: `{}` needs {} but it is already resolved as {} ({})",
                    name, owner, dep.describe(), existing.source, existing.version))
                    .hint("Bone resolves one version of each package; align the dependency sources"));
            }
            return Ok(());
        }
        // The dependency's own manifest (optional for path/git dirs).
        let (version, sub_deps) = if dir.join(MANIFEST).is_file() {
            let m = read_manifest(&dir)?;
            if m.name != name {
                return Err(err("E7013", format!(
                    "dependency `{}` at {} declares package name `{}` in its bone.toml; renaming is not supported yet",
                    name, dir.display(), m.name)));
            }
            (m.version, m.dependencies)
        } else {
            ("0.0.0".to_string(), BTreeMap::new())
        };
        let entry = lib_entry(&dir, name)?;
        let checksum = checksum_dir(&dir)?;
        // Insert before recursing so diamond deps resolve once; a cycle back
        // to this package is caught by `stack`, not by this placeholder.
        self.packages.insert(name.to_string(), ResolvedPackage {
            name: name.to_string(),
            version: version.clone(),
            source: source.clone(),
            is_git,
            root: dir.clone(),
            entry,
            checksum,
            dependencies: Vec::new(),
            identity,
        });
        stack.push(name.to_string());
        let sub_names = self.resolve_deps(name, &dir, &sub_deps, stack);
        stack.pop();
        let sub_names = sub_names?;
        if let Some(p) = self.packages.get_mut(name) {
            p.dependencies = sub_names;
        }
        Ok(())
    }
}

pub fn resolve(root_dir: &Path) -> BResult<Resolution> {
    let root_dir = root_dir.canonicalize().unwrap_or_else(|_| root_dir.to_path_buf());
    let root = read_manifest(&root_dir)?;
    let mut resolver = Resolver { root_dir: root_dir.clone(), packages: BTreeMap::new() };
    let mut stack = vec![root.name.clone()];
    resolver.resolve_deps(&root.name.clone(), &root_dir, &root.dependencies.clone(), &mut stack)?;
    Ok(Resolution { root, packages: resolver.packages })
}

// ---------------------------------------------------------------- lockfile

#[derive(Clone, Debug, PartialEq)]
pub struct LockEntry {
    pub name: String,
    pub version: String,
    pub source: String,
    pub checksum: String,
    pub dependencies: Vec<String>,
}

pub fn lock_entries(res: &Resolution) -> Vec<LockEntry> {
    // BTreeMap iteration is sorted by name: deterministic output.
    res.packages.values().map(|p| LockEntry {
        name: p.name.clone(),
        version: p.version.clone(),
        source: p.source.clone(),
        checksum: p.checksum.clone(),
        dependencies: p.dependencies.clone(),
    }).collect()
}

pub fn render_lock(entries: &[LockEntry]) -> String {
    let mut out = String::from(
        "# This file is automatically @generated by Bone.\n# It is not intended for manual editing.\nversion = 1\n");
    for e in entries {
        out.push_str("\n[[package]]\n");
        out.push_str(&format!("name = {}\n", quote(&e.name)));
        out.push_str(&format!("version = {}\n", quote(&e.version)));
        out.push_str(&format!("source = {}\n", quote(&e.source)));
        out.push_str(&format!("checksum = {}\n", quote(&e.checksum)));
        if !e.dependencies.is_empty() {
            let deps: Vec<String> = e.dependencies.iter().map(|d| quote(d)).collect();
            out.push_str(&format!("dependencies = [{}]\n", deps.join(", ")));
        }
    }
    out
}

pub fn parse_lock(text: &str, file: &Path) -> BResult<Vec<LockEntry>> {
    let mut entries: Vec<LockEntry> = Vec::new();
    let mut cur: Option<LockEntry> = None;
    for (idx, raw) in text.lines().enumerate() {
        let line_no = (idx + 1) as u32;
        let line = strip_comment(raw).trim();
        if line.is_empty() { continue; }
        if line == "[[package]]" {
            if let Some(e) = cur.take() { entries.push(e); }
            cur = Some(LockEntry { name: String::new(), version: String::new(), source: String::new(), checksum: String::new(), dependencies: Vec::new() });
            continue;
        }
        let eq = line.find('=').ok_or_else(|| err_at(file, line_no, "E7014", format!("invalid lockfile line `{}`", line)))?;
        let key = line[..eq].trim();
        let value = line[eq + 1..].trim();
        if cur.is_none() {
            if key == "version" { continue; }
            return Err(err_at(file, line_no, "E7014", format!("lockfile key `{}` outside [[package]]", key)));
        }
        let e = cur.as_mut().unwrap();
        match key {
            "dependencies" => {
                let inner = value.strip_prefix('[').and_then(|v| v.strip_suffix(']'))
                    .ok_or_else(|| err_at(file, line_no, "E7014", "dependencies must be a list of strings"))?;
                let mut rest = inner.trim();
                while !rest.is_empty() {
                    let (v, after) = parse_string(rest, file, line_no)?;
                    e.dependencies.push(v);
                    let after = after.trim_start();
                    rest = after.strip_prefix(',').map(|r| r.trim_start()).unwrap_or(after);
                }
            }
            "name" | "version" | "source" | "checksum" => {
                let (v, _) = parse_string(value, file, line_no)?;
                match key {
                    "name" => e.name = v,
                    "version" => e.version = v,
                    "source" => e.source = v,
                    _ => e.checksum = v,
                }
            }
            other => return Err(err_at(file, line_no, "E7014", format!("unknown lockfile key `{}`", other))),
        }
    }
    if let Some(e) = cur.take() { entries.push(e); }
    for e in &entries {
        if e.name.is_empty() || e.source.is_empty() || e.checksum.is_empty() {
            return Err(err_at(file, 1, "E7014", "lockfile [[package]] entry is missing name/source/checksum"));
        }
    }
    entries.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(entries)
}

/// Resolve dependencies and reconcile with bone.lock.
///
/// - `--locked`: bone.lock must exist and match the resolution exactly
///   (names, versions, sources, checksums); any drift is an error and the
///   lockfile is never written.
/// - Default: a git dependency whose contents changed under the same commit
///   is a checksum/tamper error; path dependencies may evolve and the
///   lockfile is rewritten to match.
pub fn resolve_and_lock(root_dir: &Path, locked: bool) -> BResult<Resolution> {
    let res = resolve(root_dir)?;
    let root_dir = res.root.dir.clone();
    let lock_path = root_dir.join(LOCKFILE);
    let fresh = lock_entries(&res);
    if lock_path.is_file() {
        let text = std::fs::read_to_string(&lock_path)
            .map_err(|e| err("E7014", format!("cannot read {}: {}", lock_path.display(), e)))?;
        let existing = parse_lock(&text, &lock_path)?;
        if locked {
            if existing != fresh {
                let mut problems = Vec::new();
                for f in &fresh {
                    match existing.iter().find(|e| e.name == f.name) {
                        None => problems.push(format!("`{}` is not in bone.lock", f.name)),
                        Some(e) if e != f => {
                            if e.checksum != f.checksum && e.source == f.source {
                                problems.push(format!(
                                    "checksum mismatch for `{}` ({}): lock has {}, sources hash to {} — the dependency was modified after locking",
                                    f.name, f.source, e.checksum, f.checksum));
                            } else {
                                problems.push(format!("`{}` changed: lock has {} {}, now {} {}",
                                    f.name, e.version, e.source, f.version, f.source));
                            }
                        }
                        _ => {}
                    }
                }
                for e in &existing {
                    if !fresh.iter().any(|f| f.name == e.name) {
                        problems.push(format!("`{}` is in bone.lock but no longer a dependency", e.name));
                    }
                }
                return Err(err("E7015", format!(
                    "bone.lock is out of date (--locked): {}", problems.join("; ")))
                    .hint("run without --locked to update bone.lock"));
            }
            return Ok(res);
        }
        // Default mode: git deps are immutable at a commit — a checksum
        // change there means the cache/source was tampered with.
        for f in &fresh {
            if let Some(e) = existing.iter().find(|e| e.name == f.name) {
                let pkg_is_git = res.packages.get(&f.name).map(|p| p.is_git).unwrap_or(false);
                if pkg_is_git && e.source == f.source && e.checksum != f.checksum {
                    return Err(err("E7015", format!(
                        "checksum mismatch for git dependency `{}` ({}): lock has {}, sources hash to {} — the cached dependency was modified",
                        f.name, f.source, e.checksum, f.checksum))
                        .hint("delete the cache entry and rebuild to re-fetch a clean copy"));
                }
            }
        }
    } else if locked {
        return Err(err("E7015", "no bone.lock found but --locked was given")
            .hint("run once without --locked to generate bone.lock"));
    }
    if !locked {
        let rendered = render_lock(&fresh);
        let current = std::fs::read_to_string(&lock_path).unwrap_or_default();
        if current != rendered {
            std::fs::write(&lock_path, rendered)
                .map_err(|e| err("E7014", format!("cannot write {}: {}", lock_path.display(), e)))?;
        }
    }
    Ok(res)
}

// ---------------------------------------------------------------- commands

/// `bone init`: create bone.toml + main.bone in `dir`; refuse to overwrite.
pub fn init(dir: &Path, name: &str) -> BResult<()> {
    if !valid_package_name(name) {
        return Err(err("E7002", format!(
            "invalid package name `{}` (letters, digits, `_`; must start with a letter or `_`)", name)));
    }
    for f in [MANIFEST, "main.bone"] {
        if dir.join(f).exists() {
            return Err(err("E7016", format!("{} already exists; refusing to overwrite", dir.join(f).display())));
        }
    }
    std::fs::create_dir_all(dir).map_err(|e| err("E7016", e.to_string()))?;
    std::fs::write(dir.join(MANIFEST), manifest_text(name)).map_err(|e| err("E7016", e.to_string()))?;
    std::fs::write(dir.join("main.bone"), "fn main():\n    println(\"Hello from Bone!\")\n")
        .map_err(|e| err("E7016", e.to_string()))?;
    Ok(())
}

/// `bone add <name> ...`: edit bone.toml in `dir`, then resolve + lock.
/// Rolls the manifest back if resolution fails.
pub fn add(dir: &Path, name: &str, dep: Dependency) -> BResult<Resolution> {
    if !valid_package_name(name) {
        return Err(err("E7002", format!("invalid dependency name `{}`", name)));
    }
    let manifest_path = dir.join(MANIFEST);
    let original = std::fs::read_to_string(&manifest_path).map_err(|_| {
        err("E7005", format!("no {} in {} — run `bone init` first", MANIFEST, dir.display()))
    })?;
    // Validate the existing manifest before editing it.
    let _ = parse_manifest(&original, dir)?;
    let entry_line = format!("{} = {}", name, dep.to_toml());
    let mut lines: Vec<String> = original.lines().map(|l| l.to_string()).collect();
    let mut in_deps = false;
    let mut deps_header: Option<usize> = None;
    let mut replaced = false;
    for i in 0..lines.len() {
        let t = strip_comment(&lines[i]).trim().to_string();
        if t.starts_with('[') {
            in_deps = t == "[dependencies]";
            if in_deps { deps_header = Some(i); }
            continue;
        }
        if in_deps {
            if let Some(eq) = t.find('=') {
                if t[..eq].trim().trim_matches('"') == name {
                    lines[i] = entry_line.clone();
                    replaced = true;
                }
            }
        }
    }
    if !replaced {
        match deps_header {
            Some(h) => lines.insert(h + 1, entry_line),
            None => {
                if lines.last().map(|l| !l.trim().is_empty()).unwrap_or(false) {
                    lines.push(String::new());
                }
                lines.push("[dependencies]".to_string());
                lines.push(entry_line);
            }
        }
    }
    let mut text = lines.join("\n");
    text.push('\n');
    std::fs::write(&manifest_path, &text).map_err(|e| err("E7016", e.to_string()))?;
    match resolve_and_lock(dir, false) {
        Ok(res) => Ok(res),
        Err(e) => {
            let _ = std::fs::write(&manifest_path, &original);
            Err(e)
        }
    }
}

// ---------------------------------------------------------------- SHA-256

pub fn sha256_hex(data: &[u8]) -> String {
    let mut h = Sha256::new();
    h.update(data);
    hex(&h.finish())
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{:02x}", b)).collect()
}

const K: [u32; 64] = [
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
    0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
    0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
    0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
    0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
    0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
    0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
    0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
];

struct Sha256 {
    state: [u32; 8],
    buf: [u8; 64],
    buf_len: usize,
    total_len: u64,
}

impl Sha256 {
    fn new() -> Self {
        Sha256 {
            state: [0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a,
                    0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19],
            buf: [0; 64],
            buf_len: 0,
            total_len: 0,
        }
    }
    fn update(&mut self, mut data: &[u8]) {
        self.total_len = self.total_len.wrapping_add(data.len() as u64);
        if self.buf_len > 0 {
            let take = (64 - self.buf_len).min(data.len());
            self.buf[self.buf_len..self.buf_len + take].copy_from_slice(&data[..take]);
            self.buf_len += take;
            data = &data[take..];
            if self.buf_len == 64 {
                let block = self.buf;
                self.compress(&block);
                self.buf_len = 0;
            }
        }
        while data.len() >= 64 {
            let mut block = [0u8; 64];
            block.copy_from_slice(&data[..64]);
            self.compress(&block);
            data = &data[64..];
        }
        if !data.is_empty() {
            self.buf[..data.len()].copy_from_slice(data);
            self.buf_len = data.len();
        }
    }
    fn finish(mut self) -> [u8; 32] {
        let bit_len = self.total_len.wrapping_mul(8);
        self.update(&[0x80]);
        while self.buf_len != 56 {
            self.update(&[0]);
        }
        // Append length without counting it in total_len (update() already
        // ran; feed the 8 length bytes through the buffer manually).
        self.buf[56..64].copy_from_slice(&bit_len.to_be_bytes());
        let block = self.buf;
        self.compress(&block);
        let mut out = [0u8; 32];
        for (i, word) in self.state.iter().enumerate() {
            out[i * 4..i * 4 + 4].copy_from_slice(&word.to_be_bytes());
        }
        out
    }
    fn compress(&mut self, block: &[u8; 64]) {
        let mut w = [0u32; 64];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([block[i * 4], block[i * 4 + 1], block[i * 4 + 2], block[i * 4 + 3]]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16].wrapping_add(s0).wrapping_add(w[i - 7]).wrapping_add(s1);
        }
        let (mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h) =
            (self.state[0], self.state[1], self.state[2], self.state[3],
             self.state[4], self.state[5], self.state[6], self.state[7]);
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let t1 = h.wrapping_add(s1).wrapping_add(ch).wrapping_add(K[i]).wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);
            h = g; g = f; f = e;
            e = d.wrapping_add(t1);
            d = c; c = b; b = a;
            a = t1.wrapping_add(t2);
        }
        self.state[0] = self.state[0].wrapping_add(a);
        self.state[1] = self.state[1].wrapping_add(b);
        self.state[2] = self.state[2].wrapping_add(c);
        self.state[3] = self.state[3].wrapping_add(d);
        self.state[4] = self.state[4].wrapping_add(e);
        self.state[5] = self.state[5].wrapping_add(f);
        self.state[6] = self.state[6].wrapping_add(g);
        self.state[7] = self.state[7].wrapping_add(h);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha256_vectors() {
        assert_eq!(sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855");
        assert_eq!(sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
        // 56-byte FIPS vector (padding boundary) and a long input.
        assert_eq!(sha256_hex(b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"),
            "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1");
        assert_eq!(sha256_hex(&vec![b'a'; 1_000_000]),
            "cdc76e5c9914fb9281a1c7e284d73e67f1809a48a497200e046d39ccc7112cd0");
    }

    #[test]
    fn manifest_parse_and_errors() {
        let dir = Path::new("/tmp/pkg");
        let m = parse_manifest(
            "[package]\nname = \"app\"\nversion = \"1.2.3\"\nedition = \"2027\"\n\n[dependencies]\nlib = { path = \"../lib\" } # comment\ng = { git = \"https://example.com/g\", tag = \"v1\" }\n",
            dir).unwrap();
        assert_eq!(m.name, "app");
        assert_eq!(m.dependencies.len(), 2);
        let e = parse_manifest("[package]\nname = \"app\"\nbad line\n", dir).unwrap_err();
        assert!(e.message.contains("expected `key = value`"), "{}", e.message);
        assert_eq!(e.span.line, 3);
        let e = parse_manifest("[dependencies]\nlib = { path = \"../lib\" }\n", dir).unwrap_err();
        assert!(e.message.contains("no [package]"), "{}", e.message);
    }
}
