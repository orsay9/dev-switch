import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";
import "./style.css";

type Variable =
  | { source: "plain"; key: string; value: string }
  | { source: "keychain"; key: string; account: string | null; state: "empty" | "registered" | "missing" | "unknown" };
function locked(row: Row) {
  return !row.data || (row.data.kind === "environment" &&
    row.data.variables.some(v => v.source === "keychain"));
}
type Data =
  | { kind: "proxy"; allPrograms: boolean; program: string; vip: string; port: number; target: string }
  | { kind: "hosts"; content: string }
  | { kind: "environment"; variables: Variable[] };
type Row = {
  id: string;
  name: string;
  kind: Data["kind"];
  data: Data | null;
  enabled: boolean;
  switchable?: boolean;
  attention: boolean;
  message: string | null;
};
const manager = getCurrentWindow().label === "manager";
const root = document.querySelector("main")!;
root.className = manager ? "manager" : "panel";
const heading =
  '<header><b>DevSwitch</b><span id="count"></span></header><div class="demo">상태 확인 중…</div>';
root.innerHTML = manager
  ? "<aside>" +
    heading +
    '<nav></nav><button id="add">＋ 새 세트</button><button id="zsh" hidden></button><p id="zsh-error" class="warning" hidden></p><button id="mode" disabled></button></aside><section><article></article><output></output></section>'
  : heading +
    '<nav></nav><output></output><footer><button id="manage">설정 관리</button><button id="off">모두 끄기</button><button id="quit">종료</button></footer>';

const nav = document.querySelector("nav")!;
const output = document.querySelector("output")!;
const article = document.querySelector("article");
const kinds = { hosts: "Hosts", environment: "환경변수", proxy: "Transparent Proxy" };
let rows: Row[] = [];
let selected: string | undefined;
let busy = false;
let generation = 0;
let editorKey = "";
let dirty = false;
let live = false;
let linked = false;
let linkError = "";

