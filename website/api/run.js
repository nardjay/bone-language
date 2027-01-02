"use strict";
/*
 * Bone playground API — REAL compilation, no interpreter, no fake.
 *
 * The Bone-written compiler (selfhost/bone-frontend, embedded
 * gzip+base64 in _bone-compiler.js) is decoded to /tmp once per
 * function instance. Each request: write the user's code to a fresh
 * temp dir, compile it to a native Linux x86_64 ELF with that
 * compiler, then run the ELF. Stdout/stderr/exit code are returned.
 *
 * Limits (documented on /playground): 32 KB code, 5 s compile,
 * 5 s run, 16 KB output per stream, std.net imports rejected
 * (the playground must not become a network proxy on the owner's
 * free Vercel plan), child processes get a scrubbed environment
 * and ulimit caps (CPU, file size, process count, virtual memory).
 *
 * Virtual-memory cap note: the Bone runtime reserves a 16 GiB
 * MAP_NORESERVE bump arena at startup (lazy pages, ~no physical
 * RAM), for both the compiler and compiled programs. A small
 * RLIMIT_AS (e.g. 512 MB) makes that mmap fail and the process
 * exits 101 (now with a real out-of-memory message, v0.4.1).
 * The cap is therefore 32 GiB: arena fits,
 * runaway reservations beyond it still fail. Physical memory is
 * bounded by the function memory limit + timeouts.
 *
 * Ulimits are applied one per command: a shell that rejects one
 * option (dash has no -u) must not silently drop the others.
 * (That dash/bash difference is exactly why this passed locally
 * and failed on Vercel, where /bin/sh is bash.)
 */
const fs = require("fs");
const os = require("os");
const path = require("path");
const zlib = require("zlib");
const { spawn } = require("child_process");

const MAX_CODE_BYTES = 32 * 1024;
const MAX_OUTPUT_BYTES = 16 * 1024;
const COMPILE_TIMEOUT_MS = 5000;
const RUN_TIMEOUT_MS = 5000;
const RATE_LIMIT = 30; // requests per minute per IP (best effort)
const RATE_WINDOW_MS = 60 * 1000;

const COMPILER_PATH = path.join(os.tmpdir(), "bone-playground-compiler");
let compilerReady = null;

function ensureCompiler() {
  if (!compilerReady) {
    compilerReady = (async () => {
      const b64 = require("./_bone-compiler.js");
      const bin = zlib.gunzipSync(Buffer.from(b64, "base64"));
      const tmp = COMPILER_PATH + "." + process.pid + ".tmp";
      await fs.promises.writeFile(tmp, bin, { mode: 0o755 });
      await fs.promises.rename(tmp, COMPILER_PATH);
      await fs.promises.chmod(COMPILER_PATH, 0o755);
    })().catch((err) => {
      compilerReady = null;
      throw err;
    });
  }
  return compilerReady;
}

// Best-effort in-memory rate guard (per function instance).
const rateBuckets = new Map();
function rateLimited(ip) {
  const now = Date.now();
  const hits = (rateBuckets.get(ip) || []).filter((t) => now - t < RATE_WINDOW_MS);
  hits.push(now);
  rateBuckets.set(ip, hits);
  if (rateBuckets.size > 10000) rateBuckets.clear();
  return hits.length > RATE_LIMIT;
}

function truncate(buf) {
  if (buf.length <= MAX_OUTPUT_BYTES) return { text: buf.toString("utf8"), truncated: false };
  return {
    text: buf.subarray(0, MAX_OUTPUT_BYTES).toString("utf8") + "\n[output truncated]",
    truncated: true,
  };
}

// Run a command under ulimits with a scrubbed environment and a hard
// timeout that kills the whole process group.
function runLimited(argv, cwd, timeoutMs) {
  return new Promise((resolve) => {
    const started = Date.now();
    const script =
      "ulimit -t 6 2>/dev/null; " +
      "ulimit -f 16384 2>/dev/null; " +
      "ulimit -u 256 2>/dev/null; " +
      "ulimit -v 33554432 2>/dev/null; " +
      "exec \"$@\"";
    const child = spawn("/bin/sh", ["-c", script, "sh", ...argv], {
      cwd,
      env: { PATH: "/usr/bin:/bin", HOME: cwd, TMPDIR: cwd, LANG: "C.UTF-8" },
      detached: true,
      stdio: ["ignore", "pipe", "pipe"],
    });
    const outChunks = [];
    const errChunks = [];
    let outBytes = 0;
    let errBytes = 0;
    let timedOut = false;
    let settled = false;

    const killGroup = () => {
      try { process.kill(-child.pid, "SIGKILL"); } catch (_) {
        try { child.kill("SIGKILL"); } catch (_) { /* already gone */ }
      }
    };
    const timer = setTimeout(() => { timedOut = true; killGroup(); }, timeoutMs);

    child.stdout.on("data", (d) => {
      outBytes += d.length;
      if (outBytes <= MAX_OUTPUT_BYTES * 2) outChunks.push(d);
      if (outBytes > MAX_OUTPUT_BYTES * 4) killGroup(); // output flood
    });
    child.stderr.on("data", (d) => {
      errBytes += d.length;
      if (errBytes <= MAX_OUTPUT_BYTES * 2) errChunks.push(d);
      if (errBytes > MAX_OUTPUT_BYTES * 4) killGroup();
    });
    child.on("error", (err) => {
      if (settled) return;
      settled = true;
      clearTimeout(timer);
      resolve({
        exitCode: null, signal: null, timedOut,
        stdout: Buffer.concat(outChunks),
        stderr: Buffer.concat([...errChunks, Buffer.from(String(err))]),
        ms: Date.now() - started,
      });
    });
    child.on("close", (code, signal) => {
      if (settled) return;
      settled = true;
      clearTimeout(timer);
      resolve({
        exitCode: code, signal, timedOut,
        stdout: Buffer.concat(outChunks),
        stderr: Buffer.concat(errChunks),
        ms: Date.now() - started,
      });
    });
  });
}

