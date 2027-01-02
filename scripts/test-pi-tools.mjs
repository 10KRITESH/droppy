// Run with node --test scripts/test-pi-tools.mjs on Linux with bubblewrap.
import { test } from "node:test";
import assert from "node:assert/strict";
import { mkdtemp, readFile, writeFile, rm, readdir } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";

async function setup(
  t,
  edit,
  {
    web = false,
    project = true,
    terminal = true,
    desktop = false,
    memoryPath = null,
    autoAllow = false,
  } = {},
) {
  const path = project ? await mkdtemp(join(tmpdir(), "droppy-tools-test-")) : null;
  if (path) t.after(() => rm(path, { recursive: true, force: true }));
  const source = await readFile(new URL("../src/backend/cli/pi-tools.mjs", import.meta.url), "utf8");
  const script = source
    .replaceAll(/"\.\/(pi-(?:web|desktop)\.mjs)"/g, (_, file) =>
      JSON.stringify(new URL("../src/backend/cli/" + file, import.meta.url).href),
    )
    .replace("__DROPPY_PROJECT__", () =>
      JSON.stringify({
        path,
        memoryPath,
        autoAllow,
        tools: [
          ...(project ? ["list", "read", "search", "find_files", "git_status", "git_diff"] : []),
          ...(project && terminal ? ["run"] : []),
          ...(project && edit ? ["write", "edit"] : []),
          ...(desktop
            ? [
                "system_info",
                "resource_usage",
                "list_windows",
                "open_application",
                "clipboard_read",
                "screenshot",
                ...(project ? ["open_file"] : []),
              ]
            : []),
          ...(web ? ["search_web", "read_url_content"] : []),
          ...(memoryPath ? ["memory_read", "memory_save"] : []),
        ],
      }),
    );
  const { default: register } = await import(
    "data:text/javascript;base64," + Buffer.from(script).toString("base64")
  );
  const tools = new Map();
  let start;
  register({
    on: (event, callback) => {
      if (event === "agent_start") start = callback;
    },
    registerTool: (tool) => tools.set(tool.name, tool),
  });
  function call(name, args, confirm, signal, sameTurn = false) {
    if (!sameTurn) start();
    return tools.get(name).execute("test", args, signal, null, { ui: { confirm } });
  }
  return { tools, call, path };
}

test("read-only projects have no edit tools or writable shell", async (t) => {
  const { tools, call, path } = await setup(t, false);
  assert.equal(tools.has("edit"), false);
  assert.equal(tools.has("write"), false);
  await writeFile(join(path, "demo.txt"), "sample");
  const yes = async () => true;
  assert.match((await call("read", { path: "demo.txt" }, yes)).content[0].text, /sample/);
  assert.match((await call("search", { query: "sample" }, yes)).content[0].text, /demo.txt/);
  await assert.rejects(call("read", { path: "../outside" }, yes), /relative path/);
  await assert.rejects(call("run", { command: "echo fail > blocked" }, yes), /Read-only/);
  assert.deepEqual(await readdir(path), ["demo.txt"]);
});

test("denials, cancellations, create-only writes and unique edits", async (t) => {
  const { call, path } = await setup(t, true);
  const write = { path: "demo.txt", content: "first" };
  await assert.rejects(
    call("write", write, async () => false),
    /denied/,
  );
  const stop = new AbortController();
  await assert.rejects(
    call(
      "write",
      write,
      async () => {
        stop.abort();
        return true;
      },
      stop.signal,
    ),
  );
  assert.deepEqual(await readdir(path), []);
  const yes = async () => true;
  await call("write", write, yes);
  await assert.rejects(call("write", { ...write, content: "overwrite" }, yes));
  await call("edit", { path: write.path, oldText: "first", newText: "two two" }, yes);
  await assert.rejects(call("edit", { path: write.path, oldText: "two", newText: "three" }, yes));
  assert.equal(await readFile(join(path, write.path), "utf8"), "two two");
});

