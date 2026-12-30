import { createEffect, createSignal, For, Show } from "solid-js";

import ConfirmDialog from "./ConfirmDialog";
import Context from "./Context";
import {
  api,
  type Entry,
  type InvalidEntry,
  labelClass,
  selected,
  snapshot,
  type ThreadEntry,
  threadKey,
} from "./store";

export default function Chat() {
  const [error, setError] = createSignal<string | null>(null);
  const [draft, setDraft] = createSignal("");
  const [context, setContext] = createSignal<{ file: string; line: number } | null>(null);
  const [pendingComplete, setPendingComplete] = createSignal<ThreadEntry | null>(null);
  // Any effectful request in flight: the buttons that could fire another
  // effectful request stay disabled until it resolves.
  const [submitting, setSubmitting] = createSignal(false);

  // A new selection means a new conversation: clear transient state.
  createEffect(() => {
    selected();
    setError(null);
    setPendingComplete(null);
  });

  let messagesEl: HTMLDivElement | undefined;
  createEffect(() => {
    selected();
    // Newest messages pin to the bottom, like the TUI chat.
    messagesEl?.scrollTo({ top: messagesEl.scrollHeight });
  });

  const signedIn = () => snapshot()?.identity != null;

  async function send(t: ThreadEntry) {
    if (draft().trim() === "" || submitting()) return;
    setSubmitting(true);
    try {
      const res = await api("/api/reply", { ...threadKey(t), text: draft() });
      if (res.ok) {
        setDraft("");
        setError(null);
      } else {
        setError(await res.text());
      }
    } finally {
      setSubmitting(false);
    }
  }

  async function toggle(t: ThreadEntry) {
    if (submitting()) return;
    setSubmitting(true);
    try {
      const res = await api("/api/toggle", threadKey(t));
      setError(res.ok ? null : await res.text());
    } finally {
      setSubmitting(false);
    }
  }

  async function completeConfirmed() {
    const t = pendingComplete();
    if (!t || submitting()) return;
    setSubmitting(true);
    try {
      const res = await api("/api/complete", threadKey(t));
      if (res.ok) {
        setPendingComplete(null);
        setError(null);
      } else {
        setError(await res.text());
      }
    } finally {
      setSubmitting(false);
    }
  }

  const asThread = (e: Entry | null) => (e?.type === "thread" ? (e as ThreadEntry) : null);
  const asInvalid = (e: Entry | null) => (e?.type === "invalid" ? (e as InvalidEntry) : null);

  return (
    <div class="chat">
      <Show when={selected()} fallback={<p class="muted empty">Select a discussion.</p>}>
        <Show when={asThread(selected())}>
          {(t) => (
            <>
              <div class="chat-head">
                <span class={`kind ${labelClass(t())}`}>{t().label}</span>
                <span class="who">
                  {t().recipient ? `${t().reporter} → ${t().recipient}` : t().reporter}
                </span>
                <span class="loc muted">
                  {t().file}:{t().line}
                </span>
                <span class="spacer" />
                <button
                  type="button"
                  onClick={() => setContext({ file: t().file, line: t().line })}
                >
                  context
                </button>
                <Show when={signedIn()}>
                  <button
                    type="button"
                    title={
                      t().addressed
                        ? "turn the XCR back into a CR"
                        : `mark as an XCR, handing it back to ${t().reporter}`
                    }
                    onClick={() => void toggle(t())}
                    disabled={submitting()}
                  >
                    {t().addressed ? "reopen" : "addressed"}
                  </button>
                </Show>
                <Show when={t().canComplete}>
                  <button
                    type="button"
                    class="danger"
                    onClick={() => setPendingComplete(t())}
                    disabled={submitting()}
                  >
                    complete
                  </button>
                </Show>
              </div>
              <div class="messages" ref={messagesEl}>
                <For each={t().messages}>
                  {(m) => (
                    <div class="message" classList={{ mine: m.mine }}>
                      <div class="sender muted">{m.user}</div>
                      <div class="bubble" innerHTML={m.html} />
                    </div>
                  )}
                </For>
              </div>
              <Show when={error()}>
                <div class="error">{error()}</div>
              </Show>
              <Show
                when={signedIn()}
                fallback={
                  <div class="compose muted">
                    replying needs an identity — set FAZ_USER or `git config github.user`
                  </div>
                }
              >
                <div class="compose">
                  <textarea
                    placeholder="reply (markdown ok) — ⌘⏎ / Ctrl⏎ sends"
                    value={draft()}
                    onInput={(ev) => setDraft(ev.currentTarget.value)}
                    onKeyDown={(ev) => {
                      if (ev.key === "Enter" && (ev.metaKey || ev.ctrlKey)) {
                        ev.preventDefault();
                        void send(t());
                      }
                    }}
                  />
                  <button
                    type="button"
                    onClick={() => void send(t())}
                    disabled={draft().trim() === "" || submitting()}
                  >
                    {submitting() ? "sending…" : "send"}
                  </button>
                </div>
              </Show>
            </>
          )}
        </Show>
        <Show when={asInvalid(selected())}>
          {(o) => (
            <div class="invalid-info">
              <p class="error">
                ✗ invalid CR — {o().file}:{o().line}
              </p>
              <div class="bubble" innerHTML={o().html} />
              <p class="muted">{o().problem}</p>
              <button type="button" onClick={() => setContext({ file: o().file, line: o().line })}>
                context
              </button>
            </div>
          )}
        </Show>
      </Show>
      <Show when={context()}>
        {(c) => <Context file={c().file} line={c().line} onClose={() => setContext(null)} />}
      </Show>
      <Show when={pendingComplete()}>
        {(t) => (
          <ConfirmDialog
            title="Complete this CR?"
            body={`This deletes the discussion from ${t().file}.`}
            confirmLabel="Complete"
            danger
            submitting={submitting()}
            onConfirm={() => void completeConfirmed()}
            onCancel={() => setPendingComplete(null)}
          />
        )}
      </Show>
    </div>
  );
}
