/**
 * The keeper of one form's draft: debounced saves to the core
 * (`/api/drafts/{key}`), the draft to offer back, forgetting it. What it
 * decides with lives in `drafts.ts`.
 *
 * Mirrored in the quality module's feature-kit (same file): keep both alike.
 */

import {
  DRAFT_SAVE_DELAY_MS,
  draftAction,
  draftValues,
  stableJson,
  type DraftAction,
} from "./drafts";

/** A kept draft, as the core answers it. */
export interface KeptDraft {
  values: Record<string, unknown>;
  updated_at: number;
  expires_at: number;
}

/** How the keeper reaches the core (a test passes its own). */
export interface DraftTransport {
  /** The draft, none (204; 404 from a core before 2026-12-27), or the status of a refusal. */
  get(key: string): Promise<KeptDraft | undefined | number>;
  /** The answer's status. */
  put(key: string, values: Record<string, unknown>): Promise<number>;
  /** The answer's status. */
  remove(key: string): Promise<number>;
}

/** Where the shell's session guard reads the session's last use. */
const SESSION_USED_KEY = "qd.session.used";

function noteSessionUsed(): void {
  try {
    const now = Date.now();
    const before = Number(window.localStorage.getItem(SESSION_USED_KEY));
    if (!(before > now)) window.localStorage.setItem(SESSION_USED_KEY, String(now));
  } catch {
    // Storage refused: the guard asks the server when in doubt.
  }
}

function csrfHeader(): Record<string, string> {
  const token = document.cookie
    .split("; ")
    .find((c) => c.startsWith("csrf="))
    ?.slice("csrf=".length);
  return token ? { "x-csrf-token": decodeURIComponent(token) } : {};
}

/** The core's `/api/drafts/{key}`, with the session's cookie and CSRF header. */
export function coreDraftTransport(base = "/api/drafts/"): DraftTransport {
  const call = async (method: string, key: string, body?: unknown): Promise<Response> => {
    const r = await fetch(base + encodeURIComponent(key), {
      method,
      credentials: "same-origin",
      headers: {
        ...(body === undefined ? {} : { "content-type": "application/json" }),
        ...(method === "GET" ? {} : csrfHeader()),
      },
      body: body === undefined ? undefined : JSON.stringify(body),
      keepalive: method !== "GET",
    });
    if (r.status < 400) noteSessionUsed();
    return r;
  };
  return {
    async get(key) {
      const r = await call("GET", key);
      // No draft: 204 with no body (an older core said 404).
      if (r.status === 204 || r.status === 404) return undefined;
      if (!r.ok) return r.status;
      return (await r.json()) as KeptDraft;
    },
    async put(key, values) {
      return (await call("PUT", key, { values })).status;
    },
    async remove(key) {
      return (await call("DELETE", key)).status;
    },
  };
}

/** What a {@link DraftKeeper} needs. */
export interface KeeperDeps {
  transport: DraftTransport;
  /** The form's values now. */
  current: () => Record<string, unknown>;
  /** Names never kept besides the secret-looking ones (read at each save). */
  exclude: () => Iterable<string>;
  delayMs?: number;
  /** The debounce's clock (tests). */
  schedule?: (run: () => void, ms: number) => unknown;
  cancel?: (handle: unknown) => void;
}

/** One form's draft: debounced saves, the offer to recover, forgetting it. */
export class DraftKeeper {
  private baseline: string | undefined;
  private saved: string | undefined;
  private pending: unknown;
  /** A save was answered 401: the session is gone, nothing more is sent. */
  private lapsed = false;
  private readonly schedule: (run: () => void, ms: number) => unknown;
  private readonly cancel: (handle: unknown) => void;

  constructor(
    private key: string,
    private readonly deps: KeeperDeps,
  ) {
    this.schedule = deps.schedule ?? ((run, ms) => setTimeout(run, ms));
    this.cancel = deps.cancel ?? ((h) => clearTimeout(h as ReturnType<typeof setTimeout>));
  }

  /** The values to keep now, serialised. */
  private snapshot(): string {
    return stableJson(draftValues(this.deps.current(), this.deps.exclude()));
  }

  /** The form is loaded as it is now (again for another key): edits count from here. */
  start(key: string = this.key): void {
    this.stop();
    this.key = key;
    this.baseline = this.snapshot();
    this.saved = undefined;
    this.lapsed = false;
  }

  /** Whether the form was started (its values loaded). */
  get started(): boolean {
    return this.baseline !== undefined;
  }

  /** An edit: save a little later, once the edits stop. */
  touch(): void {
    if (this.baseline === undefined || this.lapsed) return;
    if (this.pending !== undefined) this.cancel(this.pending);
    this.pending = this.schedule(() => {
      this.pending = undefined;
      void this.flush();
    }, this.deps.delayMs ?? DRAFT_SAVE_DELAY_MS);
  }

  /** Save (or forget) now what the edits call for. */
  async flush(): Promise<DraftAction> {
    if (this.baseline === undefined || this.lapsed) return "none";
    const now = this.snapshot();
    const action = draftAction(now, this.baseline, this.saved);
    try {
      if (action === "save") {
        const status = await this.deps.transport.put(this.key, JSON.parse(now));
        if (status === 401) this.lapsed = true;
        else if (status < 400) this.saved = now;
      } else if (action === "delete") {
        const status = await this.deps.transport.remove(this.key);
        if (status === 401) this.lapsed = true;
        else if (status < 400) this.saved = undefined;
      }
    } catch {
      // Offline or refused: the next edit tries again.
    }
    return action;
  }

  /**
   * The kept draft of this form, if there is one to offer: one holding just
   * what the form shows already is forgotten instead.
   */
  async find(): Promise<KeptDraft | undefined> {
    let got: KeptDraft | undefined | number;
    try {
      got = await this.deps.transport.get(this.key);
    } catch {
      return undefined;
    }
    if (typeof got !== "object") return undefined;
    if (stableJson(draftValues(got.values, this.deps.exclude())) === this.snapshot()) {
      await this.forget();
      return undefined;
    }
    return got;
  }

  /** Values recovered into the form: they are the draft now. */
  recovered(values: Record<string, unknown>): void {
    this.saved = stableJson(draftValues(values, this.deps.exclude()));
  }

  /** The form was saved, cancelled or its draft discarded: forget the draft. */
  async forget(): Promise<void> {
    this.stop();
    this.saved = undefined;
    if (this.baseline !== undefined) this.baseline = this.snapshot();
    try {
      await this.deps.transport.remove(this.key);
    } catch {
      // Gone with its 24 hours.
    }
  }

  /** Drop a save not made yet (the form goes away). */
  stop(): void {
    if (this.pending !== undefined) this.cancel(this.pending);
    this.pending = undefined;
  }

  /** Whether a save is waiting for the edits to stop. */
  get waiting(): boolean {
    return this.pending !== undefined;
  }
}
