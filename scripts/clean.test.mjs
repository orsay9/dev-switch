import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { copyFileSync, existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";

const artifacts = ["src-tauri/target", "dist", "src-tauri/gen/schemas", "node_modules/.vite", "node_modules/.vite-temp"];

function fixture(t) {
  const base = mkdtempSync(join(tmpdir(), "devswitch-clean-"));
  t.after(() => rmSync(base, { recursive: true, force: true }));
  const app = join(base, "project");
  const target = join(base, "shared-target");
  const build = join(base, "shared-build");
  for (const path of [target, build, join(app, "node_modules/dep"), join(app, "src-tauri/gen"), ...artifacts.map(p => join(app, p))]) {
    mkdirSync(path, { recursive: true });
    writeFileSync(join(path, "sentinel"), "kept");
  }
  mkdirSync(join(app, "scripts"));
  copyFileSync(new URL("./clean.mjs", import.meta.url), join(app, "scripts/clean.mjs"));
  copyFileSync(new URL("../package.json", import.meta.url), join(app, "package.json"));
  const run = (name, env = {}) => spawnSync("npm", ["run", name], {
    cwd: app, encoding: "utf8",
    env: { PATH: process.env.PATH, HOME: base, ...env },
  });
  const check = () => {
    for (const path of [target, build, join(app, "node_modules/dep"), join(app, "src-tauri/gen")]) {
      assert.equal(readFileSync(join(path, "sentinel"), "utf8"), "kept");
    }
  };
  return { app, target, build, run, check };
}

for (const mode of ["default", "environment", "config"]) {
  for (const name of ["clean", "clean:rust"]) {
    test(mode + " " + name, t => {
      const { app, target, build, run, check } = fixture(t);
      const env = mode === "environment" ? { CARGO_TARGET_DIR: target, CARGO_BUILD_BUILD_DIR: build } : {};
      if (mode === "config") {
        mkdirSync(join(app, ".cargo"));
        writeFileSync(join(app, ".cargo/config.toml"),
          '[build]\ntarget-dir = ' + JSON.stringify(target) + '\nbuild-dir = ' + JSON.stringify(build) + '\n');
      }
      symlinkSync(build, join(app, "src-tauri/target/nested-link"));
      for (let i = 0; i < 2; ++i) {
        const result = run(name, env);
        assert.equal(result.status, 0, result.stderr);
        check();
        for (const path of artifacts) {
          assert.equal(existsSync(join(app, path, "sentinel")), name === "clean:rust" && path !== "src-tauri/target");
        }
      }
    });
  }
}

for (const link of ["src-tauri/target", "node_modules", "src-tauri/gen"]) {
  test("reject link before deleting artifacts " + link, t => {
    const { app, target, run } = fixture(t);
    const path = join(app, link);
    rmSync(path, { recursive: true });
    symlinkSync(target, path);
    const result = run("clean");
    assert.notEqual(result.status, 0);
    assert.match(result.stderr, /정리 대상/);
    assert.ok(existsSync(join(app, "dist/sentinel")));
    assert.ok(existsSync(join(app, "src-tauri/target/sentinel")));
    assert.ok(existsSync(join(target, "sentinel")));
  });
}
