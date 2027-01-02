mod ast;
mod checker;
mod checker_expr;
mod codegen;
mod codegen_call;
mod codegen_expr;
mod codegen_fn;
mod diag;
mod dump;
mod fmt;
mod lexer;
mod loader;
mod lsp;
mod package;
mod parser;
mod stdlib;

use codegen::{Mode, Target};
use diag::Diagnostic;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

const RUNTIME_C: &str = include_str!("../runtime/bone_runtime.c");
const VERSION: &str = "bone 0.4.1-alpha";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match run(&args) {
        Ok(code) => ExitCode::from(code as u8),
        Err(d) => {
            eprintln!("{}", d);
            ExitCode::from(1)
        }
    }
}

fn usage() -> String {
    format!(
        "{}\nBone — a serious general-purpose programming language, direct to machine code.\n\nUSAGE:\n  bone new <name>                 create a new project (bone.toml + main.bone)\n  bone init [name]                create bone.toml + main.bone in this directory\n  bone add <name> --path <dir>    add a path dependency (resolves + locks)\n  bone add <name> --git <url> [--rev|--tag|--branch <ref>]\n  bone run [file.bone|dir] [--release|--debug] [--locked] [-- args]  compile and run, optimized by default (no arg: project in cwd)\n  bone build [file.bone|dir] [--target windows|linux|arm64] [-o out] [--release|--debug] [--locked]  optimized by default; --debug = unoptimized\n  bone check [file.bone|dir] [--json] [--locked]  type-check only\n  bone fmt <file.bone> [--check]  format (official style)\n  bone test [file.bone|dir] [--release|--debug] [--locked]  run #[test] functions (optimized by default)\n  bone audit <file.bone>          list unsafe/asm/extern sites\n  bone lsp                        language server (stdio, for editors)\n  bone dump-tokens <file.bone>    print lexer tokens (self-host parity)\n  bone dump-ast <file.bone>       print AST S-expression (self-host parity)\n  bone --version\n",
        VERSION
    )
}

fn run(args: &[String]) -> Result<i32, Diagnostic> {
    if args.is_empty() || args[0] == "--help" || args[0] == "-h" || args[0] == "help" {
        print!("{}", usage());
        return Ok(0);
    }
    if args[0] == "--version" || args[0] == "version" {
        println!("{}", VERSION);
        return Ok(0);
    }
    match args[0].as_str() {
        "new" => cmd_new(&args[1..]),
        "init" => cmd_init(&args[1..]),
        "add" => cmd_add(&args[1..]),
        "run" => cmd_run(&args[1..]),
        "build" => cmd_build(&args[1..]),
        "check" => cmd_check(&args[1..]),
        "fmt" => cmd_fmt(&args[1..]),
        "test" => cmd_test(&args[1..]),
        "audit" => cmd_audit(&args[1..]),
        "lsp" => Ok(lsp::run_lsp()),
        "dump-tokens" => cmd_dump_tokens(&args[1..]),
        "dump-ast" => cmd_dump_ast(&args[1..]),
        other => Err(Diagnostic::new(diag::Span::dummy(), "E6001", format!("unknown command '{}'", other))
            .hint("run `bone --help`")),
    }
}

fn err(msg: impl Into<String>) -> Diagnostic {
    Diagnostic::new(diag::Span::dummy(), "E6002", msg.into())
}

fn cmd_new(args: &[String]) -> Result<i32, Diagnostic> {
    let name = args.first().ok_or_else(|| err("usage: bone new <name>"))?;
    let dir = PathBuf::from(name);
    if dir.exists() {
        return Err(err(format!("{} already exists", name)));
    }
    // Package name comes from the last path component and must be
    // importable: `-` becomes `_`.
    let pkg_name = dir
        .file_name()
        .map(|n| n.to_string_lossy().replace('-', "_"))
        .ok_or_else(|| err(format!("invalid project name '{}'", name)))?;
    package::init(&dir, &pkg_name)?;
    println!("created {}/ (main.bone, bone.toml)", name);
    println!("run it: bone run {}", name);
    Ok(0)
}

