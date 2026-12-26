import { invoke } from "@tauri-apps/api/core";
import { button, element, input } from "./dom";
import type { Perform, Secret } from "./types";

export function addSecret(
  list: HTMLElement,
  id: string | undefined,
  initial: Secret | undefined,
  draft: { dirty: boolean },
  output: HTMLOutputElement,
  perform: Perform,
) {
  const pair = element("div", "", "pair secret");
  const key = input("비밀키 이름", initial?.key ?? "");
  list.append(pair);
  let last: Secret | undefined;
  function update(v?: Secret) {
    if (!pair.parentElement) return;
    if (last && last.state === v?.state && last.account === v.account) return;
    last = v;
    pair.replaceChildren();
    const state = v?.state;
    key.readOnly = !!state && state !== "empty";
    pair.append(key, element("small", state
      ? {empty:"미등록", registered:"등록됨", missing:"항목 없음", unknown:"확인 불가"}[state]
      : "저장 후 등록"));
    function operate(op: "add" | "replace" | "remove") {
      if (!id || !v) return;
      if (draft.dirty) {
        output.textContent = "세트 변경을 먼저 저장하세요.";
        return;
      }
      void perform(() => invoke("secret", {id, key: v.key, op}),
        op === "remove" ? "Keychain 등록을 해제했습니다." : "Keychain에 저장했습니다.");
    }
    if (state && state !== "unknown") {
      pair.append(state === "registered"
        ? button("교체…", () => operate("replace"), "replace")
        : button("등록…", () => operate("add"), "register"));
      if (state !== "empty")
        pair.append(button("등록 해제…", () => operate("remove"), "unregister"));
    }
    if (v?.account) {
      const details = element("details");
      details.append(element("summary", "조회 정보"));
      for (const [label, value] of [["Service", "app.devswitch.demo.secret.v1"], ["Account", v.account]] as const) {
        const field = input(label, value);
        field.readOnly = true;
        field.onclick = () => field.select();
        details.append(element("small", label), field);
      }
      const guide = element("details", "", "access-guide");
      const steps = element("ol");
      steps.append(
        element("li", "키체인 접근에서 ‘로그인’ → ‘암호’를 선택하고 DevSwitch를 검색하세요."),
        element("li", `‘DevSwitch · ${v.key}’를 두 번 클릭하고 계정이 위 Account와 같은지 확인하세요.`),
        element("li", "‘접근 제어’ → ‘접근 허용 전 확인’을 선택하세요. 항상 허용 목록에서 해제할 앱(예: java)만 선택하고 −를 누르세요."),
        element("li", "‘변경 사항 저장’ 후 앱을 다시 실행해 권한을 묻는지 확인하세요."),
      );
      guide.append(element("summary", "‘항상 허용’ 해제 방법"), steps,
        element("p", "DevSwitch나 암호 항목 자체는 삭제하지 마세요. 이미 읽은 값은 회수되지 않습니다."));
      details.append(
        element("p", "같은 Java 실행 파일을 쓰는 다른 프로젝트도 접근할 수 있어 ‘한 번 허용’을 권장합니다."),
        button("키체인 접근 열기 ↗", () => {
          void perform(() => invoke("open_keychain_access"), "키체인 접근에서 DevSwitch를 검색하세요.");
        }, "open-keychain"),
        guide,
      );
      pair.append(details);
    }
    if (!key.readOnly)
      pair.append(button("−", () => {
        pair.remove();
        draft.dirty = true;
      }));
  }
  update(id ? initial : undefined);
  return update;
}
