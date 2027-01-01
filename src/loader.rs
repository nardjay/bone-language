use crate::ast::*;
use crate::diag::{BResult, Diagnostic, Span};
use crate::parser::parse;
use std::collections::HashSet;
use std::path::{Path, PathBuf};

#[allow(dead_code)]
pub struct Loaded {
    pub program: Program,
    pub files: Vec<PathBuf>,
}

/// Load main file plus local module imports (import game.player -> game/player.bone).
/// std.* imports are handled by the checker/stdlib, not files.
pub fn load(main: &Path) -> BResult<Loaded> {
    let mut decls = Vec::new();
    let mut files = Vec::new();
    let mut visited: HashSet<PathBuf> = HashSet::new();
    let mut stack: Vec<PathBuf> = Vec::new();
    let root = main.parent().map(|p| p.to_path_buf()).unwrap_or_else(|| PathBuf::from("."));
    load_file(main, "", &root, &mut decls, &mut files, &mut visited, &mut stack)?;
    Ok(Loaded { program: Program { decls }, files })
}

fn load_file(
    path: &Path,
    module: &str,
    root: &Path,
    decls: &mut Vec<Decl>,
    files: &mut Vec<PathBuf>,
    visited: &mut HashSet<PathBuf>,
    stack: &mut Vec<PathBuf>,
) -> BResult<()> {
    let canon = path.canonicalize().map_err(|_| {
        Diagnostic::new(
            Span::new(&path.display().to_string(), 1, 1),
            "E4001",
            format!("cannot open file {}", path.display()),
        )
        .hint("check the path exists")
    })?;
    if stack.contains(&canon) {
        return Err(Diagnostic::new(
            Span::new(&path.display().to_string(), 1, 1),
            "E4002",
            format!("circular import involving {}", path.display()),
        )
        .hint("break the cycle: move shared code into a third module"));
    }
    if visited.contains(&canon) {
        return Ok(());
    }
    // Bound import-chain recursion so a generated chain of thousands
    // of modules cannot overflow the compiler stack.
    if stack.len() >= 128 {
        return Err(Diagnostic::new(
            Span::new(&path.display().to_string(), 1, 1),
            "E4004",
            "import chain is nested too deeply (limit 128 modules)",
        )
        .hint("flatten the module structure"));
    }
    visited.insert(canon.clone());
    stack.push(canon.clone());
    files.push(canon.clone());
    let src = std::fs::read_to_string(&canon).map_err(|e| {
        Diagnostic::new(Span::new(&path.display().to_string(), 1, 1), "E4001", format!("cannot read {}: {}", path.display(), e))
    })?;
    let display = path.display().to_string();
    let program = parse(&src, &display)?;
    // resolved target module per local import path, recorded on the import
    // decls below so the checker can map qualifiers/aliases to modules
    // without guessing which candidate file matched.
    let mut resolved_imports: Vec<(Vec<String>, String)> = Vec::new();
    // first resolve imports so imported decls come first
    for decl in &program.decls {
        if let DeclKind::Import { path: ipath, .. } = &decl.kind {
            if ipath.first().map(|s| s.as_str()) == Some("std") {
                continue;
            }
            // try full path as file, then drop last segment (import game.player.Player)
            let mut candidates: Vec<(PathBuf, String)> = Vec::new();
            let rel: PathBuf = ipath.iter().collect();
            candidates.push((root.join(&rel).with_extension("bone"), ipath.join(".")));
            if ipath.len() > 1 {
                let rel2: PathBuf = ipath[..ipath.len() - 1].iter().collect();
                candidates.push((root.join(&rel2).with_extension("bone"), ipath[..ipath.len() - 1].join(".")));
            }
            // also relative to importing file dir
            if let Some(dir) = canon.parent() {
                candidates.push((dir.join(&rel).with_extension("bone"), ipath.join(".")));
            }
            let mut found = false;
            for (cand, modname) in candidates {
                if cand.exists() {
                    load_file(&cand, &modname, root, decls, files, visited, stack)?;
                    resolved_imports.push((ipath.clone(), modname));
                    found = true;
                    break;
                }
            }
            if !found {
                return Err(Diagnostic::new(decl.span.clone(), "E4003",
                    format!("cannot find module {}", ipath.join(".")))
                    .hint(format!("expected a file like {}.bone next to your main file", ipath.join("/"))));
            }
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
        decls.push(decl);
    }
    stack.pop();
    Ok(())
}
