import type { FeatureModule } from "@knime-orchestador/feature-kit";
import { qualityFeature } from "@knime-orchestador/feature-quality";

/** The features mounted into the module's web: data quality alone. */
export const features: FeatureModule[] = [qualityFeature];