fn cmd_init(args: &[String]) -> Result<i32, Diagnostic> {
    let cwd = std::env::current_dir().map_err(|e| err(e.to_string()))?;
    let name = match args.first() {
        Some(n) => n.replace('-', "_"),
        None => cwd
            .file_name()
            .map(|n| n.to_string_lossy().replace('-', "_"))
            .unwrap_or_else(|| "app".to_string()),
    };
    package::init(&cwd, &name)?;
    println!("initialized package `{}` (main.bone, bone.toml)", name);
    println!("run it: bone run");
    Ok(0)
}

fn cmd_add(args: &[String]) -> Result<i32, Diagnostic> {
    let usage = "usage: bone add <name> --path <dir> | --git <url> [--rev|--tag|--branch <ref>]";
    let name = args.first().filter(|a| !a.starts_with("--")).ok_or_else(|| err(usage))?;
    let mut path: Option<String> = None;
    let mut git: Option<String> = None;
    let mut rev: Option<String> = None;
    let mut tag: Option<String> = None;
    let mut branch: Option<String> = None;
    let mut i = 1;
    while i < args.len() {
        let slot = match args[i].as_str() {
            "--path" => &mut path,
            "--git" => &mut git,
            "--rev" => &mut rev,
            "--tag" => &mut tag,
            "--branch" => &mut branch,
            other => return Err(err(format!("unknown option '{}'\n{}", other, usage))),
        };
        i += 1;
        *slot = Some(args.get(i).cloned().ok_or_else(|| err(usage))?);
        i += 1;
    }
    let dep = match (path, git) {
        (Some(p), None) => {
            if rev.is_some() || tag.is_some() || branch.is_some() {
                return Err(err("--rev/--tag/--branch only apply to --git dependencies"));
            }
            package::Dependency::Path { path: p }
        }
        (None, Some(url)) => package::Dependency::Git { url, rev, tag, branch },
        _ => return Err(err(usage)),
    };
    let cwd = std::env::current_dir().map_err(|e| err(e.to_string()))?;
    let dir = package::find_manifest_dir(&cwd)
        .ok_or_else(|| err("no bone.toml here or in a parent directory \u{2014} run `bone init` first"))?;
    let res = package::add(&dir, name, dep)?;
    match res.packages.get(name) {
        Some(p) => println!("added {} {} ({}) \u{2014} bone.toml and bone.lock updated", p.name, p.version, p.source),
        None => println!("added {} \u{2014} bone.toml and bone.lock updated", name),
    }
    Ok(0)
}

struct BuildOpts {
    file: PathBuf,
    target: Target,
    output: Option<PathBuf>,
    release: bool,
    locked: bool,
    link_libs: Vec<String>,
    root_deps: Vec<String>,
    deps: Vec<loader::DepRoot>,
}

fn parse_build_opts(args: &[String]) -> Result<(BuildOpts, Vec<String>), Diagnostic> {
    let mut file: Option<PathBuf> = None;
    let mut target = Target::host();
    let mut output = None;
    // Optimized by default: `bone build`/`run`/`test` use Cranelift
    // opt_level=speed unless --debug asks for opt_level=none.
    // --release is still accepted (and wins/loses by position, like
    // --debug: the last of the two on the command line decides).
    let mut release = true;
    let mut locked = false;
    let mut link_libs = Vec::new();
    let mut rest = Vec::new();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--target" => {
                i += 1;
                let t = args.get(i).ok_or_else(|| err("--target needs windows|linux|arm64"))?;
                target = Target::parse(t).ok_or_else(|| err(format!("unknown target '{}' (windows|linux|arm64)", t)))?;
            }
            "-o" | "--output" => {
                i += 1;
                output = Some(PathBuf::from(args.get(i).ok_or_else(|| err("-o needs a path"))?));
            }
            "--release" => release = true,
            "--locked" => locked = true,
            "--debug" => release = false,
            "--link-lib" => {
                i += 1;
                link_libs.push(args.get(i).ok_or_else(|| err("--link-lib needs a path"))?.clone());
            }
            "--" => {
                rest.extend_from_slice(&args[i + 1..]);
                break;
            }
            other if other.starts_with("--target=") => {
                let t = &other["--target=".len()..];
                target = Target::parse(t).ok_or_else(|| err(format!("unknown target '{}'", t)))?;
            }
            other => {
                if file.is_none() {
                    file = Some(PathBuf::from(other));
                } else {
                    rest.push(other.to_string());
                }
            }
        }
        i += 1;
    }
    let mut opts = BuildOpts {
        file: file.unwrap_or_else(|| PathBuf::from(".")),
        target,
        output,
        release,
        locked,
        link_libs,
        root_deps: Vec::new(),
        deps: Vec::new(),
    };
    resolve_project(&mut opts)?;
    Ok((opts, rest))
}

