use crate::ast::*;
use crate::diag::{BResult, Diagnostic, Span};
use crate::parser::parse;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

#[allow(dead_code)]
pub struct Loaded {
    pub program: Program,
    pub files: Vec<PathBuf>,
}

/// A resolved dependency package handed to the loader by the package
/// manager. Its modules are namespaced `name` / `name.module`, so they
/// cannot collide with the app's own modules or another package's.
#[derive(Clone, Debug)]
pub struct DepRoot {
    pub name: String,
    /// Package directory (contains bone.toml / lib entry).
    pub root: PathBuf,
    /// Library entry file (`src/lib.bone`, `lib.bone`, ...).
    pub entry: PathBuf,
    /// Names of this package's own direct dependencies.
    pub dependencies: Vec<String>,
}

/// Load main file plus local module imports (import game.player -> game/player.bone).
/// std.* imports are handled by the checker/stdlib, not files.
pub fn load(main: &Path) -> BResult<Loaded> {
    load_with_deps(main, &[], &[])
}

/// Like `load`, plus dependency packages: `import depname` loads the dep's
/// library entry as module `depname`; `import depname.helper` loads
/// `helper.bone` under the dep root (or its `src/`) as `depname.helper`.
/// Only direct dependencies may be imported: `root_deps` for the app, each
/// dep's own `dependencies` inside that dep (transitive deps work through
/// the packages that declare them).
pub fn load_with_deps(main: &Path, root_deps: &[String], deps: &[DepRoot]) -> BResult<Loaded> {
    let root = main.parent().map(|p| p.to_path_buf()).unwrap_or_else(|| PathBuf::from("."));
    let mut loader = Loader {
        decls: Vec::new(),
        files: Vec::new(),
        visited: HashSet::new(),
        stack: Vec::new(),
        deps: deps.iter().map(|d| (d.name.clone(), d.clone())).collect(),
        root_deps: root_deps.to_vec(),
    };
    loader.load_file(main, "", &root, None)?;
    Ok(Loaded { program: Program { decls: loader.decls }, files: loader.files })
}

struct Loader {
    decls: Vec<Decl>,
    files: Vec<PathBuf>,
    visited: HashSet<PathBuf>,
    stack: Vec<PathBuf>,
    deps: HashMap<String, DepRoot>,
    root_deps: Vec<String>,
}

impl Loader {
    /// `module` is the namespaced module name for this file ("" for main,
    /// "depname.helper" inside a dependency). `root` is the directory
    /// local imports resolve against. `pkg` is the owning dependency name,
    /// if this file belongs to one.
    fn load_file(&mut self, path: &Path, module: &str, root: &Path, pkg: Option<&str>) -> BResult<()> {
        let canon = path.canonicalize().map_err(|_| {
            Diagnostic::new(
                Span::new(&path.display().to_string(), 1, 1),
                "E4001",
                format!("cannot open file {}", path.display()),
            )
            .hint("check the path exists")
        })?;
        if self.stack.contains(&canon) {
            return Err(Diagnostic::new(
                Span::new(&path.display().to_string(), 1, 1),
                "E4002",
                format!("circular import involving {}", path.display()),
            )
            .hint("break the cycle: move shared code into a third module"));
        }
        if self.visited.contains(&canon) {
            return Ok(());
        }
        // Bound import-chain recursion so a generated chain of thousands
        // of modules cannot overflow the compiler stack.
        if self.stack.len() >= 128 {
            return Err(Diagnostic::new(
                Span::new(&path.display().to_string(), 1, 1),
                "E4004",
                "import chain is nested too deeply (limit 128 modules)",
            )
            .hint("flatten the module structure"));
        }
        self.visited.insert(canon.clone());
        self.stack.push(canon.clone());
        self.files.push(canon.clone());
        let src = std::fs::read_to_string(&canon).map_err(|e| {
            Diagnostic::new(Span::new(&path.display().to_string(), 1, 1), "E4001", format!("cannot read {}: {}", path.display(), e))
        })?;
        let display = path.display().to_string();
        let program = parse(&src, &display)?;
        // resolved target module per import path, recorded on the import
        // decls below so the checker can map qualifiers/aliases to modules
        // without guessing which candidate file matched.
        let mut resolved_imports: Vec<(Vec<String>, String)> = Vec::new();
        // first resolve imports so imported decls come first
        for decl in &program.decls {
            if let DeclKind::Import { path: ipath, .. } = &decl.kind {
                if ipath.first().map(|s| s.as_str()) == Some("std") {
                    continue;
                }
                let target = self.resolve_import(decl, ipath, &canon, root, pkg)?;
                resolved_imports.push((ipath.clone(), target));
            }
        }
        for mut decl in program.decls {
            decl.module = module.to_string();
            if let DeclKind::Import { path: ipath, resolved, .. } = &mut decl.kind {
                if let Some((_, target)) = resolved_imports.iter().find(|(p, _)| p == ipath) {
                    *resolved = Some(target.clone());
                }
            }
            if let DeclKind::Fn(f) = &mut decl.kind {
                f.module = module.to_string();
            }
            if let DeclKind::Impl { methods, .. } = &mut decl.kind {
                for m in methods {
                    m.module = module.to_string();
                }
            }
            self.decls.push(decl);
        }
        self.stack.pop();
        Ok(())
    }

