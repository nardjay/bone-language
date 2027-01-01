// Bone integration tests: compile real .bone programs to native code and run them.
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};

static COUNTER: AtomicUsize = AtomicUsize::new(0);

fn bone() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_bone"))
}

fn temp_dir() -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let dir = std::env::temp_dir().join(format!("bone_test_{}_{}", std::process::id(), n));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

struct Output {
    stdout: String,
    stderr: String,
    code: i32,
}

fn run_src(src: &str) -> Output {
    run_src_args(src, &[], None)
}

fn run_src_args(src: &str, args: &[&str], stdin: Option<&str>) -> Output {
    let dir = temp_dir();
    let file = dir.join("main.bone");
    std::fs::write(&file, src).unwrap();
    let mut cmd = Command::new(bone());
    cmd.arg("run").arg(&file);
    if !args.is_empty() {
        cmd.arg("--").args(args);
    }
    cmd.current_dir(&dir);
    if stdin.is_some() {
        cmd.stdin(Stdio::piped());
    }
    cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = cmd.spawn().unwrap();
    if let Some(input) = stdin {
        child.stdin.take().unwrap().write_all(input.as_bytes()).unwrap();
    }
    let out = child.wait_with_output().unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    Output {
        stdout: String::from_utf8_lossy(&out.stdout).to_string(),
        stderr: String::from_utf8_lossy(&out.stderr).to_string(),
        code: out.status.code().unwrap_or(-1),
    }
}

fn check_src(src: &str) -> Output {
    let dir = temp_dir();
    let file = dir.join("main.bone");
    std::fs::write(&file, src).unwrap();
    let out = Command::new(bone()).arg("check").arg(&file).output().unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    Output {
        stdout: String::from_utf8_lossy(&out.stdout).to_string(),
        stderr: String::from_utf8_lossy(&out.stderr).to_string(),
        code: out.status.code().unwrap_or(-1),
    }
}

macro_rules! run_test {
    ($name:ident, $src:expr, $expected:expr) => {
        #[test]
        fn $name() {
            let out = run_src($src);
            assert_eq!(out.code, 0, "stderr: {}", out.stderr);
            assert_eq!(out.stdout.trim(), $expected);
        }
    };
}

macro_rules! error_test {
    ($name:ident, $src:expr, $needle:expr) => {
        #[test]
        fn $name() {
            let out = check_src($src);
            assert_ne!(out.code, 0, "expected failure, stdout: {}", out.stdout);
            assert!(
                out.stderr.contains($needle),
                "stderr {:?} should contain {:?}",
                out.stderr,
                $needle
            );
        }
    };
}

