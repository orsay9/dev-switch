import assert from "node:assert/strict";
import test from "node:test";
import { dashboardSearch } from "../src/search.ts";

const rows = [
  { name: "로컬 API", profiles: ["Backend"], aliases: ["api.example.test", "alt.example.test"],
    data: { kind: "hosts", content: "127.0.0.1 api.example.test alt.example.test # note" } },
  { name: "Local", profiles: ["Backend"], data: { kind: "environment", variables: [
    { source: "plain", key: "STAGE_NAME", redacted: true, get value() { throw Error("value accessed"); } },
  ] } },
  { name: "Vault", data: { kind: "environment", variables: [
    { source: "keychain", key: "PRIVATE_KEY", account: "hidden-account", service: "private-service" },
  ] } },
];

const results = query => rows.filter(dashboardSearch(query).matches).map(row => row.name);

test("부분 검색은 한글 정규화, 대소문자, 앞뒤 공백을 처리하고 기존 순서를 유지한다", () => {
  assert.deepEqual(results("로컬".normalize("NFD")), ["로컬 API"]);
  assert.deepEqual(results("  ENd  "), ["로컬 API", "Local"]);
  assert.deepEqual(results("ALT.ex"), ["로컬 API"]);
  assert.deepEqual(results("stage_"), ["Local"]);
  assert.deepEqual(results("vAu"), ["Vault"]);
  assert.deepEqual(results("  "), rows.map(r => r.name));
  assert.equal(dashboardSearch("  ").active, false);
});

test("Hosts 원문과 Keychain 정보, 일반 변수 값은 검색하지 않는다", () => {
  for (const query of ["127.0", "note", "private", "hidden-account", "test-value"])
    assert.deepEqual(results(query), []);
});

test("필터로 좁힌 세트와 프로필 이름을 별도로 판정한다", () => {
  const search = dashboardSearch("  back  ");
  assert.equal(search.active, true);
  assert.equal(search.includes("Backend"), true);
  assert.equal(search.includes("Frontend"), false);
  assert.deepEqual(rows.slice(1).filter(search.matches), [rows[1]]);
});
