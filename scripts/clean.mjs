import { lstatSync, realpathSync, rmSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const root = dirname(dirname(fileURLToPath(import.meta.url)));
const args = process.argv.slice(2);
if (args.length > 1 || (args.length && args[0] !== "--rust")) {
  throw new Error("지원하는 옵션은 --rust뿐입니다.");
}
if (realpathSync(dirname(dirname(process.argv[1]))) !== root) {
  throw new Error("정리 스크립트의 프로젝트 경로를 확인하세요.");
}

const paths = ["src-tauri/target"];
if (!args.length) {
  paths.push("dist", "src-tauri/gen/schemas", "node_modules/.vite", "node_modules/.vite-temp");
}

// Cargo의 공유 target-dir/build-dir 설정을 사용하지 않는다.
// 한 경로라도 링크이거나 디렉터리가 아니면 삭제를 시작하지 않는다.
for (const relative of paths) {
  let path = root;
  for (const part of relative.split("/")) {
    path = join(path, part);
    const entry = lstatSync(path, { throwIfNoEntry: false });
    if (!entry) break;
    if (!entry.isDirectory()) throw new Error("정리 대상 또는 상위 경로를 확인하세요. " + relative);
  }
}
for (const relative of paths) {
  rmSync(join(root, relative), { recursive: true, force: true });
}
