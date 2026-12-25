import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";
import "./style.css";

type Variable =
  | { source: "plain"; key: string; value: string; redacted?: false }
  | { source: "plain"; key: string; redacted: true; value?: never }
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
  editLocked?: boolean;
  switchable?: boolean;
  attention: boolean;
  message: string | null;
};
const manager = getCurrentWindow().label === "manager";
const root = document.querySelector("main")!;
root.className = manager ? "manager" : "panel";
const heading =
  '<header><i class="brand"></i><b>DevSwitch</b></header>';
const meta = '<div class="nav-meta"><span>세트</span><span id="count"></span></div>' +
  '<p id="hosts-error" class="warning" role="alert" hidden></p><p id="proxy-error" class="warning" role="alert" hidden></p><p id="journal-error" class="warning" role="alert" hidden></p>';
root.innerHTML = manager
  ? "<aside>" +
    heading +
    '<button id="home">대시보드</button>' + meta + '<nav></nav><button id="add">＋ 새 세트</button><button id="zsh" hidden></button><button id="upgrade-zsh" hidden>zsh 무결성 검사 켜기…</button><p id="zsh-error" class="warning" hidden></p></aside><section><article></article><output></output></section>'
  : heading + meta +
    '<nav></nav><output></output><footer><button id="manage">설정 관리</button><button id="off">모두 끄기</button><button id="quit">종료</button></footer>';

