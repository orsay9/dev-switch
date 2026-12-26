import { invoke } from "@tauri-apps/api/core";
import { button, element } from "./dom";

export type Imported = { source: "plain"; key: string; value: string };
type Entry = { line: number; key: string; start: number; end: number };

export function importDotenv(vars: HTMLElement, append: (entries: Imported[]) => void) {
  const dialog = element("dialog", "", "dotenv");
  dialog.setAttribute("aria-labelledby", "dotenv-title");
  const title = element("h2", ".env 붙여넣기");
  title.id = "dotenv-title";
  const info = element("p", "일반 변수는 평문으로 저장되고 실행 명령의 인자에 노출될 수 있습니다. 비밀번호와 토큰은 Keychain에 등록하세요.");
  const hint = element("p", "한 줄에 이름=값을 입력하세요. 앞뒤 공백을 보존하려면 작은따옴표나 큰따옴표로 감싸세요. 셸 명령과 변수는 실행하거나 확장하지 않습니다.");
  const input = element("textarea");
  input.setAttribute("aria-label", ".env 내용");
  input.placeholder = "APP_MODE=local\nAPI_PORT=8080";
  input.autocomplete = "off";
  input.spellcheck = false;
  const list = element("ol");
  const error = element("p", "", "warning");
  error.setAttribute("role", "alert");
  const actions = element("div", "", "actions");
  const cancel = button("취소", () => dialog.close());
  const back = button("다시 편집", edit);
  const preview = button("미리보기", async () => {
    const text = input.value;
    const existing = Array.from(vars.querySelectorAll<HTMLInputElement>(".pair input"), v => v.value);
    preview.disabled = true;
    input.readOnly = true;
    error.textContent = "";
    try {
      const entries = await invoke<Entry[]>("preview_dotenv", { text, existing });
      if (!dialog.open) return;
      const lines = text.split("\n");
      list.replaceChildren();
      for (const { line, key } of entries) {
        const row = element("li");
        row.append(element("small", line + "행"), element("code", key), element("span", "••••••••"));
        list.append(row);
      }
      title.textContent = entries.length + "개 변수 미리보기";
      hint.textContent = "초안에 추가한 뒤 눈 아이콘으로 값을 확인할 수 있습니다. 저장과 적용은 별도입니다.";
      input.value = "";
      const apply = button("초안에 추가", () => {
        if (!vars.isConnected || vars.parentElement?.querySelector(".import-env:disabled")) {
          error.textContent = "편집할 수 없는 세트입니다. 상태를 확인하세요.";
          return;
        }
        append(entries.map(({ key, line, start, end }) =>
          ({ source: "plain", key, value: lines[line - 1]!.slice(start, end) })));
        dialog.close();
      }, "primary");
      back.onclick = () => {
        input.value = text;
        edit();
      };
      input.replaceWith(list);
      actions.replaceChildren(cancel, back, apply);
      apply.focus();
    } catch (e) {
      error.textContent = String(e);
    } finally {
      preview.disabled = false;
      input.readOnly = false;
    }
  }, "primary");
  const instructions = hint.textContent;
  function edit() {
    error.textContent = "";
    title.textContent = ".env 붙여넣기";
    hint.textContent = instructions;
    list.replaceWith(input);
    actions.replaceChildren(cancel, preview);
    input.focus();
  }
  dialog.append(title, info, hint, input, error, actions);
  dialog.onclose = () => {
    input.value = "";
    dialog.remove();
  };
  document.body.append(dialog);
  dialog.showModal();
  edit();
}
