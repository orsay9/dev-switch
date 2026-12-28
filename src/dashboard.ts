import { button, confirmAction, element, readOnly, setIdentity, status, toggleFor } from "./dom";
import { orderControls } from "./ordering";
import type { Row } from "./types";
import { profileList, type ProfileActions } from "./profiles";

type Actions = ProfileActions & {
  dataFolder: string;
  migrationNotice: string;
  linked: boolean;
  retryLink: boolean;
  linkError: string;
  select: (id: string) => void;
  switchSet: (row: Row) => void;
};

let ordering: "sets" | "profiles" | null = null;
let filter: "all" | "active" | "issues" = "all";

export function resetDashboard() {
  ordering = null;
  filter = "all";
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
      ordering = null;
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
    tools.append(button(ordering === "sets" ? "완료" : "순서 변경", () => {
      ordering = ordering === "sets" ? null : "sets";
      renderDashboard(article, rows, warnings, actions);
    }, "reorder"));
  if ((active.length || warnings.length || rows.some(r => r.attention)) && ordering !== "sets")
    tools.append(button("모두 끄기", () =>
      confirmAction("켜진 세트를 모두 끌까요? Keychain 등록은 유지됩니다.", "모두 끄기",
        () => change({ action: "disable" }, "모두 껐습니다."))));
  for (const [index, { row, label, tone }] of groups[filter].entries()) {
    const line = element("div", "", "set-line");
    if (ordering === "sets") {
      line.append(...setIdentity(row));
      orderControls(line, index, rows, change, "move");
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
  const profiles = profileList(rows, actions, {
    ordering: ordering === "profiles",
    toggle() {
      ordering = ordering === "profiles" ? null : "profiles";
      renderDashboard(article, rows, warnings, actions);
    },
  });
  const cleanup = element("details", "", "cleanup");
  cleanup.open = !!article.querySelector("details.cleanup[open]");
  cleanup.append(element("summary", "앱 제거 전 확인 사항"));
  const steps = element("ol");
  steps.append(
    element("li", "모두 끄기를 누르세요. ‘확인 필요’가 남으면 먼저 복원하세요. 앱을 종료해도 Hosts와 환경변수 설정은 유지됩니다."),
    element("li", "새 zsh 탭 연동을 해제하세요. 삭제할 비밀키만 각 세트에서 등록 해제하세요. 계속 사용할 항목은 조회 정보를 확인해 두세요."),
  );
  const pending = actions.migrationNotice || actions.linkError ||
    ((actions.linked || actions.retryLink) && "새 zsh 탭 연동 작업을 마치고 해제하세요.") ||
    ((active.length || issues.length || warnings.length) && "모두 끄기 후 남은 복원 기록과 경고를 먼저 확인하세요.");
  if (!pending && actions.dataFolder)
    steps.append(element("li", "메뉴 막대에서 종료한 뒤 DevSwitch를 삭제하세요. 설정까지 지우려면 Finder에서 ⇧⌘G로 아래 폴더를 열고 보관할 파일이 없는지 확인한 뒤 휴지통으로 옮기세요."));
  cleanup.append(steps);
  if (pending) cleanup.append(element("p", pending + " 폴더 삭제를 보류하세요.", "warning"));
  cleanup.append(element("code", actions.dataFolder));
  article.replaceChildren(title, stats, profiles, heading, list, cleanup);
}
