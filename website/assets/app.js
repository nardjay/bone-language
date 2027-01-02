/* ============================================================
   Bone — website behavior. Dependency-free, no build step.
   Features:
     1. Mobile nav toggle (aria-expanded, Escape to close)
     2. Copy buttons for code blocks (clipboard + fallback)
     3. Docs search filter over [data-search] sections
     4. Active nav highlight from the current path
     5. Bone syntax highlighter for code.language-bone
   Everything degrades gracefully if elements are absent, and
   the page remains fully usable with JavaScript disabled.
   ============================================================ */
(function () {
  "use strict";

  /* Mark JS availability so CSS only hides the mobile nav when
     the toggle can actually open it. */
  if (typeof document !== "undefined" && document.documentElement) {
    document.documentElement.classList.add("js");
  }

  /* ----------------------------------------------------------
     Bone syntax highlighter
     Keyword list: docs/SYNTAX.md section 14 (reserved words),
     plus built-in names from the same section and the exact-size
     numeric types from section 3.
     The scanner only wraps tokens in spans; it never alters the
     code text, so textContent is preserved exactly.
     ---------------------------------------------------------- */
  var KEYWORDS = {};
  (
    "fn let mut const struct enum trait impl match if elif else " +
    "while for loop in return break continue import pub as unsafe and or not " +
    "extern comptime macro true false self Self type where async await"
  )
    .split(" ")
    .forEach(function (word) {
      KEYWORDS[word] = true;
    });

  var BUILTIN_TYPES = {};
  (
    "Vec Map Option Result String Int Float Bool Char Byte " +
    "I8 I16 I32 I64 U8 U16 U32 U64 F32 F64 Some None Ok Err"
  )
    .split(" ")
    .forEach(function (word) {
      BUILTIN_TYPES[word] = true;
    });

  function escapeHtml(text) {
    return text
      .replace(/&/g, "&amp;")
      .replace(/</g, "&lt;")
      .replace(/>/g, "&gt;");
  }

  function span(cls, text) {
    return '<span class="' + cls + '">' + escapeHtml(text) + "</span>";
  }

  function isDigit(ch) {
    return ch >= "0" && ch <= "9";
  }
  function isIdentStart(ch) {
    return (
      (ch >= "a" && ch <= "z") ||
      (ch >= "A" && ch <= "Z") ||
      ch === "_"
    );
  }
  function isIdentChar(ch) {
    return isIdentStart(ch) || isDigit(ch);
  }

  /* Scan a number starting at index i; return end index.
     Handles 0x/0b/0o, underscores, floats and exponents.
     A range like 0..10 stops before the dots. */
  function scanNumber(src, i) {
    var n = src.length;
    if (src[i] === "0" && i + 1 < n && "xXbBoO".indexOf(src[i + 1]) !== -1) {
      var kind = src[i + 1].toLowerCase();
      var valid =
        kind === "x"
          ? /[0-9a-fA-F_]/
          : kind === "b"
            ? /[01_]/
            : /[0-7_]/;
      var j = i + 2;
      while (j < n && valid.test(src[j])) j++;
      return j;
    }
    var k = i;
    while (k < n && (isDigit(src[k]) || src[k] === "_")) k++;
    /* Fraction: '.' only when a digit follows (not a range '..'). */
    if (k < n && src[k] === "." && k + 1 < n && isDigit(src[k + 1])) {
      k++;
      while (k < n && (isDigit(src[k]) || src[k] === "_")) k++;
    }
    /* Exponent: e/E with optional sign, only if digits follow. */
    if (k < n && (src[k] === "e" || src[k] === "E")) {
      var m = k + 1;
      if (m < n && (src[m] === "+" || src[m] === "-")) m++;
      if (m < n && isDigit(src[m])) {
        while (m < n && (isDigit(src[m]) || src[m] === "_")) m++;
        k = m;
      }
    }
    return k;
  }

  function highlightBone(src) {
    var out = "";
    var i = 0;
    var n = src.length;

    while (i < n) {
      var ch = src[i];
      var next = i + 1 < n ? src[i + 1] : "";

      /* Line comment: // ... (includes /// doc comments) */
      if (ch === "/" && next === "/") {
        var lineEnd = src.indexOf("\n", i);
        if (lineEnd === -1) lineEnd = n;
        out += span("tok-com", src.slice(i, lineEnd));
        i = lineEnd;
        continue;
      }

      /* Block comment (slash-star ... star-slash), nestable in Bone. */
      if (ch === "/" && next === "*") {
        var depth = 1;
        var j = i + 2;
        while (j < n && depth > 0) {
          if (src[j] === "/" && src[j + 1] === "*") {
            depth++;
            j += 2;
          } else if (src[j] === "*" && src[j + 1] === "/") {
            depth--;
            j += 2;
          } else {
            j++;
          }
        }
        out += span("tok-com", src.slice(i, j));
        i = j;
        continue;
      }

      /* Raw string: r"..." (no escapes) */
      if (ch === "r" && next === '"') {
        var rawEnd = src.indexOf('"', i + 2);
        rawEnd = rawEnd === -1 ? n : rawEnd + 1;
        out += span("tok-str", src.slice(i, rawEnd));
        i = rawEnd;
        continue;
      }

      /* String: "..." with backslash escapes. Interpolation
         braces stay inside the string token. */
      if (ch === '"') {
        var s = i + 1;
        while (s < n) {
          if (src[s] === "\\") {
            s += 2;
          } else if (src[s] === '"' || src[s] === "\n") {
            break;
          } else {
            s++;
          }
        }
        if (s < n && src[s] === '"') s++;
        out += span("tok-str", src.slice(i, s));
        i = s;
        continue;
      }

      /* Char literal: 'A', '\n', '\u{1F9B4}' */
      if (ch === "'") {
        var charMatch = /^'(?:\\u\{[0-9a-fA-F]+\}|\\.|[^'\\\n])'/.exec(
          src.slice(i, i + 16)
        );
        if (charMatch) {
          out += span("tok-str", charMatch[0]);
          i += charMatch[0].length;
          continue;
        }
        out += escapeHtml(ch);
        i++;
        continue;
      }

      /* Number */
      if (isDigit(ch)) {
        var numEnd = scanNumber(src, i);
        out += span("tok-num", src.slice(i, numEnd));
        i = numEnd;
        continue;
      }

      /* Identifier / keyword / type / function call */
      if (isIdentStart(ch)) {
        var idEnd = i + 1;
        while (idEnd < n && isIdentChar(src[idEnd])) idEnd++;
        var word = src.slice(i, idEnd);

        /* asm! is a madaya keyword form. */
        if (word === "asm" && src[idEnd] === "!") {
          out += span("tok-kw", "asm!");
          i = idEnd + 1;
          continue;
        }
        if (KEYWORDS[word]) {
          out += span("tok-kw", word);
        } else if (BUILTIN_TYPES[word] || (word[0] >= "A" && word[0] <= "Z")) {
          /* Built-in and PascalCase names are types/constructors. */
          out += span("tok-type", word);
        } else {
          /* Function call: identifier followed by '(' */
          var look = idEnd;
          while (look < n && (src[look] === " " || src[look] === "\t")) look++;
          if (src[look] === "(") {
            out += span("tok-fn", word);
          } else {
            out += escapeHtml(word);
          }
        }
        i = idEnd;
        continue;
      }

      /* Anything else: punctuation, operators, whitespace. */
      out += escapeHtml(ch);
      i++;
    }
    return out;
  }

  /* Exposed for the playground editor overlay. */
  if (typeof window !== "undefined") window.BoneHighlight = highlightBone;

  function initHighlighting() {
    var blocks = document.querySelectorAll(
      "code.language-bone:not([data-highlighted])"
    );
    Array.prototype.forEach.call(blocks, function (code) {
      code.innerHTML = highlightBone(code.textContent);
      code.setAttribute("data-highlighted", "true");
    });
  }

  /* ----------------------------------------------------------
     Mobile nav toggle
     Markup contract:
       <button class="nav-toggle" aria-expanded="false"
               aria-controls="site-nav">…</button>
       <nav class="site-nav" id="site-nav">…</nav>
     ---------------------------------------------------------- */
  function initNavToggle() {
    var toggle = document.querySelector(".nav-toggle");
    if (!toggle) return;
    var navId = toggle.getAttribute("aria-controls");
    var nav = navId
      ? document.getElementById(navId)
      : document.querySelector(".site-nav");
    if (!nav) return;

    function setOpen(open) {
      nav.classList.toggle("is-open", open);
      toggle.setAttribute("aria-expanded", open ? "true" : "false");
    }
    function isOpen() {
      return nav.classList.contains("is-open");
    }

    toggle.addEventListener("click", function () {
      setOpen(!isOpen());
    });
    nav.addEventListener("click", function (event) {
      if (event.target.closest && event.target.closest("a")) setOpen(false);
    });
    document.addEventListener("keydown", function (event) {
      if (event.key === "Escape" && isOpen()) {
        setOpen(false);
        toggle.focus();
      }
    });
    /* Reset when crossing to the desktop layout (48rem). */
    if (window.matchMedia) {
      var mq = window.matchMedia("(min-width: 48rem)");
      var onChange = function (e) {
        if (e.matches) setOpen(false);
      };
      if (mq.addEventListener) mq.addEventListener("change", onChange);
      else if (mq.addListener) mq.addListener(onChange);
    }
  }

  /* ----------------------------------------------------------
     Copy buttons
     Markup contract (either form works):
       <div class="code-block">
         <div class="code-header">
           <span class="code-title">hello.bone</span>
           <button class="copy-btn" type="button">Copy</button>
         </div>
         <pre><code class="language-bone">…</code></pre>
       </div>
     A .code-block without a button gets one added automatically.
     Optional overrides: data-copy-text="…" copies that literal
     text; data-copy-target="#id" copies that element's text.
     ---------------------------------------------------------- */
  function copyTextFor(button) {
    var literal = button.getAttribute("data-copy-text");
    if (literal !== null) return literal;
    var targetSel = button.getAttribute("data-copy-target");
    if (targetSel) {
      var target = document.querySelector(targetSel);
      if (target) return target.textContent.replace(/\n$/, "");
    }
    var block = button.closest ? button.closest(".code-block") : null;
    var code = block ? block.querySelector("code, pre") : null;
    if (!code) {
      var prev = button.previousElementSibling;
      while (prev && !/^(PRE|CODE)$/.test(prev.tagName)) {
        prev = prev.previousElementSibling;
      }
      code = prev;
    }
    if (!code) return "";
    /* Exclude decorative prompts (<span class="prompt">$ </span>)
       so install commands copy cleanly. */
    var clone = code.cloneNode(true);
    var prompts = clone.querySelectorAll(".prompt");
    Array.prototype.forEach.call(prompts, function (p) {
      p.parentNode.removeChild(p);
    });
    return clone.textContent.replace(/\n$/, "");
  }

  function writeClipboard(text) {
    if (navigator.clipboard && navigator.clipboard.writeText) {
      return navigator.clipboard.writeText(text);
    }
    /* Fallback for older browsers / non-secure contexts. */
    return new Promise(function (resolve, reject) {
      var area = document.createElement("textarea");
      area.value = text;
      area.setAttribute("readonly", "");
      area.style.position = "fixed";
      area.style.top = "-9999px";
      area.style.opacity = "0";
      document.body.appendChild(area);
      area.select();
      area.setSelectionRange(0, area.value.length);
      var ok = false;
      try {
        ok = document.execCommand("copy");
      } catch (err) {
        ok = false;
      }
      document.body.removeChild(area);
      if (ok) resolve();
      else reject(new Error("copy failed"));
    });
  }

  function initCopyButtons() {
    /* Auto-add a floating copy button to blocks that lack one. */
    var blocks = document.querySelectorAll(".code-block");
    Array.prototype.forEach.call(blocks, function (block) {
      if (block.querySelector(".copy-btn")) return;
      var btn = document.createElement("button");
      btn.type = "button";
      btn.className = "copy-btn copy-btn--floating";
      btn.textContent = "Copy";
      btn.setAttribute("aria-label", "Copy code to clipboard");
      block.appendChild(btn);
    });

    var buttons = document.querySelectorAll(".copy-btn");
    Array.prototype.forEach.call(buttons, function (button) {
      if (!button.getAttribute("aria-label")) {
        button.setAttribute("aria-label", "Copy code to clipboard");
      }
      var originalLabel = button.textContent;
      var timer = null;
      button.addEventListener("click", function () {
        var text = copyTextFor(button);
        if (!text) return;
        writeClipboard(text).then(
          function () {
            button.textContent = "Copied";
            button.classList.add("is-copied");
            if (timer) clearTimeout(timer);
            timer = setTimeout(function () {
              button.textContent = originalLabel;
              button.classList.remove("is-copied");
            }, 2000);
          },
          function () {
            button.textContent = "Copy failed";
            if (timer) clearTimeout(timer);
            timer = setTimeout(function () {
              button.textContent = originalLabel;
            }, 2000);
          }
        );
      });
    });
  }

  /* ----------------------------------------------------------
     Docs search filter
     Markup contract:
       <div class="docs-search">
         <label for="docs-search">Search the docs</label>
         <input class="search-input" id="docs-search" type="search"
                data-docs-search placeholder="…">
         <p class="search-status" data-search-status
            role="status" aria-live="polite"></p>
       </div>
       <section class="doc-section" data-search="extra keywords">…</section>
       <p class="no-results" data-no-results hidden>…</p>
     A section matches when every query word appears in its
     data-search text or its visible text. Empty query shows all.
     ---------------------------------------------------------- */
  function initDocsSearch() {
    var input = document.querySelector("[data-docs-search]");
    if (!input) return;
    var sections = Array.prototype.slice.call(
      document.querySelectorAll("[data-search]")
    );
    if (!sections.length) return;
    var noResults = document.querySelector("[data-no-results]");
    var status = document.querySelector("[data-search-status]");

    /* Precompute lowercase haystacks once. */
    var haystacks = sections.map(function (section) {
      return (
        (section.getAttribute("data-search") || "") +
        " " +
        section.textContent
      ).toLowerCase();
    });

    function applyFilter() {
      var words = input.value
        .toLowerCase()
        .split(/\s+/)
        .filter(function (w) {
          return w.length > 0;
        });
      var visible = 0;
      sections.forEach(function (section, idx) {
        var match = words.every(function (word) {
          return haystacks[idx].indexOf(word) !== -1;
        });
        section.hidden = !match;
        if (match) visible++;
      });
      if (noResults) noResults.hidden = visible !== 0;
      if (status) {
        status.textContent =
          words.length === 0
            ? ""
            : visible === 1
              ? "1 section matches."
              : visible + " sections match.";
      }
    }

    input.addEventListener("input", applyFilter);
    input.addEventListener("keydown", function (event) {
      if (event.key === "Escape" && input.value) {
        input.value = "";
        applyFilter();
      }
    });
    /* Honor a prefilled value (e.g. browser restore). */
    if (input.value) applyFilter();
  }

  /* ----------------------------------------------------------
     Active nav highlight
     Matches .nav-link hrefs against the current path, tolerant
     of cleanUrls (/docs), .html (/docs.html) and trailing
     slashes (/docs/). A section link (/docs) also highlights
     on nested pages (/docs/syntax); the home link (/) only
     highlights on the home page itself.
     ---------------------------------------------------------- */
  function normalizePath(path) {
    if (!path) return "/";
    path = path.split(/[?#]/)[0];
    if (path.length > 1) path = path.replace(/\/+$/, "");
    path = path.replace(/\.html$/, "");
    if (path === "/index" || path === "") path = "/";
    return path;
  }

  function initActiveNav() {
    var current = normalizePath(window.location.pathname);
    var links = document.querySelectorAll(".nav-link, .docs-nav a");
    Array.prototype.forEach.call(links, function (link) {
      var href = link.getAttribute("href");
      if (!href || href.charAt(0) === "#") return;
      var target;
      try {
        target = normalizePath(new URL(href, window.location.href).pathname);
      } catch (err) {
        return;
      }
      var active =
        target === current ||
        (target !== "/" && current.indexOf(target + "/") === 0);
      if (active) {
        link.classList.add("is-active");
        if (!link.hasAttribute("aria-current")) {
          link.setAttribute("aria-current", "page");
        }
      }
    });
  }

  /* ---------------------------------------------------------- */
  function init() {
    initHighlighting();
    initNavToggle();
    initCopyButtons();
    initDocsSearch();
    initActiveNav();
  }

  if (typeof document !== "undefined") {
    if (document.readyState === "loading") {
      document.addEventListener("DOMContentLoaded", init);
    } else {
      init();
    }
  }

  /* Exposed for tests and reuse; not needed by pages. */
  var api = { highlightBone: highlightBone, normalizePath: normalizePath };
  if (typeof window !== "undefined") window.BoneSite = api;
  if (typeof module !== "undefined" && module.exports) module.exports = api;
})();