run_test!(hello, "fn main():\n    println(\"Hello from Bone!\")\n", "Hello from Bone!");
run_test!(arithmetic, "fn main():\n    println(2 + 3 * 4)\n    println(17 % 5)\n    println(2 << 10)\n", "14\n2\n2048");
run_test!(interpolation, "fn main():\n    let hp = 75\n    println(\"HP {hp} of {hp + 25}\")\n", "HP 75 of 100");
run_test!(if_elif_else, "fn main():\n    let x = 7\n    if x > 10:\n        println(\"big\")\n    elif x > 5:\n        println(\"mid\")\n    else:\n        println(\"small\")\n", "mid");
run_test!(while_loop, "fn main():\n    let mut i = 0\n    let mut sum = 0\n    while i < 5:\n        sum += i\n        i += 1\n    println(sum)\n", "10");
run_test!(for_range, "fn main():\n    let mut sum = 0\n    for i in 1..=100:\n        sum += i\n    println(sum)\n", "5050");
run_test!(for_vec, "fn main():\n    let mut sum = 0\n    for n in [1, 2, 3, 4]:\n        sum += n\n    println(sum)\n", "10");
run_test!(recursion_fib, "fn fib(n: Int) -> Int:\n    if n < 2:\n        return n\n    return fib(n - 1) + fib(n - 2)\n\nfn main():\n    println(fib(15))\n", "610");
run_test!(struct_and_method, "struct Point:\n    x: Int\n    y: Int\n\nimpl Point:\n    fn sum(self) -> Int:\n        return self.x + self.y\n\nfn main():\n    let p = Point(x=3, y=4)\n    println(p.sum())\n", "7");
run_test!(enum_match, "enum Event:\n    Damage(amount: Int)\n    Heal(amount: Int)\n    Idle\n\nfn apply(hp: Int, e: Event) -> Int:\n    match e:\n        Event.Damage(a):\n            return hp - a\n        Event.Heal(a):\n            return hp + a\n        Event.Idle:\n            return hp\n\nfn main():\n    println(apply(100, Event.Damage(35)))\n    println(apply(65, Event.Heal(10)))\n", "65\n75");
run_test!(match_expr, "fn main():\n    let grade = match 85:\n        90..100: \"A\"\n        80..89: \"B\"\n        _: \"C\"\n    println(grade)\n", "B");
run_test!(match_guard, "fn main():\n    let x = 42\n    match x:\n        n if n > 100:\n            println(\"huge\")\n        n if n > 10:\n            println(\"big {n}\")\n        _:\n            println(\"small\")\n", "big 42");
run_test!(option_result, "fn div(a: Int, b: Int) -> Result<Int, String>:\n    if b == 0:\n        return Err(\"div by zero\")\n    return Ok(a / b)\n\nfn calc() -> Result<Int, String>:\n    let x = div(10, 2)?\n    return Ok(x + 1)\n\nfn main():\n    println(calc().unwrap())\n    println(div(1, 0).unwrap_or(9))\n    let o: Option<Int> = Some(5)\n    println(o.map(|v| v * 2).unwrap())\n", "6\n9\n10");
run_test!(if_let, "fn main():\n    let o: Option<Int> = Some(3)\n    if let Some(v) = o:\n        println(v)\n    else:\n        println(\"none\")\n", "3");
run_test!(closures_capture, "fn main():\n    let base = 100\n    let add = |x| x + base\n    println(add(5))\n    let nums = [1, 2, 3]\n    println(nums.map(|n| n * 10))\n    println(nums.filter(|n| n > 1))\n    println(nums.fold(0, |acc, n| acc + n))\n", "105\n[10, 20, 30]\n[2, 3]\n6");
run_test!(generics, "fn identity<T>(x: T) -> T:\n    return x\n\nstruct Box<T>:\n    value: T\n\nfn main():\n    println(identity(42))\n    println(identity(\"bone\"))\n    println(Box(value=7).value)\n", "42\nbone\n7");
run_test!(trait_default, "trait Named:\n    fn name(self) -> String\n    fn shout(self) -> String:\n        return self.name().upper() + \"!\"\n\nstruct Hero:\n    title: String\n\nimpl Named for Hero:\n    fn name(self) -> String:\n        return self.title\n\nfn main():\n    println(Hero(title=\"bone\").shout())\n", "BONE!");
run_test!(strings, "fn main():\n    let s = \"  Bone Language  \"\n    println(s.trim().lower())\n    println(\"a,b,c\".split(\",\"))\n    println([\"x\", \"y\"].join(\"-\"))\n    println(\"hello\".replace(\"l\", \"L\"))\n    println(\"héllo\".char_count())\n", "bone language\n[a, b, c]\nx-y\nheLLo\n5");
run_test!(vec_methods, "fn main():\n    let mut nums = [5, 3, 8, 1]\n    nums.push(9)\n    nums.sort()\n    println(nums)\n    println(nums.pop().unwrap())\n    println(nums.sum())\n    println(nums[1..3])\n", "[1, 3, 5, 8, 9]\n9\n17\n[3, 5]");
run_test!(map_methods, "fn main():\n    let mut scores: Map<String, Int> = {\"elon\": 100, \"bone\": 90}\n    println(scores.get(\"elon\").unwrap())\n    println(scores.get_or(\"missing\", 7))\n    scores.set(\"new\", 1)\n    println(scores.len())\n    println(scores.has(\"bone\"))\n", "100\n7\n3\ntrue");
run_test!(floats, "fn main():\n    println(3.5 + 1.5)\n    println(to_int(9.9))\n    println(to_float(3))\n    println(parse_float(\"2.5\").unwrap())\n", "5\n9\n3\n2.5");
run_test!(bool_logic, "fn main():\n    println(true and not false)\n    println(false or true)\n    println(1 < 2 && 3 > 2)\n", "true\ntrue\ntrue");
run_test!(ternary, "fn main():\n    let hp = 75\n    println(\"strong\" if hp > 50 else \"weak\")\n", "strong");
run_test!(tuples, "fn main():\n    let pair = (1, \"one\")\n    let (a, b) = pair\n    println(a)\n    println(b)\n", "1\none");
run_test!(default_and_named_args, "fn greet(name: String, punct: String = \"!\") -> String:\n    return \"Hello {name}{punct}\"\n\nfn main():\n    println(greet(\"Elon\"))\n    println(greet(\"Elon\", punct=\"?\"))\n", "Hello Elon!\nHello Elon?");
run_test!(const_and_comptime, "const MAX: Int = 100\n\nfn main():\n    let x = comptime:\n        6 * 7\n    println(MAX + x)\n", "142");
run_test!(macro_expand, "macro double_it(x):\n    x + x\n\nfn main():\n    println(double_it!(21))\n", "42");
run_test!(unsafe_pointer, "fn main():\n    let mut hp = 100\n    unsafe:\n        let p: *mut Int = ptr_mut_of(hp)\n        *p = 9999\n        asm!(\"nop\")\n    println(hp)\n", "9999");
run_test!(repr_c_size, "#[repr(C)]\nstruct Header:\n    magic: U32\n    version: U16\n    flags: U16\n\nfn main():\n    println(size_of<Header>())\n    println(align_of<Header>())\n", "8\n4");
run_test!(labeled_break, "fn main():\n    let mut found = 0\n    for i in 0..10 outer:\n        for j in 0..10:\n            if i * j == 12:\n                found = i * 100 + j\n                break outer\n    println(found)\n", "206");
run_test!(while_let, "fn main():\n    let mut stack = [1, 2, 3]\n    let mut sum = 0\n    while let Some(v) = stack.pop():\n        sum += v\n    println(sum)\n", "6");
run_test!(let_else, "fn main():\n    let o: Option<Int> = Some(3)\n    let Some(v) = o else:\n        panic(\"nope\")\n    println(v)\n", "3");
run_test!(struct_update, "struct Player:\n    name: String\n    hp: Int\n\nfn main():\n    let p = Player(name=\"Elon\", hp=100)\n    let hurt = Player(..p, hp=50)\n    println(\"{hurt.name} {hurt.hp}\")\n", "Elon 50");
run_test!(fixed_array, "fn main():\n    let arr: [Int; 3] = [10, 20, 30]\n    println(arr[1])\n    println(arr.len())\n", "20\n3");
run_test!(raw_string, "fn main():\n    let p = r\"C:\\path\"\n    println(p.len())\n", "7");
run_test!(std_math, "import std.math\n\nfn main():\n    println(math.max(3, 9))\n    println(math.clamp(15, 0, 10))\n    println(math.sqrt(16.0))\n", "9\n10\n4");
run_test!(std_string_list, "import std.string\nimport std.list\n\nfn main():\n    println(string.upper(\"bone\"))\n    println(list.range(0, 5))\n    println(list.sum([1, 2, 3]))\n", "BONE\n[0, 1, 2, 3, 4]\n6");
run_test!(std_json, "import std.json\n\nfn main():\n    let doc = json.parse(\"\\{\\\"name\\\": \\\"Elon\\\", \\\"hp\\\": 75\\}\").unwrap()\n    println(doc.get(\"name\").unwrap().as_string().unwrap())\n    println(doc.get(\"hp\").unwrap().as_int().unwrap())\n", "Elon\n75");
run_test!(std_random_deterministic, "import std.random\n\nfn main():\n    random.seed(7)\n    let a = random.range(1, 100)\n    random.seed(7)\n    println(random.range(1, 100) == a)\n", "true");
run_test!(std_sys, "import std.sys\n\nfn main():\n    println(sys.platform())\n    println(sys.arch())\n", "linux\nx86_64");
error_test!(err_shadowing_same_block, "fn main():\n    let x = 1\n    let x = 2\n    println(x)\n", "already declared");
run_test!(string_index_char, "fn main():\n    println(\"abc\"[1])\n    println(\"bone\".chars())\n", "b\n[b, o, n, e]");
run_test!(higher_order_fn, "fn twice(f: fn(Int) -> Int, x: Int) -> Int:\n    return f(f(x))\n\nfn inc(x: Int) -> Int:\n    return x + 1\n\nfn main():\n    println(twice(inc, 10))\n    println(twice(|v| v * 3, 2))\n", "12\n18");

#[test]
fn exit_code_is_returned() {
    let out = run_src("fn main() -> Int:\n    return 7\n");
    assert_eq!(out.code, 7);
}

#[test]
fn args_exclude_program_name() {
    let out = run_src_args(
        "fn main(args: Vec<String>):\n    println(args.len())\n    println(args[0])\n",
        &["hello"],
        None,
    );
    assert_eq!(out.code, 0, "{}", out.stderr);
    assert_eq!(out.stdout.trim(), "1\nhello");
}

