/**
 * How each cut loads a dataset, in words (decision 0109): its strategy,
 * the days it reads again and, for an upsert by version, its column.
 */

import type { DatasetOut } from "./api";
import { t } from "./i18n";

export function loadText(load: DatasetOut["load"]): string {
  const key = load.version ? "upsert_version" : load.strategy;
  return t(`quality:explorer.props.strategy.${key}`, {
    days: load.overlap_days ?? 0,
    count: load.overlap_days ?? 0,
  });
}
