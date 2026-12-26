export type Variable =
  | { source: "plain"; key: string; redacted: true }
  | { source: "keychain"; key: string; account: string | null; state: "empty" | "registered" | "missing" | "unknown" };
export function locked(row: Row) {
  return !row.data || (row.data.kind === "environment" &&
    row.data.variables.some(v => v.source === "keychain"));
}
export type Data =
  | { kind: "proxy"; allPrograms: boolean; program: string; vip: string; port: number; target: string }
  | { kind: "hosts"; content: string }
  | { kind: "environment"; variables: Variable[] };
export type Row = {
  profiles?: string[];
  id: string;
  name: string;
  kind: Data["kind"];
  data: Data | null;
  enabled: boolean;
  editLocked?: boolean;
  switchable?: boolean;
  attention: boolean;
  interrupted?: string;
  message: string | null;
};

export type Secret = Extract<Variable, { source: "keychain" }>;
export type Change = (request: object, success?: string, after?: () => void) => Promise<void>;
export type Perform = (run: () => Promise<void>, success: string, after?: () => void) => Promise<void>;

export type Profile = { id: string; name: string; setIds: string[]; color: string | null };
export type Snapshot = {
  selectedProfile: string | null;
  profiles: Profile[];
  rows: Row[];
  hostsError: string | null;
  proxyError: string | null;
  journalError: string | null;
  zsh?: "off" | "legacy" | "verified" | "installing" | "removing";
  zshError?: string;
};