/// Turn the positional argument (file, project dir, or nothing) into an
/// entry file plus resolved dependencies. A file inside a package (bone.toml
/// in its directory or a parent) gets that package's dependencies; a bare
/// file with no manifest compiles exactly as before.
fn resolve_project(opts: &mut BuildOpts) -> Result<(), Diagnostic> {
    let arg = opts.file.clone();
    let (entry, manifest_dir) = if arg.is_dir() {
        let dir = arg.canonicalize().unwrap_or(arg);
        match package::find_manifest_dir(&dir) {
            Some(mdir) if mdir == dir => {
                let m = package::read_manifest(&mdir)?;
                (package::app_entry(&m)?, Some(mdir))
            }
            _ if dir.join("main.bone").is_file() => (dir.join("main.bone"), None),
            _ => {
                return Err(err(format!(
                    "no bone.toml or main.bone in {} \u{2014} run `bone init` there or pass a .bone file",
                    dir.display())))
            }
        }
    } else if arg.is_file() {
        let parent = arg.parent().map(|p| p.to_path_buf()).unwrap_or_else(|| PathBuf::from("."));
        let mdir = package::find_manifest_dir(&parent);
        (arg, mdir)
    } else if arg.extension().map(|e| e == "bone").unwrap_or(false) {
        return Err(err(format!("cannot open file {}", arg.display())));
    } else {
        return Err(err(format!("{} does not exist (expected a .bone file or a project directory)", arg.display())));
    };
    opts.file = entry;
    if let Some(mdir) = manifest_dir {
        let res = package::resolve_and_lock(&mdir, opts.locked)?;
        opts.root_deps = res.root_dependencies();
        opts.deps = res.dep_roots();
    } else if opts.locked {
        return Err(err("--locked needs a bone.toml project (no manifest found)"));
    }
    Ok(())
}

/// Load a single file for check/audit/dump, resolving package deps when the
/// file lives inside a package.
fn load_for_file(file: &Path, locked: bool) -> Result<loader::Loaded, Diagnostic> {
    let parent = file.parent().map(|p| p.to_path_buf()).unwrap_or_else(|| PathBuf::from("."));
    match package::find_manifest_dir(&parent) {
        Some(mdir) => {
            let res = package::resolve_and_lock(&mdir, locked)?;
            loader::load_with_deps(file, &res.root_dependencies(), &res.dep_roots())
        }
        None => {
            if locked {
                return Err(err("--locked needs a bone.toml project (no manifest found)"));
            }
            loader::load(file)
        }
    }
}

fn compile_and_link(opts: &BuildOpts, mode: Mode, output: &Path) -> Result<(), Diagnostic> {
    let loaded = loader::load_with_deps(&opts.file, &opts.root_deps, &opts.deps)?;
    let checked = checker::check(&loaded.program)?;
    for w in &checked.warnings {
        eprintln!("warning: {}", w);
    }
    let object = codegen::compile(&loaded.program, checked, opts.target, opts.release, mode)?;
    link(&object, opts, output)
}

