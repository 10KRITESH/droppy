// Explicitly loaded in project, desktop or web mode. No Pi built-ins, MCP or discovered extensions.
import { execFile } from "node:child_process";
import { promisify } from "node:util";
import {
  mkdirSync,
  readFileSync,
  realpathSync,
  renameSync,
  unlinkSync,
  writeFileSync,
} from "node:fs";
import { dirname } from "node:path";
import { randomUUID } from "node:crypto";
import { registerDesktop, showText } from "./pi-desktop.mjs";
import { searchWeb, fetchPublicUrl, validatePublicUrl } from "./pi-web.mjs";

const exec = promisify(execFile);
const project = __DROPPY_PROJECT__;
const sandbox = [
  "--die-with-parent",
  "--new-session",
  "--unshare-all",
  "--clearenv",
  "--ro-bind",
  "/usr",
  "/usr",
  "--symlink",
  "usr/bin",
  "/bin",
  "--symlink",
  "usr/lib",
  "/lib",
  "--symlink",
  "usr/lib",
  "/lib64",
  "--dev",
  "/dev",
  "--proc",
  "/proc",
  "--size",
  "67108864",
  "--tmpfs",
  "/tmp",
  "--setenv",
  "HOME",
  "/tmp",
  "--setenv",
  "PATH",
  "/usr/bin",
  "--setenv",
  "LANG",
  "C.UTF-8",
];

// Only this fixed program runs with a writable project. Never interpolate model text into code.
const changeFile = `
const fs = require("node:fs");
const [op,path,first,second] = process.argv.slice(1);
if (op === "write") {
  fs.writeFileSync(path,first,{flag:"wx", mode:0o600});
} else {
  const stat = fs.lstatSync(path);
  if (!stat.isFile() || stat.size > 1048576 || !first) throw Error("Expected a small text file and a nonempty match");
  const old = new TextDecoder("utf-8",{fatal:true,ignoreBOM:true}).decode(fs.readFileSync(path));
  if (old.includes("\\0") || old.indexOf(first)<0 || old.indexOf(first)!==old.lastIndexOf(first))
    throw Error("Expected exactly one text match");
  const tmp = path + "." + require("node:crypto").randomUUID();
  fs.writeFileSync(tmp,old.replace(first,()=>second),{flag:"wx",mode:stat.mode & 0o777});
  try { fs.renameSync(tmp,path); } catch(e) { fs.unlinkSync(tmp); throw e; }
}
console.log("Saved " + path);
`;

const MAX_OUTPUT = 12288;

const readFileScript = `
p="$1"
case "$p" in
  *.[pP][dD][fF]) is_pdf=1 ;;
  *) [ "$(head -c 5 -- "$p" 2>/dev/null)" = "%PDF-" ] && is_pdf=1 || is_pdf=0 ;;
esac
if [ "$is_pdf" -eq 1 ]; then
  /usr/bin/pdftotext -f 1 -l 8 - /tmp/pdf.txt < "$p" || exit $?
  if ! grep -q '[^[:space:]]' /tmp/pdf.txt; then
    printf 'PDF has no extractable text (it may be scanned or image-only).\\n'
  else
    head -c 12289 -- /tmp/pdf.txt
  fi
else
  exec head -c 12288 -- "$p"
fi
`;

const BIDI = /[\u061c\u200e\u200f\u202a-\u202e\u2066-\u2069]/u;