function element<K extends keyof HTMLElementTagNameMap>(
  tag: K,
  text = "",
  className = "",
) {
  const el = document.createElement(tag);
  el.className = className;
  el.textContent = text;
  return el;
}
function button(text: string, click: () => void, className = "") {
  const el = element("button", text, className);
  el.type = "button";
  el.onclick = click;
  return el;
}
function status(row: Row) {
  if (live && row.kind === "proxy" && !row.switchable)
    return { label: manager ? "저장 전용" : "저장됨 · 미적용" };
  if (!manager && row.data?.kind === "environment") {
    const keys = row.data.variables.filter(v => v.source === "keychain");
    if (keys.length) {
      if (keys.some(v => v.state === "unknown"))
        return { label: "조회 불가 · 확인 필요", tone: "warning" };
      if (keys.some(v => v.state === "missing"))
        return { label: "항목 누락 · 확인 필요", tone: "warning" };
      const count = keys.filter(v => v.state === "registered").length;
      return { label: keys.length > 1 ? `등록 ${count}/${keys.length}` : count ? "등록됨" : "미등록" };
    }
  }
  if (locked(row)) return { label: "관리 전용" };
  if (row.attention) return { label: "확인 필요", tone: "warning" };
  return row.enabled ? { label: "켜짐", tone: "on" } : { label: "꺼짐" };
}
function render() {
  const banner = document.querySelector(".demo")!;
  banner.classList.toggle("live", live);
  banner.textContent = live
    ? linked
      ? "Mac 세션 · 새 zsh 탭 연동 · 프록시만 종료 시 해제"
      : "Mac 세션 · Hosts는 시스템 전체 · 프록시만 종료 시 해제"
    : "데모 · Mac 설정은 바뀌지 않음";
  if (manager) {
    const mode = document.querySelector<HTMLButtonElement>("#mode")!;
    mode.disabled = false;
    mode.textContent = live ? "데모로 돌아가기" : "Mac 세션 사용…";
    const link = document.querySelector<HTMLButtonElement>("#zsh")!;
    link.hidden = !live;
    link.disabled = !!linkError;
    link.textContent = linked ? "새 zsh 탭 연동 해제…" : "새 zsh 탭 연동…";
    const issue = document.querySelector<HTMLElement>("#zsh-error")!;
    issue.hidden = !live || !linkError;
    issue.textContent = linkError;
  }
  document.querySelector("#count")!.textContent =
    rows.filter((r) => r.enabled && !r.attention).length + "개 켜짐";
  nav.replaceChildren();
  for (const kind of ["hosts", "environment", "proxy", "keychain"] as const) {

    const group = rows.filter(r => (locked(r) ? "keychain" : r.kind) === kind);
    if (!group.length) continue;
    nav.append(element("h3", kind === "keychain" ? "Keychain" : kinds[kind]));
    for (const row of group) {
      const readOnly = kind === "keychain" || (live && kind === "proxy" && !row.switchable);
      const block = element("div", "", "block");
      const line = element("div", "", "line");
      const name = element("span", row.name, "name");
      name.title = row.name;
      const { label, tone } = status(row);
      const info = element("small", label, tone);
      if (manager) {
        const pick = button("", () => select(row.id), "pick");
        pick.append(name, info);
        pick.classList.toggle("selected", selected === row.id);
        line.append(pick);
      } else if (readOnly) {
        block.classList.add("summary", kind);
        line.append(name, info);
      } else {
        line.append(name, info);
        const toggle = button("", () => switchSet(row), "toggle");
        toggle.setAttribute("role", "switch");
        toggle.setAttribute("aria-label", row.name);
        toggle.setAttribute(
          "aria-checked",
          String(row.enabled && !row.attention),
        );
        toggle.disabled = row.attention;
        line.append(toggle);
      }
      block.append(line);
      if (!manager && live && row.kind === "proxy" && row.switchable)
        block.append(element("p", "이 VIP의 다른 포트도 영향 · 종료 시 해제"));
      if (!manager && !readOnly && row.message) {
        block.append(element("p", row.message, "warning"));
      }
      nav.append(block);
    }
  }
  if (!nav.children.length)
    nav.append(
      element(
        "p",
        manager
          ? "아래에서 새 세트를 추가하세요."
          : "설정 관리에서 세트를 추가하세요.",
      ),
    );
  if (manager) renderEditor();
}
async function refresh() {
  const seq = ++generation;
  try {
    const fresh = await invoke<{
      live: boolean;
      rows: Row[];
      zsh?: boolean;
      zshError?: string;
    }>("snapshot");
    if (seq !== generation) return;
    if (live !== fresh.live) {
      selected = undefined;
      editorKey = "";
      dirty = false;
      live = fresh.live;
      output.textContent = "";
    }
    rows = fresh.rows;
    linked = !!fresh.zsh;
    linkError = fresh.zshError ?? "";
    if (
      selected === undefined ||
      (selected && !rows.some((r) => r.id === selected))
    )
      selected = rows[0]?.id;
    render();
  } catch (e) {
    output.textContent = String(e);
  }
}
function change(request: object, success = "", after?: () => void) {
  return perform(() => invoke("change", { request, live }), success, after);
}
async function perform(run: () => Promise<void>, success: string, after?: () => void) {
  if (busy) return;
  busy = true;
  root.inert = true;
  output.textContent = "처리 중…";
  try {
    await run();
    after?.();
    output.textContent = success;
  } catch (e) {
    output.textContent = String(e);
  } finally {
    await refresh();
    busy = false;
    root.inert = false;
  }
}
function switchSet(row: Row, trial = "normal") {
  return change({ action: "switch", id: row.id, target: !row.enabled, trial });
}
function confirmAction(message: string, accept: string, run: () => void) {
  const dialog = element("dialog");
  const actions = element("div", "", "actions");
  actions.append(
    button("취소", () => dialog.close()),
    button(
      accept,
      () => {
        dialog.close();
        run();
      },
      "danger",
    ),
  );
  dialog.append(element("p", message), actions);
  dialog.onclose = () => dialog.remove();
  document.body.append(dialog);
  dialog.showModal();
}
function select(id: string) {
  if (dirty) {
    confirmAction("저장하지 않은 편집 내용을 버릴까요?", "버리기", () => {
      dirty = false;
      select(id);
    });
    return;
  }
  selected = id;
  dirty = false;
  editorKey = "";
  output.textContent = "";
  render();
}
function input(placeholder: string, value: string) {
  const field = element("input");
  field.placeholder = placeholder;
  field.setAttribute("aria-label", placeholder);
  field.value = value;
  field.spellcheck = false;
  return field;
}
function renderEditor() {
  if (!article) return;
  const row = rows.find((r) => r.id === selected);
  const key = JSON.stringify([selected, row?.data, row?.name]);
  // 다른 창에서 전환해도 저장 전 입력은 유지한다.
  if (editorKey !== key) {
    editorKey = key;
    article.replaceChildren();
    dirty = false;
    if (selected === undefined) {
      article.append(
        element("h2", live ? "Mac 세션 설정" : "세트를 선택하세요."),
      );
      if (live)
        article.append(
          element(
            "p",
            "Hosts는 모든 사용자에게 적용되며 앱 실행 후 첫 변경 시 관리자 인증이 필요합니다. 일반 변수는 로그인 세션에 등록됩니다. 새로 실행한 앱에 전달될 수 있으며 기존 터미널과 IDE는 이전 값을 사용할 수 있습니다. 기존의 비어 있지 않은 값은 덮어쓰지 않습니다. 종료해도 유지되며 ‘모두 끄기’로 복원합니다.",
          ),
        );
      return;
    }
    if (row && !row.data) {
      article.append(
        element("h2", row.name),
        element("p", "잠김 · 인증 정보는 조회하거나 적용하지 않습니다."),
      );
      return;
    }
    const name = input("세트 이름", row?.name ?? "");
    const kind = element("select");
    kind.setAttribute("aria-label", "세트 종류");
    for (const [value, label] of Object.entries(kinds))
      kind.add(new Option(label, value));
    if (live) kind.add(new Option("Keychain", "keychain"));
    kind.value = row && locked(row) ? "keychain" : row?.kind ?? (live ? "environment" : "hosts");
    kind.disabled = !!row;
    const title = element("div", "", "title");
    title.append(name, kind);
    const fields = element("fieldset");
    const hosts = element("textarea");
    hosts.placeholder = "127.0.0.1 api.devswitch.test";
    hosts.setAttribute("aria-label", "Hosts 원문");
    hosts.spellcheck = false;
    hosts.value = row?.data?.kind === "hosts" ? row.data.content : "";
    const proxy = row?.data?.kind === "proxy" ? row.data : undefined;
    const vip = input("VIP 또는 도메인", proxy?.vip ?? "");
    const originalPort = input("원본 포트", proxy ? String(proxy.port) : "");
    // Rust serializes SocketAddr as IPv4:port or [IPv6]:port.
    const target = proxy?.target ?? "";
    const separator = target.lastIndexOf(":");
    const physical = input("물리 IP", target.slice(0, separator).replace(/^\[|\]$/g, ""));
    const targetPort = input("대상 포트", target.slice(separator + 1));
    function endpoint(address: HTMLInputElement, port: HTMLInputElement) {
      const pair = element("div", "", "pair proxy");
      port.inputMode = "numeric";
      pair.append(address, element("span", ":"), port);
      return pair;
    }
    const source = endpoint(vip, originalPort);
    const destination = endpoint(physical, targetPort);
    const vars = element("div", "", "vars");
    function addSecretTo(list: HTMLElement, v?: Extract<Variable, {source:"keychain"}>) {
      const pair = element("div", "", "pair secret");
      const key = input("비밀키 이름", v?.key ?? "");
      const state = v?.state;
      key.readOnly = !!state && state !== "empty";
      pair.append(key, element("small", state
        ? {empty:"미등록", registered:"등록됨", missing:"항목 없음", unknown:"확인 불가"}[state]
        : "저장 후 등록"));
      function operate(op: "add" | "replace" | "remove") {
        if (!row || !v || busy) return;
        if (dirty) {
          output.textContent = "세트 변경을 먼저 저장하세요.";
          return;
        }
        void perform(() => invoke("secret", {id:row.id, key:v.key, op}),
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
        pair.append(button("−", () => {pair.remove(); dirty = true;}));
      list.append(pair);
    }
    function addVar(v?: Variable) {
      if (v?.source === "keychain") return addSecretTo(vars, v);
      const pair = element("div", "", "pair");
      const remove = button("−", () => {
        pair.remove();
        dirty = true;
      });
      remove.ariaLabel = "변수 삭제";
      pair.append(
        input("변수 이름", v?.key ?? ""),
        input("일반 값", v?.value ?? ""),
        remove,
      );
      vars.append(pair);
    }
    if (row?.data?.kind === "environment") row.data.variables.forEach(addVar);
    else addVar();
    const keys = element("div", "", "vars");
    function showFields() {
      if (kind.value === "proxy") {
        fields.replaceChildren(
          element("p", live ? "켜면 이 Mac에서 원본 VIP 전체가 로컬로 연결됩니다. 다른 포트는 원래 서버에 닿지 않을 수 있습니다. 종료 시 해제됩니다." : "데모 · 규칙 충돌만 확인하며 네트워크는 변경하지 않습니다.", "warning"),
          element("h3", "원본 VIP 또는 도메인 · 포트"), source,
          element("h3", "연결할 물리 IP · 포트"), destination,
          element("p", "예: 192.0.2.1:3306 → 192.0.2.10:13306"),
          element("p", "원본은 IPv4 VIP와 1024 이상 포트만 전환합니다. 도메인과 IPv6 원본은 저장만 가능합니다."),
          element("p", proxy && !proxy.allPrograms
            ? "이전 프로그램 한정 규칙입니다. 기존 제한은 유지됩니다. 전체 앱용 규칙은 새로 만드세요."
            : "원본 주소와 포트가 일치하는 이 Mac의 모든 앱이 대상입니다."),
        );
        return;
      }
      if (kind.value === "keychain") {
        // Keep unsaved plain inputs separate when switching the new-set type.
        const list = row ? vars : keys;
        if (!list.children.length) addSecretTo(list);
        fields.replaceChildren(element("h3", "비밀키 이름을 저장한 뒤 ‘등록…’에서 값을 입력하세요."), list,
          button("＋ 비밀키 추가", () => { addSecretTo(list); dirty = true; }, "add-secret"),
          element("p", "앱이 Keychain에서 직접 조회합니다. ‘등록 해제’는 항목을 삭제합니다. 모두 끄기·종료 시에는 보관합니다."));
        return;
      }
      if (kind.value === "hosts")
        fields.replaceChildren(element("h3", live ? "Hosts · 시스템 전체 · 앱 실행 후 첫 변경 시 관리자 인증" : "IP 주소와 호스트 이름"), hosts);
      else
        fields.replaceChildren(
          element(
            "h3",
            live
              ? "일반 값은 평문 저장 · 토큰은 반드시 비밀키로 추가하세요"
              : "일반 환경변수 · 평문 저장, 토큰 입력 금지",
          ),
          vars,
          button("＋ 변수 추가", () => {
            addVar();
            dirty = true;
          }),
        );

    }
    kind.onchange = showFields;
    showFields();
    article.oninput = () => {
      dirty = true;
    };
    const actions = element("div", "", "actions");
    if (row)
      actions.append(
        button(
          "삭제",
          () => {
            confirmAction("이 세트를 삭제할까요?", "삭제", () =>
              change(
                { action: "edit", id: row.id, draft: null },
                "삭제했습니다.",
                () => {
                  selected = undefined;
                },
              ),
            );
          },
          "danger",
        ),
      );
    actions.append(
      button(
        "저장",
        () => {
          const id = row?.id ?? crypto.randomUUID();
          const ip = physical.value.trim();
          if (kind.value === "proxy" && (!vip.value.trim() || !/^[\da-fA-F:.]+$/.test(ip) ||
              [originalPort, targetPort].some(field => !/^\d{1,5}$/.test(field.value.trim()) ||
                Number(field.value) < 1 || Number(field.value) > 65535))) {
            output.textContent = "주소와 포트를 각각 입력하세요. 포트는 1~65535, IPv6는 대괄호 없이 입력하세요.";
            return;
          }
          const variables = Array.from(
            (kind.value === "keychain" && !row ? keys : vars).querySelectorAll(".pair"),
            (pair) => {
              const [key, value] = pair.querySelectorAll("input");
              if (pair.classList.contains("secret"))
                return { source: "keychain", key: key!.value, secretRef: "" };
              return { source: "plain", key: key!.value, value: value!.value };
            },
          );
          const original = row?.data;
          const data =
            kind.value === "proxy" ? {
              allPrograms: proxy?.allPrograms ?? true,
              program: proxy?.program ?? "",
              vip: vip.value.trim(), port: Number(originalPort.value),
              target: `${ip.includes(":") ? "[" + ip + "]" : ip}:${Number(targetPort.value)}`,
            } :
            kind.value === "hosts"
              ? {
                  content:
                    original?.kind === "hosts" &&
                    original.content.replace(/\r\n?/g, "\n") === hosts.value
                      ? original.content
                      : hosts.value,
                }
              : { variables };
          void change(
            {
              action: "edit",
              id: row?.id ?? "",
              draft: { id, name: name.value.trim(), kind: kind.value === "keychain" ? "environment" : kind.value, ...data },
            },
            "저장했습니다.",
            () => {
              selected = id;
              editorKey = "";
              dirty = false;
            },
          );
        },
        "primary",
      ),
    );
    article.append(title, fields, actions, element("div", "", "testing"));
  }
  if (!row?.data) return;
  article.querySelector("fieldset")!.disabled = row.enabled;
  article.querySelector<HTMLButtonElement>(".danger")!.disabled = row.enabled;
  const testing = article.querySelector(".testing")!;
  testing.replaceChildren(
    element(
      "p",
      row.message ||
        (row.enabled
          ? "내용 변경이나 삭제 전에 먼저 꺼주세요."
          : "저장된 내용으로만 전환합니다."),
      row.message ? "warning" : "",
    ),
  );
  if (live && row.kind === "proxy") {
    if (row.switchable && (!row.attention || row.enabled))
      testing.append(button(row.attention ? "해제 재시도" : row.enabled ? "끄기" : "켜기", () => switchSet(row)));
    return;
  }
  if (!row.attention && !locked(row))
    testing.append(button(row.enabled ? "끄기" : "켜기", () => switchSet(row)));
  if (live && row.attention && row.kind === "hosts" && row.enabled)
    testing.append(button("해제 재시도", () => switchSet(row)));
  if (live && row.attention && row.kind === "environment") {
    testing.append(
      button("복원 재시도", () => switchSet(row)),
      button("기록 해제…", () =>
        confirmAction(
          "현재 Mac 값은 그대로 두고 이 세트의 남은 복원 기록을 삭제합니다. 이후 자동 복원할 수 없습니다.",
          "기록 해제",
          () => change({ action: "forget", id: row.id }),
        ),
      ),
    );
  }
  if (live && !locked(row))
    testing.append(
      element(
        "p",
        row.kind === "hosts" ? "Hosts 파일 반영 후에도 이름 해석 캐시와 기존 연결은 유지될 수 있습니다." : "이미 실행 중인 앱·셸에는 소급되지 않습니다. IntelliJ 실행 경로는 별도 확인이 필요합니다.",
      ),
    );
  if (!live && !row.enabled) {
    testing.append(
      button("실패 모의", () => switchSet(row, "failure")),
      button("외부 변경 모의", () => switchSet(row, "external")),
    );
  }
}
if (manager) {
  document.querySelector("#zsh")!.addEventListener("click", () => {
    const target = !linked;
    confirmAction(
      target
        ? "기본 ~/.zshrc 앞에 DevSwitch 시작 구간을 추가하고 앱 데이터에 실행 파일 사본을 둡니다. 새 대화형 zsh에서만 적용되며 기존 탭은 바뀌지 않습니다. 뒤에서 정의한 셸 설정이 우선합니다."
        : "DevSwitch가 추가한 시작 구간과 연동 파일을 제거합니다. 현재 탭과 Mac 세션에 등록한 값은 그대로 유지됩니다.",
      target ? "연동 켜기" : "연동 해제",
      () =>
        change(
          { action: "zsh", target },
          target
            ? "연동했습니다. 새 zsh 탭에서 확인하세요."
            : "새 탭 연동을 해제했습니다.",
        ),
    );
  });
  document.querySelector("#mode")!.addEventListener("click", () => {
    if (dirty) {
      output.textContent =
        "편집을 저장하거나 다른 세트를 선택해 변경을 취소하세요.";
      return;
    }
    confirmAction(
      live
        ? "데모로 돌아갑니다. Mac 세트 정의와 새 탭 연동 설정은 별도로 유지됩니다."
        : "데모 상태는 초기화됩니다. Hosts는 앱 실행 후 첫 변경 시 관리자 인증을 거쳐 시스템 전체에 적용되며 종료 후에도 유지됩니다. Mac 세션에서 켠 일반 변수는 새 앱에 전달될 수 있고 종료 후에도 유지됩니다. 일반 값은 평문으로 저장되고 명령 인자에 노출됩니다. 토큰은 비밀키로만 등록하세요. 비밀키는 Keychain에서만 관리합니다.",
      live ? "데모로 전환" : "Mac 세션 사용",
      () => change({ action: "mode", target: !live }),
    );
  });
  document.querySelector("#add")!.addEventListener("click", () => select(""));
} else {
  document.querySelector("#manage")!.addEventListener("click", () =>
    invoke("manage").catch((e) => {
      output.textContent = String(e);
    }),
  );
  document
    .querySelector("#off")!
    .addEventListener("click", () =>
      change({ action: "disable" }, "모두 껐습니다."),
    );
  document
    .querySelector("#quit")!
    .addEventListener("click", () => invoke("quit").catch(e => { output.textContent = String(e); }));
  document.addEventListener("keydown", (e) => {
    if (e.key === "Escape") void invoke("hide_panel");
  });
}
await listen("changed", refresh);
window.addEventListener("focus", refresh);
await refresh();
