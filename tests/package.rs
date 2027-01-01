// Package manager tests: manifests, lockfile, path/git dependencies,
// transitive deps, cycles, conflicts, checksum verification, init/add.
// Everything runs the real `bone` binary in temp directories.
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

static COUNTER: AtomicUsize = AtomicUsize::new(0);

fn bone() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_bone"))
}

fn temp_dir() -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let dir = std::env::temp_dir().join(format!("bone_pkg_test_{}_{}", std::process::id(), n));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

struct Output {
    stdout: String,
    stderr: String,
    code: i32,
}

fn run_bone(cwd: &Path, cache: &Path, args: &[&str]) -> Output {
    let out = Command::new(bone())
        .args(args)
        .current_dir(cwd)
        .env("BONE_CACHE", cache)
        .output()
        .unwrap();
    Output {
        stdout: String::from_utf8_lossy(&out.stdout).to_string(),
        stderr: String::from_utf8_lossy(&out.stderr).to_string(),
        code: out.status.code().unwrap_or(-1),
    }
}

fn write(path: &Path, contents: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, contents).unwrap();
}

fn manifest(name: &str, deps: &str) -> String {
    format!(
        "[package]\nname = \"{}\"\nversion = \"0.1.0\"\nedition = \"2027\"\n\n[dependencies]\n{}",
        name, deps
    )
}

/// A library package at `dir` with src/lib.bone = `lib_src`.
fn make_lib(dir: &Path, name: &str, deps: &str, lib_src: &str) {
    write(&dir.join("bone.toml"), &manifest(name, deps));
    write(&dir.join("src/lib.bone"), lib_src);
}

fn make_app(dir: &Path, deps: &str, main_src: &str) {
    write(&dir.join("bone.toml"), &manifest("app", deps));
    write(&dir.join("main.bone"), main_src);
}