test("web tools are opt-in, approval-gated and block private URLs", async (t) => {
  const off = await setup(t, false, { web: false, project: true });
  assert.equal(off.tools.has("search_web"), false);
  assert.equal(off.tools.has("read_url_content"), false);

  const webOnly = await setup(t, false, { web: true, project: false });
  assert.deepEqual([...webOnly.tools.keys()].sort(), ["read_url_content", "search_web"]);

  await assert.rejects(
    webOnly.call("search_web", { query: "rust" }, async () => false),
    /denied/,
  );
  await assert.rejects(
    webOnly.call("read_url_content", { url: "https://example.com" }, async () => false),
    /denied/,
  );

  const yes = async () => true;
  for (const blocked of [
    "file:///etc/passwd",
    "https://user:pass@example.com/",
    "http://127.0.0.1/",
    "http://localhost/",
    "http://169.254.169.254/latest/meta-data/",
    "http://[::1]/",
  ]) {
    await assert.rejects(webOnly.call("read_url_content", { url: blocked }, yes));
  }
});

test("files-only omits the terminal, while approved shell commands read the chosen folder", async (t) => {
  const files = await setup(t, false, { terminal: false, web: true });
  assert.deepEqual(
    [...files.tools.keys()],
    [
      "find_files",
      "git_status",
      "git_diff",
      "list",
      "read",
      "search",
      "search_web",
      "read_url_content",
    ],
  );
  const { call, path } = await setup(t, false);
  await writeFile(join(path, "example.txt"), "hello");
  const args = { command: "ls && grep hello example.txt" };
  await assert.rejects(
    call("run", args, async () => false),
    /denied/,
  );
  const result = await call("run", args, async (title, detail) => {
    assert.equal(title, "Pi · run");
    assert.ok(detail.includes(path));
    assert.ok(detail.includes(args.command));
    return true;
  });
  assert.match(result.content[0].text, /example.txt\nhello/);
});

import { execFileSync } from "node:child_process";
import { windowSummary } from "../src/backend/cli/pi-desktop.mjs";
import {
  htmlToText,
  queryTerms,
  rank,
  results,
  simplifyQuery,
  validatePublicUrl,
} from "../src/backend/cli/pi-web.mjs";

test("desktop tools independently require approval and never accept arbitrary launch commands", async (t) => {
  const { tools, call } = await setup(t, false, { desktop: true, project: false });
  assert.deepEqual(
    [...tools.keys()],
    [
      "system_info",
      "resource_usage",
      "list_windows",
      "open_application",
      "clipboard_read",
      "screenshot",
    ],
  );
  for (const name of tools.keys()) {
    await assert.rejects(
      call(name, name === "open_application" ? { app: "editor" } : {}, async () => false),
      /denied/,
    );
  }
  await assert.rejects(
    call("open_application", { app: "/bin/sh" }, async () => true),
    /Invalid/,
  );
  await assert.rejects(
    call("screenshot", { region: "fullscreen" }, async () => true),
    /Invalid/,
  );
  const info = await call("system_info", {}, async () => true);
  assert.match(info.content[0].text, /Linux .*logical CPUs/s);
  const usage = await call("resource_usage", {}, async () => true);
  assert.match(usage.content[0].text, /CPU: [\d.]+%\nRAM: [\d.]+/);
  const windows = windowSummary(
    JSON.stringify([
      { class: "Editor", mapped: true, title: "private" },
      { class: "Editor", mapped: true },
      { class: "Other", hidden: true, mapped: true },
    ]),
  );
  assert.equal(windows, '["Editor"]');
});

test("file discovery and Git tools work without shell or desktop access", async (t) => {
  const { tools, call, path } = await setup(t, false, { terminal: false });
  assert.ok(!tools.has("open_file"));
  const git = (...args) =>
    execFileSync(
      "/usr/bin/git",
      [
        "-C",
        path,
        "-c",
        "user.email=test@example.invalid",
        "-c",
        "user.name=Test",
        "-c",
        "commit.gpgsign=false",
        "-c",
        "core.hooksPath=/dev/null",
        ...args,
      ],
      { env: { PATH: "/usr/bin", HOME: path } },
    );
  git("init", "-q");
  await writeFile(join(path, "Notes.txt"), "before\n");
  git("add", "Notes.txt");
  git("commit", "-qm", "fixture");
  await writeFile(join(path, "Notes.txt"), "after\n");
  for (const [name, args, pattern] of [
    ["find_files", { query: "note" }, /Notes.txt/],
    ["git_status", {}, /M Notes.txt/],
    ["git_diff", {}, /\+after/],
  ]) {
    const result = await call(name, args, async () => true);
    assert.match(result.content[0].text, pattern);
  }
  const desktop = await setup(t, false, { desktop: true });
  await assert.rejects(
    desktop.call("open_file", { path: "../a" }, async () => true),
    /relative/,
  );
  await assert.rejects(
    desktop.call("open_file", { path: "a" }, async () => false),
    /denied/,
  );
});

