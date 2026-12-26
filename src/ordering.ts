import { button, element } from "./dom";
import type { Change } from "./types";

export function orderControls(
  line: HTMLElement, index: number, rows: { id: string; name: string }[],
  change: Change, action: "move" | "moveprofile",
) {
  const row = rows[index];
  if (!row) return;
  const move = (id: string, to: string) => {
    if (id !== to && rows.some(item => item.id === id))
      void change({ action, id, to });
  };
  const grip = element("span", "⠿", "grip");
  grip.title = "드래그해서 이동";
  line.prepend(grip);
  line.draggable = true;
  const format = action === "move" ? "application/x-devswitch-set" : "application/x-devswitch-profile";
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
