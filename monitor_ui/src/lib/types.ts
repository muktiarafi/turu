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

export interface Pair {
  readonly cur: number;
  readonly max: number;
}

export interface Target {
  readonly name: string;
  readonly hp: number;
  readonly maxHp: number;
}

export interface ScriptInfo {
  readonly name?: string | null;
  readonly path?: string | null;
  readonly status: string;
  readonly running: boolean;
  readonly scheduler?: boolean;
}

export interface InventorySlots {
  readonly used: number;
  readonly slots: number;
}

export interface BotStats {
  readonly kills: number;
  readonly drops: number;
  readonly questsCompleted: number;
  readonly deaths: number;
  readonly relogins: number;
  readonly runSeconds?: number | null;
}

export interface SessionGain {
  readonly gold: number;
  readonly xp: number;
  readonly seconds: number;
}

export interface Snapshot {
  readonly name: string;
  readonly state:
    | "playing"
    | "dead"
    | "loading"
    | "loggedOut"
    | "notLoaded"
    | (string & {});
  readonly relogging?: boolean;
  readonly manualHold?: boolean;
  readonly auto?: string | null;
  readonly server?: string | null;
  readonly map: string;
  readonly roomId?: number;
  readonly cell: string;
  readonly pad: string;
  readonly level: number;
  readonly class?: string | null;
  readonly hp: Pair;
  readonly mp: Pair;
  readonly gold: number;
  readonly coins: number;
  readonly xp: number;
  readonly target?: Target | null;
  readonly equipment?: readonly string[];
  readonly quests?: readonly string[];
  readonly inventory: InventorySlots;
  readonly stats: BotStats;
  readonly session?: SessionGain | null;
  readonly script: ScriptInfo;
  readonly sampledAt: number;
  readonly inCombat?: boolean;
  readonly pendingDrops?: number;
}

export interface ContainerUsage {
  readonly used: number;
  readonly limit: number;
}

export interface ProcessUsage {
  readonly id?: string | null;
  readonly machine?: string | null;
  readonly label?: string | null;
  readonly cpuPercent?: number | null;
  readonly rss: number;
  readonly footprint?: number | null;
  readonly peakRss: number;
  readonly peakFootprint?: number | null;
  readonly container?: ContainerUsage | null;
}

export interface MachineSnapshot {
  readonly host: string;
  readonly os: string;
  readonly osVersion?: string | null;
  readonly cores: number;
  readonly cpuPercent?: number | null;
  readonly cpuBusySince?: number | null;
  readonly memoryAvailable: number;
  readonly memoryTotal: number;
  readonly at: number;
  readonly turu: readonly ProcessUsage[];
}

export interface MachineHistory {
  readonly points: readonly (readonly [number, number, number])[];
  readonly turu: readonly {
    readonly id: string | null;
    readonly points: readonly (readonly [number, number])[];
  }[];
}

export interface BotEntry {
  readonly id: string;
  readonly label: string;
  readonly kind: "tab" | "army" | "remote" | "offline" | (string & {});
  readonly machine?: string | null;
  readonly online: boolean;
  readonly lastSeen?: number | null;
  readonly stalledSince?: number | null;
  readonly hour?: readonly (number | null)[];
  readonly recent?: readonly BotEvent[];
  readonly snapshot?: Snapshot | null;
  readonly process?: ProcessUsage | null;
  readonly capabilities?: Capabilities | null;
}

export interface UpdateInstallState {
  readonly state: "idle" | "busy" | "failed" | (string & {});
  readonly message?: string | null;
}

export interface UpdateInfo {
  readonly version: string;
  readonly url: string;
  readonly canInstall?: boolean;
  readonly install?: UpdateInstallState | null;
}

export interface MonitorState {
  now: number;
  uptimeSeconds: number;
  readonly version: string;
  readonly allowControl: boolean;
  readonly capabilities?: Capabilities | null;
  readonly update?: UpdateInfo | null;
  readonly bots: readonly BotEntry[];
  readonly machines?: readonly MachineSnapshot[];
}

export interface HistoryPoint {
  readonly at: number;
  readonly kills: number;
  readonly gold: number;
  readonly xp: number;
  readonly drops: number;
}

export interface BotDetail {
  readonly events: readonly BotEvent[];
  readonly history: readonly HistoryPoint[];
}

export interface LogLine {
  readonly time: number;
  readonly text: string;
}

