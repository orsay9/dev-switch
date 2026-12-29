import { invoke } from "@tauri-apps/api/core";
import { button, confirmAction, element, input } from "./dom";
import type { Perform, Secret } from "./types";

const states = { empty: "미등록", registered: "등록됨", missing: "항목 없음", unknown: "확인 불가" };
type Operation = "add" | "replace" | "remove" | "migrate" | "retire";

function lookup(v: Secret, perform: Perform) {
  const details = element("details");
  details.append(element("summary", v.legacy ? "기존 형식 · 조회 정보" : v.previous ? "새 형식 · 조회 정보" : "조회 정보"));
  for (const [label, value] of [["이름 (Label)", v.label], ["Service", v.service], ["Account", v.account]]) {
    if (!label || !value) continue;
    const field = input(label, value);
    field.readOnly = true;
    field.onclick = () => field.select();
    details.append(element("small", label), field);
  }
  const guide = element("details", "", "access-guide");
  const steps = element("ol");
  steps.append(
    element("li", `키체인 접근에서 ‘로그인’ → ‘암호’를 선택하고 ‘${v.label}’을 검색하세요.`),
    element("li", `위치 ‘${v.service}’와 계정 ‘${v.account}’이 모두 일치하는 항목을 여세요.`),
    element("li", "‘접근 제어’ → ‘접근 허용 전 확인’을 선택하세요. 항상 허용 목록에서 해제할 앱만 선택해 −를 누르세요."),
    element("li", "‘변경 사항 저장’ 후 앱을 다시 실행해 권한을 묻는지 확인하세요."),
  );
  guide.append(element("summary", "‘항상 허용’ 해제 방법"), steps,
    element("p", "암호 항목 자체는 삭제하지 마세요. 이미 읽은 값은 회수되지 않습니다."));
  details.append(
    element("p", "같은 Service에 계정이 여러 개면 조회 결과가 모호합니다. 외부 앱에서 Service와 Account를 함께 지정하세요. 앱의 검색 범위와 접근 권한도 확인해야 합니다."),
    element("p", "같은 Java 실행 파일을 쓰는 다른 프로젝트도 접근할 수 있어 ‘한 번 허용’을 권장합니다."),
    button("키체인 접근 열기 ↗", () => {
      void perform(() => invoke("open_keychain_access"), `‘${v.label}’을 검색하고 계정 ‘${v.account}’을 확인하세요.`);
    }, "open-keychain"),
    guide,
  );
  return details;
}

export function addSecret(
  list: HTMLElement,
  id: string | undefined,
  initial: Secret | undefined,
  draft: { dirty: boolean },
  output: HTMLOutputElement,
  perform: Perform,
  defaultAccount: string,
) {
  const pair = element("div", "", "pair secret");
  const key = input("비밀키 이름", initial?.key ?? "");
  const account = input("계정", "");
  account.className = "account";
  account.autocapitalize = "off";
  const field = element("label", "계정", "account-field");
  field.append(account);
  list.append(pair);
  let last: Secret | undefined;
  function update(v?: Secret) {
    if (!pair.parentElement || (last && JSON.stringify(last) === JSON.stringify(v))) return;
    const state = v?.state;
    // 실시간 상태 조회가 미등록 행의 입력을 덮어쓰지 않도록 한다.
    if (state !== "empty" || last?.state !== "empty") account.value = v?.account ?? defaultAccount;
    last = v;
    pair.replaceChildren();
    key.readOnly = account.readOnly = !!state && state !== "empty";
    pair.append(key, field, element("small", state ? states[state] : "저장 후 등록"));
    function operate(op: Operation) {
      if (!id || !v) return;
      if (draft.dirty) {
        output.textContent = "세트 변경을 먼저 저장하세요.";
        return;
      }
      const run = (migrationAccount?: string) => perform(() => invoke("secret", { id, key: v.key, op, migrationAccount }),
        op === "remove" || op === "retire" ? "Keychain 등록을 해제했습니다." :
        op === "migrate" ? "새 형식으로 등록했습니다. 기존 항목도 유지됩니다." : "Keychain에 저장했습니다.");
      if (op === "migrate") {
        const old = v.previous ?? v;
        const next = input("새 계정", v.migrationAccount ?? "");
        next.readOnly = !!v.previous;
        const label = element("label", "새 계정", "account-field");
        label.append(next);
        confirmAction(`기존 주소 ‘${old.service}’ / ‘${old.account}’은 유지됩니다. 새 Service ‘${v.key}’에 비밀값을 다시 입력하고 본인 인증을 진행합니다. 연동 앱의 조회 주소도 갱신하세요.`,
          "새 형식으로 등록", () => run(next.readOnly ? undefined : next.value), label);
      } else if (op === "retire") {
        confirmAction("연동 앱에서 새 주소로 조회되는 것을 확인했나요? 기존 주소를 사용하는 앱은 더 이상 이전 항목을 읽을 수 없습니다.", "기존 등록 해제", run);
      } else void run();
    }
    if (state === "unknown")
      pair.append(element("small", "접근 권한과 같은 위치·계정의 다른 항목을 확인하세요. 등록 정보는 유지됩니다.", "warning"));
    if (state && state !== "unknown") {
      if (state === "registered") pair.append(button("교체…", () => operate("replace"), "replace"));
      else if (!v?.legacy && !v?.previous) pair.append(button("등록…", () => operate("add"), "register"));
      if (v?.previous && v.previous.state !== "registered")
        pair.append(element("small", "기존 항목을 확인할 수 없어 새 등록을 해제할 수 없습니다.", "warning"));
      else if (state !== "empty")
        pair.append(button(v?.previous ? "새 등록 해제…" : "등록 해제…", () => operate("remove"), "unregister"));
    }
    if (v?.legacy && state === "registered" || v?.previous?.state === "registered" && state === "missing")
      pair.append(button("새 형식으로 등록…", () => operate("migrate"), "migrate"));
    if (v && state === "registered") pair.append(lookup(v, perform));
    if (v?.previous) {
      pair.append(element("small", "기존 형식 · " + states[v.previous.state]));
      if (v.previous.state === "registered") pair.append(lookup(v.previous, perform));
      if (state === "registered" && v.previous.state !== "unknown")
        pair.append(button("기존 등록 해제…", () => operate("retire"), "retire"));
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
