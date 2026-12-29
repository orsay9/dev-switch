import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { locked, type Row, type Snapshot } from "./types";
import { button, confirmAction, element, icon, pruneSwitches, readOnly, setIdentity, showSwitch, status, toggleFor } from "./dom";
import { renderDashboard, resetDashboard } from "./dashboard";
import { profileList } from "./profiles";
import { hasDraft, renderEditor, resetEditor } from "./editor";
import "./style.css";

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
const setHeading = document.querySelector<HTMLElement>(".nav-meta")!;
const hostsWarning = document.querySelector<HTMLElement>("#hosts-error")!;
const output = document.querySelector("output")!;
output.title = "클릭해서 닫기";
output.onclick = () => { output.textContent = ""; };
const article = document.querySelector("article");
let rows: Row[] = [];
let profiles: Snapshot["profiles"] = [];
let selectedProfile: string | null = null;
let warnings: string[] = [];
let selected: string | undefined;
let busy = false;
let generation = 0;
let linked = false;
let retryLink = false;
let unstarted = false;
let legacyLink = false;
let linkError = "";
let dataFolder = "";
let defaultAccount = "";
let migrationNotice = "";
function pendingLinkMessage() {
  if (unstarted) return "실행 파일을 복사하기 전에 설치가 중단됐습니다. 설치를 취소한 뒤 다시 연동하세요.";
  return migrationNotice || (retryLink ? "중단된 zsh 연동 작업을 설정 관리에서 확인하세요." : "");
}
function render() {
  if (manager) {
    document.querySelector("#home")!.setAttribute("aria-current", selected === undefined ? "page" : "false");
    const link = document.querySelector<HTMLButtonElement>("#zsh")!;
    link.hidden = false;
    link.disabled = !!linkError || (!!migrationNotice && !linked && !retryLink);
    document.querySelector<HTMLButtonElement>("#upgrade-zsh")!.hidden = !legacyLink || !!migrationNotice;
    link.textContent = unstarted ? "구버전 설치 취소…" : retryLink ? (linked ? "zsh 해제 재시도…" : "zsh 설치 재시도…") : linked ? "새 zsh 탭 연동 해제…" : "새 zsh 탭 연동…";
    const issue = document.querySelector<HTMLElement>("#zsh-error")!;
    issue.hidden = !linkError && !retryLink && !migrationNotice;
    issue.textContent = linkError || pendingLinkMessage();
  }
  document.querySelector("#count")!.textContent =
    rows.filter((r) => r.enabled && !r.attention).length + "개 켜짐";
  const profileActions = { profiles, change, switchProfile, selectedProfile };
  const expanded = nav.querySelector("details")?.open ?? true;
  nav.replaceChildren();
  if (!manager) {
    if (profiles.length) {
      const group = element("details", "", "profile-group");
      group.open = expanded;
      const summary = element("summary", "프로필");
      summary.append(element("span", String(profiles.length), "profile-count"));
      const selected = profiles.find(p => p.id === selectedProfile);
      if (selected) summary.append(element("span", selected.name, "collapsed-name"));
      group.append(summary, profileList(rows, profileActions));
      nav.append(group);
    }
    nav.append(setHeading);
  }
  for (const row of rows) {
    const block = element("div", "", "block");
    const kind = locked(row) ? "keychain" : row.kind;
    const line = manager ? button("", () => select(row.id), "pick") : element("div", "", "line");
    const { label, tone } = status(row, manager);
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
      line.append(toggleFor(row, switchSet));
    }
    block.append(line);
    nav.append(block);
  }
  if (!rows.length)
    nav.append(
      element(
        "p",
        manager
          ? "아직 저장된 세트가 없습니다."
          : "설정 관리에서 세트를 추가하세요.",
      ),
    );
  if (!article) return;
  if (selected === undefined) {
    resetEditor();
    renderDashboard(article, rows, warnings, { ...profileActions, select, switchSet, dataFolder, migrationNotice, linked, retryLink, linkError });
  } else {
    renderEditor(article, rows.find(r => r.id === selected), {
      change, switchSet, output, perform, render, defaultAccount,
      saved(id) {
        selected = id;
        resetEditor();
      },
    });
  }
}
const failure = element("div", "", "warning");
failure.hidden = true;
failure.setAttribute("role", "alert");
output.before(failure);
function setUnavailable(unavailable: boolean) {
  if (article) article.hidden = unavailable;
  nav.hidden = unavailable;
  failure.hidden = !unavailable;
  for (const item of document.querySelectorAll<HTMLElement>("aside button, #off")) {
    item.inert = unavailable;
  }
}
let retryRefresh: number | undefined;
async function refresh(): Promise<void> {
  window.clearTimeout(retryRefresh);
  const seq = ++generation;
  try {
    const fresh = await invoke<Snapshot>("snapshot");
    if (seq !== generation) return;
    dataFolder = fresh.dataFolder;
    defaultAccount = fresh.defaultAccount ?? "";
    migrationNotice = fresh.migrationNotice ?? "";
    setUnavailable(false);
    profiles = fresh.profiles;
    selectedProfile = fresh.selectedProfile;
    rows = fresh.rows.map(row => ({ ...row, profiles: profiles.filter(p => p.setIds.includes(row.id)).map(p => p.name) }));
    pruneSwitches(rows);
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
    unstarted = fresh.zsh === "unstarted";
    retryLink = unstarted || fresh.zsh === "installing" || fresh.zsh === "removing";
    linked = legacyLink || fresh.zsh === "verified" || fresh.zsh === "removing";
    linkError = fresh.zshError ?? "";
    const pendingLink = linkError || pendingLinkMessage();
    if (pendingLink) warnings.push(pendingLink);
    if (!manager) {
      journalWarning.textContent = [journalError, pendingLink].filter(Boolean).join(" · ");
      journalWarning.hidden = !journalWarning.textContent;
    }
    if (selected && !rows.some((r) => r.id === selected)) selected = undefined;
    render();
  } catch (e) {
    if (seq !== generation) return;
    if (e === "SESSION_BUSY") {
      // 다른 창이 먼저 조회해도 이전 상태의 클릭 핸들러를 다시 열지 않는다.
      if (busy) {
        await new Promise(resolve => window.setTimeout(resolve, 50));
        if (seq === generation) await refresh();
      } else {
        retryRefresh = window.setTimeout(refresh, 250);
      }
      return;
    }
    document.querySelector("#count")!.textContent = "조회 실패";
    setUnavailable(true);
    output.textContent = "";
    failure.replaceChildren(
      element("strong", "상태 조회 실패"),
      element("p", String(e)),
      button("다시 조회", () => void refresh()),
    );
    if (manager) failure.append(element("p", "계속 실패하면 설정과 복원 기록을 보존하고 문제를 해결한 뒤 앱을 다시 시작하세요."));
  }
}
function change(request: object, success = "", after?: () => void) {
  return perform(() => invoke("change", { request }), success, after);
}
async function perform(run: () => Promise<void>, success: string, after?: () => void) {
  if (busy) return;
  busy = true;
  root.inert = true;
  const profileEditor = document.querySelector<HTMLDialogElement>(".profile-editor[open]");
  if (profileEditor) profileEditor.inert = true;
  ++generation;
  window.clearTimeout(retryRefresh);
  output.textContent = "";
  try {
    await run();
    after?.();
    if (success) {
      const toast = element("span", success, "success");
      output.replaceChildren(toast);
      // 새 안내나 오류가 나타났다면 이전 메시지만 제거한다.
      window.setTimeout(() => toast.remove(), 2500);
    }
  } catch (e) {
    const error = profileEditor?.querySelector(".profile-error") ?? output;
    error.textContent = manager ? String(e) : "변경 실패 · " + String(e);
  } finally {
    await refresh();
    busy = false;
    root.inert = false;
    if (profileEditor) profileEditor.inert = false;
  }
}
type Proposal = { token: string; on: string; off: string[]; members: string[] };

