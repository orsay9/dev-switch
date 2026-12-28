import { button, confirmAction, element, input, kinds, readOnly } from "./dom";
import { orderControls } from "./ordering";
import type { Change, Profile, Row } from "./types";

const palette = [
  ["그린", "#157456"], ["블루", "#3565A3"], ["퍼플", "#7356B0"], ["앰버", "#986022"],
  ["틸", "#146F7C"], ["올리브", "#65712F"], ["브릭 레드", "#A64D48"], ["로즈", "#974D7A"],
] as const;

function marker(color: string | null) {
  const dot = element("i", "", "profile-dot");
  if (color) dot.style.backgroundColor = color;
  else dot.classList.add("unset");
  dot.setAttribute("aria-hidden", "true");
  return dot;
}

function colors(initial: string | null, save: HTMLButtonElement, dirty: () => void) {
  const box = element("div", "", "profile-colors");
  const samples = element("div", "", "swatches");
  const fields = element("div", "", "color-fields");
  const picker = input("사용자 색상 선택", "");
  picker.type = "color";
  const hex = input("#RRGGBB", "");
  hex.setAttribute("aria-label", "HEX");
  const rgb = ["R", "G", "B"].map(channel => {
    const field = input(channel, "");
    field.inputMode = "numeric";
    return field;
  });
  const hint = element("small", "", "color-hint");
  hint.setAttribute("aria-live", "polite");
  let value = initial;
  function update(next: string | null, source?: HTMLInputElement) {
    value = next?.toUpperCase() ?? null;
    save.disabled = false;
    hint.classList.remove("warning");
    hint.textContent = palette.find(([,code]) => code === value)?.[0] ?? (value ? "사용자 지정" : "미지정");
    picker.value = value || "#157456";
    picker.classList.toggle("unset", !value);
    if (source !== hex) hex.value = value ?? "";
    rgb.forEach((field, i) => {
      if (field !== source) field.value = value ? String(parseInt(value.slice(1 + i * 2, 3 + i * 2), 16)) : "";
    });
    for (const item of samples.querySelectorAll("button"))
      item.setAttribute("aria-pressed", String(item.dataset.color === value));
  }
  function invalid() {
    save.disabled = true;
    hint.classList.add("warning");
    hint.textContent = "HEX 6자리 또는 RGB 각 0~255를 입력하세요.";
  }
  for (const [name, code] of palette) {
    const sample = button("", () => { dirty(); update(code); });
    sample.dataset.color = code;
    sample.append(marker(code), element("span", name));
    samples.append(sample);
  }
  picker.oninput = () => update(picker.value);
  hex.oninput = () => {
    const text = hex.value.trim();
    if (!/^#?[0-9a-f]{6}$/i.test(text)) return invalid();
    update("#" + text.slice(-6), hex);
  };
  for (const channel of rgb) channel.oninput = () => {
    if (rgb.some(f => !/^\d{1,3}$/.test(f.value) || Number(f.value) > 255)) return invalid();
    update("#" + rgb.map(f => Number(f.value).toString(16).padStart(2, "0")).join(""), channel);
  };
  fields.append(picker, hex, ...rgb, button("초기화", () => { dirty(); update(null); }));
  box.append(samples, fields, hint);
  update(initial);
  return { box, value: () => value };
}

function editProfile(rows: Row[], change: Change, profile?: Profile) {
  const dialog = element("dialog", "", "profile-editor");
  dialog.setAttribute("aria-label", profile ? "프로필 편집" : "새 프로필");
  const name = input("프로필 이름", profile?.name ?? "");
  name.className = "profile-name";
  const list = element("div", "", "members");
  const chosen = new Set(profile?.setIds);
  let dirty = false;
  const markDirty = () => { dirty = true; };
  dialog.oninput = markDirty;
  for (const row of rows.filter(r => !readOnly(r) || chosen.has(r.id))) {
    const label = element("label");
    const check = element("input");
    check.type = "checkbox";
    check.value = row.id;
    check.checked = chosen.has(row.id);
    check.onchange = () => check.checked ? chosen.add(row.id) : chosen.delete(row.id);
    label.append(check, element("span", row.name), element("small", row.kind === "proxy" ? "Proxy · 지원 중단" : kinds[row.kind]));
    list.append(label);
  }
  if (rows.some(r => r.kind === "proxy" && chosen.has(r.id)))
    list.append(element("p", "Proxy를 해제하고 지원하는 세트를 선택해 저장하세요. 더 이상 쓰지 않는 프로필은 삭제할 수 있습니다."));
  if (!list.children.length) list.append(element("p", "먼저 전환 가능한 세트를 저장하세요."));
  const error = element("p", "", "profile-error warning");
  error.setAttribute("role", "alert");
  const actions = element("div", "", "actions");
  const save = button("저장", () => {
    if (save.disabled) return;
    const draft: Profile = {
      id: profile?.id ?? crypto.randomUUID(), name: name.value.trim(), setIds: [...chosen], color: color.value(),
    };
    void change({ action: "profile", id: profile?.id ?? "", draft }, "프로필을 저장했습니다.", () => dialog.close());
  }, "primary");
  const color = colors(profile?.color ?? null, save, markDirty);
  function cancel() {
    if (dirty) confirmAction("저장하지 않은 프로필 변경을 버릴까요?", "버리기", () => dialog.close());
    else dialog.close();
  }
  if (profile) actions.append(button("삭제", () =>
    confirmAction("프로필을 삭제할까요? 구성 세트와 현재 적용 상태는 유지됩니다.", "삭제", () =>
      change({ action: "profile", id: profile.id, draft: null }, "프로필을 삭제했습니다.", () => dialog.close())), "danger"));
  actions.append(button("취소", cancel), save);
  dialog.oncancel = e => { e.preventDefault(); cancel(); };
  dialog.onclose = () => dialog.remove();
  dialog.append(element("h2", profile ? "프로필 편집" : "새 프로필"), name,
    element("h3", "함께 전환할 세트"), list,
    element("h3", "중요도 색상"), color.box, error, actions);
  document.body.append(dialog);
  dialog.showModal();
  name.focus();
}

export type ProfileActions = {
  profiles: Profile[];
  selectedProfile: string | null;
  switchProfile: (id: string, target: boolean) => void;
  change: Change;
};

export function profileList(
  rows: Row[], { profiles, change, selectedProfile, switchProfile }: ProfileActions,
  manager?: { searching: boolean; ordering: boolean; toggle: () => void },
) {
  const box = element("div", "", "profiles");
  if (manager) {
    const heading = element("div", "", "list-heading");
    const tools = element("div", "", "profile-tools");
    if (!manager.searching && (profiles.length > 1 || manager.ordering))
      tools.append(button(manager.ordering ? "완료" : "순서 변경", manager.toggle, "profile-reorder"));
    if (!manager.ordering)
      tools.append(button("＋ 새 프로필", () => editProfile(rows, change), "new-profile"));
    heading.append(element("h2", "프로필"), tools);
    box.append(heading);
  }
  for (const [index, p] of profiles.entries()) {
    const line = element("div", "", "profile-line");
    const members = rows.filter(r => p.setIds.includes(r.id));
    const active = members.filter(r => r.enabled && !r.attention).length;
    const problem = members.length !== p.setIds.length || members.some(r => r.attention);
    const retired = members.some(r => r.kind === "proxy");
    const status = retired ? "Proxy 제외 필요" : problem ? "확인 필요" : active === p.setIds.length ? "적용됨" : active ? "일부 적용" : "꺼짐";
    line.classList.toggle("attention", problem);
    const title = element("span", p.name, "name");
    title.title = p.name + " · " + members.map(r => r.name).join(", ");
    const summary = status + " · " + active + "/" + p.setIds.length;
    const info = element("small", summary, problem ? "warning" : "");
    if (manager?.ordering) {
      line.append(marker(p.color), title, info);
      orderControls(line, index, profiles, change, "moveprofile");
    } else {
      const current = selectedProfile === p.id;
      const turnOff = current && !problem && active === p.setIds.length;
      const apply = button("", () => switchProfile(p.id, !turnOff), "profile-apply");
      apply.disabled = retired && !turnOff;
      apply.dataset.id = p.id;
      apply.setAttribute("aria-current", String(current));
      apply.setAttribute("aria-label", p.name + (turnOff ? " 프로필 끄기" : " 프로필 적용") + " · " + summary);
      apply.title = turnOff ? "이 프로필로 켠 세트만 끄기" : title.title;
      apply.append(marker(p.color), title, info,
        element("span", turnOff ? "끄기" : "›", "profile-action"));
      line.append(apply);
      if (manager) line.append(button("편집", () => editProfile(rows, change, p), "profile-edit"));
    }
    box.append(line);
  }
  return box;
}
