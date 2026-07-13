import { For, Show } from "solid-js";

import { type Entry, kindClass, selected, setSelected, snapshot } from "./store";

function isSelected(e: Entry): boolean {
  const sel = selected();
  return !!sel && sel.type === e.type && sel.file === e.file && sel.line === e.line;
}

export default function List() {
  return (
    <Show
      when={(snapshot()?.groups.length ?? 0) > 0}
      fallback={<p class="muted empty">No CR discussions in this project.</p>}
    >
      <For each={snapshot()!.groups}>
        {(group) => (
          <section>
            <h2>{group.label}</h2>
            <For each={group.entries}>
              {(entry) => (
                <button
                  type="button"
                  class="entry"
                  classList={{ selected: isSelected(entry) }}
                  onClick={() => setSelected(entry)}
                >
                  <Show
                    when={entry.type === "thread" && (entry as Extract<Entry, { type: "thread" }>)}
                    fallback={
                      <>
                        <span class="kind cr">✗ XCR</span>
                        <span class="title">
                          {(entry as Extract<Entry, { type: "orphan" }>).user} without preceding CR
                        </span>
                      </>
                    }
                  >
                    {(t) => (
                      <>
                        <span class="dot" classList={{ on: t().concerns }}>
                          ●
                        </span>
                        <span class={`kind ${kindClass(t().kind)}`}>{t().kind}</span>
                        <span class="assignee">{t().assignee}</span>
                        <span class="title">{t().title}</span>
                      </>
                    )}
                  </Show>
                </button>
              )}
            </For>
          </section>
        )}
      </For>
    </Show>
  );
}
