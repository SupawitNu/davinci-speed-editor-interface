import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { existsSync, mkdirSync, readFileSync, readdirSync, writeFileSync } from "node:fs";
import { join, relative, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const root = fileURLToPath(new URL("../", import.meta.url));
const stateDirectory = join(root, "target", "hooks");
const monitoredPaths = ["Cargo.toml", "Cargo.lock", "build.rs", "src", "profiles", "scripts"];

const checks = [
  ["fmt", "--check"],
  ["clippy", "--locked", "--all-targets", "--", "-D", "warnings"],
  ["test", "--release", "--locked"],
];

function verify(build, print = false) {
  for (const args of build ? [...checks, ["build", "--release", "--locked"]] : checks) {
    const result = spawnSync("cargo", args, {
      cwd: root,
      encoding: "utf8",
      timeout: 150_000,
      windowsHide: true,
    });
    const output = [result.stdout, result.stderr].filter(Boolean).join("\n").trim();
    if (print && output) process.stdout.write(output + "\n");
    if (result.status !== 0) {
      return [`cargo ${args.join(" ")} (exit ${result.status ?? "unavailable"})`,
        result.error?.message, output].filter(Boolean).join("\n");
    }
  }
}

function* files(path) {
  for (const entry of readdirSync(path, { withFileTypes: true })) {
    const child = join(path, entry.name);
    if (entry.isDirectory()) yield* files(child);
    if (entry.isFile()) yield child;
  }
}

function snapshot() {
  const paths = monitoredPaths.flatMap((name) => {
    const path = join(root, name);
    if (!existsSync(path)) return [];
    return name.includes(".") ? [path] : [...files(path)];
  });
  const hash = createHash("sha256");
  for (const path of paths.sort()) {
    hash.update(relative(root, path) + "\0");
    hash.update(createHash("sha256").update(readFileSync(path)).digest());
  }
  return hash.digest("hex");
}

function warning(command) {
  if (/\bgit\s+(?:reset\s+--hard|clean\s+-[a-z]*f|push\b[^\r\n]*\s--force(?:\s|$))/i.test(command ?? "")) {
    return "Review the scope and authorization for this destructive Git command before execution.";
  }
}

export function applyHook(event, session, command, continued = false) {
  if (!session) return {};
  const id = createHash("sha256").update(session).digest("hex");
  const path = join(stateDirectory, `${id}.json`);
  if (!existsSync(path) && event === "Stop") return {};
  mkdirSync(stateDirectory, { recursive: true });
  const state = existsSync(path)
    ? JSON.parse(readFileSync(path, "utf8"))
    : { baseline: snapshot(), attempted: null };
  const save = () => writeFileSync(path, JSON.stringify(state));
  if (event === "PreToolUse") {
    if (!existsSync(path)) save();
    const message = warning(command);
    return message ? { systemMessage: message } : {};
  }
  if (event === "PostToolUse") {
    state.latest = snapshot();
    save();
    return {};
  }
  if (event !== "Stop") return {};
  const current = state.latest ?? snapshot();
  if (current === state.baseline) return {};
  if (continued ? state.retried : state.attempted === current) return {};
  state.attempted = current;
  state.retried = continued;
  save();
  const error = verify(false);
  if (!error) {
    state.baseline = current;
    save();
    return {};
  }
  return continued
    ? { systemMessage: `Project verification still failed.\n${error}` }
    : { decision: "block", reason: `Project verification failed. Diagnose and retry once.\n${error}` };
}

function map() {
  const tests = [...files(join(root, "src"))]
    .filter((path) => /#\[cfg\(test\)\]/.test(readFileSync(path, "utf8")))
    .map((path) => relative(root, path).replaceAll("\\", "/"))
    .sort();
  console.log([
    "Desktop → src/gui_main.rs → src/gui.rs → src/gui/live.rs",
    "CLI → src/main.rs → src/cli.rs → src/filmcraft.rs, src/shortcuts.rs",
    "USB input → src/speed_editor.rs → src/device_loop.rs → src/routing.rs",
    "Control integration → src/control.rs, src/gui/lightcraft.rs, src/gui/overlay.rs, src/gui/dial_motion.rs",
    "Soundboard → src/gui/audio_input.rs, src/gui/soundboard.rs → VB-CABLE",
    "Profiles → src/gui/profiles.rs, profiles/ → LOCALAPPDATA settings",
    "Dependencies and build → Cargo.toml, Cargo.lock, build.rs, src/gui/windows.manifest",
    "Windows distribution → scripts/package-windows.ps1 → target/dist",
    "Tests → " + tests.join(", "),
  ].join("\n"));
}

if (resolve(process.argv[1] ?? "") === fileURLToPath(import.meta.url)) {
  switch (process.argv[2]) {
    case "map": map(); break;
    case "verify": {
      const error = verify(true, true);
      if (error) {
        console.error(error.split("\n")[0]);
        process.exitCode = 1;
      }
      break;
    }
    case "hook": {
      const input = JSON.parse(readFileSync(0, "utf8"));
      const result = applyHook(input.hook_event_name, input.session_id,
        input.tool_input?.command ?? input.tool_input?.cmd, input.stop_hook_active);
      console.log(JSON.stringify(result));
      break;
    }
    default: throw new Error("Use map, verify, or hook.");
  }
}