const nav = document.querySelector("nav")!;
const hostsWarning = document.querySelector<HTMLElement>("#hosts-error")!;
const output = document.querySelector("output")!;
const article = document.querySelector("article");
const kinds = { hosts: "Hosts", environment: "Environment", proxy: "Proxy" };
let rows: Row[] = [];
let warnings: string[] = [];
let selected: string | undefined;
let busy = false;
let generation = 0;
let editorKey = "";
let dirty = false;
let linked = false;
let retryLink = false;
let legacyLink = false;
let linkError = "";
let ordering = false;
let filter: "all" | "active" | "issues" = "all";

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
  if (row.attention) return { label: "확인 필요", tone: "warning" };
  if (row.kind === "proxy" && !row.switchable)
    return { label: manager ? "저장 전용" : "저장됨 · 미적용" };
  if (row.data?.kind === "environment") {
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

  return row.enabled ? { label: "켜짐", tone: "on" } : { label: "꺼짐" };
}
function readOnly(row: Row) {
  return locked(row) || (row.kind === "proxy" && !row.switchable);
}
function toggleFor(row: Row) {
  const toggle = button("", () => switchSet(row), "toggle");
  toggle.setAttribute("role", "switch");
  toggle.setAttribute("aria-label", row.name);
  toggle.setAttribute("aria-checked", String(row.enabled && !row.attention));
  toggle.disabled = row.attention;
  return toggle;
}
function render() {
  if (manager) {
    document.querySelector("#home")!.setAttribute("aria-current", selected === undefined ? "page" : "false");
    const link = document.querySelector<HTMLButtonElement>("#zsh")!;
    link.hidden = false;
    link.disabled = !!linkError;
    document.querySelector<HTMLButtonElement>("#upgrade-zsh")!.hidden = !legacyLink;
    link.textContent = retryLink ? (linked ? "zsh 해제 재시도…" : "zsh 설치 재시도…") : linked ? "새 zsh 탭 연동 해제…" : "새 zsh 탭 연동…";
    const issue = document.querySelector<HTMLElement>("#zsh-error")!;
    issue.hidden = !linkError && !retryLink;
    issue.textContent = linkError || (retryLink ? "중단된 연동 작업이 있습니다. 같은 작업을 다시 시도하세요." : "");
  }
  document.querySelector("#count")!.textContent =
    rows.filter((r) => r.enabled && !r.attention).length + "개 켜짐";
  nav.replaceChildren();
  for (const row of rows) {
    const block = element("div", "", "block");
    const kind = locked(row) ? "keychain" : row.kind;
    const line = manager ? button("", () => select(row.id), "pick") : element("div", "", "line");
    const { label, tone } = status(row);
    line.append(...setIdentity(row));
    line.title = row.attention && row.message ? row.message : row.name;
    if (manager) {
      line.classList.toggle("selected", selected === row.id);
      if (row.enabled && !row.attention) line.append(element("span", "", "active-dot"));
    }
    if (readOnly(row) || row.attention) {
      block.classList.add("summary", kind);
      line.append(element("small", label, "state " + (tone ?? "")));
    } else if (!manager) {
      line.append(toggleFor(row));
    }
    block.append(line);
    nav.append(block);
  }
  if (!nav.children.length)
    nav.append(
      element(
        "p",
        manager
          ? "아직 저장된 세트가 없습니다."
          : "설정 관리에서 세트를 추가하세요.",
      ),
    );
  if (manager && selected === undefined) renderDashboard();
  else if (manager) renderEditor();
}
let retryRefresh: number | undefined;
async function refresh() {
  window.clearTimeout(retryRefresh);
  const seq = ++generation;
  try {
    const fresh = await invoke<{
      rows: Row[];
      hostsError: string | null;
      proxyError: string | null;
      journalError: string | null;
      zsh?: "off" | "legacy" | "verified" | "installing" | "removing";
      zshError?: string;
    }>("snapshot");
    if (seq !== generation) return;
    rows = fresh.rows;
    const {hostsError, proxyError, journalError} = fresh;
    const journalWarning = document.querySelector<HTMLElement>("#journal-error")!;
    journalWarning.textContent = journalError;
    journalWarning.hidden = !journalError;
    warnings = [hostsError, proxyError, journalError].filter((s): s is string => !!s);
    const proxyWarning = document.querySelector<HTMLElement>("#proxy-error")!;
    proxyWarning.textContent = proxyError;
    proxyWarning.hidden = !proxyError;
    hostsWarning.textContent = hostsError;
    hostsWarning.hidden = !hostsError;
    legacyLink = fresh.zsh === "legacy";
    retryLink = fresh.zsh === "installing" || fresh.zsh === "removing";
    linked = legacyLink || fresh.zsh === "verified" || fresh.zsh === "removing";
    linkError = fresh.zshError ?? "";
    if (selected && !rows.some((r) => r.id === selected)) selected = undefined;
    render();
  } catch (e) {
    if (seq !== generation) return;
    if (e === "SESSION_BUSY") {
      retryRefresh = window.setTimeout(refresh, 250);
      return;
    }
    if (article && !article.children.length) {
      article.append(element("h2", "설정을 불러오지 못했습니다"), button("다시 시도", refresh));
    }
    output.textContent = String(e);
  }
}
function change(request: object, success = "", after?: () => void) {
  return perform(() => invoke("change", { request }), success, after);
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
    output.textContent = manager ? String(e) : "변경 실패 · 설정 관리에서 확인하세요.";
  } finally {
    await refresh();
    busy = false;
    root.inert = false;
  }
}
function switchSet(row: Row) {
  if (manager && dirty && !row.enabled) {
    output.textContent = "변경 내용을 먼저 저장하세요.";
    return;
  }
  return change({ action: "switch", id: row.id, target: !row.enabled });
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
function select(id: string | undefined) {
  if (dirty) {
    confirmAction("저장하지 않은 편집 내용을 버릴까요?", "버리기", () => {
      dirty = false;
      select(id);
    });
    return;
  }
  selected = id;
  ordering = false;
  filter = "all";
  if (article) article.scrollTop = 0;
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
const icons = {
  hosts: "M4 4h16v6H4z M4 14h16v6H4z M7 7h1 M7 17h1",
  environment: "M4 6l6 6-6 6 M13 18h7",
  proxy: "M3 7h17l-4-4 M21 17H4l4 4",
  keychain: "M15 13a5 5 0 1 0-4-4L3 17v4h4v-3h3v-2z M16 7h.1",
  home: "M3 3h7v7H3z M14 3h7v7h-7z M3 14h7v7H3z M14 14h7v7h-7z",
};
function icon(kind: keyof typeof icons) {
  const svg = document.createElementNS("http://www.w3.org/2000/svg", "svg");
  svg.setAttribute("viewBox", "0 0 24 24");
  svg.setAttribute("aria-hidden", "true");
  const path = document.createElementNS(svg.namespaceURI, "path");
  path.setAttribute("d", icons[kind]);
  svg.append(path);
  return svg;
}
function setIdentity(row: Row) {
  const kind = locked(row) ? "keychain" : row.kind;
  const mark = element("span", "", "mark " + kind);
  mark.append(icon(kind));
  const text = element("span", "", "set-text");
  text.append(element("span", row.name, "name"), element("small", kind === "keychain" ? "Keychain" : kinds[row.kind]));
  return [mark, text];
}

function orderControls(line: HTMLElement, row: Row, index: number) {
  const move = (id: string, to: string) => {
    if (id !== to && rows.some(item => item.id === id))
      void change({ action: "move", id, to });
  };
  const grip = element("span", "⠿", "grip");
  grip.title = "드래그해서 이동";
  line.prepend(grip);
  line.draggable = true;
  const format = "application/x-devswitch-set";
  line.ondragstart = event => {
    if (!event.dataTransfer) return;
    event.dataTransfer.setData(format, row.id);
    event.dataTransfer.effectAllowed = "move";
  };
  line.ondragover = event => {
    if (!event.dataTransfer?.types.includes(format)) return;
    event.preventDefault();
    line.classList.add("drop-target");
  };
  line.ondragleave = () => line.classList.remove("drop-target");
  line.ondrop = event => {
    event.preventDefault();
    line.classList.remove("drop-target");
    const id = event.dataTransfer?.getData(format);
    if (id) move(id, row.id);
  };
  for (const delta of [-1, 1]) {
    const target = rows[index + delta];
    const control = button(delta < 0 ? "↑" : "↓", () => target && move(row.id, target.id), "move");
    control.disabled = !target;
    control.ariaLabel = row.name + (delta < 0 ? " 위로" : " 아래로");
    line.append(control);
  }
}

function renderDashboard() {
  if (!article) return;
  editorKey = "";
  article.oninput = null;
  article.className = "dashboard";
  const title = element("div", "", "dash-title");
  title.append(element("h1", "대시보드"), button("＋ 새 세트", () => select(""), "create"));
  const items = rows.map(row => ({ row, ...status(row) }));
  const active = items.filter(item => item.row.enabled && !item.row.attention);
  const issues = items.filter(item => item.tone === "warning");
  const groups = { all: items, active, issues };
  const stats = element("div", "", "stats");
  for (const [key, name] of [["all", "전체 세트"], ["active", "켜짐"], ["issues", "확인 필요"]] as const) {
    const stat = button("", () => {
      ordering = false;
      filter = key;
      renderDashboard();
      article.querySelector<HTMLButtonElement>("button[aria-pressed=true]")?.focus();
    }, key);
    stat.setAttribute("aria-pressed", String(filter === key));
    const count = groups[key].length + (key === "issues" ? warnings.length : 0);
    stat.append(element("span", name), element("strong", String(count)));
    stats.append(stat);
  }
  const list = element("div", "", "set-list");
  const heading = element("div", "", "list-heading");
  heading.append(element("h2", { all: "모든 세트", active: "켜진 세트", issues: "확인할 항목" }[filter]));
  if (filter === "issues") for (const warning of warnings)
    list.append(element("p", warning, "hosts-issue warning"));
  const tools = element("div", "", "list-tools");
  heading.append(tools);
  if (filter === "all" && rows.length > 1)
    tools.append(button(ordering ? "완료" : "순서 변경", () => {
      ordering = !ordering;
      renderDashboard();
    }, "reorder"));
  if ((active.length || warnings.length || rows.some(r => r.attention)) && !ordering)
    tools.append(button("모두 끄기", () =>
      confirmAction("켜진 세트를 모두 끌까요? Keychain 등록은 유지됩니다.", "모두 끄기",
        () => change({ action: "disable" }, "모두 껐습니다."))));
  for (const [index, { row, label, tone }] of groups[filter].entries()) {
    const line = element("div", "", "set-line");
    if (ordering) {
      line.append(...setIdentity(row));
      orderControls(line, row, index);
    } else {
      const open = button("", () => select(row.id), "open-set");
      open.title = row.name;
      open.append(...setIdentity(row));
      line.append(open);
      if (readOnly(row) || row.attention) {
        open.append(element("small", label, tone), element("span", "›", "chevron"));
      } else {
        line.append(toggleFor(row));
      }
    }
    list.append(line);
  }
  if (!list.children.length) {
    const empty = element("div", "", "empty");
    empty.append(element("h2", { all: "첫 세트를 만들어 보세요", active: "켜진 세트가 없습니다", issues: "확인할 항목이 없습니다" }[filter]));
    if (filter === "all")
      empty.append(element("p", "오른쪽 위 ‘새 세트’에서 시작하세요."));
    list.append(empty);
  }
  const cleanup = element("details", "", "cleanup");
  cleanup.open = !!article.querySelector("details.cleanup[open]");
  cleanup.append(element("summary", "앱 제거 전 확인 사항"));
  const steps = element("ol");
  for (const step of [
    "모두 끄기 후 ‘확인 필요’가 남으면 먼저 복원하세요. 앱 종료만으로는 Hosts와 환경변수가 해제되지 않습니다.",
    "새 zsh 탭 연동을 해제하고, 삭제할 Keychain 항목은 각 세트에서 등록 해제하세요.",
    "메뉴 막대에서 종료한 뒤 앱을 삭제하세요. 설정도 지우려면 Finder에서 ⇧⌘G로 아래 폴더를 열고 내용을 확인한 뒤 휴지통으로 옮기세요.",
  ]) steps.append(element("li", step));
  cleanup.append(steps, element("code", "~/Library/Application Support/app.devswitch.demo/"));
  article.replaceChildren(title, stats, heading, list, cleanup);
}

function renderEditor() {
  if (!article) return;
  article.className = "";
  const row = rows.find((r) => r.id === selected);
  const key = JSON.stringify([selected, row?.data, row?.name]);
  // 다른 창에서 전환해도 저장 전 입력은 유지한다.
  if (editorKey !== key) {
    editorKey = key;
    article.replaceChildren();
    dirty = false;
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
    kind.add(new Option("Keychain", "keychain"));
    kind.value = row && locked(row) ? "keychain" : row?.kind ?? "environment";
    kind.disabled = !!row;
    const title = element("div", "", "title");
    title.append(name, kind);
    const help = element("p", "", "set-help");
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
      const name = input("변수 이름", v?.key ?? "");
      if (v?.redacted) {
        pair.classList.add("redacted");
        name.readOnly = true;
        pair.append(name, element("span", "민감한 값 숨김", "warning"), remove);
      } else {
        pair.append(name, input("일반 값", v?.value ?? ""), remove);
      }
      vars.append(pair);
    }
    if (row?.data?.kind === "environment") row.data.variables.forEach(addVar);
    else addVar();
    const keys = element("div", "", "vars");
    function showFields() {
      if (kind.value === "proxy") {
        help.textContent = proxy && !proxy.allPrograms
          ? "이전 프로그램 전용 규칙입니다. 저장만 가능합니다."
          : "모든 앱에 적용 · IPv4 원본 포트 1024 이상. 같은 VIP의 다른 포트도 영향을 받으며 종료 시 해제됩니다.";
        fields.replaceChildren(element("h3", "원본 VIP 또는 도메인 · 포트"), source,
          element("h3", "연결할 물리 IP · 포트"), destination);
      } else if (kind.value === "keychain") {
        help.textContent = "키 이름을 저장한 뒤 값을 등록하세요. 등록 해제 시 Keychain에서도 삭제됩니다.";
        const list = row ? vars : keys;
        if (!list.children.length) addSecretTo(list);
        fields.replaceChildren(list, button("＋ 비밀키 추가", () => {
          addSecretTo(list);
          dirty = true;
        }, "add-secret"));
      } else if (kind.value === "hosts") {
        help.textContent = "Mac 전체에 적용 · 첫 변경 시 관리자 인증이 필요합니다.";
        fields.replaceChildren(hosts);
      } else {
        help.textContent = "새로 실행하는 앱에 적용됩니다. 값은 평문으로 저장되니 비밀키는 Keychain을 사용하세요.";
        fields.replaceChildren(vars, button("＋ 변수 추가", () => {
          addVar();
          dirty = true;
        }));
      }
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
          if (vars.querySelector(".redacted")) {
            output.textContent = "숨긴 항목을 삭제한 뒤 저장하세요. 기존 값은 변경하지 않았습니다.";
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
    article.append(title, help, element("div", "", "testing"), fields, actions);
  }
  if (!row?.data) return;
  const protectedSet = row.editLocked ?? row.enabled;
  article.querySelector("fieldset")!.disabled = protectedSet;
  article.querySelector<HTMLButtonElement>(".danger")!.disabled = protectedSet;
  const title = article.querySelector(".title")!;
  title.querySelector(".toggle")?.remove();
  if (!readOnly(row) && !row.attention) title.append(toggleFor(row));
  const testing = article.querySelector(".testing")!;
  testing.replaceChildren();
  if (row.message && (!locked(row) || row.attention))
    testing.append(element("p", row.message, "warning"));
  if (row.attention && row.kind !== "environment" && row.enabled)
    testing.append(button("해제 재시도", () => switchSet(row)));
  if (row.attention && row.kind === "environment" && row.enabled) {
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
}
if (manager) {
  const home = document.querySelector("#home")!;
  home.prepend(icon("home"));
  home.addEventListener("click", () => select(undefined));
  document.querySelector("#upgrade-zsh")!.addEventListener("click", () =>
    confirmAction(
      "기존 연동 파일을 확인한 뒤 ~/.zshrc의 DevSwitch 구간만 갱신합니다. 새 탭에서는 실행 파일의 지문이 일치할 때만 연동합니다.",
      "검사 켜기",
      () => change({ action: "zsh", target: true }, "새 탭부터 무결성을 검사합니다."),
    ),
  );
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