fn find_tool(candidates: &[&str]) -> Result<String, Diagnostic> {
    for c in candidates {
        if Command::new(c).arg("--version").output().is_ok() {
            return Ok(c.to_string());
        }
    }
    Err(err(format!("required tool not found: {} (install clang/lld)", candidates.join(" or "))))
}

fn link(object: &[u8], opts: &BuildOpts, output: &Path) -> Result<(), Diagnostic> {
    let tmp = std::env::temp_dir().join(format!("bone-build-{}", std::process::id()));
    std::fs::create_dir_all(&tmp).map_err(|e| err(e.to_string()))?;
    let obj_path = tmp.join("bone.o");
    let rt_c = tmp.join("bone_runtime.c");
    let rt_o = tmp.join("bone_runtime.o");
    std::fs::write(&obj_path, object).map_err(|e| err(e.to_string()))?;
    std::fs::write(&rt_c, RUNTIME_C).map_err(|e| err(e.to_string()))?;
    let clang = find_tool(&["clang", "clang-23"])?;
    let mut clang_cmd = Command::new(&clang);
    clang_cmd.args([
        &format!("--target={}", opts.target.clang_target()),
        "-ffreestanding",
        "-nostdlib",
        "-fno-stack-protector",
        "-fno-builtin",
        "-O2",
        "-c",
    ]);
    if !matches!(opts.target, Target::WindowsX64) {
        // PIC runtime so Linux outputs can be static PIEs (ASLR).
        clang_cmd.arg("-fPIE");
    }
    let status = clang_cmd
        .arg(&rt_c)
        .arg("-o")
        .arg(&rt_o)
        .status()
        .map_err(|e| err(e.to_string()))?;
    if !status.success() {
        return Err(err("runtime compilation failed (clang)"));
    }
    if let Some(parent) = output.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent).map_err(|e| err(e.to_string()))?;
        }
    }
    let result = match opts.target {
        Target::LinuxX64 | Target::Arm64 => {
            let lld = find_tool(&["ld.lld", "ld.lld-23"])?;
            let mut cmd = Command::new(&lld);
            // Static PIE: ET_DYN + ASLR, no dynamic linker / libc needed.
            cmd.args(["-pie", "--no-dynamic-linker", "-z", "noexecstack", "-z", "relro", "-z", "now", "--strip-all", "-o"])
                .arg(output)
                .arg(&obj_path)
                .arg(&rt_o);
            for lib in &opts.link_libs {
                cmd.arg(lib);
            }
            cmd.status().map_err(|e| err(e.to_string()))?
        }
        Target::WindowsX64 => {
            // generate kernel32 import lib
            let def_path = tmp.join("kernel32.def");
            let lib_path = tmp.join("kernel32.lib");
            std::fs::write(&def_path, KERNEL32_DEF).map_err(|e| err(e.to_string()))?;
            let dlltool = find_tool(&["llvm-dlltool", "llvm-dlltool-23"])?;
            let st = Command::new(&dlltool)
                .args(["-d"])
                .arg(&def_path)
                .arg("-l")
                .arg(&lib_path)
                .args(["-m", "i386:x86-64"])
                .status()
                .map_err(|e| err(e.to_string()))?;
            if !st.success() {
                return Err(err("kernel32 import library generation failed"));
            }
            let lld = find_tool(&["lld-link", "lld-link-23"])?;
            let mut cmd = Command::new(&lld);
            cmd.args([
                "/entry:_start",
                "/subsystem:console",
                "/nxcompat",
                "/dynamicbase",
                "/highentropyva",
                "/nodefaultlib",
            ])
            .arg(format!("/out:{}", output.display()))
            .arg(&obj_path)
            .arg(&rt_o)
            .arg(&lib_path);
            for lib in &opts.link_libs {
                cmd.arg(lib);
            }
            cmd.status().map_err(|e| err(e.to_string()))?
        }
    };
    let _ = std::fs::remove_dir_all(&tmp);
    if !result.success() {
        return Err(err("linking failed"));
    }
    Ok(())
}

