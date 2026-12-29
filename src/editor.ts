import { locked, type Change, type Perform, type Row, type Secret, type Variable } from "./types";
import { button, confirmAction, element, input, kinds, readOnly, toggleFor } from "./dom";
import { plainRow } from "./plain";
import { addSecret } from "./keychain";
import { importDotenv, type Imported } from "./dotenv";

type Actions = {
  defaultAccount: string;
  output: HTMLOutputElement;
  perform: Perform;
  change: Change;
  switchSet: (row: Row) => void;
  saved: (id: string | undefined) => void;
  render: () => void;
};

const draft = { dirty: false, copying: false };
const secretRows = new Map<string, (v: Secret) => void>();
let editorKey = "";

export function hasDraft() {
  return draft.dirty;
}

export function resetEditor() {
  draft.dirty = false;
  draft.copying = false;
  editorKey = "";
  secretRows.clear();
}

function savedKey(row?: Row) {
  const data = row?.data;
  const fields = data?.kind === "environment"
    ? data.variables.map(v => v.source === "keychain" ? { source: v.source, key: v.key } : v)
    : data;
  return JSON.stringify([row?.id, row?.name, row?.restoreOnQuit, fields]);
}

export function renderEditor(article: HTMLElement, row: Row | undefined, actions: Actions) {
  article.className = "";
  const key = savedKey(row);
  if (editorKey !== key) {
    resetEditor();
    editorKey = key;
    buildForm(article, row, actions);
  } else if (draft.copying) {
    // 원본의 실시간 적용 상태와 Keychain 조회 정보는 복제 초안에 반영하지 않는다.
    return;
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
  const copying = draft.copying;
  const name = input("세트 이름", copying ? `${row!.name} 복사본` : row?.name ?? "");
  const kind = element("select");
  kind.setAttribute("aria-label", "세트 종류");
  for (const [value, label] of Object.entries(kinds))
    if (value !== "proxy" || row?.kind === "proxy") kind.add(new Option(label, value));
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
  const plainRows = new WeakMap<Element, ReturnType<typeof plainRow>["read"]>();
  function addSecretTo(list: HTMLElement, v?: Secret) {
    const update = addSecret(list, copying ? undefined : row?.id, v, draft, output, perform, handlers.defaultAccount);
    if (v && !copying) secretRows.set(v.key, update);
  }
  function addVar(v?: Variable | Imported) {
    if (v?.source === "keychain") return addSecretTo(vars, v);
    const { pair, name, read } = plainRow(row?.id, v, output, () => { draft.dirty = true; });
    plainRows.set(pair, read);
    vars.append(pair);
    return name;
  }
  if (row?.data?.kind === "environment") row.data.variables.forEach(addVar);
  else addVar();
  const keys = element("div", "", "vars");
  const restore = element("input");
  restore.type = "checkbox";
  restore.checked = !copying && !!row?.restoreOnQuit;
  const option = element("label", "", "restore-on-quit");
  option.append(restore, "앱 종료 시 이 세트 끄기");
  function showFields() {
    option.hidden = kind.value !== "hosts" && kind.value !== "environment";
    if (kind.value === "proxy") {
      name.readOnly = true;
      help.textContent = "Proxy 지원이 중단되었습니다. 저장된 설정만 확인할 수 있습니다." +
        (proxy?.program ? " 대상 프로그램 · " + proxy.program : "");
      fields.replaceChildren(element("h3", "원본 VIP 또는 도메인 · 포트"), source,
        element("h3", "연결할 물리 IP · 포트"), destination);
    } else if (kind.value === "keychain") {
      help.textContent = "기본 계정은 Mac 계정 이름입니다. 키별로 계정을 변경하고 저장한 뒤 ‘등록…’을 누르세요. 교체와 등록 해제에는 본인 인증이 필요하며, 해제하면 Keychain에서도 삭제됩니다.";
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
        addVar()?.focus();
      }), button(".env 붙여넣기…", () => importDotenv(vars, (entries) => {
        for (const entry of entries) addVar(entry);
        draft.dirty = true;
      }), "import-env"));
    }
  }
  kind.onchange = showFields;
  showFields();
  article.oninput = () => {
    draft.dirty = true;
  };
  function save() {
    const id = copying || !row ? crypto.randomUUID() : row.id;
    if (proxy) return;
    const variables = Array.from(
      (kind.value === "keychain" && !row ? keys : vars).querySelectorAll(".pair"),
      (pair) => {
        if (pair.classList.contains("secret")) {
          const account = pair.querySelector<HTMLInputElement>(".account:not([readonly])");
          return { source: "keychain", key: pair.querySelector("input")!.value, secretRef: "", account: account?.value };
        }
        return plainRows.get(pair)!();
      },
    ).filter(variable => variable !== undefined);
    const original = row?.data;
    const data =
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
        ...(copying ? { action: "duplicate", source: row!.id } : { action: "edit", id: row?.id ?? "" }),
        draft: { id, name: name.value.trim(), restoreOnQuit: !option.hidden && restore.checked, kind: kind.value === "keychain" ? "environment" : kind.value, ...data },
      },
      "저장했습니다.",
      () => saved(id),
    );
  }

  const actions = element("div", "", "actions");
  if (copying) {
    article.append(element("p", locked(row!)
      ? "복제 중 · 비밀키는 이름만 복사합니다. 저장 후 새로 등록하세요."
      : "복제 중 · 저장하면 꺼진 새 세트로 추가됩니다.", "copy-notice"));
    actions.append(button("취소", () => {
      resetEditor();
      output.textContent = "";
      handlers.render();
    }, "cancel-copy"));
  } else if (row && !proxy) {
    actions.append(button("삭제", () =>
      confirmAction("이 세트를 삭제할까요?", "삭제", () =>
        change({ action: "edit", id: row.id, draft: null }, "삭제했습니다.", () => saved(undefined)),
      ), "danger"));
    actions.append(button("복제", () => {
      const start = () => {
        secretRows.clear();
        draft.copying = true;
        draft.dirty = true;
        output.textContent = "";
        buildForm(article, row, handlers);
      };
      if (draft.dirty) confirmAction("저장하지 않은 편집을 버리고 저장된 세트를 복제할까요?", "버리고 복제", start);
      else start();
    }, "duplicate"));
  }
  if (!proxy) actions.append(button(copying ? "복사본 저장" : "저장", save, "primary"));
  article.append(title, help, element("div", "", "testing"), fields, option, actions);
  if (copying) {
    article.scrollTop = 0;
    name.focus();
    name.select();
  }
}

