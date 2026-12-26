import { button, confirmAction, element, readOnly, setIdentity, status, toggleFor } from "./dom";
import type { Change, Profile, Row } from "./types";
import { profileList } from "./profiles";

type Actions = {
  profiles: Profile[];
  change: Change;
  select: (id: string) => void;
  switchSet: (row: Row) => void;
};

let ordering = false;
let filter: "all" | "active" | "issues" = "all";

export function resetDashboard() {
  ordering = false;
  filter = "all";
}

function orderControls(line: HTMLElement, row: Row, index: number, rows: Row[], change: Change) {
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

export function renderDashboard(article: HTMLElement, rows: Row[], warnings: string[], actions: Actions) {
  const { change, select, switchSet } = actions;
  article.oninput = null;
  article.className = "dashboard";
  const title = element("div", "", "dash-title");
  title.append(element("h1", "대시보드"), button("＋ 새 세트", () => select(""), "create"));
  const items = rows.map(row => ({ row, ...status(row, true) }));
  const active = items.filter(item => item.row.enabled && !item.row.attention);
  const issues = items.filter(item => item.tone === "warning");
  const groups = { all: items, active, issues };
  const stats = element("div", "", "stats");
  for (const [key, name] of [["all", "전체 세트"], ["active", "켜짐"], ["issues", "확인 필요"]] as const) {
    const stat = button("", () => {
      ordering = false;
      filter = key;
      renderDashboard(article, rows, warnings, actions);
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
      renderDashboard(article, rows, warnings, actions);
    }, "reorder"));
  if ((active.length || warnings.length || rows.some(r => r.attention)) && !ordering)
    tools.append(button("모두 끄기", () =>
      confirmAction("켜진 세트를 모두 끌까요? Keychain 등록은 유지됩니다.", "모두 끄기",
        () => change({ action: "disable" }, "모두 껐습니다."))));
  for (const [index, { row, label, tone }] of groups[filter].entries()) {
    const line = element("div", "", "set-line");
    if (ordering) {
      line.append(...setIdentity(row));
      orderControls(line, row, index, rows, change);
    } else {
      const open = button("", () => select(row.id), "open-set");
      open.title = row.name;
      open.append(...setIdentity(row));
      line.append(open);
      if (readOnly(row) || row.attention) {
        open.append(element("small", label, tone), element("span", "›", "chevron"));
      } else {
        line.append(toggleFor(row, switchSet));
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
  article.replaceChildren(title, stats, profileList(actions.profiles, rows, true, change), heading, list, cleanup);
}