#[test]
fn path_dep_run_build_check_test_and_lock_determinism() {
    let root = temp_dir();
    let cache = root.join("cache");
    make_lib(&root.join("zlib"), "zlib", "", "pub fn z() -> Int:\n    return 1\n");
    make_lib(
        &root.join("mathlib"),
        "mathlib",
        "",
        "import mathlib.helper\n\npub fn answer() -> Int:\n    return helper.base() + 2\n",
    );
    write(&root.join("mathlib/src/helper.bone"), "pub fn base() -> Int:\n    return 40\n");
    let app = root.join("app");
    make_app(
        &app,
        "zlib = { path = \"../zlib\" }\nmathlib = { path = \"../mathlib\" }\n",
        "import mathlib\nimport mathlib.helper\nimport zlib\n\nfn main():\n    println(mathlib.answer() + zlib.z())\n    println(helper.base())\n\n#[test]\nfn answer_is_42():\n    assert(mathlib.answer() == 42)\n",
    );

    // No-arg run inside the project dir.
    let out = run_bone(&app, &cache, &["run"]);
    assert_eq!(out.code, 0, "stderr: {}", out.stderr);
    assert_eq!(out.stdout.trim(), "43\n40");

    // Lockfile: sorted by name, path sources, sha256 checksums, stable.
    let lock1 = std::fs::read_to_string(app.join("bone.lock")).unwrap();
    assert!(lock1.contains("name = \"mathlib\""), "{}", lock1);
    assert!(lock1.contains("source = \"path+../mathlib\""), "{}", lock1);
    assert!(lock1.contains("checksum = \"sha256:"), "{}", lock1);
    assert!(
        lock1.find("mathlib").unwrap() < lock1.find("zlib").unwrap(),
        "lock entries must be sorted:\n{}",
        lock1
    );
    let out = run_bone(&root, &cache, &["run", app.to_str().unwrap()]);
    assert_eq!(out.code, 0, "stderr: {}", out.stderr);
    let lock2 = std::fs::read_to_string(app.join("bone.lock")).unwrap();
    assert_eq!(lock1, lock2, "lockfile must be deterministic");

    // --locked passes when nothing changed; check + test resolve deps too.
    let out = run_bone(&app, &cache, &["run", "--locked"]);
    assert_eq!(out.code, 0, "stderr: {}", out.stderr);
    let out = run_bone(&app, &cache, &["check"]);
    assert_eq!(out.code, 0, "stderr: {}", out.stderr);
    let out = run_bone(&app, &cache, &["test"]);
    assert_eq!(out.code, 0, "stdout: {} stderr: {}", out.stdout, out.stderr);

    // build -o produces a runnable native binary.
    let exe = root.join("app_bin");
    let out = run_bone(&app, &cache, &["build", "-o", exe.to_str().unwrap()]);
    assert_eq!(out.code, 0, "stderr: {}", out.stderr);
    let ran = Command::new(&exe).output().unwrap();
    assert_eq!(String::from_utf8_lossy(&ran.stdout).trim(), "43\n40");
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn transitive_deps_and_direct_only_imports() {
    let root = temp_dir();
    let cache = root.join("cache");
    make_lib(&root.join("blib"), "blib", "", "pub fn b() -> Int:\n    return 10\n");
    make_lib(
        &root.join("alib"),
        "alib",
        "blib = { path = \"../blib\" }\n",
        "import blib\n\npub fn a() -> Int:\n    return blib.b() + 1\n",
    );
    let app = root.join("app");
    make_app(
        &app,
        "alib = { path = \"../alib\" }\n",
        "import alib\n\nfn main():\n    println(alib.a())\n",
    );
    let out = run_bone(&app, &cache, &["run"]);
    assert_eq!(out.code, 0, "stderr: {}", out.stderr);
    assert_eq!(out.stdout.trim(), "11");
    // Transitive dep is locked too.
    let lock = std::fs::read_to_string(app.join("bone.lock")).unwrap();
    assert!(lock.contains("name = \"blib\""), "{}", lock);
    assert!(lock.contains("dependencies = [\"blib\"]"), "{}", lock);

    // Importing a transitive dep directly is an error.
    write(
        &app.join("main.bone"),
        "import blib\n\nfn main():\n    println(blib.b())\n",
    );
    let out = run_bone(&app, &cache, &["run"]);
    assert_ne!(out.code, 0);
    assert!(out.stderr.contains("not a direct dependency"), "{}", out.stderr);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn dep_modules_do_not_collide() {
    let root = temp_dir();
    let cache = root.join("cache");
    for (pkg, val) in [("alib", 1), ("blib", 2)] {
        make_lib(
            &root.join(pkg),
            pkg,
            "",
            &format!("import {}.helper\n\npub fn value() -> Int:\n    return helper.value()\n", pkg),
        );
        write(
            &root.join(pkg).join("src/helper.bone"),
            &format!("pub fn value() -> Int:\n    return {}\n", val),
        );
    }
    let app = root.join("app");
    make_app(
        &app,
        "alib = { path = \"../alib\" }\nblib = { path = \"../blib\" }\n",
        "import alib\nimport blib\nimport alib.helper\nimport blib.helper\n\nfn main():\n    println(alib.value() + blib.value() * 10)\n    println(alib.helper.value() + blib.helper.value() * 10)\n",
    );
    let out = run_bone(&app, &cache, &["run"]);
    assert_eq!(out.code, 0, "stderr: {}", out.stderr);
    assert_eq!(out.stdout.trim(), "21\n21");
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn cycle_and_conflict_and_missing_are_clear_errors() {
    let root = temp_dir();
    let cache = root.join("cache");
    // Cycle a -> b -> a.
    make_lib(&root.join("alib"), "alib", "blib = { path = \"../blib\" }\n",
             "pub fn a() -> Int:\n    return 1\n");
    make_lib(&root.join("blib"), "blib", "alib = { path = \"../alib\" }\n",
             "pub fn b() -> Int:\n    return 2\n");
    let app = root.join("app");
    make_app(&app, "alib = { path = \"../alib\" }\n", "fn main():\n    println(1)\n");
    let out = run_bone(&app, &cache, &["check"]);
    assert_ne!(out.code, 0);
    assert!(out.stderr.contains("dependency cycle"), "{}", out.stderr);

    // Conflict: app wants xlib from one path, alib wants it from another.
    make_lib(&root.join("x1"), "xlib", "", "pub fn x() -> Int:\n    return 1\n");
    make_lib(&root.join("x2"), "xlib", "", "pub fn x() -> Int:\n    return 2\n");
    make_lib(&root.join("alib"), "alib", "xlib = { path = \"../x2\" }\n",
             "pub fn a() -> Int:\n    return 1\n");
    make_app(&app, "alib = { path = \"../alib\" }\nxlib = { path = \"../x1\" }\n",
             "fn main():\n    println(1)\n");
    let out = run_bone(&app, &cache, &["check"]);
    assert_ne!(out.code, 0);
    assert!(out.stderr.contains("dependency conflict"), "{}", out.stderr);
    assert!(out.stderr.contains("xlib"), "{}", out.stderr);

    // Missing path dep.
    make_app(&app, "ghost = { path = \"../ghost\" }\n", "fn main():\n    println(1)\n");
    let out = run_bone(&app, &cache, &["check"]);
    assert_ne!(out.code, 0);
    assert!(out.stderr.contains("ghost") && out.stderr.contains("not found"), "{}", out.stderr);

    // Version-only dep: honest no-registry error.
    make_app(&app, "ghost = \"1.0\"\n", "fn main():\n    println(1)\n");
    let out = run_bone(&app, &cache, &["check"]);
    assert_ne!(out.code, 0);
    assert!(out.stderr.contains("no package registry"), "{}", out.stderr);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn manifest_errors_have_line_numbers() {
    let root = temp_dir();
    let cache = root.join("cache");
    let app = root.join("app");
    write(&app.join("main.bone"), "fn main():\n    println(1)\n");

    write(&app.join("bone.toml"), "[package]\nname = \"app\"\nnot a key value\n");
    let out = run_bone(&app, &cache, &["check"]);
    assert_ne!(out.code, 0);
    assert!(out.stderr.contains("bone.toml:3"), "{}", out.stderr);

    write(&app.join("bone.toml"), "[package]\nversion = \"0.1.0\"\n");
    let out = run_bone(&app, &cache, &["check"]);
    assert_ne!(out.code, 0);
    assert!(out.stderr.contains("missing `name`"), "{}", out.stderr);

    write(&app.join("bone.toml"), "[package]\nname = \"app\"\nentry = \"nope.bone\"\n");
    let out = run_bone(&app, &cache, &["run"]);
    assert_ne!(out.code, 0);
    assert!(out.stderr.contains("entry"), "{}", out.stderr);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn checksum_tamper_fails_locked() {
    let root = temp_dir();
    let cache = root.join("cache");
    make_lib(&root.join("mathlib"), "mathlib", "",
             "pub fn answer() -> Int:\n    return 42\n");
    let app = root.join("app");
    make_app(&app, "mathlib = { path = \"../mathlib\" }\n",
             "import mathlib\n\nfn main():\n    println(mathlib.answer())\n");

    // --locked before any lock exists is an error.
    let out = run_bone(&app, &cache, &["run", "--locked"]);
    assert_ne!(out.code, 0);
    assert!(out.stderr.contains("no bone.lock"), "{}", out.stderr);

    let out = run_bone(&app, &cache, &["run"]);
    assert_eq!(out.code, 0, "stderr: {}", out.stderr);
    assert_eq!(out.stdout.trim(), "42");

    // Tamper with the dependency source: --locked must refuse.
    write(&root.join("mathlib/src/lib.bone"),
          "pub fn answer() -> Int:\n    return 43\n");
    let out = run_bone(&app, &cache, &["run", "--locked"]);
    assert_ne!(out.code, 0);
    assert!(out.stderr.contains("checksum mismatch"), "{}", out.stderr);

    // Without --locked a path dep may evolve; the lock updates.
    let out = run_bone(&app, &cache, &["run"]);
    assert_eq!(out.code, 0, "stderr: {}", out.stderr);
    assert_eq!(out.stdout.trim(), "43");
    let out = run_bone(&app, &cache, &["run", "--locked"]);
    assert_eq!(out.code, 0, "stderr: {}", out.stderr);
    let _ = std::fs::remove_dir_all(&root);
}

fn git(dir: &Path, args: &[&str]) {
    let out = Command::new("git")
        .args(args)
        .current_dir(dir)
        .env("GIT_AUTHOR_NAME", "Bone Test")
        .env("GIT_AUTHOR_EMAIL", "test@bone.invalid")
        .env("GIT_COMMITTER_NAME", "Bone Test")
        .env("GIT_COMMITTER_EMAIL", "test@bone.invalid")
        .output()
        .expect("git must be available for package tests");
    assert!(out.status.success(), "git {:?}: {}", args, String::from_utf8_lossy(&out.stderr));
}

#[test]
fn git_file_dep_by_tag() {
    let root = temp_dir();
    let cache = root.join("cache");
    let repo = root.join("mathlib_repo");
    make_lib(&repo, "mathlib", "", "pub fn answer() -> Int:\n    return 42\n");
    git(&repo, &["init", "--quiet"]);
    git(&repo, &["add", "-A"]);
    git(&repo, &["commit", "--quiet", "-m", "v1"]);
    git(&repo, &["tag", "v1"]);
    // A newer commit after the tag must not leak into a tag checkout.
    write(&repo.join("src/lib.bone"), "pub fn answer() -> Int:\n    return 99\n");
    git(&repo, &["add", "-A"]);
    git(&repo, &["commit", "--quiet", "-m", "v2"]);

    let url = format!("file://{}", repo.display());
    let app = root.join("app");
    make_app(
        &app,
        &format!("mathlib = {{ git = \"{}\", tag = \"v1\" }}\n", url),
        "import mathlib\n\nfn main():\n    println(mathlib.answer())\n",
    );
    let out = run_bone(&app, &cache, &["run"]);
    assert_eq!(out.code, 0, "stderr: {}", out.stderr);
    assert_eq!(out.stdout.trim(), "42", "tag v1 checkout, not HEAD");

    let lock = std::fs::read_to_string(app.join("bone.lock")).unwrap();
    assert!(lock.contains(&format!("source = \"git+{}#", url)), "{}", lock);
    // Cache layout: $BONE_CACHE/git/mathlib-<hash>
    let git_cache = cache.join("git");
    let entries: Vec<_> = std::fs::read_dir(&git_cache).unwrap().flatten().collect();
    assert_eq!(entries.len(), 1);
    assert!(entries[0].file_name().to_string_lossy().starts_with("mathlib-"));

    // Second run reuses the cache; --locked passes.
    let out = run_bone(&app, &cache, &["run", "--locked"]);
    assert_eq!(out.code, 0, "stderr: {}", out.stderr);
    assert_eq!(out.stdout.trim(), "42");
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn init_new_and_add_commands() {
    let root = temp_dir();
    let cache = root.join("cache");

    // bone new: manifest with edition, runnable by directory.
    let out = run_bone(&root, &cache, &["new", "my_app"]);
    assert_eq!(out.code, 0, "stderr: {}", out.stderr);
    let toml = std::fs::read_to_string(root.join("my_app/bone.toml")).unwrap();
    assert!(toml.contains("edition = \"2027\""), "{}", toml);
    assert!(toml.contains("name = \"my_app\""), "{}", toml);
    let out = run_bone(&root, &cache, &["run", "my_app"]);
    assert_eq!(out.code, 0, "stderr: {}", out.stderr);
    assert_eq!(out.stdout.trim(), "Hello from Bone!");

    // bone init in an empty dir, then refuse to overwrite.
    let proj = root.join("proj");
    std::fs::create_dir_all(&proj).unwrap();
    let out = run_bone(&proj, &cache, &["init"]);
    assert_eq!(out.code, 0, "stderr: {}", out.stderr);
    assert!(proj.join("bone.toml").is_file() && proj.join("main.bone").is_file());
    let out = run_bone(&proj, &cache, &["init"]);
    assert_ne!(out.code, 0);
    assert!(out.stderr.contains("refusing to overwrite"), "{}", out.stderr);

    // bone add --path edits the manifest, resolves and locks.
    make_lib(&root.join("mathlib"), "mathlib", "",
             "pub fn answer() -> Int:\n    return 42\n");
    let out = run_bone(&proj, &cache, &["add", "mathlib", "--path", "../mathlib"]);
    assert_eq!(out.code, 0, "stderr: {}", out.stderr);
    let toml = std::fs::read_to_string(proj.join("bone.toml")).unwrap();
    assert!(toml.contains("mathlib = { path = \"../mathlib\" }"), "{}", toml);
    let lock = std::fs::read_to_string(proj.join("bone.lock")).unwrap();
    assert!(lock.contains("name = \"mathlib\""), "{}", lock);
    write(&proj.join("main.bone"),
          "import mathlib\n\nfn main():\n    println(mathlib.answer())\n");
    let out = run_bone(&proj, &cache, &["run"]);
    assert_eq!(out.code, 0, "stderr: {}", out.stderr);
    assert_eq!(out.stdout.trim(), "42");

    // A failing add rolls the manifest back.
    let before = std::fs::read_to_string(proj.join("bone.toml")).unwrap();
    let out = run_bone(&proj, &cache, &["add", "ghost", "--path", "../ghost"]);
    assert_ne!(out.code, 0);
    assert_eq!(std::fs::read_to_string(proj.join("bone.toml")).unwrap(), before);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn git_dep_rejects_option_like_url_and_ref() {
    let root = temp_dir();
    let cache = root.join("cache");
    let app = root.join("app");
    make_app(&app, "evil = { git = \"--upload-pack=touch /tmp/pwned\" }\n",
             "fn main():\n    println(1)\n");
    let out = run_bone(&app, &cache, &["check"]);
    assert_ne!(out.code, 0, "option-like git url must error");
    assert!(out.stderr.contains("invalid git url") || out.stdout.contains("invalid git url"),
        "stdout={} stderr={}", out.stdout, out.stderr);
    make_app(&app, "evil = { git = \"https://example.invalid/x.git\", rev = \"--help\" }\n",
             "fn main():\n    println(1)\n");
    let out = run_bone(&app, &cache, &["check"]);
    assert_ne!(out.code, 0, "option-like rev must error");
    assert!(out.stderr.contains("invalid rev") || out.stdout.contains("invalid rev"),
        "stdout={} stderr={}", out.stdout, out.stderr);
}