function updateStatus(article: HTMLElement, row: Row, { switchSet, change }: Actions) {
  const protectedSet = row.editLocked ?? row.enabled;
  const fields = article.querySelector("fieldset")!;
  if (row.kind === "environment" && !locked(row)) {
    // 활성 세트에서도 저장된 값은 확인하고 다시 숨길 수 있다.
    for (const control of fields.querySelectorAll<HTMLInputElement | HTMLButtonElement>("input, button:not(.plain-visibility)"))
      control.disabled = protectedSet;
    for (const value of fields.querySelectorAll("textarea"))
      value.readOnly = protectedSet || value.classList.contains("masked");
  } else {
    fields.disabled = protectedSet;
  }
  const remove = article.querySelector<HTMLButtonElement>(".danger");
  if (remove) remove.disabled = protectedSet;
  const title = article.querySelector(".title")!;
  title.querySelector(".toggle")?.remove();
  if (!readOnly(row) && !row.attention) title.append(toggleFor(row, switchSet));
  const testing = article.querySelector(".testing")!;
  testing.replaceChildren();
  if (row.profiles?.length) testing.append(element("p", "변경이 반영되는 프로필 · " + row.profiles.join(", ") + ". 삭제하려면 먼저 프로필에서 제외하세요."));
  if (row.message && (!locked(row) || row.attention))
    testing.append(element("p", row.message, "warning"));
  if (row.interrupted) {
    testing.append(button("전환 상태 확인 완료…", () =>
      confirmAction(
        "관련 세트의 전환 중단 알림을 함께 지울까요? 현재 설정과 각 세트의 복원 기록은 유지됩니다.",
        "알림 지우기",
        () => change({ action: "acknowledge", token: row.interrupted }),
      ),
    ));
  }
  if (row.attention && row.kind === "proxy")
    testing.append(button("VIP 상태 재확인", () => change({ action: "switch", id: row.id, target: false })));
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