async function switchProfile(id: string, target: boolean, token?: string) {
  const request = token ? { action: "replace", token } : { action: "applyprofile", id, target };
  let plan: Proposal | null = null;
  await perform(async () => {
    plan = await invoke<Proposal | null>("change", { request });
  }, "");
  if (plan) confirmSwitch(plan, id, true);
}

function confirmSwitch(plan: Proposal, id: string, profile = false) {
  const dialog = element("dialog", "", "replacement");
  dialog.setAttribute("aria-labelledby", "switch-title");
  const title = element("h2", profile ? "‘" + plan.on + "’ 프로필로 전환할까요?" : "세트를 전환할까요?");
  title.id = "switch-title";
  const list = element("ul");
  for (const name of plan.off) list.append(element("li", name));
  const actions = element("div", "", "actions");
  actions.append(
    button("취소", () => dialog.close()),
    button("전환", () => {
      dialog.close("replace");
      if (profile) return void switchProfile(id, true, plan.token);
      void switchRequest({ action: "replace", token: plan.token }, id, true);
    }, "primary"),
  );
  dialog.append(title, element("small", "끄는 세트 · " + plan.off.length + "개"), list,
    element("small", "켜는 세트"), element("strong", profile ? plan.members.join("\n") || "추가로 켤 세트 없음" : plan.on), actions);
  dialog.onclose = () => {
    dialog.remove();
    if (dialog.returnValue !== "replace")
      void invoke("change", { request: { action: "cancel", token: plan.token } }).catch(refresh);
  };
  document.body.append(dialog);
  dialog.showModal();
}

