import type { Row } from "./types";

function normalize(value: string) {
  return value.normalize().toLowerCase();
}

export function dashboardSearch(query: string) {
  const term = normalize(query.trim());
  const includes = (value: string) => normalize(value).includes(term);
  // 공개 필드만 비교한다. 원문·주석이나 Keychain 조회 정보는 포함하지 않는다.
  function matches(row: Row) {
    if (includes(row.name) || row.profiles?.some(includes)) return true;
    if (row.data?.kind === "hosts") return row.aliases?.some(includes) ?? false;
    return row.data?.kind === "environment" &&
      row.data.variables.some(v => v.source === "plain" && includes(v.key));
  }
  return { active: !!term, includes, matches };
}
