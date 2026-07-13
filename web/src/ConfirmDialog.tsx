import { onMount } from "solid-js";

/// A themed replacement for `window.confirm` — a `<dialog>` element that
/// mounts with `showModal()` so it grabs focus and blocks the rest of the
/// panel *visually* without pausing the JS event loop. Escape cancels
/// natively via the dialog's own `close` event, mapped to `onCancel`.
export default function ConfirmDialog(props: {
  title: string;
  body: string;
  confirmLabel: string;
  submitting: boolean;
  danger?: boolean;
  onConfirm: () => void;
  onCancel: () => void;
}) {
  let dialogEl: HTMLDialogElement | undefined;
  onMount(() => dialogEl?.showModal());
  return (
    <dialog ref={dialogEl} class="modal confirm" onClose={props.onCancel}>
      <div class="modal-head">
        <span>{props.title}</span>
      </div>
      <div class="confirm-body">{props.body}</div>
      <div class="confirm-actions">
        <button type="button" onClick={props.onCancel} disabled={props.submitting}>
          Cancel
        </button>
        <button
          type="button"
          class={props.danger ? "danger" : ""}
          onClick={props.onConfirm}
          disabled={props.submitting}
        >
          {props.submitting ? `${props.confirmLabel}…` : props.confirmLabel}
        </button>
      </div>
    </dialog>
  );
}