async function switchSet(row: Row) {
  if (manager && hasDraft() && !row.enabled) {
    output.textContent = "변경 내용을 먼저 저장하세요.";
    return;
  }
  return switchRequest({ action: "switch", id: row.id, target: !row.enabled }, row.id, !row.enabled);
}

async function switchRequest(request: object, id: string, target: boolean) {
  if (busy) return;
  showSwitch(id, target);
  let plan: Proposal | null = null;
  await perform(async () => {
    try {
      plan = await invoke<Proposal | null>("change", { request });
      if (plan) showSwitch(id, !target);
    } catch (error) {
      showSwitch(id, !target);
      throw error;
    }
  }, "");
  if (plan) confirmSwitch(plan, id);
}
function select(id: string | undefined) {
  if (hasDraft()) {
    confirmAction("저장하지 않은 편집 내용을 버릴까요?", "버리기", () => {
      resetEditor();
      select(id);
    });
    return;
  }
  selected = id;
  resetDashboard();
  if (article) article.scrollTop = 0;
  resetEditor();
  output.textContent = "";
  render();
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
    if (unstarted) {
      confirmAction("구버전에서 시작하지 못한 설치를 취소할까요? 시작 파일과 브리지가 변경되지 않았는지 확인하고 설치 대기 기록만 정리합니다.",
        "설치 취소", () => change({ action: "zsh", target: false }, migrationNotice ? "앱을 재시작해 이전을 마치세요." : "설치를 취소했습니다. 필요하면 다시 연동하세요."));
      return;
    }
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
  document.querySelector("#quit")!.addEventListener("click", () => void quit());
  document.addEventListener("keydown", (e) => {
    if (e.key === "Escape" && !document.querySelector("dialog[open]")) void invoke("hide_panel");
  });
  window.addEventListener("blur", () => document.querySelector<HTMLDialogElement>("dialog.replacement")?.close());
}
async function quit(acknowledgeVip = false) {
  try {
    await invoke("quit", { acknowledgeVip });
  } catch (e) {
    await quitWarning(String(e));
  }
}
async function quitWarning(reason: string) {
  await refresh();
  const prefix = "VIP_PENDING ";
  if (reason.startsWith(prefix)) {
    confirmAction(reason.slice(prefix.length) + " 복구 기록을 유지한 채 종료할까요? 취소 후 모두 끄기로 다시 확인할 수 있습니다.",
      "경고 확인 후 종료", () => void quit(true));
  } else output.textContent = reason;
}
if (manager) await listen<string>("quit-warning", ({ payload }) => void quitWarning(payload));
function refreshWhenIdle() {
  if (!busy) void refresh();
}
await listen<string | null>("profile-progress", ({ payload }) => {
  for (const item of document.querySelectorAll<HTMLButtonElement>(".profile-apply")) {
    item.setAttribute("aria-busy", String(item.dataset.id === payload));
  }
});
await listen("changed", refreshWhenIdle);
window.addEventListener("focus", refreshWhenIdle);
await refresh();
