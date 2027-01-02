# Bone website — design system

Static site, no build step, no external fonts or scripts. Every page links
the same two assets and uses the classes below. `404.html` is the reference
page for the header/footer markup — copy it.

```html
<link rel="icon" href="/favicon.svg" type="image/svg+xml">
<link rel="stylesheet" href="/assets/style.css">
<!-- end of body -->
<script src="/assets/app.js" defer></script>
```

Rules: dark only, no gradients/glows/neon/chips/bento tiles/fake stats.
No inline `style=` attributes or inline scripts — the CSP in `vercel.json`
is `script-src 'self'; style-src 'self'`, so they will be blocked.

## Tokens (`assets/style.css` `:root`)

| Token | Value | Use |
|---|---|---|
| `--bg` | `#131210` | page background (warm charcoal) |
| `--bg-raised` | `#1a1815` | header menus, footer, table wrap |
| `--bg-code` | `#181613` | code blocks |
| `--surface` / `--surface-hover` | `#1d1a16` / `#24211b` | inline code, hover rows |
| `--border` / `--border-strong` | `#2f2a22` / `#4a4232` | hairlines / control borders |
| `--text` | `#ede8da` | body text (bone ivory, 15.3:1 on bg) |
| `--text-muted` | `#b3a98f` | secondary text (8.0:1) |
| `--text-faint` | `#9a8f74` | captions, placeholders (5.8:1) |
| `--accent` / `--accent-strong` | `#d9b36c` / `#e8c987` | muted amber: primary button, focus ring, active nav |
| `--accent-ink` | `#1a160d` | text on accent fills |
| `--link` / `--link-hover` | `#e0be7a` / `#f0d69a` | links |
| `--danger` / `--ok` | `#e39a87` / `#a9bc8e` | warnings / copied state |
| `--max-width` | `72rem` | page container |
| `--measure` | `46rem` | prose column |
| `--header-height` | `3.75rem` | sticky header, scroll offset |
| `--radius` / `--radius-lg` | `6px` / `8px` | controls / blocks |
| `--font-sans`, `--font-mono` | system stacks | no webfonts, by design |

Syntax token colors: `--tok-kw #d9b36c`, `--tok-str #a9bc8e`,
`--tok-num #dda06f`, `--tok-com #9a8f74` (italic), `--tok-type #93b8b2`,
`--tok-fn #f0e3bb`. All ≥5.6:1 on `--bg-code`.

## Page skeleton

```html
<body>
  <a class="skip-link" href="#main">Skip to content</a>
  <header class="site-header">
    <div class="header-inner">
      <a class="brand" href="/" aria-label="Bone — home">
        <svg class="brand-mark" viewBox="0 0 32 32" aria-hidden="true">…</svg>
        Bone <span class="brand-version">v0.2.1 alpha</span>
      </a>
      <button class="nav-toggle" type="button"
              aria-expanded="false" aria-controls="site-nav">
        <span class="nav-toggle-icon" aria-hidden="true"></span> Menu
      </button>
      <nav class="site-nav" id="site-nav" aria-label="Main">
        <ul class="nav-list">
          <li><a class="nav-link" href="/">Home</a></li>
          <li><a class="nav-link" href="/docs">Docs</a></li>
          <li><a class="nav-link" href="https://github.com/nardjay/bone-language">GitHub</a></li>
        </ul>
      </nav>
    </div>
  </header>
  <main id="main">…</main>
  <footer class="site-footer">
    <div class="footer-inner">
      <div>
        <p class="footer-brand">… Bone</p>
        <p class="footer-note">…</p>
      </div>
      <nav aria-label="Footer">
        <ul class="footer-links"><li><a href="/docs">Docs</a></li>…</ul>
      </nav>
    </div>
    <div class="container"><p class="footer-legal">…</p></div>
  </footer>
  <script src="/assets/app.js" defer></script>
</body>
```

The brand SVG is the same bone mark as `favicon.svg` (copy the shapes from
`404.html`, fill `#d9b36c`). Active nav state is added by JS from the URL —
do not hard-code `is-active`. With JS off, the mobile nav stays visible and
wraps under the brand instead of hiding.

## Classes page builders must use