export interface LogStreamPayload {
  readonly lines: readonly LogLine[];
  readonly next: number;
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

export type StateTone = "ok" | "warn" | "bad" | "off";

export interface MachineTrouble {
  readonly host: string;
  readonly who: string;
  readonly kind: "bad" | "warn";
  readonly about: "memory" | "container" | "cpu" | "growth";
  readonly why: string;
  readonly id?: string | null;
  readonly secret?: boolean;
}

export type LinkState = "connecting" | "live" | "lost" | "key";
export type JournalKind = "cmd" | "err" | "conn";

export interface JournalEntry {
  readonly at: number;
  readonly text: string;
  readonly name: string;
  readonly kind: JournalKind;
}

export type FleetPage = "bots" | "launch" | "queue" | "butler" | "machines";
export type BotSection =
  | "overview"
  | "control"
  | "vault"
  | "scripts"
  | "chat"
  | "log";
export type FleetView = "status" | "accounts" | "totals";

export type Place =
  | { readonly page: FleetPage }
  | { readonly page: "bot"; readonly id: string; readonly section: BotSection };

export interface CommandReply {
  readonly options?: string;
  readonly optionsWindow?: boolean;
  readonly map?: string;
  readonly updating?: string;
  readonly error?: string;
  readonly code?: string;
  readonly runningScripts?: number;
  readonly [key: string]: unknown;
}

export type ScriptOptionKind =
  | "bool"
  | "int"
  | "choice"
  | "string"
  | (string & {});

export interface ScriptOptionDecl {
  readonly name: string;
  readonly displayName?: string;
  readonly description?: string;
  readonly kind: ScriptOptionKind;
  readonly default?: unknown;
  readonly choices?: readonly string[];
  readonly item?: string | null;
  readonly value: unknown;
}

export interface ScriptOptionCategory {
  readonly name: string;
  readonly options: readonly ScriptOptionDecl[];
}

export interface ScriptOptionsReply {
  readonly script?: string | null;
  readonly options: "none" | "saved" | "defaults" | (string & {});
  readonly file?: string | null;
  readonly storage?: string | null;
  readonly saved?: boolean;
  readonly dontPreconfigure?: boolean;
  readonly categories: readonly ScriptOptionCategory[];
}

export type PickerSort = "name" | "updated" | "size";
export type PickerStatusFilter = "" | "downloaded" | "outdated" | "local";

export interface ScriptListItem {
  readonly path: string;
  readonly name: string;
  readonly description: string;
  readonly status: string;
  readonly size: number;
  readonly updated: number;
}

export interface ScriptInfoReply {
  readonly path?: string;
  readonly name?: string;
  readonly description?: string;
  readonly status?: string;
  readonly maps?: readonly string[];
  readonly deps?: readonly string[];
}

export interface ScriptSearchReply {
  readonly scripts?: readonly unknown[];
  readonly matched?: number;
  readonly commit?: string;
  readonly fetched?: string;
  readonly categories?: readonly unknown[];
}

export interface SchedulerEntry {
  readonly id: string;
  readonly name: string;
  readonly path: string;
  readonly status: string;
  readonly seconds?: number | null;
}

export interface SchedulerReply {
  readonly running: boolean;
  readonly summary?: string;
  readonly current?: number | null;
  readonly entries: readonly SchedulerEntry[];
}

export interface MapMonster {
  readonly cell: string;
  readonly id: number;
  readonly name: string;
}

export interface MapReadData {
  readonly cells: readonly string[];
  readonly monsters: readonly MapMonster[];
}

export interface SkillSlot {
  readonly slot: number;
  readonly name: string;
  readonly empty: boolean;
}

export type GameOptionsMap = Readonly<Record<string, unknown>>;

export type RawPacketTarget = "server" | "client";

export interface RawPacketHistoryItem {
  readonly target: RawPacketTarget;
  readonly kind: string;
  readonly packet: string;
}

export type VaultTab = "bag" | "bank" | "drops" | "quests";

export type VaultItemKind =
  | "all"
  | "weapon"
  | "class"
  | "armor"
  | "helm"
  | "cape"
  | "pet"
  | "misc"
  | "ac"
  | "equipped";

export type VaultSortOrder = "name" | "amount" | "level" | "type";

export interface VaultItem {
  readonly id: number;
  readonly name: string;
  readonly category: string;
  readonly slot: string;
  readonly quantity: number;
  readonly max: number;
  readonly level: number;
  readonly enhancement: string;
  readonly equipped: boolean;
  readonly ac: boolean;
}

export interface BankReadData {
  readonly loaded: boolean;
  readonly asOf: number;
  readonly used?: number;
  readonly slots?: number;
  readonly items: readonly VaultItem[];
}

export interface LoadoutItem {
  readonly name: string;
  readonly place: string;
}

export interface LoadoutEntry {
  readonly id: string;
  readonly name: string;
  readonly source: string;
  readonly worn: boolean;
  readonly items: readonly LoadoutItem[];
}

export interface LoadoutsReadData {
  readonly problems: readonly string[];
  readonly list: readonly LoadoutEntry[];
}

export interface DropsReadData {
  readonly items: readonly VaultItem[];
  readonly refused: ReadonlySet<number>;
  readonly temp: readonly VaultItem[];
  readonly takes: readonly string[];
  readonly rest: boolean;
  readonly all: boolean;
  readonly ac: boolean;
  readonly none: boolean;
}

export interface QuestNeed {
  readonly name: string;
  readonly quantity: number;
  readonly have: number;
  readonly temp: boolean;
}

export interface QuestReward {
  readonly id: number;
  readonly name: string;
}

export interface QuestEntry {
  readonly id: number;
  readonly name: string;
  readonly level: number;
  readonly member: boolean;
  readonly ready: boolean;
  readonly needs: readonly QuestNeed[];
  readonly rewards: readonly QuestReward[];
}

export interface QuestsReadData {
  readonly list: readonly QuestEntry[];
  readonly auto: readonly number[];
}

export interface QuestLookupResult {
  readonly id: number;
  readonly name: string;
  readonly level: number;
  readonly member: boolean;
  readonly needs: readonly string[];
}

export type ChatChannel = "zone" | "party" | "guild" | "whisper";

export interface ChatLine {
  readonly seq: number;
  readonly at: number;
  readonly region: ChatChannel;
  readonly sender: string;
  readonly to: string;
  readonly text: string;
  readonly mine: boolean;
}

export interface ChatStreamPayload {
  readonly available?: boolean;
  readonly lines?: readonly unknown[];
}

export interface SavedAccount {
  readonly username: string;
  readonly displayName: string;
  readonly label: string;
  readonly tags: readonly string[];
  readonly groups: readonly string[];
  readonly online: boolean;
}

export interface SavedGroup {
  readonly name: string;
  readonly accounts: readonly string[];
  readonly onlineCount: number;
  readonly totalCount: number;
}

export interface HostAccountsReply {
  readonly available: boolean;
  readonly accounts: readonly SavedAccount[];
  readonly groups: readonly SavedGroup[];
  readonly server: string;
  readonly mode: string;
  readonly autoStart: boolean;
  readonly script: string;
}

export interface LaunchFailure {
  readonly username: string;
  readonly error: string;
}

export interface LaunchAccountsReply {
  readonly launched?: readonly string[];
  readonly skipped?: readonly string[];
  readonly failed?: readonly LaunchFailure[];
}

export interface QueueMember {
  readonly username: string;
  readonly displayName: string;
  readonly label: string;
  readonly scriptPath: string | null;
  readonly scriptLabel: string;
  readonly status: string;
}

export interface QueueStep {
  readonly name: string;
  readonly scriptPath: string | null;
  readonly status: string;
  readonly accounts: readonly QueueMember[];
}

export interface QueueConfig {
  readonly name: string;
  readonly delayBetweenStepsSeconds: number;
  readonly delayBetweenLaunchesSeconds: number;
  readonly timeoutMinutes: number;
  readonly steps: readonly QueueStep[];
}

export interface QueueStatus {
  readonly running: boolean;
  readonly paused: boolean;
  readonly canPause: boolean;
  readonly canResume: boolean;
  readonly text: string;
  readonly activeStep: number;
  readonly progress: number;
}

export interface ArmyQueueReply {
  readonly available: boolean;
  readonly config: QueueConfig;
  readonly presets: readonly string[];
  readonly status: QueueStatus;
}

export interface ButlerFollowing {
  readonly master: string;
  readonly summoned: boolean;
  readonly parked: boolean;
}

export interface ButlerAccount {
  readonly username: string;
  readonly server: string;
  readonly map: string;
  readonly cell: string;
  readonly class: string;
  readonly attacking: boolean;
  readonly following: string;
  readonly script: string;
  readonly parking: boolean;
  readonly summoned: boolean;
  readonly unavailable: string;
}

export interface ButlerReply {
  readonly enabled: boolean;
  readonly username: string;
  readonly server: string;
  readonly following: ButlerFollowing | null;
  readonly followers: readonly string[];
  readonly accounts: readonly ButlerAccount[];
  readonly message?: string;
}
