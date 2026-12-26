import { locked, type Row } from "./types";

export const kinds = { hosts: "Hosts", environment: "Environment", proxy: "Proxy" };

export function element<K extends keyof HTMLElementTagNameMap>(
  tag: K,
  text = "",
  className = "",
) {
  const el = document.createElement(tag);
  el.className = className;
  el.textContent = text;
  return el;
}
export function button(text: string, click: () => void, className = "") {
  const el = element("button", text, className);
  el.type = "button";
  el.onclick = click;
  return el;
}
export function status(row: Row, manager: boolean) {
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
export function readOnly(row: Row) {
  return locked(row) || (row.kind === "proxy" && !row.switchable);
}
export function toggleFor(row: Row, switchSet: (row: Row) => void) {
  const toggle = button("", () => switchSet(row), "toggle");
  toggle.setAttribute("role", "switch");
  toggle.setAttribute("aria-label", row.name);
  toggle.setAttribute("aria-checked", String(row.enabled && !row.attention));
  toggle.disabled = row.attention;
  return toggle;
}
export function confirmAction(message: string, accept: string, run: () => void) {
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
export function input(placeholder: string, value: string) {
  const field = element("input");
  field.placeholder = placeholder;
  field.setAttribute("aria-label", placeholder);
  field.value = value;
  field.spellcheck = false;
  return field;
}
const icons = {
  eye: "M2 12s3.5-7 10-7 10 7 10 7-3.5 7-10 7S2 12 2 12z M15 12a3 3 0 1 1-6 0 3 3 0 1 1 6 0",
  "eye-off": "M3 3l18 18 M9 5.5A10 10 0 0 1 12 5c6.5 0 10 7 10 7a19 19 0 0 1-3 4 M6 7C3.5 9 2 12 2 12s3.5 7 10 7c1.8 0 3.4-.4 4.8-1.2 M10 10a3 3 0 0 0 4 4",
  hosts: "M4 4h16v6H4z M4 14h16v6H4z M7 7h1 M7 17h1",
  environment: "M4 6l6 6-6 6 M13 18h7",
  proxy: "M3 7h17l-4-4 M21 17H4l4 4",
  keychain: "M15 13a5 5 0 1 0-4-4L3 17v4h4v-3h3v-2z M16 7h.1",
  home: "M3 3h7v7H3z M14 3h7v7h-7z M3 14h7v7H3z M14 14h7v7h-7z",
};
export function icon(kind: keyof typeof icons) {
  const svg = document.createElementNS("http://www.w3.org/2000/svg", "svg");
  svg.setAttribute("viewBox", "0 0 24 24");
  svg.setAttribute("aria-hidden", "true");
  const path = document.createElementNS(svg.namespaceURI, "path");
  path.setAttribute("d", icons[kind]);
  svg.append(path);
  return svg;
}
export function setIdentity(row: Row) {
  const kind = locked(row) ? "keychain" : row.kind;
  const mark = element("span", "", "mark " + kind);
  mark.append(icon(kind));
  const text = element("span", "", "set-text");
  text.append(element("span", row.name, "name"), element("small", kind === "keychain" ? "Keychain" : kinds[row.kind]));
  return [mark, text];
}