Layout: `.container` (add `.container--narrow` for a prose-width page),
`.section`, `.section-title`, `.section-lede`.
Hero: `.hero` > `.container` > `.eyebrow`, `.hero-title`, `.hero-lede`,
`.hero-actions`, `.hero-note`. For copy-left/code-right use `.hero-grid`
with two children inside `.hero > .container`.
Buttons: `.btn .btn-primary`, `.btn .btn-secondary`, size `.btn-small`.
Features: `.feature-grid` (`.feature-grid--3` for 3 columns on desktop) >
`.feature` > `.feature-title` + `p`. Plain bordered cells — keep copy real,
no invented numbers.
Spec rows: `.spec-list` > `.spec-row` > `.spec-term` + `.spec-desc`
(for targets/requirements/status lists).
Prose: wrap long-form content in `.prose` (heading rhythm, blockquote,
`.heading-anchor` permalink inside `h2`/`h3`).
Callouts: `.callout` (+ `.callout-warning`) > `.callout-title` + `p`.
Tables: always `.table-wrap` > `table` (optional `caption`); `thead th`
is styled automatically. The wrapper gives horizontal scroll on phones.
Utilities: `.text-muted`, `.text-faint`, `.text-small`, `.visually-hidden`.

## Code blocks

```html
<div class="code-block">
  <div class="code-header">
    <span class="code-title">hello.bone</span>
    <button class="copy-btn" type="button">Copy</button>
  </div>
  <pre><code class="language-bone">fn main():
    println("Hello from Bone!")</code></pre>
</div>
```

- Escape `<`, `>`, `&` in the HTML source as usual; JS reads `textContent`
  and re-escapes, so highlighting never corrupts the code.
- Only `code.language-bone` is highlighted. Shell/other snippets: use
  `code.language-text` (plain). Install commands: add `.install-cmd` to the
  `.code-block` and wrap the `$` in `<span class="prompt">$ </span>` — JS
  excludes `.prompt` content when copying, so the command copies cleanly.
  For a fully custom copy string use `data-copy-text="…"` on the button.
- A `.code-block` without a `.copy-btn` gets a floating one added by JS.
  `data-copy-target="#id"` copies another element's text instead.
- Token classes emitted by the highlighter (never write them by hand):
  `.tok-kw` keyword, `.tok-str` string/char, `.tok-num` number,
  `.tok-com` comment, `.tok-type` type/constructor, `.tok-fn` function call.
  Keywords come from `docs/SYNTAX.md` §14.

## Docs page

```html
<div class="container docs-layout">
  <aside class="docs-sidebar">
    <p class="docs-sidebar-title">Documentation</p>
    <ul class="docs-nav">
      <li><a href="#install">Install</a></li>
      …
    </ul>
  </aside>
  <div class="docs-content prose">
    <div class="docs-search">
      <label for="docs-search">Search the docs</label>
      <input class="search-input" id="docs-search" type="search"
             data-docs-search placeholder="e.g. match, unsafe, Vec">
      <p class="search-status" data-search-status role="status" aria-live="polite"></p>
    </div>
    <section class="doc-section" id="install" data-search="download setup cli">
      <h2>Install</h2>
      …
    </section>
    …
    <p class="no-results" data-no-results hidden>No sections match your search.</p>
  </div>
</div>
```

Search contract: every filterable block needs `data-search` (extra keywords;
visible text is searched too). A block shows only if **every** query word
matches. `[data-no-results]` and `[data-search-status]` are optional but
recommended. Escape clears the search. Note `.prose h2` adds a top border —
inside `.doc-section`s that is intended as the section divider.

## JS behavior (`assets/app.js`, dependency-free)

1. Adds `html.js`; mobile nav toggle with `aria-expanded`, closes on
   link click / Escape (focus returns to the button) / resize to desktop.
2. Copy buttons: `navigator.clipboard` with a textarea fallback; label
   becomes "Copied" for 2s (`.is-copied`), "Copy failed" on error.
3. Docs search filter as above, with a polite live-region result count.
4. Active nav: `.nav-link` / `.docs-nav a` matching the current path get
   `.is-active` + `aria-current="page"`; tolerant of cleanUrls, `.html`,
   trailing slashes; `/docs` also highlights on `/docs/anything`.
5. Bone highlighter for `code.language-bone` (comments incl. nested
   `/* */`, strings, raw `r"..."`, chars, numbers incl. `0x/0b/0o`,
   ranges like `0..10`, `asm!`). Idempotent via `data-highlighted`.
   Exposed as `window.BoneSite.highlightBone` for tests only.

## Deployment notes

- `vercel.json`: `cleanUrls: true`, `trailingSlash: false`, security
  headers (CSP, nosniff, frame deny, referrer, permissions, COOP), short
  cache for `/assets/*` (filenames are not hashed — bump by editing).
- **Placeholder domain:** `robots.txt` and `sitemap.xml` use
  `bone-language.vercel.app`. Update both when the real domain is known,
  and add one `<url>` per public page to `sitemap.xml` as pages ship
  (currently only `/` and `/docs`).
- `favicon.svg`: original single-color bone mark (ivory on charcoal
  rounded square), bold shapes for 16×16 legibility.