const KERNEL32_DEF: &str = "LIBRARY kernel32.dll\nEXPORTS\n    WriteFile\n    ReadFile\n    GetStdHandle\n    ExitProcess\n    VirtualAlloc\n    VirtualFree\n    CreateFileA\n    CloseHandle\n    DeleteFileA\n    GetFileAttributesA\n    GetCommandLineA\n    GetEnvironmentVariableA\n    Sleep\n    GetSystemTimeAsFileTime\n    GetCurrentProcessId\n";

fn cmd_build(args: &[String]) -> Result<i32, Diagnostic> {
    let (opts, _) = parse_build_opts(args)?;
    let output = opts.output.clone().unwrap_or_else(|| {
        let stem = opts
            .file
            .file_stem()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|| "bone-out".into());
        PathBuf::from(format!("{}{}", stem, opts.target.exe_suffix()))
    });
    compile_and_link(&opts, Mode::Normal, &output)?;
    let size = std::fs::metadata(&output).map(|m| m.len()).unwrap_or(0);
    println!(
        "built {} ({} bytes, target {})",
        output.display(),
        size,
        opts.target.triple()
    );
    Ok(0)
}

fn cmd_run(args: &[String]) -> Result<i32, Diagnostic> {
    let (opts, rest) = parse_build_opts(args)?;
    if opts.target != Target::host() {
        return Err(err("bone run only runs the host target; use bone build --target for cross-compile"));
    }
    let tmp = std::env::temp_dir().join(format!("bone-run-{}", std::process::id()));
    compile_and_link(&opts, Mode::Normal, &tmp)?;
    let status = Command::new(&tmp).args(&rest).status().map_err(|e| err(e.to_string()))?;
    let _ = std::fs::remove_file(&tmp);
    Ok(status.code().unwrap_or(1))
}

fn cmd_check(args: &[String]) -> Result<i32, Diagnostic> {
    let json = args.iter().any(|a| a == "--json");
    let locked = args.iter().any(|a| a == "--locked");
    let positional = args.iter().find(|a| !a.starts_with("--")).cloned();
    // Load/parse errors are single (the parser stops at the first);
    // checker errors collect up to 10 independent diagnostics, the
    // same collector the LSP uses.
    let loaded_result = (|| -> Result<(String, loader::Loaded), Diagnostic> {
        match &positional {
            Some(p) if Path::new(p).is_file() => {
                Ok((p.clone(), load_for_file(Path::new(p), locked)?))
            }
            _ => {
                let mut opts = BuildOpts {
                    file: positional.map(PathBuf::from).unwrap_or_else(|| PathBuf::from(".")),
                    target: Target::LinuxX64,
                    output: None,
                    release: false,
                    locked,
                    link_libs: Vec::new(),
                    root_deps: Vec::new(),
                    deps: Vec::new(),
                };
                resolve_project(&mut opts)?;
                let loaded = loader::load_with_deps(&opts.file, &opts.root_deps, &opts.deps)?;
                Ok((opts.file.display().to_string(), loaded))
            }
        }
    })();
    let (file, loaded) = match loaded_result {
        Ok(pair) => pair,
        Err(d) => {
            if json {
                println!("{{\"ok\":false,\"diagnostics\":[{}]}}", d.to_json());
                return Ok(1);
            }
            return Err(d);
        }
    };
    let (errors, checked, _panicked) = lsp::check_collecting(&loaded.program, true);
    if errors.is_empty() {
        if json {
            println!("{{\"ok\":true,\"diagnostics\":[]}}");
        } else {
            if let Some(checked) = &checked {
                for w in &checked.warnings {
                    eprintln!("warning: {}", w);
                }
            }
            println!("{}: ok", file);
        }
        Ok(0)
    } else if json {
        let diags = errors.iter().map(|d| d.to_json()).collect::<Vec<_>>().join(",");
        println!("{{\"ok\":false,\"diagnostics\":[{}]}}", diags);
        Ok(1)
    } else {
        for (i, d) in errors.iter().enumerate() {
            if i > 0 {
                eprintln!();
            }
            eprintln!("{}", d);
        }
        if errors.len() > 1 {
            eprintln!("\n{} errors found", errors.len());
        }
        Ok(1)
    }
}

