export type Variable =
  | { source: "plain"; key: string; redacted: true }
  | Secret;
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
  aliases?: string[];
  restoreOnQuit?: boolean;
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

export type Secret = {
  source: "keychain";
  key: string;
  state: "empty" | "registered" | "missing" | "unknown";
  account: string | null;
  migrationAccount?: string;
  label?: string;
  service?: string;
  legacy?: boolean;
  previous?: Secret;
};
export type Change = (request: object, success?: string, after?: () => void) => Promise<void>;
export type Perform = (run: () => Promise<void>, success: string, after?: () => void) => Promise<void>;

export type Profile = { id: string; name: string; setIds: string[]; color: string | null };
export type Snapshot = {
  defaultAccount?: string;
  dataFolder: string;
  migrationNotice?: string;
  selectedProfile: string | null;
  profiles: Profile[];
  rows: Row[];
  hostsError: string | null;
  proxyError: string | null;
  journalError: string | null;
  zsh?: "off" | "legacy" | "verified" | "installing" | "removing" | "unstarted";
  zshError?: string;
};
