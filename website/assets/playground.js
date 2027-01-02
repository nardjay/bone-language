/* Bone playground — sends code to /api/run, where the real
   Bone-written compiler compiles it to native machine code and
   runs it on the server. No interpreter in the browser. */
(function () {
  "use strict";

  var PRESETS = {
    hello: [
      "fn main():",
      "    println(\"Hello from Bone!\")",
      "    println(\"6 * 7 = {6 * 7}\")",
      ""
    ].join("\n"),
    player: [
      "import std.math",
      "",
      "struct Player:",
      "    name: String",
      "    hp: Int",
      "    level: Int",
      "",
      "enum Event:",
      "    Damage(amount: Int)",
      "    Heal(amount: Int)",
      "    LevelUp",
      "",
      "fn apply(player: Player, event: Event) -> Player:",
      "    match event:",
      "        Event.Damage(amount):",
      "            let hp = math.max(0, player.hp - amount)",
      "            return Player(name=player.name, hp=hp, level=player.level)",
      "        Event.Heal(amount):",
      "            let hp = math.min(100, player.hp + amount)",
      "            return Player(name=player.name, hp=hp, level=player.level)",
      "        Event.LevelUp:",
      "            return Player(name=player.name, hp=player.hp, level=player.level + 1)",
      "",
      "fn main():",
      "    let mut hero = Player(name=\"Elon\", hp=100, level=1)",
      "    hero = apply(hero, Event.Damage(35))",
      "    hero = apply(hero, Event.Heal(10))",
      "    hero = apply(hero, Event.LevelUp)",
      "    if hero.hp > 50:",
      "        println(\"{hero.name} is strong: HP {hero.hp} level {hero.level}\")",
      "    else:",
      "        println(\"{hero.name} needs rest: HP {hero.hp}\")",
      ""
    ].join("\n"),
    sorting: [
      "fn main():",
      "    let mut scores = [42, 7, 99, 13, 7, 56]",
      "    scores.sort()",
      "    println(\"sorted: {scores}\")",
      "    let doubled = scores.map(|s| s * 2)",
      "    println(\"doubled: {doubled}\")",
      "    let big = scores.filter(|s| s > 40)",
      "    println(\"big: {big}\")",
      "    println(\"sum: {scores.sum()}\")",
      ""
    ].join("\n"),
    fibonacci: [
      "fn fib(n: Int) -> Int:",
      "    if n < 2:",
      "        return n",
      "    return fib(n - 1) + fib(n - 2)",
      "",
      "fn main():",
      "    for i in 0..15:",
      "        println(\"fib({i}) = {fib(i)}\")",
      ""
    ].join("\n")
  };

  function init() {
    var editor = document.getElementById("pg-code");
    var runBtn = document.getElementById("pg-run");
    var output = document.getElementById("pg-output");
    var status = document.getElementById("pg-status");
    var presetBtns = document.querySelectorAll("[data-preset]");
    if (!editor || !runBtn || !output) return;

    editor.value = PRESETS.hello;

    presetBtns.forEach(function (btn) {
      btn.addEventListener("click", function () {
        var code = PRESETS[btn.getAttribute("data-preset")];
        if (code) {
          editor.value = code;
          output.textContent = "";
          status.textContent = "";
        }
      });
    });

    // Tab key inserts 4 spaces (Bone indent) instead of leaving the editor.
    editor.addEventListener("keydown", function (e) {
      if (e.key === "Tab") {
        e.preventDefault();
        var start = editor.selectionStart;
        editor.setRangeText("    ", start, editor.selectionEnd, "end");
      }
      if ((e.ctrlKey || e.metaKey) && e.key === "Enter") {
        e.preventDefault();
        run();
      }
    });

    var running = false;
    function run() {
      if (running) return;
      running = true;
      runBtn.disabled = true;
      runBtn.textContent = "Compiling…";
      status.textContent = "Real Bone compiler working on the server…";
      output.textContent = "";

      fetch("/api/run", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ code: editor.value })
      })
        .then(function (r) { return r.json(); })
        .then(function (data) {
          if (data.error && !data.stage) {
            output.textContent = data.error;
            status.textContent = "Not run.";
            return;
          }
          var text = "";
          if (data.stdout) text += data.stdout;
          if (data.stderr) text += (text && !text.endsWith("\n") ? "\n" : "") + data.stderr;
          output.textContent = text || "(no output)";
          if (data.stage === "compile") {
            status.textContent = "Compile error — fix the code and run again.";
          } else if (data.timedOut) {
            status.textContent = "Timed out after 5 seconds.";
          } else {
            status.textContent =
              "Compiled in " + data.compileMs + " ms, ran in " + data.runMs +
              " ms, exit code " + data.exitCode + ". Native Linux x86_64 machine code.";
          }
        })
        .catch(function () {
          output.textContent = "Could not reach the playground server. Check your connection and try again.";
          status.textContent = "Network error.";
        })
        .finally(function () {
          running = false;
          runBtn.disabled = false;
          runBtn.textContent = "Run";
        });
    }

    runBtn.addEventListener("click", run);
  }

  if (document.readyState === "loading") {
    document.addEventListener("DOMContentLoaded", init);
  } else {
    init();
  }
})();