const git = [
  "git",
  "--no-pager",
  "--no-optional-locks",
  "-c",
  "core.fsmonitor=false",
  "-c",
  "core.hooksPath=/dev/null",
  "-c",
  "diff.external=",
];
const tasks = {
  find_files: [
    "Find project files by a literal part of their name, ignoring case.",
    ["query"],
    (a) => [
      "node",
      "-e",
      `
    const fs=require("node:fs"), query=process.argv[1].toLowerCase();
    const skipHidden=!query.startsWith(".");
    const skipDirs=new Set([".git","node_modules","target","__pycache__"]);
    let remaining=40000, count=0;
    function visit(dir,depth) {
      let entries;
      try { entries=fs.readdirSync(dir,{withFileTypes:true}); } catch { return; }
      for(const e of entries) {
        if(--remaining<0||count>=80)return;
        if(e.isSymbolicLink())continue;
        if(e.isDirectory()&&(skipDirs.has(e.name)||(skipHidden&&e.name.startsWith("."))))continue;
        const path=dir+"/"+e.name;
        if(e.isDirectory()&&depth<20)visit(path,depth+1);
        else if(e.isFile()&&e.name.toLowerCase().includes(query)){console.log(path);count++;}
      }
    }
    visit(".",0);
    if(remaining<0||count>=80)console.log("Results limited");
    else if(!count)console.log("No matching files");
  `,
      "--",
      a.query,
    ],
  ],
  git_status: [
    "Inspect repository changes in the selected project.",
    [],
    () => [...git, "status", "--short", "--branch", "--ignore-submodules=all"],
  ],
  git_diff: [
    "Show tracked changes against HEAD, including staged changes.",
    [],
    () => [...git, "diff", "--no-ext-diff", "--no-textconv", "--ignore-submodules=all", "HEAD", "--"],
  ],
  open_file: [
    "Display a project text file locally in a read-only preview. Close the preview to continue.",
    ["path"],
    (a) => ["head", "-c", "12288", "--", a.path],
  ],
  list: ["List a project directory. Use . for the root.", ["path"], (a) => ["ls", "-A", "--", a.path]],
  read: [
    "Read the first 12 KiB of a project file (extracts text from the first 8 pages of PDFs).",
    ["path"],
    (a) => ["sh", "-c", readFileScript, "--", a.path],
  ],
  search: [
    "Find literal text in project files.",
    ["query"],
    (a) => ["rg", "-n", "-F", "-m", "20", "--", a.query, "."],
  ],
  run: [
    "Run a shell command in a read-only project without network access.",
    ["command"],
    (a) => ["sh", "-c", a.command],
  ],
  write: [
    "Create a new text file, never overwrite.",
    ["path", "content"],
    (a) => ["node", "-e", changeFile, "--", "write", a.path, a.content],
  ],
  edit: [
    "Replace exactly one occurrence of oldText in a project file.",
    ["path", "oldText", "newText"],
    (a) => ["node", "-e", changeFile, "--", "edit", a.path, a.oldText, a.newText],
  ],
};

