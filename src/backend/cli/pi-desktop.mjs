// Fixed operations only. Never pass a model-provided command or path to a host process.
import { execFile } from "node:child_process";
import { promisify } from "node:util";
import { readFile } from "node:fs/promises";
import { arch, cpus, release, uptime } from "node:os";
import { setTimeout as sleep } from "node:timers/promises";

const exec = promisify(execFile);
const apps = new Map([
  ["files", "org.gnome.Nautilus"],
  ["editor", "org.xfce.mousepad"],
  ["browser", "firefox"],
  ["calculator", "org.gnome.Calculator"],
]);
const env = { PATH: "/usr/bin", LANG: "C.UTF-8" };
for (const key of [
  "WAYLAND_DISPLAY",
  "XDG_RUNTIME_DIR",
  "HOME",
  "HYPRLAND_INSTANCE_SIGNATURE",
  "DBUS_SESSION_BUS_ADDRESS",
  "XDG_CONFIG_HOME",
  "XDG_DATA_HOME",
]) {
  if (process.env[key]) env[key] = process.env[key];
}

function clean(s) {
  return s.replace(/[\x00-\x08\x0b-\x1f\x7f\u061c\u200e\u200f\u202a-\u202e\u2066-\u2069]/gu, "");
}

async function host(file, args, signal, maxBuffer = 65536, timeout = 5000) {
  try {
    const { stdout } = await exec(file, args, {
      env,
      signal,
      timeout,
      maxBuffer,
      killSignal: "SIGKILL",
    });
    return stdout;
  } catch {
    signal?.throwIfAborted();
    throw Error("Desktop action cancelled, unavailable or exceeded its limit.");
  }
}

function ticks() {
  let idle = 0,
    total = 0;
  for (const { times } of cpus()) {
    idle += times.idle;
    total += Object.values(times).reduce((a, b) => a + b, 0);
  }
  return { idle, total };
}

async function resources(signal) {
  const before = ticks();
  const gpu = host(
    "/usr/bin/nvidia-smi",
    ["--query-gpu=name,utilization.gpu,memory.used,memory.total", "--format=csv,noheader"],
    signal,
    2048,
    1800,
  ).catch(() => "Unavailable");
  await sleep(200, null, { signal });
  const after = ticks();
  const mem = await readFile("/proc/meminfo", "utf8");
  const total = Number(mem.match(/MemTotal:\s+(\d+)/)?.[1]);
  const free = Number(mem.match(/MemAvailable:\s+(\d+)/)?.[1]);
  const percent = 100 * (1 - (after.idle - before.idle) / Math.max(1, after.total - before.total));
  return `CPU: ${percent.toFixed(1)}%\nRAM: ${((total - free) / 1048576).toFixed(2)} / ${(total / 1048576).toFixed(2)} GiB used\nGPU (NVIDIA, usage, memory used and total): ${(await gpu).trim()}`;
}

export function windowSummary(raw) {
  const classes = JSON.parse(raw)
    .filter((w) => w.mapped && !w.hidden && typeof w.class === "string")
    .map((w) => clean(w.class).slice(0, 80))
    .filter(Boolean);
  return JSON.stringify([...new Set(classes)].slice(0, 60));
}

const actions = {
  system_info: [
    "Read Linux distribution, kernel, CPU and uptime. No username or hostname.",
    async () => {
      const os = await readFile("/etc/os-release", "utf8");
      const cpu = cpus();
      return [
        os.match(/^PRETTY_NAME=(.*)$/m)?.[1],
        `Linux ${release()} ${arch()}`,
        `${cpu[0]?.model} · ${cpu.length} logical CPUs`,
        `Uptime: ${Math.floor(uptime() / 60)} minutes`,
      ].join("\n");
    },
  ],
  resource_usage: ["Sample current CPU, RAM and NVIDIA GPU usage.", resources],
  list_windows: [
    "List mapped Hyprland application classes without window titles.",
    async (signal) => {
      return windowSummary(await host("/usr/bin/hyprctl", ["-j", "clients"], signal, 1024 * 1024));
    },
  ],
  open_application: [
    "Launch a predefined desktop application.",
    async (signal, app) => {
      await host("/usr/bin/gtk-launch", [apps.get(app)], signal);
      return "Launch requested for " + app;
    },
  ],
  clipboard_read: [
    "Send current clipboard text to the model. Check for passwords and private data first.",
    async (signal) => {
      const text = await host(
        "/usr/bin/wl-paste",
        ["--no-newline", "--type", "text"],
        signal,
        8192,
        2500,
      );
      return clean(text) || "(empty clipboard)";
    },
  ],
  screenshot: [
    "Select a region interactively and send its image to the model. Region selection skips window exclusions. Esc cancels.",
    null,
  ],
};

export function registerDesktop(pi, project, enqueue) {
  for (const [name, [description, run]] of Object.entries(actions)) {
    if (!project.tools.includes(name)) continue;
    const launch = name === "open_application";
    pi.registerTool({
      name,
      label: name,
      description,
      executionMode: "sequential",
      parameters: {
        type: "object",
        properties: launch ? { app: { type: "string", enum: [...apps.keys()] } } : {},
        required: launch ? ["app"] : [],
        additionalProperties: false,
      },
      async execute(_id, args, signal, _update, ctx) {
        if (!args || Object.keys(args).length !== Number(launch) || (launch && !apps.has(args.app)))
          throw Error("Invalid desktop arguments");
        const app = args.app;
        const detail = launch ? `Launch ${app} (${apps.get(app)})` : description;
        return enqueue(ctx, name, detail, signal, async () => {
          if (name === "screenshot") {
            const data = await host(
              project.helper,
              ["--pi-select-region"],
              signal,
              3 * 1024 * 1024,
              60000,
            );
            if (!data.startsWith("/9j/")) throw Error("No screenshot captured");
            return { content: [{ type: "image", mimeType: "image/jpeg", data }] };
          }
          const text = await run(signal, app);
          return { content: [{ type: "text", text: clean(text).slice(0, 8192) }] };
        });
      },
    });
  }
}

// The viewer receives only bounded plain text from the isolated reader, never a path or URI.
export function showText(text, signal) {
  if (text.includes("\0")) throw Error("Only plain text can be previewed");
  return new Promise((resolve, reject) => {
    const viewer = execFile(
      "/usr/bin/zenity",
      ["--text-info", "--title=Droppy · Project preview", "--width=760", "--height=520"],
      { env: { ...env, GSK_RENDERER: "cairo" }, signal, timeout: 120000, maxBuffer: 16384 },
      (err) => (err ? reject(Error("Preview closed or unavailable")) : resolve()),
    );
    viewer.stdin.on("error", () => {});
    viewer.stdin.end(clean(text));
  });
}
