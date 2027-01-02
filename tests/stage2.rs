// Stage 2 self-hosting tests: the Bone-written codegen compiles
// programs, and the Bone-written compiler compiles itself to a
// byte-identical fixed point.
//
// Chain: Stage 0 (Rust) builds selfhost/main.bone -> bone2.
// bone2 builds examples -> native ELFs that run.
// bone2 builds selfhost/main.bone -> frontend2.
// frontend2 builds selfhost/main.bone -> stage3.
// frontend2 and stage3 must be byte-identical.
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::Command;

fn bone() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_bone"))
}

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn run(cmd: &mut Command) -> (i32, String, String) {
    let out = cmd.output().unwrap();
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).to_string(),
        String::from_utf8_lossy(&out.stderr).to_string(),
    )
}

fn chmod_x(path: &PathBuf) {
    let mut perms = std::fs::metadata(path).unwrap().permissions();
    perms.set_mode(0o755);
    std::fs::set_permissions(path, perms).unwrap();
}

#[test]
fn stage2_codegen_and_fixed_point() {
    if !cfg!(target_os = "linux") || !cfg!(target_arch = "x86_64") {
        return; // Stage 2 backend is Linux x86_64 only.
    }
    let dir = std::env::temp_dir().join(format!("bone_stage2_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let main_bone = root().join("selfhost/main.bone");

    // Stage 0 builds the Bone-written compiler.
    let bone2 = dir.join("bone2");
    let (code, _out, err) = run(Command::new(bone())
        .arg("build")
        .arg(&main_bone)
        .arg("-o")
        .arg(&bone2));
    assert_eq!(code, 0, "stage0 build selfhost: {err}");

    // Bone-written codegen compiles examples that run correctly.
    for (example, expected) in [
        ("hello", "Hello from Bone!\n"),
        ("player", "Elon is strong: HP 75 level 2\n"),
    ] {
        let exe = dir.join(example);
        let (code, _out, err) = run(Command::new(&bone2)
            .arg("build")
            .arg(root().join(format!("examples/{example}.bone")))
            .arg("-o")
            .arg(&exe));
        assert_eq!(code, 0, "bone2 build {example}: {err}");
        chmod_x(&exe);
        let (code, out, err) = run(&mut Command::new(&exe));
        assert_eq!(code, 0, "run {example}: {err}");
        assert_eq!(out, expected, "{example} output");
    }

    // Self-compile fixed point: bone2 -> frontend2 -> stage3,
    // frontend2 and stage3 byte-identical.
    let frontend2 = dir.join("bone-frontend2");
    let (code, _out, err) = run(Command::new(&bone2)
        .arg("build")
        .arg(&main_bone)
        .arg("-o")
        .arg(&frontend2));
    assert_eq!(code, 0, "bone2 build selfhost: {err}");
    chmod_x(&frontend2);

    let stage3 = dir.join("bone-stage3");
    let (code, _out, err) = run(Command::new(&frontend2)
        .arg("build")
        .arg(&main_bone)
        .arg("-o")
        .arg(&stage3));
    assert_eq!(code, 0, "frontend2 build selfhost: {err}");

    let a = std::fs::read(&frontend2).unwrap();
    let b = std::fs::read(&stage3).unwrap();
    assert_eq!(a.len(), b.len(), "fixed-point size");
    assert!(a == b, "fixed-point bytes must be identical");

    let _ = std::fs::remove_dir_all(&dir);
}