    fn allowed_deps(&self, pkg: Option<&str>) -> Vec<String> {
        match pkg {
            None => self.root_deps.clone(),
            Some(name) => self.deps.get(name).map(|d| d.dependencies.clone()).unwrap_or_default(),
        }
    }

    /// Resolve one import, loading the target file. Returns its module name.
    fn resolve_import(
        &mut self,
        decl: &Decl,
        ipath: &[String],
        importer: &Path,
        root: &Path,
        pkg: Option<&str>,
    ) -> BResult<String> {
        let first = ipath[0].as_str();
        // Dependency import: `import depname` / `import depname.module`.
        // (A dep import of the package we are already inside is treated as
        // a local module reference, e.g. lib.bone importing depname.helper.)
        if self.deps.contains_key(first) && pkg != Some(first) {
            if !self.allowed_deps(pkg).iter().any(|d| d == first) {
                return Err(Diagnostic::new(decl.span.clone(), "E4005",
                    format!("`{}` is not a direct dependency of {}", first,
                        pkg.map(|p| format!("package `{}`", p)).unwrap_or_else(|| "this package".to_string())))
                    .hint(format!("add it to [dependencies] in bone.toml (bone add {} --path <dir> or --git <url>)", first)));
            }
            let dep = self.deps[first].clone();
            if ipath.len() == 1 {
                self.load_file(&dep.entry, &dep.name, &dep.root, Some(&dep.name))?;
                return Ok(dep.name.clone());
            }
            // depname.a.b -> <root>/a/b.bone or <root>/src/a/b.bone;
            // drop-last-segment form is an item import (depname.helper.Fn).
            let rest = &ipath[1..];
            for take in [rest.len(), rest.len() - 1] {
                if take == 0 { continue; }
                let rel: PathBuf = rest[..take].iter().collect();
                for base in [dep.root.clone(), dep.root.join("src")] {
                    let cand = base.join(&rel).with_extension("bone");
                    if cand.exists() {
                        let modname = format!("{}.{}", dep.name, rest[..take].join("."));
                        self.load_file(&cand, &modname, &dep.root, Some(&dep.name))?;
                        return Ok(modname);
                    }
                }
            }
            return Err(Diagnostic::new(decl.span.clone(), "E4003",
                format!("cannot find module {} in dependency `{}`", ipath.join("."), first))
                .hint(format!("expected {}.bone or src/{}.bone inside the `{}` package",
                    rest.join("/"), rest.join("/"), first)));
        }
        // Local import. Inside a dependency, `import helper` and
        // `import depname.helper` both mean a module of that package,
        // namespaced depname.helper so it cannot collide with app modules.
        let local_path: &[String] = if pkg == Some(first) && ipath.len() > 1 {
            &ipath[1..]
        } else {
            ipath
        };
        let rel: PathBuf = local_path.iter().collect();
        let mut candidates: Vec<(PathBuf, Vec<String>)> =
            vec![(root.join(&rel).with_extension("bone"), local_path.to_vec())];
        if pkg.is_some() {
            candidates.push((root.join("src").join(&rel).with_extension("bone"), local_path.to_vec()));
        }
        if local_path.len() > 1 {
            let rel2: PathBuf = local_path[..local_path.len() - 1].iter().collect();
            let used = local_path[..local_path.len() - 1].to_vec();
            candidates.push((root.join(&rel2).with_extension("bone"), used.clone()));
            if pkg.is_some() {
                candidates.push((root.join("src").join(&rel2).with_extension("bone"), used));
            }
        }
        if let Some(dir) = importer.parent() {
            candidates.push((dir.join(&rel).with_extension("bone"), local_path.to_vec()));
        }
        for (cand, used) in candidates {
            if cand.exists() {
                let modname = match pkg {
                    Some(name) => self.dep_module_name(name, &cand, &used),
                    None => used.join("."),
                };
                self.load_file(&cand, &modname, root, pkg)?;
                return Ok(modname);
            }
        }
        Err(Diagnostic::new(decl.span.clone(), "E4003",
            format!("cannot find module {}", ipath.join(".")))
            .hint(format!("expected a file like {}.bone next to your main file", ipath.join("/"))))
    }

    /// Module name for a file inside dependency `pkg`: derived from its
    /// path under the package root (or `src/`), prefixed with the package
    /// name — `src/sub/helper.bone` in package `lib` is `lib.sub.helper`.
    /// The entry file itself is just `lib`.
    fn dep_module_name(&self, pkg: &str, file: &Path, import_path: &[String]) -> String {
        if let Some(dep) = self.deps.get(pkg) {
            if let Ok(canon) = file.canonicalize() {
                if canon == dep.entry.canonicalize().unwrap_or_else(|_| dep.entry.clone()) {
                    return pkg.to_string();
                }
                for base in [dep.root.join("src"), dep.root.clone()] {
                    let base = base.canonicalize().unwrap_or(base);
                    if let Ok(rel) = canon.strip_prefix(&base) {
                        let mut parts: Vec<String> = rel
                            .with_extension("")
                            .components()
                            .map(|c| c.as_os_str().to_string_lossy().to_string())
                            .collect();
                        if !parts.is_empty() {
                            parts.insert(0, pkg.to_string());
                            return parts.join(".");
                        }
                    }
                }
            }
        }
        format!("{}.{}", pkg, import_path.join("."))
    }
}
