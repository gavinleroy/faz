import { createSignal } from "solid-js";

export type Message = { user: string; mine: boolean; html: string };
export type ThreadEntry = {
  type: "thread";
  /** The marker as written: CR, CR-soon, XCR, ... */
  label: string;
  /** Addressed: the marker is an XCR. */
  addressed: boolean;
  priority: "now" | "soon" | "someday";
  reporter: string;
  recipient: string | null;
  digest: string;
  file: string;
  line: number;
  title: string;
  concerns: boolean;
  canComplete: boolean;
  messages: Message[];
};
export type InvalidEntry = {
  type: "invalid";
  problem: string;
  file: string;
  line: number;
  title: string;
  html: string;
};
export type Entry = ThreadEntry | InvalidEntry;
export type Group = { label: string; entries: Entry[] };
export type Snapshot = {
  project: string | null;
  identity: { name: string; source: string } | null;
  attention: number;
  watcher: {
    state: "none" | "running" | "exited";
    code: number | null;
    attempt: number;
    restartInMs: number | null;
  };
  groups: Group[];
  logSeq: number;
};
export type LogLine = { seq: number; html: string };
export type ContextRow =
  | { type: "code"; number: number; text: string }
  | { type: "marker"; active: boolean; label: string };

const token = new URLSearchParams(location.search).get("token") ?? "";

export const [snapshot, setSnapshot] = createSignal<Snapshot | null>(null);
export const [logLines, setLogLines] = createSignal<LogLine[]>([]);
export const [connected, setConnected] = createSignal(false);
export const [selected, setSelected] = createSignal<Entry | null>(null);

const MAX_LOG = 2000;

export function connect() {
  const proto = location.protocol === "https:" ? "wss" : "ws";
  const ws = new WebSocket(`${proto}://${location.host}/ws?token=${token}`);
  ws.onopen = () => setConnected(true);
  ws.onmessage = (ev) => {
    const msg = JSON.parse(ev.data);
    if (msg.type === "snapshot") {
      setSnapshot(msg.data);
      reselect(msg.data);
    } else if (msg.type === "log") {
      setLogLines((old) => [...old, ...msg.lines].slice(-MAX_LOG));
    }
  };
  // CR-someday claude for gavinleroy: this reconnects on a flat 1s timer with
  //   no backoff and no cap, so a truly-dead server sees ~one request per
  //   second forever from every open tab. The Rust watcher supervisor uses
  //   500ms doubling to a 30s cap (see `restart_delay` in `src/core/engine.rs`)
  //   — mirroring that here would match the behaviour and stop the flood.
  ws.onclose = () => {
    setConnected(false);
    setTimeout(connect, 1000);
  };
}

// Keep the selection pointing at the same discussion across snapshots
// (auto-rescan re-sends the whole document; entries are fresh objects).
function reselect(snap: Snapshot) {
  const all = snap.groups.flatMap((g) => g.entries);
  const sel = selected();
  const match = sel
    ? all.find((e) => e.type === sel.type && e.file === sel.file && e.line === sel.line)
    : undefined;
  setSelected(match ?? all[0] ?? null);
}

export function api(path: string, body?: unknown): Promise<Response> {
  return fetch(path, {
    method: body === undefined ? "GET" : "POST",
    headers: {
      "x-faz-token": token,
      ...(body !== undefined ? { "content-type": "application/json" } : {}),
    },
    body: body === undefined ? undefined : JSON.stringify(body),
  });
}

export function threadKey(t: ThreadEntry) {
  return { file: t.file, line: t.line, digest: t.digest };
}

/** The CSS class coloring a thread's marker. */
export function labelClass(t: ThreadEntry): string {
  return t.addressed ? "addressed" : t.priority;
}