export default function register(pi) {
  // Pi may execute sibling calls concurrently. Keep only one approval outstanding.
  let queue = Promise.resolve();
  // A refusal ends tool use for this turn, including already queued siblings.
  let turn = { denied: false };
  pi.on("agent_start", () => {
    turn = { denied: false };
  });

  function enqueue(ctx, name, detail, signal, run) {
    const owner = turn;
    const pending = queue.then(async () => {
      if (owner !== turn || owner.denied)
        throw Error("Tool access ended for this turn. Stop calling tools and report the denial.");
      signal?.throwIfAborted();
      if (detail.length > 4096 || BIDI.test(detail))
        throw Error("Split into smaller, reviewable actions");
      if (!project.autoAllow && !(await ctx.ui.confirm("Pi · " + name, detail))) {
        owner.denied = true;
        throw Error("User denied this action. Stop using tools for this turn. Report the denial.");
      }
      if (owner !== turn) throw Error("This request expired");
      signal?.throwIfAborted();
      return run();
    });
    queue = pending.catch(() => {});
    return pending;
  }

  registerDesktop(pi, project, enqueue);
  if (project.memoryPath && project.tools.includes("memory_read")) {
    const MAX_MEMORY_BYTES = 8192;
    pi.registerTool({
      name: "memory_read",
      label: "memory_read",
      description: "Read saved user memory notes from memory.md.",
      executionMode: "sequential",
      parameters: { type: "object", properties: {}, required: [], additionalProperties: false },
      async execute(_id, args, signal, _update, ctx) {
        if (args && Object.keys(args).length > 0) throw Error("Unexpected argument");
        return enqueue(ctx, "memory_read", "File: " + project.memoryPath, signal, async () => {
          let text = "";
          try {
            text = readFileSync(project.memoryPath, "utf8");
          } catch (e) {
            if (e?.code === "ENOENT") return { content: [{ type: "text", text: "(empty memory)" }] };
            throw Error("Could not read memory file");
          }
          if (text.length > MAX_MEMORY_BYTES) text = text.slice(0, MAX_MEMORY_BYTES) + "\n[truncated]";
          return { content: [{ type: "text", text: text.trim() || "(empty memory)" }] };
        });
      },
    });
  }
  if (project.memoryPath && project.tools.includes("memory_save")) {
    const MAX_MEMORY_BYTES = 8192;
    pi.registerTool({
      name: "memory_save",
      label: "memory_save",
      description:
        "Save a short durable user fact or preference as a bullet line in memory.md. Never save secrets.",
      executionMode: "sequential",
      parameters: {
        type: "object",
        properties: { entry: { type: "string" } },
        required: ["entry"],
        additionalProperties: false,
      },
      async execute(_id, args, signal, _update, ctx) {
        if (!args || Object.keys(args).some((k) => k !== "entry")) throw Error("Unexpected argument");
        const raw = args.entry;
        if (
          typeof raw !== "string" ||
          !raw.trim() ||
          raw.length > 512 ||
          /[\0\r\n]/u.test(raw) ||
          BIDI.test(raw)
        ) {
          return Promise.reject(Error("Provide a short single-line memory note"));
        }
        const entry = raw.trim().replace(/^[-*]\s+/, "");
        const line = "- " + entry;
        const detail = `Add to memory: ${line}\nFile: ${project.memoryPath}`;
        return enqueue(ctx, "memory_save", detail, signal, async () => {
          let current = "";
          try {
            current = readFileSync(project.memoryPath, "utf8");
          } catch (e) {
            if (e?.code !== "ENOENT") throw Error("Could not read memory file");
          }
          const lines = current.split(/\r?\n/).map((l) => l.trim());
          if (lines.includes(line)) {
            return { content: [{ type: "text", text: "Already saved: " + line }] };
          }
          const prefix = current && !current.endsWith("\n") ? "\n" : "";
          const next = current + prefix + line + "\n";
          if (Buffer.byteLength(next, "utf8") > MAX_MEMORY_BYTES) {
            throw Error("Memory file exceeds 8 KiB limit. Trim old notes first.");
          }
          mkdirSync(dirname(project.memoryPath), { recursive: true, mode: 0o700 });
          const tmp = `${project.memoryPath}.${randomUUID()}`;
          writeFileSync(tmp, next, { flag: "wx", mode: 0o600 });
          try {
            renameSync(tmp, project.memoryPath);
          } catch (e) {
            try {
              unlinkSync(tmp);
            } catch {}
            throw e;
          }
          return { content: [{ type: "text", text: "Saved to memory: " + line }] };
        });
      },
    });
  }
  if (project.path) {
    for (const [name, [description, keys, argv]] of Object.entries(tasks)) {
      const writable = name === "edit" || name === "write";
      if (!project.tools.includes(name)) continue;
      pi.registerTool({
        name,
        label: name,
        description,
        executionMode: "sequential",
        parameters: {
          type: "object",
          properties: Object.fromEntries(keys.map((k) => [k, { type: "string" }])),
          required: keys,
          additionalProperties: false,
        },
        async execute(_id, args, signal, _update, ctx) {
          if (!args || Object.keys(args).some((k) => !keys.includes(k)))
            throw Error("Unexpected argument");
          const request = Object.fromEntries(keys.map((k) => [k, args[k]]));
          if (keys.some((k) => typeof request[k] !== "string" || request[k].includes("\0")))
            return Promise.reject(Error("Invalid arguments"));
          if (keys.some((k) => !["content", "newText"].includes(k) && !request[k].trim()))
            throw Error("Expected nonempty arguments");
          if (
            keys.includes("path") &&
            (!request.path || request.path.startsWith("/") || request.path.split("/").includes(".."))
          )
            return Promise.reject(Error("Use a relative path inside the project"));
          const summary =
            name === "run"
              ? "Command: " + JSON.stringify(request.command)
              : JSON.stringify(request, null, 2);
          const detail = summary + "\nProject: " + project.path;
          return enqueue(ctx, name, detail, signal, async () => {
            if (realpathSync(project.path) !== project.path) throw Error("Project path changed");
            const command = [
              ...sandbox,
              writable ? "--bind" : "--ro-bind",
              project.path,
              "/workspace",
              "--chdir",
              "/workspace",
              "/usr/bin/prlimit",
              "--nproc=128",
              "--fsize=2097152",
              "--cpu=20",
              "--",
              ...argv(request),
            ];
            const result = await exec("/usr/bin/bwrap", command, {
              signal,
              timeout: 30000,
              killSignal: "SIGKILL",
              maxBuffer: 32768,
              env: {},
            }).catch((e) => {
              throw Error(
                (e.stderr || e.stdout || "Command failed or exceeded its limit").slice(0, 2048),
              );
            });
            if (name === "open_file") {
              await showText(result.stdout, signal);
              return { content: [{ type: "text", text: "Local preview closed." }] };
            }
            const output = result.stdout + result.stderr;
            const text =
              output.length > MAX_OUTPUT
                ? output.slice(0, MAX_OUTPUT) + "\n[output truncated]"
                : output;
            return {
              content: [
                {
                  type: "text",
                  text:
                    text ||
                    (name === "git_diff" ? "No tracked changes." : "Command succeeded with no output."),
                },
              ],
            };
          });
        },
      });
    }
  }

  if (project.tools.includes("search_web") && project.tools.includes("read_url_content")) {
    // Session-only cache. Permission is checked on each call, including cache hits.
    const cache = new Map();
    pi.registerTool({
      name: "search_web",
      label: "search_web",
      description:
        "Search public reference info on the web (Bing web results, DuckDuckGo and Wikipedia).",
      executionMode: "sequential",
      parameters: {
        type: "object",
        properties: { query: { type: "string" } },
        required: ["query"],
        additionalProperties: false,
      },
      async execute(_id, args, signal, _update, ctx) {
        const query = args?.query;
        if (
          typeof query !== "string" ||
          !query.trim() ||
          query.length > 256 ||
          /[\0\r\n]/.test(query)
        ) {
          return Promise.reject(Error("Provide a short single-line search query"));
        }
        const detail = `Query: ${query.trim()}\nSources: Bing, DuckDuckGo Instant Answer, Wikipedia`;
        return enqueue(ctx, "search_web", detail, signal, async () => {
          const key = query.trim();
          const hit = cache.get(key);
          if (hit && Date.now() >= hit.at && Date.now() - hit.at < 120000)
            return {
              content: [{ type: "text", text: "Cached search (under two minutes old)\n" + hit.text }],
            };
          const text = await searchWeb(key, signal);
          if (cache.size >= 12) cache.delete(cache.keys().next().value);
          cache.set(key, { text, at: Date.now() });
          return { content: [{ type: "text", text }] };
        });
      },
    });

    pi.registerTool({
      name: "read_url_content",
      label: "read_url_content",
      description: "Read a public webpage or small PDF. Optionally compare up to two additional URLs.",
      executionMode: "sequential",
      parameters: {
        type: "object",
        properties: {
          url: { type: "string" },
          additional_urls: { type: "array", maxItems: 2, items: { type: "string" } },
        },
        required: ["url"],
        additionalProperties: false,
      },
      async execute(_id, args, signal, _update, ctx) {
        const extra = args?.additional_urls ?? [];
        if (!Array.isArray(extra) || extra.length > 2) throw Error("At most two additional URLs");
        const urls = [
          ...new Set(
            [args?.url, ...extra].map((raw) => {
              if (
                typeof raw !== "string" ||
                raw.length > 2048 ||
                /[\0\r\n]/.test(raw) ||
                BIDI.test(raw)
              )
                throw Error("Provide a valid public http or https URL");
              return validatePublicUrl(raw.trim()).href;
            }),
          ),
        ];
        const detail = "Read public pages or PDFs:\n" + urls.join("\n");
        return enqueue(ctx, "read_url_content", detail, signal, async () => {
          if (urls.length === 1) {
            const text = await fetchPublicUrl(urls[0], signal, sandbox);
            return { content: [{ type: "text", text }] };
          }
          const reads = await Promise.allSettled(
            urls.map((url) => fetchPublicUrl(url, signal, sandbox)),
          );
          signal?.throwIfAborted();
          if (reads.every((r) => r.status === "rejected")) throw Error("No pages could be read");
          const text = reads
            .map((r, i) =>
              r.status === "fulfilled"
                ? r.value.slice(0, Math.floor(MAX_OUTPUT / urls.length))
                : "Unavailable: " + urls[i],
            )
            .join("\n\n");
          return { content: [{ type: "text", text }] };
        });
      },
    });
  }
}