#[test]
fn read_line_from_stdin() {
    let out = run_src_args(
        "fn main():\n    let line = read_line()\n    println(\"got: {line}\")\n",
        &[],
        Some("bone\n"),
    );
    assert_eq!(out.code, 0, "{}", out.stderr);
    assert_eq!(out.stdout.trim(), "got: bone");
}

#[test]
fn file_round_trip() {
    let out = run_src(
        "import std.file\n\nfn main():\n    file.write(\"demo.txt\", \"native bone\\n\").unwrap()\n    print(file.read(\"demo.txt\").unwrap())\n    println(file.exists(\"demo.txt\"))\n    file.delete(\"demo.txt\").unwrap()\n    println(file.exists(\"demo.txt\"))\n",
    );
    assert_eq!(out.code, 0, "{}", out.stderr);
    assert_eq!(out.stdout.trim(), "native bone\ntrue\nfalse");
}

#[test]
fn overflow_panics() {
    let out = run_src("fn main():\n    let x = 9223372036854775807\n    println(x + 1)\n");
    assert_eq!(out.code, 101);
    assert!(out.stderr.contains("integer overflow"), "{}", out.stderr);
}

#[test]
fn bounds_panics() {
    let out = run_src("fn main():\n    let v = [1, 2, 3]\n    println(v[10])\n");
    assert_eq!(out.code, 101);
    assert!(out.stderr.contains("index out of bounds"), "{}", out.stderr);
}

#[test]
fn div_zero_panics() {
    let out = run_src("fn main():\n    let y = 0\n    println(10 / y)\n");
    assert_eq!(out.code, 101);
    assert!(out.stderr.contains("division by zero"), "{}", out.stderr);
}

#[test]
fn cast_out_of_range_panics() {
    let out = run_src("fn main():\n    println(300 as U8)\n");
    assert_eq!(out.code, 101);
    assert!(out.stderr.contains("cast to U8 out of range"), "{}", out.stderr);
}

#[test]
fn deep_recursion_panics_cleanly_not_segfault() {
    // Unbounded recursion must hit the call-depth guard (panic, exit 101),
    // never a native stack-overflow segfault (signal / code -1 here).
    let out = run_src(
        "fn dive(n: Int) -> Int:\n    return dive(n + 1)\n\nfn main():\n    println(dive(0))\n",
    );
    assert_eq!(out.code, 101, "stderr: {}", out.stderr);
    assert!(out.stderr.contains("stack overflow"), "{}", out.stderr);
}

#[test]
fn moderate_recursion_still_works() {
    let out = run_src(
        "fn sum(n: Int) -> Int:\n    if n == 0:\n        return 0\n    return n + sum(n - 1)\n\nfn main():\n    println(sum(1000))\n",
    );
    assert_eq!(out.code, 0, "stderr: {}", out.stderr);
    assert_eq!(out.stdout.trim(), "500500");
}

error_test!(err_immutable, "fn main():\n    let x = 1\n    x = 2\n", "immutable");
error_test!(err_unknown_name, "fn main():\n    println(hp)\n", "unknown name 'hp'");
error_test!(err_type_mismatch, "fn main():\n    let x: Int = \"hi\"\n", "type mismatch");
error_test!(err_nonexhaustive, "enum E:\n    A\n    B\n\nfn f(e: E) -> Int:\n    match e:\n        E.A:\n            return 1\n\nfn main():\n    println(f(E.A))\n", "not exhaustive");
error_test!(err_tab, "fn main():\n\tprintln(\"hi\")\n", "tab character");
error_test!(err_semicolon, "fn main():\n    println(\"hi\");\n", "semicolons are not used");
error_test!(err_unsafe_required, "fn main():\n    let mut x = 1\n    let p = ptr_mut_of(x)\n    println(x)\n", "only allowed inside unsafe");
error_test!(err_null, "fn main():\n    let x = null\n", "unknown name 'null'");
error_test!(err_wrong_arg_count, "fn add(a: Int, b: Int) -> Int:\n    return a + b\n\nfn main():\n    println(add(1))\n", "takes 2 argument");
error_test!(err_missing_return, "fn f() -> Int:\n    let x = 1\n\nfn main():\n    println(f())\n", "return");
error_test!(err_chained_comparison, "fn main():\n    println(1 < 2 < 3)\n", "cannot be chained");
error_test!(err_asm_unsupported, "fn main():\n    unsafe:\n        asm!(\"mov rax, 1\")\n", "asm!");

