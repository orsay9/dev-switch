import { invoke } from "@tauri-apps/api/core";
import { locked, type Change, type Perform, type Row, type Secret, type Variable } from "./types";
import { button, confirmAction, element, input, kinds, readOnly, toggleFor } from "./dom";
import { addSecret } from "./keychain";

type Actions = {
  output: HTMLOutputElement;
  perform: Perform;
  change: Change;
  switchSet: (row: Row) => void;
  saved: (id: string | undefined) => void;
};

const draft = { dirty: false };
const secretRows = new Map<string, (v: Secret) => void>();
let editorKey = "";

export function hasDraft() {
  return draft.dirty;
}

export function resetEditor() {
  draft.dirty = false;
  editorKey = "";
  secretRows.clear();
}

function savedKey(row?: Row) {
  const data = row?.data;
  const fields = data?.kind === "environment"
    ? data.variables.map(v => v.source === "keychain" ? { source: v.source, key: v.key } : v)
    : data;
  return JSON.stringify([row?.id, row?.name, fields]);
}

export function renderEditor(article: HTMLElement, row: Row | undefined, actions: Actions) {
  article.className = "";
  const key = savedKey(row);
  if (editorKey !== key) {
    resetEditor();
    editorKey = key;
    buildForm(article, row, actions);
  } else if (row?.data?.kind === "environment") {
    // 저장된 키로만 연결한다. 삭제한 행이나 아직 저장하지 않은 새 행은 건드리지 않는다.
    for (const v of row.data.variables)
      if (v.source === "keychain") secretRows.get(v.key)?.(v);
  }
  if (row?.data) updateStatus(article, row, actions);
}

function buildForm(article: HTMLElement, row: Row | undefined, handlers: Actions) {
  const { output, change, perform, saved } = handlers;
  article.replaceChildren();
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
  function addSecretTo(list: HTMLElement, v?: Secret) {
    const update = addSecret(list, row?.id, v, draft, output, perform);
    if (v) secretRows.set(v.key, update);
  }
  function addVar(v?: Variable) {
    if (v?.source === "keychain") return addSecretTo(vars, v);
    const pair = element("div", "", "pair");
    const remove = button("−", () => {
      pair.remove();
      draft.dirty = true;
    });
    remove.ariaLabel = "변수 삭제";
    const name = input("변수 이름", v?.key ?? "");
    const value = element("textarea");
    value.rows = 1;
    value.spellcheck = false;
    value.autocomplete = "off";
    value.placeholder = "일반 값";
    value.setAttribute("aria-label", "일반 값");
    if (v && row) {
      name.readOnly = true;
      const reveal = button("값 보기", async () => {
        reveal.disabled = true;
        try {
          const original = await invoke<string>("plain_value", { id: row.id, key: v.key });
          if (!pair.isConnected) return;
          // textarea는 줄바꿈을 LF로 바꾼다. 수정하지 않은 원문은 그대로 보존한다.
          value.defaultValue = original;
          value.rows = Math.min(5, value.value.split("\n").length);
          name.readOnly = false;
          value.readOnly = name.disabled;
          const hide = button("숨기기", () => {
            value.hidden = !value.hidden;
            hide.textContent = value.hidden ? "값 보기" : "숨기기";
          }, "plain-visibility");
          reveal.replaceWith(value, hide);
          value.focus();
        } catch {
          output.textContent = "일반 값을 불러오지 못했습니다. 설정 파일과 권한을 확인하세요.";
          reveal.disabled = false;
        }
      }, "reveal-plain plain-visibility");
      pair.append(name, reveal, remove);
    } else {
      pair.append(name, value, remove);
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
        draft.dirty = true;
      }, "add-secret"));
    } else if (kind.value === "hosts") {
      help.textContent = "Mac 전체에 적용 · 첫 변경 시 관리자 인증이 필요합니다.";
      fields.replaceChildren(hosts);
    } else {
      help.textContent = "새로 실행하는 앱에 적용됩니다. 값은 설정·복원 파일에 평문으로 저장되고 실행 명령의 인자에 노출될 수 있습니다. 비밀번호와 토큰은 Keychain 보관을 권장합니다.";
      fields.replaceChildren(vars, button("＋ 변수 추가", () => {
        addVar();
        draft.dirty = true;
      }));
    }
  }
  kind.onchange = showFields;
  showFields();
  article.oninput = () => {
    draft.dirty = true;
  };
  function save() {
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
        const key = pair.querySelector("input")!.value;
        if (pair.classList.contains("secret"))
          return { source: "keychain", key, secretRef: "" };
        const field = pair.querySelector("textarea");
        if (!field) return { source: "keepPlain", key };
        const original = field.defaultValue;
        const value = original.replace(/\r\n?/g, "\n") === field.value ? original : field.value;
        return { source: "plain", key, value };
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
      () => saved(id),
    );
  }

  const actions = element("div", "", "actions");
  if (row) {
    actions.append(button("삭제", () =>
      confirmAction("이 세트를 삭제할까요?", "삭제", () =>
        change({ action: "edit", id: row.id, draft: null }, "삭제했습니다.", () => saved(undefined)),
      ), "danger"));
  }
  actions.append(button("저장", save, "primary"));
  article.append(title, help, element("div", "", "testing"), fields, actions);
}

function updateStatus(article: HTMLElement, row: Row, { switchSet, change }: Actions) {
  const protectedSet = row.editLocked ?? row.enabled;
  const fields = article.querySelector("fieldset")!;
  if (row.kind === "environment" && !locked(row)) {
    // 활성 세트에서도 저장된 값은 확인하고 다시 숨길 수 있다.
    for (const control of fields.querySelectorAll<HTMLInputElement | HTMLButtonElement>("input, button:not(.plain-visibility)"))
      control.disabled = protectedSet;
    for (const value of fields.querySelectorAll("textarea")) value.readOnly = protectedSet;
  } else {
    fields.disabled = protectedSet;
  }
  article.querySelector<HTMLButtonElement>(".danger")!.disabled = protectedSet;
  const title = article.querySelector(".title")!;
  title.querySelector(".toggle")?.remove();
  if (!readOnly(row) && !row.attention) title.append(toggleFor(row, switchSet));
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
