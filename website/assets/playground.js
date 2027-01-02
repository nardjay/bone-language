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
    var presetSel = document.getElementById("pg-preset");
    var gutter = document.getElementById("pg-gutter");
    var highlight = document.getElementById("pg-highlight");
    var highlightCode = document.getElementById("pg-highlight-code");
    var lineHl = document.getElementById("pg-linehl");
    if (!editor || !runBtn || !output) return;

    var LINE_H = 24; /* matches CSS font-size 16px / line-height 24px */
    var PAD_TOP = 12;

    function currentLine() {
      var upto = editor.value.slice(0, editor.selectionStart || 0);
      return upto.split("\n").length; /* 1-based */
    }

    function render() {
      var code = editor.value;
      var lines = code.split("\n").length;
      var cur = currentLine();
      if (window.BoneHighlight && highlightCode) {
        /* Trailing space keeps the last empty line's height. */
        highlightCode.innerHTML = window.BoneHighlight(code) + " ";
      }
      if (gutter) {
        var html = "";
        for (var i = 1; i <= lines; i++) {
          html += '<span class="pg-ln' + (i === cur ? " pg-ln-current" : "") + '">' + i + "</span>";
        }
        gutter.innerHTML = html;
      }
      syncScroll();
      if (lineHl) {
        lineHl.style.transform =
          "translateY(" + (PAD_TOP + (cur - 1) * LINE_H - editor.scrollTop) + "px)";
      }
    }

    function syncScroll() {
      if (highlight) {
        highlight.scrollTop = editor.scrollTop;
        highlight.scrollLeft = editor.scrollLeft;
      }
      if (gutter) gutter.scrollTop = editor.scrollTop;
    }

    editor.value = PRESETS.hello;
    render();

    if (presetSel) {
      presetSel.addEventListener("change", function () {
        var code = PRESETS[presetSel.value];
        if (code) {
          editor.value = code;
          editor.scrollTop = 0;
          editor.scrollLeft = 0;
          output.textContent = "";
          status.textContent = "";
          render();
        }
      });
    }

    editor.addEventListener("input", render);
    editor.addEventListener("scroll", function () {
      syncScroll();
      if (lineHl) {
        lineHl.style.transform =
          "translateY(" + (PAD_TOP + (currentLine() - 1) * LINE_H - editor.scrollTop) + "px)";
      }
    });
    editor.addEventListener("keyup", render);
    editor.addEventListener("click", render);

    // Tab key inserts 4 spaces (Bone indent) instead of leaving the editor.
    editor.addEventListener("keydown", function (e) {
      if (e.key === "Tab") {
        e.preventDefault();
        var start = editor.selectionStart;
        editor.setRangeText("    ", start, editor.selectionEnd, "end");
        render();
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
      runBtn.textContent = "Compiling\u2026";
      status.textContent = "Real Bone compiler working on the server\u2026";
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
            status.textContent = "Compile error \u2014 fix the code and run again.";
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
