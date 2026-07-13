import { createEffect, createSignal, For, onCleanup, Show } from "solid-js";

import { logLines, snapshot } from "./store";

/// The Building pane, web-idiom: a status chip and a scrolling *log* of
/// watcher output (colors preserved server-side), not a terminal grid.
export default function Building() {
  const [open, setOpen] = createSignal(true);
  const [pinned, setPinned] = createSignal(true); // autoscroll until the user scrolls up
  const [now, setNow] = createSignal(Date.now());
  const timer = setInterval(() => setNow(Date.now()), 1000);
  onCleanup(() => clearInterval(timer));

  // restartInMs counts from when the snapshot arrived.
  let restartBase = { at: 0, ms: 0 };
  createEffect(() => {
    const ms = snapshot()?.watcher.restartInMs;
    if (ms != null) restartBase = { at: Date.now(), ms };
  });

  const status = () => {
    const w = snapshot()?.watcher;
    if (!w || w.state === "none") return { text: "no watcher", cls: "muted" };
    if (w.state === "running") return { text: "watcher running", cls: "ok" };
    const code = w.code != null ? ` (${w.code})` : "";
    if (w.restartInMs != null) {
      const left = Math.max(0, restartBase.ms - (now() - restartBase.at));
      return {
        text: `exited${code} — restarting in ${Math.ceil(left / 1000)}s (attempt ${w.attempt})`,
        cls: "warn",
      };
    }
    return { text: `exited${code}`, cls: "warn" };
  };

  let logEl: HTMLDivElement | undefined;
  createEffect(() => {
    logLines();
    if (pinned() && open()) logEl?.scrollTo({ top: logEl.scrollHeight });
  });

  return (
    <section class="building" classList={{ closed: !open() }}>
      <button type="button" class="building-head" onClick={() => setOpen(!open())}>
        <span class="chevron">{open() ? "▾" : "▸"}</span>
        <span>Building</span>
        <span class={`chip ${status().cls}`}>{status().text}</span>
      </button>
      <Show when={open()}>
        <div
          class="log"
          ref={logEl}
          onScroll={() => {
            if (!logEl) return;
            const bottom = logEl.scrollHeight - logEl.scrollTop - logEl.clientHeight;
            setPinned(bottom < 8);
          }}
        >
          <For each={logLines()}>{(line) => <div class="log-line" innerHTML={line.html} />}</For>
        </div>
      </Show>
    </section>
  );
}
