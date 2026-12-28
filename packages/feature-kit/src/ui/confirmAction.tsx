import { createSignal } from "solid-js";
import { render } from "solid-js/web";
import { ConfirmDialog, type ConfirmText } from "./ConfirmDialog";
import { failureText } from "./confirm";
import { t } from "./i18n";

/**
 * Asks for a confirmation and, when given, runs the action inside the
 * dialog: `await confirmAction({ title, message, confirmLabel, run })`.
 * Resolves `true` once confirmed (and `run` succeeded), `false` when
 * cancelled. While `run` runs the dialog shows it and nothing else may be
 * pressed; when it throws, the failure (`errorText`, else the error's
 * message) is said inside the dialog, which stays open to try again or
 * cancel. The dialog is drawn on its own root, so any page may call it
 * without placing anything.
 */
export function confirmAction(
  opts: ConfirmText & {
    run?: (typed?: string) => Promise<unknown>;
    errorText?: (err: unknown) => string;
  },
): Promise<boolean> {
  return new Promise((resolve) => {
    const host = document.createElement("div");
    host.dataset.fkConfirm = "";
    document.body.append(host);
    const [open, setOpen] = createSignal(true);
    const [pending, setPending] = createSignal(false);
    const [error, setError] = createSignal<string>();
    const finish = (ok: boolean) => {
      setOpen(false);
      resolve(ok);
      // Let the dialog's cleanup give the focus back before the root goes.
      queueMicrotask(() => {
        dispose();
        host.remove();
      });
    };
    const confirm = async (typed?: string) => {
      if (!opts.run) return finish(true);
      setPending(true);
      setError(undefined);
      try {
        await opts.run(typed);
        finish(true);
      } catch (err) {
        setError(opts.errorText?.(err) ?? failureText(err, t("kit:confirm.failed")));
      } finally {
        setPending(false);
      }
    };
    const dispose = render(
      () => (
        <ConfirmDialog
          {...opts}
          open={open()}
          pending={pending()}
          error={error()}
          onCancel={() => {
            if (!pending()) finish(false);
          }}
          onConfirm={(typed) => void confirm(typed)}
        />
      ),
      host,
    );
  });
}
