import {
  createEffect,
  createSignal,
  createUniqueId,
  For,
  Show,
  type Component,
  type JSX,
} from "solid-js";
// One icon by its own path, as in Modal.
import AlertTriangle from "lucide-solid/icons/triangle-alert";
import CircleHelp from "lucide-solid/icons/circle-question-mark";
import { Modal } from "./Modal";
import { confirmReady, initialFocus, type ConfirmTone } from "./confirm";
import { t } from "./i18n";

/** What a confirmation says and asks: shared by the dialog and `confirmAction`. */
export interface ConfirmText {
  title: string;
  /** What will happen, in one or two sentences. */
  message: string;
  /** Its consequences, one per line (a list under the message). */
  details?: string[];
  /** The button names the action ("Usar para capas", "Eliminar"…). */
  confirmLabel?: string;
  cancelLabel?: string;
  /** Shown on the button while the action runs. */
  pendingLabel?: string;
  /** `danger` (the default): what cannot be undone, a red button, cancel focused. */
  tone?: ConfirmTone;
  /** A name the person types again before a destructive action may go. */
  typeToConfirm?: string;
}

/**
 * The action-confirmation dialog on top of {@link Modal} (an alertdialog):
 * what will happen and its consequences, cancel and a button naming the
 * action, an optional name to type again, the running state (nothing else
 * may be pressed, Escape does not close it) and the failure said inside it,
 * so the person may try again or cancel. Replaces `window.confirm`.
 */
export const ConfirmDialog: Component<
  ConfirmText & {
    open: boolean;
    pending?: boolean;
    /** Why the action failed, shown inside the dialog. */
    error?: string;
    /** More content under the message (a form, a table). */
    children?: JSX.Element;
    onCancel: () => void;
    /** Called with the typed name when one was asked. */
    onConfirm: (typed?: string) => void;
  }
> = (props) => {
  const id = createUniqueId();
  const tone = () => props.tone ?? "danger";
  const [typed, setTyped] = createSignal("");
  createEffect(() => {
    if (props.open) setTyped("");
  });
  const ready = () =>
    confirmReady({ pending: props.pending, typeToConfirm: props.typeToConfirm, typed: typed() });
  let cancelBtn: HTMLButtonElement | undefined;
  let confirmBtn: HTMLButtonElement | undefined;
  let typedField: HTMLInputElement | undefined;
  const go = () => {
    if (ready()) props.onConfirm(props.typeToConfirm ? typed().trim() : undefined);
  };
  const label = () => props.confirmLabel ?? t("kit:delete");
  const pendingLabel = () =>
    props.pendingLabel ?? (props.confirmLabel ? t("kit:confirm.working") : t("kit:deleting"));
  return (
    <Modal
      open={props.open}
      title={props.title}
      role="alertdialog"
      size="narrow"
      describedBy={`${id}-msg`}
      locked={props.pending}
      initialFocus={() => {
        const at = initialFocus({ tone: tone(), typeToConfirm: props.typeToConfirm });
        return at === "typed" ? typedField : at === "cancel" ? cancelBtn : confirmBtn;
      }}
      onClose={() => props.onCancel()}
    >
      <form
        class="fk-confirm"
        classList={{ "fk-confirm--danger": tone() === "danger" }}
        onSubmit={(e) => {
          e.preventDefault();
          go();
        }}
      >
        <ConfirmMessage
          id={`${id}-msg`}
          tone={tone()}
          message={props.message}
          details={props.details}
        />
        {props.children}
        <Show when={props.typeToConfirm}>
          {(name) => (
            <TypedName
              name={name()}
              value={typed()}
              disabled={props.pending}
              ref={(el) => (typedField = el)}
              onInput={setTyped}
            />
          )}
        </Show>
        <Show when={props.error}>
          <p class="fk-confirm__error" role="alert">
            {props.error}
          </p>
        </Show>
        <div class="fk-confirm__actions">
          <button
            ref={cancelBtn}
            type="button"
            class="fk-btn"
            disabled={props.pending}
            onClick={() => props.onCancel()}
          >
            {props.cancelLabel ?? t("kit:cancel")}
          </button>
          <button
            ref={confirmBtn}
            type="submit"
            class="fk-btn"
            classList={{
              "fk-btn--danger": tone() === "danger",
              "fk-btn--primary": tone() !== "danger",
            }}
            disabled={!ready()}
            aria-busy={props.pending ? "true" : undefined}
          >
            {props.pending ? pendingLabel() : label()}
          </button>
        </div>
      </form>
    </Modal>
  );
};

/** What will happen and its consequences, with the tone's icon. */
const ConfirmMessage: Component<{
  id: string;
  tone: ConfirmTone;
  message: string;
  details?: string[];
}> = (props) => (
  <div class="fk-confirm__message" id={props.id}>
    {props.tone === "danger" ? (
      <AlertTriangle size={20} class="fk-confirm__icon" aria-hidden="true" />
    ) : (
      <CircleHelp size={20} class="fk-confirm__icon" aria-hidden="true" />
    )}
    <div>
      <p class="fk-confirm__text">{props.message}</p>
      <Show when={props.details?.length}>
        <ul class="fk-confirm__details">
          <For each={props.details}>{(line) => <li>{line}</li>}</For>
        </ul>
      </Show>
    </div>
  </div>
);

/** The name to type again before a destructive action may go. */
const TypedName: Component<{
  name: string;
  value: string;
  disabled?: boolean;
  ref: (el: HTMLInputElement) => void;
  onInput: (value: string) => void;
}> = (props) => (
  <label class="fk-confirm__typed">
    <span>
      {t("kit:confirm.typeBefore")}
      <code>{props.name}</code>
      {t("kit:confirm.typeAfter")}
    </span>
    <input
      ref={props.ref}
      class="fk-input"
      autocomplete="off"
      spellcheck={false}
      disabled={props.disabled}
      value={props.value}
      onInput={(e) => props.onInput(e.currentTarget.value)}
    />
  </label>
);
