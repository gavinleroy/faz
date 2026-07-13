import { Show } from "solid-js";

import Building from "./Building";
import Chat from "./Chat";
import List from "./List";
import { connected, snapshot } from "./store";

export default function App() {
  return (
    <div class="app">
      <header>
        <span class="logo">faz</span>
        <Show when={snapshot()?.project}>{(name) => <span class="project">{name()}</span>}</Show>
        <Show when={(snapshot()?.attention ?? 0) > 0}>
          <span class="badge" title="discussions that need you">
            ●{snapshot()!.attention}
          </span>
        </Show>
        <span class="spacer" />
        <span class="identity">
          <Show
            when={snapshot()?.identity}
            fallback={<span class="muted">no identity (set FAZ_USER)</span>}
          >
            {(id) => <span title={`from ${id().source}`}>{id().name}</span>}
          </Show>
          <Show when={!connected()}>
            <span class="disconnected">reconnecting…</span>
          </Show>
        </span>
      </header>
      <div class="columns">
        <aside>
          <List />
        </aside>
        <main>
          <Chat />
        </main>
      </div>
      <Building />
    </div>
  );
}
