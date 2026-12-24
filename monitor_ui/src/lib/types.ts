import type { HubFeature } from "./contracts";

export type BotEventKind =
  | "scriptStarted"
  | "scriptStopped"
  | "scriptError"
  | "scriptOptions"
  | "death"
  | "connectionLost"
  | "relogin"
  | "login"
  | "logout"
  | "drop";

export interface BotEvent {
  readonly seq: number;
  readonly at: number;
  readonly kind: BotEventKind | (string & {});
  readonly text?: string;
}

export interface Capabilities {
  readonly commands: boolean;
  readonly features: readonly (HubFeature | (string & {}))[];
  readonly allowRawPackets?: boolean;
  readonly canLaunchAccounts?: boolean;
  readonly canFocusTabs?: boolean;
  readonly canCloseTabs?: boolean;
  readonly hasArmyQueue?: boolean;
}

export interface BotSnapshotSummary {
  readonly name?: string;
  readonly sampledAt?: number;
}

export interface BotNewsSource {
  readonly id: string;
  readonly online: boolean;
  readonly stalledSince?: number | null;
  readonly lastSeen?: number | null;
  readonly recent?: readonly BotEvent[];
  readonly snapshot?: BotSnapshotSummary | null;
}

export interface MonitorNewsState {
  readonly now: number;
  readonly bots: readonly BotNewsSource[];
}

export interface MachineTrouble {
  readonly host: string;
  readonly who: string;
  readonly about: string;
  readonly why: string;
  readonly id?: string;
  readonly secret?: boolean;
}
