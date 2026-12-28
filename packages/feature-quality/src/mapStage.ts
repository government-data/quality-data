import type { MapProgress } from "./api";
import { reasonText } from "./reason";

/**
 * A map in course: waiting for a worker, sampling, then (once published
 * from the form) its cut extracting and evaluating.
 */
export type MapRunning = "queued" | "mapping" | "extracting" | "evaluating";

/** Where a map is: in course, or over. */
export type MapStage =
  | { at: MapRunning }
  | { at: "sampled" }
  | { at: "ready"; records: number }
  | { at: "failed"; step: "map" | "extract" | "evaluate"; error: string; detail?: string };

/** The stage of a map from what `GET /quality/maps/{job}` says. */
export function stage(p: MapProgress): MapStage {
  if (p.state === "failed")
    return { at: "failed", step: "map", error: p.error ?? "", detail: p.detail ?? undefined };
  if (p.state === "queued") return { at: "queued" };
  // Profiled: the form proposes, the person publishes (decision 0111).
  if (p.state === "done" && p.sampled) return { at: "sampled" };
  if (p.state !== "done" || !p.cut) return { at: "mapping" };
  if (p.cut.state === "done") return { at: "ready", records: p.cut.records ?? 0 };
  if (p.cut.state === "failed") {
    const step = p.cut.failed_at === "extract" ? "extract" : "evaluate";
    return { at: "failed", step, error: p.cut.error ?? "", detail: p.cut.detail ?? undefined };
  }
  return { at: p.cut.state === "evaluating" ? "evaluating" : "extracting" };
}

/**
 * Why a map failed, in words (2026-12-24: the toast said "No se pudo mapear
 * ventas." and nothing more): the reason's code said as a sentence, the
 * engine's words after it.
 */
export function failureReason(f: { error: string; detail?: string }): string {
  return reasonText({ code: f.error || undefined, message: f.detail });
}