fn cmd_fmt(args: &[String]) -> Result<i32, Diagnostic> {
    let check = args.iter().any(|a| a == "--check");
    let file = args
        .iter()
        .find(|a| !a.starts_with("--"))
        .ok_or_else(|| err("usage: bone fmt <file.bone> [--check]"))?;
    let src = std::fs::read_to_string(file).map_err(|e| err(format!("cannot read {}: {}", file, e)))?;
    let formatted = fmt::format_source(&src);
    if check {
        if formatted != src {
            eprintln!("{}: not formatted (run bone fmt {})", file, file);
            return Ok(1);
        }
        println!("{}: formatted", file);
        Ok(0)
    } else {
        std::fs::write(file, &formatted).map_err(|e| err(e.to_string()))?;
        println!("formatted {}", file);
        Ok(0)
    }
}

fn cmd_test(args: &[String]) -> Result<i32, Diagnostic> {
    let (opts, _) = parse_build_opts(args)?;
    // verify there are tests
    let loaded = loader::load_with_deps(&opts.file, &opts.root_deps, &opts.deps)?;
    let checked = checker::check(&loaded.program)?;
    if checked.tests.is_empty() {
        println!("no #[test] functions found in {}", opts.file.display());
        return Ok(0);
    }
    let tmp = std::env::temp_dir().join(format!("bone-test-{}", std::process::id()));
    compile_and_link(&opts, Mode::Test, &tmp)?;
    let status = Command::new(&tmp).status().map_err(|e| err(e.to_string()))?;
    let _ = std::fs::remove_file(&tmp);
    Ok(status.code().unwrap_or(1))
}

fn cmd_audit(args: &[String]) -> Result<i32, Diagnostic> {
    let file = args
        .first()
        .ok_or_else(|| err("usage: bone audit <file.bone>"))?;
    let loaded = load_for_file(Path::new(file), false)?;
    let checked = checker::check(&loaded.program)?;
    let mut sites = checked.unsafe_sites.clone();
    for decl in &loaded.program.decls {
        if let ast::DeclKind::Extern { lib, fns } = &decl.kind {
            for f in fns {
                sites.push((f.span.clone(), format!("extern \"{}\" fn {}", lib, f.name)));
            }
        }
    }
    sites.sort_by(|a, b| (a.0.file.clone(), a.0.line).cmp(&(b.0.file.clone(), b.0.line)));
    sites.dedup_by(|a, b| a.0.file == b.0.file && a.0.line == b.0.line && a.1 == b.1);
    if sites.is_empty() {
        println!("audit {}: no unsafe sites. Safe Bone only.", file);
    } else {
        println!("audit {}: {} unsafe site(s):", file, sites.len());
        for (span, what) in &sites {
            println!("  {}:{}: {}", span.file, span.line, what);
        }
    }
    Ok(0)
}

fn cmd_dump_tokens(args: &[String]) -> Result<i32, Diagnostic> {
    let file = args.first().ok_or_else(|| err("usage: bone dump-tokens <file.bone>"))?;
    let src = std::fs::read_to_string(file)
        .map_err(|e| err(format!("cannot read {}: {}", file, e)))?;
    let tokens = lexer::lex(&src, file)?;
    print!("{}", dump::dump_tokens(&tokens));
    Ok(0)
}

fn cmd_dump_ast(args: &[String]) -> Result<i32, Diagnostic> {
    let file = args.first().ok_or_else(|| err("usage: bone dump-ast <file.bone>"))?;
    let loaded = load_for_file(Path::new(file), false)?;
    print!("{}", dump::dump_ast(&loaded.program));
    Ok(0)
}