#[test]
fn check_json_ok_and_error() {
    let dir = temp_dir();
    let good = dir.join("good.bone");
    std::fs::write(&good, "fn main():\n    println(\"hi\")\n").unwrap();
    let out = Command::new(bone()).arg("check").arg("--json").arg(&good).output().unwrap();
    assert!(out.status.success());
    assert!(String::from_utf8_lossy(&out.stdout).contains("\"ok\":true"));
    let bad = dir.join("bad.bone");
    std::fs::write(&bad, "fn main():\n    let x: Int = \"hi\"\n").unwrap();
    let out = Command::new(bone()).arg("check").arg("--json").arg(&bad).output().unwrap();
    assert!(!out.status.success());
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(text.contains("\"ok\":false"), "{}", text);
    assert!(text.contains("\"line\":2"), "{}", text);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn fmt_is_idempotent() {
    let dir = temp_dir();
    let file = dir.join("main.bone");
    std::fs::write(&file, "import std.math\n\nfn main():\n    let x=1\n    println( x )\n").unwrap();
    let out = Command::new(bone()).arg("fmt").arg(&file).output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let once = std::fs::read_to_string(&file).unwrap();
    let out = Command::new(bone()).arg("fmt").arg("--check").arg(&file).output().unwrap();
    assert!(out.status.success(), "fmt --check after fmt must pass");
    let out = Command::new(bone()).arg("fmt").arg(&file).output().unwrap();
    assert!(out.status.success());
    let twice = std::fs::read_to_string(&file).unwrap();
    assert_eq!(once, twice);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn bone_new_creates_runnable_project() {
    let dir = temp_dir();
    let proj = dir.join("myproj");
    let out = Command::new(bone()).arg("new").arg(&proj).output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert!(proj.join("main.bone").exists());
    assert!(proj.join("bone.toml").exists());
    let out = Command::new(bone()).arg("run").arg(proj.join("main.bone")).output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert!(String::from_utf8_lossy(&out.stdout).contains("Hello"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn bone_test_runs_test_fns() {
    let dir = temp_dir();
    let file = dir.join("main.bone");
    std::fs::write(
        &file,
        "fn add(a: Int, b: Int) -> Int:\n    return a + b\n\n#[test]\nfn test_add():\n    assert_eq(add(2, 3), 5)\n\nfn main():\n    println(add(1, 2))\n",
    )
    .unwrap();
    let out = Command::new(bone()).arg("test").arg(&file).output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(text.contains("ok test_add"), "{}", text);
    assert!(text.contains("1 test(s) passed"), "{}", text);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn bone_audit_lists_unsafe() {
    let dir = temp_dir();
    let file = dir.join("main.bone");
    std::fs::write(
        &file,
        "fn main():\n    let mut x = 1\n    unsafe:\n        let p = ptr_mut_of(x)\n        *p = 2\n    println(x)\n",
    )
    .unwrap();
    let out = Command::new(bone()).arg("audit").arg(&file).output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(text.contains("unsafe"), "{}", text);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn modules_and_privacy() {
    let dir = temp_dir();
    std::fs::write(
        dir.join("greeter.bone"),
        "pub fn greet(name: String) -> String:\n    return \"Hello, {name}!\"\n\nfn secret() -> Int:\n    return 42\n",
    )
    .unwrap();
    let main = dir.join("main.bone");
    std::fs::write(&main, "import greeter\n\nfn main():\n    println(greeter.greet(\"Elon\"))\n").unwrap();
    let out = Command::new(bone()).arg("run").arg(&main).current_dir(&dir).output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "Hello, Elon!");
    std::fs::write(&main, "import greeter\n\nfn main():\n    println(greeter.secret())\n").unwrap();
    let out = Command::new(bone()).arg("check").arg(&main).current_dir(&dir).output().unwrap();
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("private"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn circular_import_is_error() {
    let dir = temp_dir();
    std::fs::write(dir.join("a.bone"), "import b\n\nfn main():\n    println(b.f())\n").unwrap();
    std::fs::write(dir.join("b.bone"), "import a\n\npub fn f() -> Int:\n    return 1\n").unwrap();
    let out = Command::new(bone()).arg("check").arg(dir.join("a.bone")).output().unwrap();
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("circular import"));
    let _ = std::fs::remove_dir_all(&dir);
}


fn write_files(dir: &PathBuf, files: &[(&str, &str)]) {
    for (name, src) in files {
        let path = dir.join(name);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        std::fs::write(&path, src).unwrap();
    }
}

fn run_files(files: &[(&str, &str)], main: &str) -> Output {
    let dir = temp_dir();
    write_files(&dir, files);
    let out = Command::new(bone())
        .arg("run")
        .arg(dir.join(main))
        .current_dir(&dir)
        .output()
        .unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    Output {
        stdout: String::from_utf8_lossy(&out.stdout).to_string(),
        stderr: String::from_utf8_lossy(&out.stderr).to_string(),
        code: out.status.code().unwrap_or(-1),
    }
}

fn check_files(files: &[(&str, &str)], main: &str) -> Output {
    let dir = temp_dir();
    write_files(&dir, files);
    let out = Command::new(bone())
        .arg("check")
        .arg(dir.join(main))
        .current_dir(&dir)
        .output()
        .unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    Output {
        stdout: String::from_utf8_lossy(&out.stdout).to_string(),
        stderr: String::from_utf8_lossy(&out.stderr).to_string(),
        code: out.status.code().unwrap_or(-1),
    }
}

#[test]
fn duplicate_fn_names_across_modules() {
    let out = run_files(
        &[
            ("a.bone", "pub fn helper() -> String:\n    return \"a\"\n\npub fn call_helper() -> String:\n    return helper()\n\npub fn add(x: Int, y: Int) -> Int:\n    return x + y\n\npub fn id<T>(v: T) -> T:\n    return v\n"),
            ("b.bone", "pub fn helper() -> String:\n    return \"b\"\n\npub fn call_helper() -> String:\n    return helper()\n\npub fn add(x: Int, y: Int) -> Int:\n    return x * y\n\npub fn id<T>(v: T) -> T:\n    return v\n"),
            ("greeter.bone", "pub fn greet() -> String:\n    return \"mod\"\n"),
            ("main.bone", "import a\nimport b\nimport greeter\n\nfn helper() -> String:\n    return \"main\"\n\nfn greeter_greet() -> String:\n    return \"mainfn\"\n\nfn main():\n    println(helper())\n    println(a.helper())\n    println(b.helper())\n    println(a.call_helper())\n    println(b.call_helper())\n    println(a.add(2, 3))\n    println(b.add(2, 3))\n    println(a.id(1))\n    println(b.id(\"x\"))\n    let f = a.helper\n    let g = b.helper\n    println(f())\n    println(g())\n    println(greeter_greet())\n    println(greeter.greet())\n"),
        ],
        "main.bone",
    );
    assert_eq!(out.code, 0, "stderr: {}", out.stderr);
    assert_eq!(
        out.stdout.trim(),
        "main\na\nb\na\nb\n5\n6\n1\nx\na\nb\nmainfn\nmod"
    );
}

#[test]
fn duplicate_fn_ambiguous_and_private() {
    let a = "fn base() -> Int:\n    return 10\n\npub fn helper() -> String:\n    return \"a\"\n";
    let b = "fn base() -> Int:\n    return 20\n\npub fn helper() -> String:\n    return \"b\"\n";
    // unqualified call with two pub candidates is ambiguous
    let out = check_files(
        &[("a.bone", a), ("b.bone", b), ("main.bone", "import a\nimport b\n\nfn main():\n    println(helper())\n")],
        "main.bone",
    );
    assert_ne!(out.code, 0);
    assert!(out.stderr.contains("ambiguous"), "{}", out.stderr);
    // private fn stays private, qualified call and as a value
    for main in [
        "import a\n\nfn main():\n    println(a.base())\n",
        "import a\n\nfn main():\n    let f = a.base\n    println(f())\n",
        "import a\n\nfn main():\n    println(base())\n",
    ] {
        let out = check_files(&[("a.bone", a), ("main.bone", main)], "main.bone");
        assert_ne!(out.code, 0, "main: {}", main);
        assert!(out.stderr.contains("private"), "{}", out.stderr);
    }
    // a wrong qualifier does not silently call another module's fn
    let out = check_files(
        &[("a.bone", a), ("main.bone", "import a\n\nfn main():\n    println(wrong.helper())\n")],
        "main.bone",
    );
    assert_ne!(out.code, 0);
    assert!(out.stderr.contains("unknown name 'wrong'"), "{}", out.stderr);
    // missing fn in a real module
    let out = check_files(
        &[("a.bone", a), ("main.bone", "import a\n\nfn main():\n    println(a.missing())\n")],
        "main.bone",
    );
    assert_ne!(out.code, 0);
    assert!(out.stderr.contains("module a has no function 'missing'"), "{}", out.stderr);
    // unique pub fn still callable unqualified (pre-namespacing style)
    let out = check_files(
        &[("a.bone", a), ("main.bone", "import a\n\nfn main():\n    println(helper())\n")],
        "main.bone",
    );
    assert_eq!(out.code, 0, "stderr: {}", out.stderr);
    // duplicate fn in the same module is still an error
    let out = check_files(
        &[("main.bone", "fn f() -> Int:\n    return 1\n\nfn f() -> Int:\n    return 2\n\nfn main():\n    println(f())\n")],
        "main.bone",
    );
    assert_ne!(out.code, 0);
    assert!(out.stderr.contains("already defined"), "{}", out.stderr);
}

#[test]
fn nested_modules_aliases_and_ambiguous_qualifier() {
    let out = run_files(
        &[
            ("x/util.bone", "pub fn who() -> String:\n    return \"x\"\n"),
            ("y/util.bone", "pub fn who() -> String:\n    return \"y\"\n"),
            ("game/player.bone", "pub fn heal(v: Int) -> Int:\n    return v + 1\n"),
            ("main.bone", "import x.util as xu\nimport y.util as yu\nimport game.player\n\nfn main():\n    println(xu.who())\n    println(yu.who())\n    println(x.util.who())\n    println(y.util.who())\n    println(player.heal(1))\n    println(game.player.heal(2))\n    let f = game.player.heal\n    println(f(3))\n"),
        ],
        "main.bone",
    );
    assert_eq!(out.code, 0, "stderr: {}", out.stderr);
    assert_eq!(out.stdout.trim(), "x\ny\nx\ny\n2\n3\n4");
    // same last segment imported twice without aliases: qualifier ambiguous
    let out = check_files(
        &[
            ("x/util.bone", "pub fn who() -> String:\n    return \"x\"\n"),
            ("y/util.bone", "pub fn who() -> String:\n    return \"y\"\n"),
            ("main.bone", "import x.util\nimport y.util\n\nfn main():\n    println(util.who())\n"),
        ],
        "main.bone",
    );
    assert_ne!(out.code, 0);
    assert!(out.stderr.contains("ambiguous"), "{}", out.stderr);
}

#[test]
fn module_main_does_not_replace_entry() {
    let out = run_files(
        &[
            ("helper.bone", "fn main() -> Int:\n    return 99\n\npub fn run() -> String:\n    return \"run\"\n"),
            ("main.bone", "import helper\n\nfn main():\n    println(helper.run())\n"),
        ],
        "main.bone",
    );
    assert_eq!(out.code, 0, "stderr: {}", out.stderr);
    assert_eq!(out.stdout.trim(), "run");
}

#[test]
fn duplicate_fn_defaults_and_comptime() {
    let out = run_files(
        &[
            ("a.bone", "fn base() -> Int:\n    return 10\n\npub fn with_default(v: Int = base()) -> Int:\n    return v\n\npub const A_VAL: Int = base()\n\npub fn computed() -> Int:\n    let x = comptime:\n        base()\n    return x\n"),
            ("b.bone", "fn base() -> Int:\n    return 20\n\npub fn with_default(v: Int = base()) -> Int:\n    return v\n\npub const B_VAL: Int = base()\n\npub fn computed() -> Int:\n    let x = comptime:\n        base()\n    return x\n"),
            ("main.bone", "import a\nimport b\n\nconst FROM_A: Int = a.with_default()\nconst FROM_B: Int = b.with_default()\n\nfn main():\n    println(a.with_default())\n    println(b.with_default())\n    println(A_VAL)\n    println(B_VAL)\n    println(FROM_A)\n    println(FROM_B)\n    println(a.computed())\n    println(b.computed())\n"),
        ],
        "main.bone",
    );
    assert_eq!(out.code, 0, "stderr: {}", out.stderr);
    assert_eq!(out.stdout.trim(), "10\n20\n10\n20\n10\n20\n10\n20");
}

#[test]
fn local_module_shadows_leaked_std_alias() {
    // usesstd imports std.math; the local math module imported by main
    // must win over the leaked std alias for math.max(...)
    let out = run_files(
        &[
            ("usesstd.bone", "import std.math\n\npub fn f() -> Int:\n    return math.max(1, 2)\n"),
            ("math.bone", "pub fn max(x: Int, y: Int) -> Int:\n    return x * 100 + y\n"),
            ("main.bone", "import math\nimport usesstd\n\nfn main():\n    println(math.max(3, 9))\n    println(usesstd.f())\n"),
        ],
        "main.bone",
    );
    assert_eq!(out.code, 0, "stderr: {}", out.stderr);
    assert_eq!(out.stdout.trim(), "309\n2");
}

#[test]
fn duplicate_struct_names_across_modules() {
    let a = "pub struct Point:\n    pub x: Int\n    pub y: Int\n\npub fn make() -> Point:\n    return Point(x=1, y=2)\n\npub fn sum(p: Point) -> Int:\n    return p.x + p.y\n\nimpl Point:\n    fn total(self) -> Int:\n        return self.x * 10 + self.y\n";
    let b = "pub struct Point:\n    pub x: Int\n    pub label: String\n    pub extra: Int\n\npub fn make() -> Point:\n    return Point(x=9, label=\"b\", extra=3)\n\npub fn describe(p: Point) -> String:\n    return p.label\n\nimpl Point:\n    fn total(self) -> Int:\n        return self.x * 100 + self.extra\n";
    let out = run_files(
        &[
            ("a.bone", a),
            ("b.bone", b),
            ("main.bone", "import a\nimport b\n\nfn take_a(p: a.Point) -> Int:\n    return p.x\n\nfn main():\n    let pa: a.Point = a.Point(x=3, y=4)\n    let pb: b.Point = b.Point(x=5, label=\"bee\", extra=6)\n    println(pa.x + pa.y)\n    println(pb.label)\n    println(take_a(pa))\n    println(a.sum(pa))\n    println(b.describe(pb))\n    println(pa.total())\n    println(pb.total())\n    println(a.make().y)\n    println(b.make().label)\n    println(pa)\n    println(size_of<a.Point>())\n    println(size_of<b.Point>())\n"),
        ],
        "main.bone",
    );
    assert_eq!(out.code, 0, "stderr: {}", out.stderr);
    assert_eq!(
        out.stdout.trim(),
        "7\nbee\n3\n7\nbee\n34\n506\n2\nb\na.Point(x=3, y=4)\n16\n24"
    );
    // passing one module's Point where the other's is expected is an error
    let out = check_files(
        &[
            ("a.bone", a),
            ("b.bone", b),
            ("main.bone", "import a\nimport b\n\nfn take_a(p: a.Point) -> Int:\n    return p.x\n\nfn main():\n    println(take_a(b.make()))\n"),
        ],
        "main.bone",
    );
    assert_ne!(out.code, 0);
    assert!(out.stderr.contains("expected a.Point, found b.Point"), "{}", out.stderr);
}

#[test]
fn duplicate_enum_names_across_modules() {
    let a = "pub enum Color:\n    Red\n    Green(v: Int)\n";
    let b = "pub enum Color:\n    Blue\n    Green(v: Int)\n    Purple\n";
    let out = run_files(
        &[
            ("a.bone", a),
            ("b.bone", b),
            ("main.bone", "import a\nimport b\n\nfn main():\n    let ca: a.Color = a.Color.Green(7)\n    let cb = b.Color.Green(8)\n    match ca:\n        a.Color.Red:\n            println(\"a red\")\n        a.Color.Green(v):\n            println(v)\n    match cb:\n        b.Color.Blue:\n            println(\"b blue\")\n        b.Color.Green(v):\n            println(v)\n        b.Color.Purple:\n            println(\"b purple\")\n    println(a.Color.Red)\n    println(b.Color.Purple)\n"),
        ],
        "main.bone",
    );
    assert_eq!(out.code, 0, "stderr: {}", out.stderr);
    assert_eq!(out.stdout.trim(), "7\n8\na.Color.Red\nb.Color.Purple");
    // exhaustiveness is per canonical enum: b.Color needs Purple too
    let out = check_files(
        &[
            ("a.bone", a),
            ("b.bone", b),
            ("main.bone", "import a\nimport b\n\nfn main():\n    let cb = b.Color.Blue\n    match cb:\n        b.Color.Blue:\n            println(1)\n        b.Color.Green(v):\n            println(v)\n"),
        ],
        "main.bone",
    );
    assert_ne!(out.code, 0);
    assert!(out.stderr.contains("not exhaustive: missing Purple"), "{}", out.stderr);
    // arms for the wrong module's enum do not cover this one
    let out = check_files(
        &[
            ("a.bone", a),
            ("b.bone", b),
            ("main.bone", "import a\nimport b\n\nfn main():\n    let ca = a.Color.Red\n    match ca:\n        b.Color.Blue:\n            println(1)\n        b.Color.Green(v):\n            println(v)\n        b.Color.Purple:\n            println(3)\n"),
        ],
        "main.bone",
    );
    assert_ne!(out.code, 0);
    assert!(out.stderr.contains("but the matched value is a.Color"), "{}", out.stderr);
}

#[test]
fn duplicate_type_private_and_ambiguous() {
    let a = "pub struct Point:\n    pub x: Int\n    pub y: Int\n\npub enum Color:\n    Red\n    Green\n";
    let b = "pub struct Point:\n    pub x: Int\n    pub label: String\n\npub enum Color:\n    Blue\n    Green\n";
    // ambiguous unqualified type name: annotation, ctor, and enum path
    for main in [
        "import a\nimport b\n\nfn main():\n    let p: Point = a.Point(x=1, y=2)\n    println(p.x)\n",
        "import a\nimport b\n\nfn main():\n    let p = Point(x=1, y=2)\n    println(p.x)\n",
        "import a\nimport b\n\nfn main():\n    let c = Color.Red\n    println(c)\n",
    ] {
        let out = check_files(&[("a.bone", a), ("b.bone", b), ("main.bone", main)], "main.bone");
        assert_ne!(out.code, 0, "main: {}", main);
        assert!(out.stderr.contains("ambiguous"), "{}", out.stderr);
        assert!(out.stderr.contains("qualify it with its module"), "{}", out.stderr);
    }
    // unique pub type still usable unqualified (pre-namespacing style)
    let out = run_files(
        &[
            ("a.bone", a),
            ("main.bone", "import a\n\nfn main():\n    let p: Point = Point(x=1, y=2)\n    println(p.x + p.y)\n"),
        ],
        "main.bone",
    );
    assert_eq!(out.code, 0, "stderr: {}", out.stderr);
    assert_eq!(out.stdout.trim(), "3");
    // private type: ctor, annotation, field access, enum variant
    let secret = "struct Hidden:\n    pub v: Int\n\nenum Shade:\n    Dark\n    Light\n\npub fn make() -> Hidden:\n    return Hidden(v=42)\n";
    for main in [
        "import secret\n\nfn main():\n    let h = secret.Hidden(v=1)\n    println(h.v)\n",
        "import secret\n\nfn main():\n    let h: secret.Hidden = secret.make()\n    println(h.v)\n",
        "import secret\n\nfn main():\n    let h: Hidden = secret.make()\n    println(h)\n",
        "import secret\n\nfn main():\n    let h = secret.make()\n    println(h.v)\n",
        "import secret\n\nfn main():\n    let s = secret.Shade.Dark\n    println(s)\n",
    ] {
        let out = check_files(&[("secret.bone", secret), ("main.bone", main)], "main.bone");
        assert_ne!(out.code, 0, "main: {}", main);
        assert!(out.stderr.contains("private"), "{}", out.stderr);
    }
    // private field of a pub struct cannot be set from another module
    let account = "pub struct Account:\n    pub name: String\n    balance: Int\n\npub fn open(name: String) -> Account:\n    return Account(name=name, balance=0)\n";
    let out = check_files(
        &[
            ("a.bone", account),
            ("main.bone", "import a\n\nfn main():\n    let acc = a.Account(name=\"elon\", balance=999)\n    println(acc.name)\n"),
        ],
        "main.bone",
    );
    assert_ne!(out.code, 0);
    assert!(out.stderr.contains("field a.Account.balance is private"), "{}", out.stderr);
}

#[test]
fn duplicate_type_main_module_and_nested() {
    let out = run_files(
        &[
            ("a.bone", "pub struct Point:\n    pub x: Int\n    pub y: Int\n"),
            ("game/player.bone", "pub struct Player:\n    pub hp: Int\n\npub enum Mood:\n    Calm\n    Angry(level: Int)\n"),
            ("main.bone", "import a\nimport game.player\n\nstruct Point:\n    z: Int\n\nfn main():\n    let p = Point(z=1)\n    let q: a.Point = a.Point(x=2, y=3)\n    println(p.z + q.x + q.y)\n    let hero: game.player.Player = game.player.Player(hp=50)\n    println(hero.hp)\n    let mood = game.player.Mood.Angry(3)\n    match mood:\n        game.player.Mood.Calm:\n            println(\"calm\")\n        game.player.Mood.Angry(level):\n            println(level)\n"),
        ],
        "main.bone",
    );
    assert_eq!(out.code, 0, "stderr: {}", out.stderr);
    assert_eq!(out.stdout.trim(), "6\n50\n3");
}

#[test]
fn qualified_impl_and_alias_types() {
    let out = run_files(
        &[
            ("a.bone", "pub struct Point:\n    pub x: Int\n    pub y: Int\n"),
            ("x/util.bone", "pub struct Point:\n    pub v: Int\n"),
            ("main.bone", "import a\nimport x.util as xu\n\ntrait Label:\n    fn label(self) -> String\n\nimpl Label for a.Point:\n    fn label(self) -> String:\n        return \"point\"\n\nimpl a.Point:\n    fn doubled(self) -> Int:\n        return (self.x + self.y) * 2\n\nfn main():\n    let p = a.Point(x=1, y=2)\n    let q = a.Point(x=9, ..p)\n    println(q.x + q.y)\n    println(p == a.Point(x=1, y=2))\n    println(p.label())\n    println(p.doubled())\n    let u: xu.Point = xu.Point(v=5)\n    println(u.v)\n"),
        ],
        "main.bone",
    );
    assert_eq!(out.code, 0, "stderr: {}", out.stderr);
    assert_eq!(out.stdout.trim(), "11\ntrue\npoint\n6\n5");
}

#[test]
fn duplicate_generic_box_across_modules() {
    let out = run_files(
        &[
            ("a.bone", "pub struct Box<T>:\n    pub value: T\n\nimpl<T> Box<T>:\n    fn get(self) -> T:\n        return self.value\n"),
            ("b.bone", "pub struct Box<T>:\n    pub value: T\n    pub tag: String\n\nimpl<T> Box<T>:\n    fn get(self) -> T:\n        return self.value\n"),
            ("main.bone", "import a\nimport b\n\nfn main():\n    let ba: a.Box<Int> = a.Box(value=7)\n    let bb: b.Box<String> = b.Box(value=\"bee\", tag=\"t\")\n    println(ba.get())\n    println(bb.get())\n    println(bb.tag)\n"),
        ],
        "main.bone",
    );
    assert_eq!(out.code, 0, "stderr: {}", out.stderr);
    assert_eq!(out.stdout.trim(), "7\nbee\nt");
}

#[test]
fn duplicate_trait_names_across_modules() {
    let a = "fn helper() -> Int:\n    return 10\n\npub trait Show:\n    fn show(self) -> String\n    fn shout(self) -> String:\n        return self.show() + \"!\"\n    fn score(self) -> Int:\n        return helper()\n\npub struct Point:\n    pub x: Int\n\nimpl Show for Point:\n    fn show(self) -> String:\n        return \"a-point\"\n\npub fn describe<T: Show>(v: T) -> String:\n    return \"described\"\n";
    let b = "fn helper() -> Int:\n    return 20\n\npub trait Show:\n    fn show(self) -> String\n    fn score(self) -> Int:\n        return helper()\n\npub struct Point:\n    pub x: Int\n\nimpl Show for Point:\n    fn show(self) -> String:\n        return \"b-point\"\n";
    let out = run_files(
        &[
            ("a.bone", a),
            ("b.bone", b),
            ("main.bone", "import a\nimport b\n\nfn main():\n    let pa = a.Point(x=1)\n    let pb = b.Point(x=2)\n    println(pa.show())\n    println(pb.show())\n    println(pa.shout())\n    println(pa.score())\n    println(pb.score())\n    println(a.describe(pa))\n"),
        ],
        "main.bone",
    );
    assert_eq!(out.code, 0, "stderr: {}", out.stderr);
    assert_eq!(out.stdout.trim(), "a-point\nb-point\na-point!\n10\n20\ndescribed");
    // b.Point implements b.Show, not a.Show: the bound must reject it
    let out = check_files(
        &[
            ("a.bone", a),
            ("b.bone", b),
            ("main.bone", "import a\nimport b\n\nfn main():\n    println(a.describe(b.Point(x=2)))\n"),
        ],
        "main.bone",
    );
    assert_ne!(out.code, 0);
    assert!(out.stderr.contains("b.Point does not implement trait a.Show"), "{}", out.stderr);
}

#[test]
fn duplicate_macro_const_extern_definitions() {
    // duplicate const/macro in the same module: error, not silent overwrite
    for main in [
        "const X: Int = 1\nconst X: Int = 2\n\nfn main():\n    println(X)\n",
        "macro m(v):\n    v + 1\n\nmacro m(v):\n    v + 2\n\nfn main():\n    println(m!(1))\n",
        "trait Show:\n    fn show(self) -> String\n\ntrait Show:\n    fn show(self) -> String\n\nfn main():\n    println(1)\n",
        "struct Point:\n    x: Int\n\nstruct Point:\n    y: Int\n\nfn main():\n    println(1)\n",
    ] {
        let out = check_files(&[("main.bone", main)], "main.bone");
        assert_ne!(out.code, 0, "main: {}", main);
        assert!(out.stderr.contains("already defined"), "{}", out.stderr);
    }
    // const/macro names are not module-namespaced yet: a cross-module
    // duplicate is also an error instead of silent last-wins
    let out = check_files(
        &[
            ("a.bone", "pub const SHARED: Int = 1\n"),
            ("b.bone", "pub const SHARED: Int = 2\n"),
            ("main.bone", "import a\nimport b\n\nfn main():\n    println(SHARED)\n"),
        ],
        "main.bone",
    );
    assert_ne!(out.code, 0);
    assert!(out.stderr.contains("const 'SHARED' is already defined"), "{}", out.stderr);
    // extern: same C symbol + same signature is fine, different is an error
    let out = check_files(
        &[("main.bone", "extern \"C\":\n    fn abs(x: Int) -> Int\n\nextern \"C\":\n    fn abs(x: Int) -> Int\n\nfn main():\n    println(1)\n")],
        "main.bone",
    );
    assert_eq!(out.code, 0, "stderr: {}", out.stderr);
    let out = check_files(
        &[("main.bone", "extern \"C\":\n    fn abs(x: Int) -> Int\n\nextern \"C\":\n    fn abs(x: Float) -> Int\n\nfn main():\n    println(1)\n")],
        "main.bone",
    );
    assert_ne!(out.code, 0);
    assert!(out.stderr.contains("already declared with a different signature"), "{}", out.stderr);
}

#[test]
fn cross_target_artifacts() {
    let dir = temp_dir();
    let file = dir.join("main.bone");
    std::fs::write(&file, "fn main():\n    println(\"Hello from Bone!\")\n").unwrap();
    // Linux: ELF x86-64, and it runs.
    let linux = dir.join("hello_linux");
    let out = Command::new(bone())
        .args(["build"])
        .arg(&file)
        .args(["--target", "linux", "-o"])
        .arg(&linux)
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let bytes = std::fs::read(&linux).unwrap();
    assert_eq!(&bytes[0..4], b"\x7fELF");
    assert_eq!(u16::from_le_bytes([bytes[18], bytes[19]]), 62, "x86-64 machine");
    let run = Command::new(&linux).output().unwrap();
    assert_eq!(String::from_utf8_lossy(&run.stdout).trim(), "Hello from Bone!");
    // Windows: PE32+ x86-64 (format-verified only; cannot run here).
    let win = dir.join("hello.exe");
    let out = Command::new(bone())
        .args(["build"])
        .arg(&file)
        .args(["--target", "windows", "-o"])
        .arg(&win)
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let bytes = std::fs::read(&win).unwrap();
    assert_eq!(&bytes[0..2], b"MZ");
    let pe_off = u32::from_le_bytes([bytes[0x3c], bytes[0x3d], bytes[0x3e], bytes[0x3f]]) as usize;
    assert_eq!(&bytes[pe_off..pe_off + 4], b"PE\0\0");
    assert_eq!(u16::from_le_bytes([bytes[pe_off + 4], bytes[pe_off + 5]]), 0x8664, "x86-64 COFF");
    // ARM64: ELF aarch64 (format-verified only; cannot run here).
    let arm = dir.join("hello_arm64");
    let out = Command::new(bone())
        .args(["build"])
        .arg(&file)
        .args(["--target", "arm64", "-o"])
        .arg(&arm)
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let bytes = std::fs::read(&arm).unwrap();
    assert_eq!(&bytes[0..4], b"\x7fELF");
    assert_eq!(u16::from_le_bytes([bytes[18], bytes[19]]), 183, "aarch64 machine");
    let _ = std::fs::remove_dir_all(&dir);
}

// Regression (self-host Stage 1): nested generics Vec<Vec<Int>> lex the
// closing >> as one shift token; the parser must split it in type context.
run_test!(nested_generics_no_space, "fn main():\n    let mut grid: Vec<Vec<Int>> = [[1, 2], [3]]\n    grid[0].push(4)\n    let m: Map<String, Vec<Int>> = {\"a\": [1]}\n    println(grid)\n    println(m.get(\"a\").unwrap())\n", "[[1, 2, 4], [3]]\n[1]");

// Regression (self-host Stage 1): Vec<Char>.join typechecked but crashed
// at runtime; join is Vec<String> only and must be a compile error.
error_test!(join_non_string_vec_error, "fn main():\n    println(['a', 'b'].join(\"-\"))\n", "join works on Vec<String>");

// ---- integer / allocator boundaries (review finding 8) ----
// Existing coverage: + overflow, bounds, div-by-zero, cast range.
// These pin the remaining edges so they panic cleanly (101) or fail
// at compile time, never wrap, segfault, or try to allocate exabytes.

#[test]
fn sub_mul_neg_overflow_panic() {
    for src in [
        "fn main():\n    let x = -9223372036854775807 - 1\n    println(x - 1)\n",
        "fn main():\n    let x = 9223372036854775807\n    println(x * 2)\n",
        "fn main():\n    let x = -9223372036854775807 - 1\n    println(-x)\n",
    ] {
        let out = run_src(src);
        assert_eq!(out.code, 101, "src {:?} stderr: {}", src, out.stderr);
        assert!(out.stderr.contains("integer overflow"), "{}", out.stderr);
    }
}

#[test]
fn min_div_mod_neg_one_panics_not_sigfpe() {
    for op in ["/", "%"] {
        let src = format!(
            "fn main():\n    let x = -9223372036854775807 - 1\n    let y = 0 - 1\n    println(x {} y)\n",
            op
        );
        let out = run_src(&src);
        assert_eq!(out.code, 101, "op {} stderr: {}", op, out.stderr);
        assert!(out.stderr.contains("integer overflow"), "{}", out.stderr);
    }
}

#[test]
fn shift_out_of_range_panics() {
    for src in [
        "fn main():\n    println(1 << 100)\n",
        "fn main():\n    let y = 0 - 1\n    println(1 << y)\n",
    ] {
        let out = run_src(src);
        assert_eq!(out.code, 101, "stderr: {}", out.stderr);
        assert!(out.stderr.contains("shift amount out of range"), "{}", out.stderr);
    }
}

error_test!(
    const_overflow_is_compile_error,
    "const X: Int = 9223372036854775807 + 1\nfn main():\n    println(X)\n",
    "const integer overflow"
);

#[test]
fn huge_string_repeat_panics_not_oom() {
    for src in [
        "fn main():\n    let s = \"ab\".repeat(9223372036854775807)\n    println(s.len())\n",
        "fn main():\n    let s = \"ab\".repeat(0 - 5)\n    println(s.len())\n",
    ] {
        let out = run_src(src);
        assert_eq!(out.code, 101, "stderr: {}", out.stderr);
        assert!(
            out.stderr.contains("string too large") || out.stderr.contains("repeat count is negative"),
            "{}",
            out.stderr
        );
    }
}

#[test]
fn main_signature_validated() {
    // Regression: fn main(x: Int) used to pass check and receive the
    // args vector pointer in an Int slot.
    let out = check_src("fn main(x: Int) -> Int:\n    return x\n");
    assert_ne!(out.code, 0, "stdout: {}", out.stdout);
    assert!(out.stderr.contains("E5004"), "{}", out.stderr);
    let out = check_src("fn main() -> String:\n    return \"x\"\n");
    assert_ne!(out.code, 0);
    assert!(out.stderr.contains("E5004"), "{}", out.stderr);
    let out = check_src("fn main(args: Vec<String>) -> Int:\n    return args.len()\n");
    assert_eq!(out.code, 0, "{}", out.stderr);
}

#[test]
fn const_annotation_must_match_value_type() {
    let bad = check_src("const X: Int = \"s\"\nfn main():\n    println(X)\n");
    assert_ne!(bad.code, 0, "const type mismatch must error: {}", bad.stdout);
    assert!(bad.stderr.contains("E3001") || bad.stdout.contains("E3001"),
        "expected E3001, got stdout={} stderr={}", bad.stdout, bad.stderr);
    let good = check_src("const X: Int = 42\nconst S: String = \"hi\"\nconst V: Vec<Int> = [1, 2]\nfn main():\n    println(X)\n");
    assert_eq!(good.code, 0, "matching const annotations must pass: {}", good.stderr);
    let bad_vec = check_src("const V: Vec<Int> = [\"a\"]\nfn main():\n    println(1)\n");
    assert_ne!(bad_vec.code, 0, "vec elem mismatch must error");
}
