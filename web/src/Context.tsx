import { createResource, For, onMount, Show } from "solid-js";

import { api, type ContextRow } from "./store";

/// Read-only code context: the file with every discussion collapsed to a
/// marker, centered on the one being read — the web twin of the TUI's `x`.
/// Uses the native `<dialog>` element for free ESC handling and the
/// backdrop-click-to-close pattern (dialog receives the click; the inner
/// panel doesn't).
export default function Context(props: { file: string; line: number; onClose: () => void }) {
  const [data] = createResource(async () => {
    const res = await api(`/api/context?file=${encodeURIComponent(props.file)}&line=${props.line}`);
    if (!res.ok) throw new Error(await res.text());
    return (await res.json()) as { rows: ContextRow[]; active: number };
  });

  let dialogEl: HTMLDialogElement | undefined;
  let activeEl: HTMLDivElement | undefined;
  const close = () => {
    dialogEl?.close();
    props.onClose();
  };
  onMount(() => dialogEl?.showModal());

  return (
    <>
      {/* biome-ignore lint/a11y/useKeyWithClickEvents: <dialog> handles Escape natively; the onClick only implements backdrop-close */}
      <dialog
        ref={dialogEl}
        class="modal"
        onClose={props.onClose}
        onClick={(ev) => {
          // Click on the dialog element itself = backdrop; children stop here.
          if (ev.target === dialogEl) close();
        }}
      >
        <div class="modal-head">
          <span>Context: {props.file} — read-only</span>
          <span class="spacer" />
          <button type="button" onClick={close}>
            close
          </button>
        </div>
        <div class="context-rows">
          <Show when={data.error}>
            <p class="error">{String(data.error)}</p>
          </Show>
          <Show when={data()}>
            {(d) => (
              <For each={d().rows}>
                {(row, i) => {
                  const isActive = () => i() === d().active;
                  if (row.type === "code") {
                    return (
                      <div class="ctx-code">
                        <span class="lineno muted">{row.number}</span>
                        <pre>{row.text || " "}</pre>
                      </div>
                    );
                  }
                  return (
                    <div
                      class="ctx-marker"
                      classList={{ active: row.active }}
                      ref={(el) => {
                        if (isActive()) {
                          activeEl = el;
                          queueMicrotask(() => activeEl?.scrollIntoView({ block: "center" }));
                        }
                      }}
                    >
                      💬 {row.label}
                      {row.active ? " — this discussion" : ""}
                    </div>
                  );
                }}
              </For>
            )}
          </Show>
        </div>
      </dialog>
    </>
  );
}