test("search results are ranked, deduplicated, bounded and attributed", () => {
  const rss =
    "<rss><item><title>Rust &amp; tools</title><link>https://example.org/docs?utm_source=a</link><description>Rust docs</description></item></rss>";
  const output = rank("rust docs", [
    ["Bing", results("Bing", rss)],
    [
      "Wikipedia",
      results(
        "Wikipedia",
        JSON.stringify({ query: { search: [{ title: "Programming", snippet: "<b>Language</b>" }] } }),
      ),
    ],
    [
      "DuckDuckGo",
      [
        ["Duplicate", "https://example.org/docs", ""],
        ["Blocked", "https://localhost/", ""],
      ],
    ],
  ]);
  assert.match(output, /^\[1\] Rust & tools \(Bing\)\nhttps:\/\/example.org\/docs\n/);
  assert.match(output, /Wikipedia/);
  assert.doesNotMatch(output, /utm_|Duplicate|Blocked|<b>/);
  for (const url of [
    "http://[::]",
    "http://[::ffff:127.0.0.1]",
    "https://[fd00::1]",
    "ftp://example.com",
    "https://192.168.1.1",
  ])
    assert.throws(() => validatePublicUrl(url));
});

test("a denial suppresses repeated and queued approvals only until the next turn", async (t) => {
  const { call } = await setup(t, false, { web: true, desktop: true, project: false });
  let prompts = 0;
  const deny = async () => {
    prompts++;
    return false;
  };
  const first = call("search_web", { query: "test" }, deny);
  const sibling = call("system_info", {}, deny, undefined, true);
  await assert.rejects(first, /denied/);
  await assert.rejects(sibling, /ended/);
  await assert.rejects(call("search_web", { query: "test again" }, deny, undefined, true), /ended/);
  assert.equal(prompts, 1);
  await assert.rejects(call("system_info", {}, deny), /denied/);
  assert.equal(prompts, 2);
});

test("a batch review names every URL and rejects mixed private targets before approval", async (t) => {
  const { call } = await setup(t, false, { web: true, project: false });
  const args = { url: "https://example.org/a", additional_urls: ["https://example.com/b"] };
  let prompts = 0;
  const deny = async (_, detail) => {
    prompts++;
    assert.ok(detail.includes(args.url) && detail.includes(args.additional_urls[0]));
    return false;
  };
  await assert.rejects(call("read_url_content", args, deny), /denied/);
  await assert.rejects(
    call("read_url_content", { ...args, additional_urls: ["http://localhost/"] }, deny),
    /blocked/,
  );
  assert.equal(prompts, 1);
});

test("htmlToText strips chrome and extracts main content including truncated pages", () => {
  const html = `
    <!-- comment noise -->
    <nav>Skip to content Sign in Products Pricing</nav>
    <header>Top banner</header>
    <aside>Sidebar tags</aside>
    <main>
      <h1>Release v0.2.54-nightly.3</h1>
      <button>Compare</button>
      <p>Linux: dropping a Wayland display connection exits cleanly instead of crashing.</p>
    </main>
    <footer>Copyright footer</footer>
  `;
  const text = htmlToText(html);
  assert.match(text, /Release v0\.2\.54-nightly\.3/);
  assert.match(text, /Wayland display connection exits cleanly/);
  assert.doesNotMatch(text, /Skip to content|Top banner|Sidebar tags|Compare|Copyright footer|comment noise/);

  const truncated = `<nav>Menu</nav><main><h1>Release Notes</h1><p>${"Detail sentence. ".repeat(8)}</p>`;
  assert.match(htmlToText(truncated), /^Release Notes/);
  assert.doesNotMatch(htmlToText(truncated), /Menu/);
});

