import rawContracts from "../../../bot/src/monitor/contracts.json";

export interface DailyOptionSwitch {
  readonly name: string;
  readonly label: string;
}

export interface MoreOptionSwitch {
  readonly name: string;
  readonly label: string;
  readonly description: string;
}

export interface NumberOptionSpec {
  readonly name: string;
  readonly label: string;
  readonly description: string;
  readonly min: number;
  readonly max: number;
}

/**
 * Literal tuple of `bot/src/monitor/hub.rs::FEATURES`, kept in lockstep with `contracts.json`
 * via `tests/contracts.test.ts` so `HubFeature` stays a strict literal union instead of widening
 * to `string` under TypeScript's `resolveJsonModule`.
 */
export const HUB_FEATURES = [
  "script",
  "scriptOptions",
  "scriptLoad",
  "move",
  "goto",
  "auto",
  "fight",
  "gameOptions",
  "log",
  "vault",
  "chat",
  "scheduler",
  "butler",
  "manualHold",
] as const;

export type HubFeature = (typeof HUB_FEATURES)[number];

export interface MonitorContracts {
  readonly optionSwitches: {
    readonly daily: readonly DailyOptionSwitch[];
    readonly more: readonly MoreOptionSwitch[];
  };
  readonly optionNumbers: readonly NumberOptionSpec[];
  readonly features: readonly HubFeature[];
  readonly featuresBefore: readonly HubFeature[];
}

const KNOWN_FEATURES = new Set<string>(HUB_FEATURES);

function assertHubFeatures(
  list: readonly string[],
  label: string,
): readonly HubFeature[] {
  for (const name of list) {
    if (!KNOWN_FEATURES.has(name)) {
      throw new Error(`Unknown hub feature in contracts.json (${label}): ${name}`);
    }
  }
  return list as readonly HubFeature[];
}

export const CONTRACTS: MonitorContracts = {
  optionSwitches: rawContracts.optionSwitches,
  optionNumbers: rawContracts.optionNumbers,
  features: assertHubFeatures(rawContracts.features, "features"),
  featuresBefore: assertHubFeatures(
    rawContracts.featuresBefore,
    "featuresBefore",
  ),
};

export const DAILY_SWITCHES = CONTRACTS.optionSwitches.daily;
export const MORE_SWITCHES = CONTRACTS.optionSwitches.more;
export const NUMBER_OPTIONS = CONTRACTS.optionNumbers;
export const FEATURES = CONTRACTS.features;
export const FEATURES_BEFORE = CONTRACTS.featuresBefore;
