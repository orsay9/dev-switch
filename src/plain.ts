import { invoke } from "@tauri-apps/api/core";
import { button, element, icon, input } from "./dom";
import type { Variable } from "./types";
import type { Imported } from "./dotenv";

export function plainRow(
  id: string | undefined,
  v: Extract<Variable, { source: "plain" }> | Imported | undefined,
  output: HTMLOutputElement,
  removed: () => void,
) {
  const pair = element("div", "", "pair");
  const remove = button("−", () => {
    pair.remove();
    if (v) removed();
  });
  remove.ariaLabel = "변수 삭제";
  const name = input("변수 이름", v?.key ?? "");
  const value = element("textarea");
  value.rows = 1;
  value.spellcheck = false;
  value.autocomplete = "off";
  value.placeholder = "일반 값";
  value.setAttribute("aria-label", "일반 값");
  // 숨긴 동안에는 DOM에서 값을 비운다. 미열람 원문과 빈 문자열을 구분한다.
  let original = v ? ("value" in v ? v.value : undefined) : "";
  let maskedDraft = original ?? "";
  let visible = !v;
  const toggle = button("", async () => {
    if (visible) {
      maskedDraft = value.value;
      value.value = "";
    } else {
      if (original === undefined && v && id) {
        toggle.disabled = true;
        try {
          original = await invoke<string>("plain_value", { id, key: v.key });
          if (!pair.isConnected) return;
          maskedDraft = original;
          value.rows = Math.min(5, original.split(/\r\n?|\n/).length);
        } catch {
          if (pair.isConnected) output.textContent = "일반 값을 불러오지 못했습니다. 설정 파일과 권한을 확인하세요.";
          return;
        } finally {
          toggle.disabled = false;
        }
      }
      value.value = maskedDraft;
    }
    visible = !visible;
    updateVisibility();
  }, "plain-visibility");
  function updateVisibility() {
    name.readOnly = original === undefined;
    value.classList.toggle("masked", !visible);
    value.readOnly = !visible || name.disabled;
    value.placeholder = visible ? "일반 값" : "••••••••";
    toggle.title = visible ? "값 숨기기" : "값 보기";
    toggle.setAttribute("aria-label", toggle.title);
    toggle.setAttribute("aria-pressed", String(visible));
    toggle.replaceChildren(icon(visible ? "eye-off" : "eye"));
  }
  updateVisibility();
  function read(): { source: "keepPlain"; key: string } | { source: "plain"; key: string; value: string } | undefined {
    const key = name.value;
    if (original === undefined) return { source: "keepPlain", key };
    const edited = visible ? value.value : maskedDraft;
    if (!v && key === "" && edited === "") return undefined;
    // textarea는 줄바꿈을 LF로 바꾼다. 수정하지 않은 원문은 그대로 보존한다.
    return { source: "plain", key, value: original.replace(/\r\n?/g, "\n") === edited ? original : edited };
  }
  pair.append(name, value, toggle, remove);
  return { pair, name, read };
}