test("queryTerms and simplifyQuery strip filler words for retry", () => {
  assert.deepEqual(queryTerms("latest ardia nightly release"), ["ardia", "nightly", "release"]);
  assert.equal(simplifyQuery("latest ardia nightly release"), "ardia nightly release");
  assert.deepEqual(queryTerms("what is the latest"), ["what", "is", "the", "latest"]);
});

test("memory tools require approval, deduplicate, and enforce single-line bounds", async (t) => {
  const dir = await mkdtemp(join(tmpdir(), "droppy-mem-test-"));
  t.after(() => rm(dir, { recursive: true, force: true }));
  const memoryPath = join(dir, "memory.md");
  const { call } = await setup(t, false, { project: false, memoryPath });
  const yes = async () => true;

  assert.equal((await call("memory_read", {}, yes)).content[0].text, "(empty memory)");
  await assert.rejects(
    call("memory_save", { entry: "Prefers dark mode" }, async () => false),
    /denied/,
  );
  await assert.rejects(call("memory_save", { entry: "bad\nline" }, yes), /single-line/);

  const saved = await call("memory_save", { entry: "Prefers dark mode" }, yes);
  assert.match(saved.content[0].text, /Saved to memory: - Prefers dark mode/);
  const dup = await call("memory_save", { entry: "- Prefers dark mode" }, yes);
  assert.match(dup.content[0].text, /Already saved/);
  assert.equal((await call("memory_read", {}, yes)).content[0].text, "- Prefers dark mode");
});

test("autoAllow skips confirmation prompts until disabled", async (t) => {
  const dir = await mkdtemp(join(tmpdir(), "droppy-auto-test-"));
  t.after(() => rm(dir, { recursive: true, force: true }));
  const memoryPath = join(dir, "memory.md");
  const { call } = await setup(t, false, { project: false, memoryPath, autoAllow: true });
  let prompts = 0;
  const count = async () => {
    prompts++;
    return false;
  };
  const saved = await call("memory_save", { entry: "Auto note" }, count);
  assert.match(saved.content[0].text, /Saved to memory: - Auto note/);
  assert.equal(prompts, 0);
});

function makeTinyPdf(text) {
  const stream = text ? `BT /F1 12 Tf 72 720 Td (${text}) Tj ET` : "";
  const objects = [
    "1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n",
    "2 0 obj\n<< /Type /Pages /Kids [3 0 R] /Count 1 >>\nendobj\n",
    "3 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F1 4 0 R >> >> /Contents 5 0 R >>\nendobj\n",
    "4 0 obj\n<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>\nendobj\n",
    `5 0 obj\n<< /Length ${Buffer.byteLength(stream)} >>\nstream\n${stream}\nendstream\nendobj\n`,
  ];
  let pdf = "%PDF-1.4\n";
  const offsets = [0];
  for (const obj of objects) {
    offsets.push(Buffer.byteLength(pdf));
    pdf += obj;
  }
  const xref = Buffer.byteLength(pdf);
  pdf += `xref\n0 ${offsets.length}\n0000000000 65535 f \n`;
  for (let i = 1; i < offsets.length; i++) {
    pdf += `${String(offsets[i]).padStart(10, "0")} 00000 n \n`;
  }
  pdf += `trailer\n<< /Size ${offsets.length} /Root 1 0 R >>\nstartxref\n${xref}\n%%EOF\n`;
  return Buffer.from(pdf);
}

test("read extracts text from local PDFs inside the sandbox", async (t) => {
  const { call, path } = await setup(t, false, { terminal: false });
  const yes = async () => true;

  await writeFile(join(path, "resume.pdf"), makeTinyPdf("Hello PDF Resume"));
  const res = await call("read", { path: "resume.pdf" }, yes);
  assert.match(res.content[0].text, /Hello PDF Resume/);
  assert.doesNotMatch(res.content[0].text, /%PDF-/);

  await writeFile(join(path, "blob"), makeTinyPdf("Detected by header"));
  const byHeader = await call("read", { path: "blob" }, yes);
  assert.match(byHeader.content[0].text, /Detected by header/);

  await writeFile(join(path, "blank.pdf"), makeTinyPdf(""));
  const blank = await call("read", { path: "blank.pdf" }, yes);
  assert.match(blank.content[0].text, /no extractable text/i);
});