async function readBody(req) {
  if (req.body !== undefined && req.body !== null) {
    if (typeof req.body === "string") return req.body;
    if (Buffer.isBuffer(req.body)) return req.body.toString("utf8");
    return JSON.stringify(req.body);
  }
  const chunks = [];
  let total = 0;
  for await (const chunk of req) {
    total += chunk.length;
    if (total > MAX_CODE_BYTES * 2) throw new Error("request too large");
    chunks.push(chunk);
  }
  return Buffer.concat(chunks).toString("utf8");
}

function send(res, status, obj) {
  const body = JSON.stringify(obj);
  res.statusCode = status;
  res.setHeader("Content-Type", "application/json; charset=utf-8");
  res.setHeader("Cache-Control", "no-store");
  res.end(body);
}

module.exports = async function handler(req, res) {
  if (req.method !== "POST") {
    return send(res, 405, { ok: false, error: "POST only. Send JSON: {\"code\": \"...\"}" });
  }
  const ip = String(req.headers["x-forwarded-for"] || req.socket?.remoteAddress || "unknown")
    .split(",")[0].trim();
  if (rateLimited(ip)) {
    return send(res, 429, { ok: false, error: "Too many runs. Wait a minute and try again." });
  }

  let code;
  try {
    const raw = await readBody(req);
    code = JSON.parse(raw).code;
  } catch (_) {
    return send(res, 400, { ok: false, error: "Invalid JSON body. Send {\"code\": \"...\"}." });
  }
  if (typeof code !== "string" || code.trim() === "") {
    return send(res, 400, { ok: false, error: "No code. Write some Bone first." });
  }
  if (Buffer.byteLength(code, "utf8") > MAX_CODE_BYTES) {
    return send(res, 413, { ok: false, error: "Code is over the 32 KB playground limit." });
  }
  if (/^\s*import\s+std\.net\b/m.test(code)) {
    return send(res, 400, {
      ok: false,
      stage: "rejected",
      error: "std.net is disabled in the playground (no network on the server). " +
        "Everything else runs for real — download Bone to use networking.",
    });
  }

  let dir = null;
  try {
    await ensureCompiler();
    dir = await fs.promises.mkdtemp(path.join(os.tmpdir(), "bone-playground-"));
    await fs.promises.writeFile(path.join(dir, "main.bone"), code, "utf8");

    const compile = await runLimited(
      [COMPILER_PATH, "build", "main.bone", "-o", "prog"], dir, COMPILE_TIMEOUT_MS);
    if (compile.timedOut || compile.exitCode !== 0) {
      const out = truncate(compile.stdout);
      const err = truncate(compile.stderr);
      // Never generic-only: always surface exit code / signal so a
      // silent compiler death is diagnosable from the response.
      const detail = compile.signal
        ? "compiler killed by signal " + compile.signal
        : "compiler exit code " + compile.exitCode;
      if (!err.text && !out.text) {
        console.error("playground compile failed silently:", detail);
      }
      return send(res, 200, {
        ok: false,
        stage: "compile",
        timedOut: compile.timedOut,
        exitCode: compile.exitCode,
        signal: compile.signal,
        stdout: out.text,
        stderr: compile.timedOut
          ? "Compile timed out after 5 seconds."
          : err.text || out.text ||
            "Compilation failed (" + detail + ", no compiler output).",
        compileMs: compile.ms,
      });
    }

    await fs.promises.chmod(path.join(dir, "prog"), 0o755);
    const run = await runLimited([path.join(dir, "prog")], dir, RUN_TIMEOUT_MS);
    const out = truncate(run.stdout);
    const err = truncate(run.stderr);
    return send(res, 200, {
      ok: run.exitCode === 0 && !run.timedOut,
      stage: "run",
      timedOut: run.timedOut,
      exitCode: run.exitCode,
      signal: run.signal,
      stdout: out.text,
      stderr: run.timedOut
        ? err.text + (err.text ? "\n" : "") + "[timed out after 5 seconds — infinite loop?]"
        : err.text || (run.signal ? "[killed by signal " + run.signal + "]" : ""),
      compileMs: compile.ms,
      runMs: run.ms,
    });
  } catch (err) {
    console.error("playground handler error:", err);
    return send(res, 500, { ok: false, error: "Playground server error: " + String(err && err.message || err) });
  } finally {
    if (dir) fs.promises.rm(dir, { recursive: true, force: true }).catch(() => {});
  }
};

module.exports.config = { maxDuration: 15 };
