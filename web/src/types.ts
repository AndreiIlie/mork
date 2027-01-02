// Generated from crates/types by cargo xtask web-types.

export type Account = {
  id: string;
  plan: string;
};

export type AccountChoice = {
  name: string;
  label: string;
  exclude_models: Array<string>;
};

export type ActionId = string;

export type AgentKey = string;

export type AgentLight =
  | "working"
  | "asking"
  | "error"
  | "waiting"
  | "idle";

export type AgentList = {
  agent: AgentKey;
  steps: Array<ListStep>;
};

export type AgentRow = {
  parent?: AgentKey;
  agent: AgentKey;
  role: Role;
  topic?: string;
  label: string;
  effort: string;
  difficulty?: Difficulty;
  light: AgentLight;
  doing: Doing;
  context: [number, number] | null;
  steps: Array<string>;
  setting?: Setting;
  pending?: Setting;
  choices?: Array<ModelChoice>;
  accounts?: Array<AccountChoice>;
  efforts: Array<Effort>;
  turn?: TurnView;
  cache?: CacheState;
};

export type Answer =
  | {
      id: number;
      ok: unknown;
    }
  | {
      id: number;
      err: ErrorBody;
    };

export type Approval = {
  by: Sender;
  via: ApprovedVia;
  at_ms: number;
};

export type ApprovedPlan = {
  text: string;
  approval: Approval;
  risks?: Array<Risk>;
  verified: Sha | null;
};

export type ApprovedVia =
  | "approve"
  | "chat"
  | "clear";

export type Arm = {
  cli: Cli;
  model: string;
  effort: Effort;
};

export type AskId = string;

export type AskKind =
  | "approve-brief"
  | "answer"
  | "merge"
  | "approve-pr"
  | "done"
  | "stuck"
  | "checks"
  | "blocked"
  | "error"
  | "cut"
  | "held"
  | "alarm"
  | "token"
  | "new-pr"
  | "door"
  | "mock"
  | "triage";

export type Author =
  | { is: "operator" }
  | { is: "engine" }
  | { is: "orchestrator" } & {
      project: string;
    }
  | { is: "pa" }
  | { is: "agent" } & {
      label: string;
      role?: Role;
    };

export type AutoView = {
  score: number;
  target: number | null;
  target_met: boolean;
  waiting: string | null;
};

export type BoardGroup = {
  name: string;
  count: number;
  cards: Array<BoardRow>;
};

export type BoardRow = {
  id: CardId;
  title: string;
  ran: boolean;
  live: LiveMarks | null;
  status?: string;
  carried?: Array<CarriedCard>;
};

export type BoardView = {
  unnotified?: boolean;
  project: ProjectId;
  live: BoardGroup;
  merge: MergeQueue;
  areas: Array<BoardGroup>;
  done: BoardGroup;
};

export type BriefDeliverable = {
  name: string;
  intent?: string;
};

export type BriefView = {
  deliverable?: string;
  detail?: string;
  changes?: Array<string>;
  code_shape?: Array<string>;
  deliverables?: Array<BriefDeliverable>;
};

export type BuilderRow = {
  group: QualityGroup;
  counts: FirstPass;
};

export type CacheState =
  | { is: "running" }
  | { is: "idle" } & {
      cold_at_ms: number;
    };

export type CardAbout = {
  preview?: PreviewControl;
  actions?: Array<string>;
  project: ProjectId;
  branch?: string;
  base: string;
  fork?: string;
  pr?: number;
  pr_url?: string;
  run_cost_cents?: number;
  run_cost_unknown?: boolean;
  seat_costs?: Array<SeatCost>;
  switches?: Array<Switch>;
};

export type CardHeader = {
  id: CardId;
  title: string;
  mode: Mode;
  stage: Stage;
  paused: boolean;
  pipeline: Array<StageMark>;
  times: Times;
  facts: Array<Fact>;
  cost_cents: number | null;
  clone: string | null;
  about: CardAbout;
  parent?: CardId;
};

export type CardId = string;

export type CardsLeft = {
  pool_id: string;
  pool: string;
  window: string;
  cards: number;
};

export type CarriedCard = {
  id: CardId;
  title: string;
};

export type ChatTurn = {
  agent: AgentKey;
  after_seq: number;
  running: boolean;
  step_count: number;
  turn: TurnView;
};

export type Choices = {
  ask: string;
  options: Array<string>;
  pick?: number;
  reason?: string;
};

export type ClaudeAuth =
  | "ready"
  | "missing"
  | "expired"
  | "duplicate";

export type Cli =
  | "claude"
  | "codex"
  | "agy"
  | "vibe";

export type Color =
  | "grey"
  | "green"
  | "yellow"
  | "red";

export type Command =
  | { watch: {
      places: Array<string>;
      tail?: number;
      full?: boolean;
    } }
  | { hook: Record<string, never> }
  | { wakes: Record<string, never> }
  | { history: {
      place: PlaceId;
      before?: number;
      count?: number;
      turns?: boolean;
      full?: boolean;
    } }
  | { "history.search": {
      words: string;
    } }
  | { "history.journal": {
      card: CardId;
      count: number;
      seq?: number;
      at?: number;
      before?: number;
      kinds?: Array<string>;
    } }
  | { status: {
      jobs?: boolean;
      all?: boolean;
      card?: string;
    } }
  | { usage: Record<string, never> }
  | { config: Record<string, never> }
  | { "web.key": Record<string, never> }
  | { tunnel: {
      name: string;
      open: boolean;
    } }
  | { "config.change": {
      change: ConfigChange;
    } }
  | { quality: {
      project?: string;
    } }
  | { "pool.reset": {
      pool: string;
      timestamp: string;
    } }
  | { stance: {
      pool: string;
      stance: string;
      "until-reset"?: boolean;
    } }
  | { projects: Record<string, never> }
  | { lookback: {
      project: ProjectId;
      read?: string;
    } }
  | { build: {
      commit: string;
    } }
  | { pin: {
      commit: string;
    } }
  | { reload: {
      target?: string;
    } }
  | { "say.image": {
      image: string;
      data: string;
    } }
  | { say: {
      place: PlaceId;
      to?: string;
      text: string;
      images?: Array<string>;
      kind?: Intent;
      delivery?: Delivery;
      ask?: AskId;
      choice?: number;
    } }
  | { "message.send-now": {
      place: PlaceId;
      seq: number;
    } }
  | { dm: {
      card: CardId;
      role: Role;
    } }
  | { spawn: {
      card: CardId;
      role: Role;
      task: string;
      difficulty: string;
      topic?: string;
    } }
  | { ack: {
      ask: AskId;
    } }
  | { start: {
      card: CardId;
      mode?: Mode;
      visual?: boolean;
      difficulty: string;
      carries?: Array<CardId>;
      fixes?: CardId;
    } }
  | { approve: {
      card: CardId;
      ask?: AskId;
    } }
  | { brief: {
      card: CardId;
      words?: string;
    } }
  | { merge: {
      card: CardId;
    } }
  | { stop: {
      card?: CardId;
      agent?: AgentKey;
    } }
  | { resume: {
      card?: CardId;
      agent?: AgentKey;
    } }
  | { fresh: {
      agent: string;
    } }
  | { pick: {
      agent: string;
      model?: string;
      effort?: string;
      cli?: string;
      account?: string;
    } }
  | { close: {
      card: CardId;
      why: string;
      fault?: Fault;
    } }
  | { done: {
      card: CardId;
    } }
  | { preview: {
      card: CardId;
      action?: string;
    } }
  | { demo: {
      card: CardId;
    } }
  | { prs: {
      project: ProjectId;
    } }
  | { review: {
      project: ProjectId;
      pr: number;
      difficulty: string;
    } }
  | { "review.merge": {
      project: ProjectId;
      pr: number;
      difficulty: string;
    } }
  | { "review.branch": {
      project: ProjectId;
      branch: string;
      difficulty: string;
    } }
  | { post: {
      card: CardId;
    } }
  | { resolve: {
      card: CardId;
      n: number;
      declined?: boolean;
      dropped?: string;
    } }
  | { answer: {
      card: CardId;
      n: number;
      text: string;
    } }
  | { reword: {
      card: CardId;
      n: number;
      summary?: string;
      proof?: string;
    } }
  | { rereview: {
      card: CardId;
      difficulty?: string;
    } }
  | { triage: {
      card: CardId;
      fix?: Array<string>;
      decline?: Array<string>;
      builder?: Array<string>;
    } }
  | { deliverables: {
      card: CardId;
      names: TextList;
      sketch?: string;
    } }
  | { plan: {
      card: CardId;
      deliverable: Pick;
      tasks: TextList;
    } }
  | { "plan.task": {
      card: CardId;
      deliverable: Pick;
      task: Pick;
    } }
  | { "card.show": {
      card: CardId;
      full?: boolean;
    } }
  | { findings: {
      card: CardId;
      full?: boolean;
    } }
  | { "card.create": {
      project: ProjectId;
      title: string;
      description: string;
      id?: CardId;
    } }
  | { "card.change": {
      card: CardId;
      note?: string;
      decision?: string;
      withdraw?: string;
      title?: string;
      status?: string;
      priority?: string;
      labels?: Array<string>;
      parent?: string;
      acceptance?: string;
      description?: string;
    } }
  | { "card.attach": {
      card: CardId;
      paths: Array<string>;
    } }
  | { "card.attach.file": {
      card: CardId;
      path: string;
      data: string;
      last?: boolean;
    } }
  | { "card.detach": {
      card: CardId;
      names: Array<string>;
    } }
  | { "card.files": {
      card: CardId;
      project?: string;
      from?: number;
    } }
  | { "card.close": {
      card: CardId;
      as: string;
      note: string;
    } }
  | { actions: Record<string, never> }
  | { "action.retry": {
      action: ActionId;
    } }
  | { "action.drop": {
      action: ActionId;
    } }
  | { "action.done": {
      action: ActionId;
      note: string;
    } }
  | { door: {
      target: string;
      op: string;
      params: unknown;
    } }
  | { "door.file": {
      action: ActionId;
      offset: number;
    } }
  | { "door.once": {
      ask: AskId;
    } }
  | { "door.no": {
      ask: AskId;
    } }
  | { "door.help": {
      target?: string;
    } }
  | { give: {
      ask: AskId;
    } }
  | { opinion: {
      ask: AskId;
    } }
  | { visual: {
      card: CardId;
      off?: boolean;
    } }
  | { "memory.read": {
      memory: string;
      name: string;
    } }
  | { "memory.search": {
      words: string;
      full?: boolean;
    } }
  | { "memory.write": {
      memory: string;
      name: string;
      description: string;
      text: string;
      new?: boolean;
    } }
  | { "memory.delete": {
      memory: string;
      name: string;
    } }
  | { "memory.stats": {
      memory?: string;
      full?: boolean;
    } }
  | { "notes.add": {
      kind: NewNote;
      text: string;
      file?: TextList;
      title?: string;
      line?: number;
      why?: string;
      project?: ProjectId;
    } }
  | { notes: {
      project: ProjectId;
    } }
  | { "notes.delete": {
      project: ProjectId;
      ids: Array<string>;
    } }
  | { "orchestrator.review": {
      section: ReviewSection;
      target: string;
    } }
  | { "room.open": RoomOpen }
  | { "room.list": Record<string, never> }
  | { "room.show": RoomShow }
  | { "room.draft": RoomDraft }
  | { "room.reading": RoomReading }
  | { "room.send": RoomSend }
  | { "room.decide": RoomDecide }
  | { "room.point": RoomPoint }
  | { "room.take": RoomTake }
  | { "room.reply": RoomReply }
  | { "room.end": RoomEnd };

export type CommandView = {
  text: string;
  cut?: boolean;
};

export type ComposerAction =
  | { action: "help" } & {
      commands: Array<[string, string]>;
    }
  | { action: "open" } & {
      card: string;
    }
  | { action: "usage" };

export type ComposerDraft = {
  context: Context;
  text: string;
  images: Array<string>;
  now: boolean;
};

export type ComposerRequest = {
  id: number;
  composer: ComposerDraft;
};

export type ConfigChange = {
  section: string;
  project: string | null;
  fields: Record<string, FieldChange>;
};

export type ConfigField = {
  key: string;
  value: ConfigValue | null;
  default: ConfigValue | null;
};

export type ConfigSection = {
  section: string;
  project: string | null;
  fields: Array<ConfigField>;
};

export type ConfigValue =
  | { text: string }
  | { entries: Array<string> };

export type ConfigView = {
  sections: Array<ConfigSection>;
  stale: boolean;
};

export type Context = {
  place: string;
  card: string | null;
  to: string;
  ask?: AskId;
};

export type ContextView = {
  agent: AgentKey;
  used: number;
  window: number | null;
  model: string | null;
};

export type DayBurn = {
  day_ms: number;
  cents: number;
  unknown: boolean;
  landed: number;
};

export type Deliverable = {
  name: string;
  intent?: string;
  difficulty?: Difficulty;
  approved?: ApprovedPlan;
  tasks: Array<string>;
  current: number;
  handoff?: string;
};

export type DeliverableView = {
  done: number;
} & Deliverable;

export type Delivery =
  | "queued"
  | "now";

export type Detail = {
  id: string;
  kind: DetailKind;
  text: string;
  cut?: boolean;
  sub?: boolean;
};

export type DetailKind =
  | "text"
  | "thinking";

export type Difficulty = string;

export type Doing =
  | { is: "working" } & {
      step: string;
    }
  | { is: "waiting-on-you" }
  | { is: "error" } & {
      words: string;
    }
  | { is: "idle" };

export type DoorCommand = {
  via: string;
  argv: Array<string>;
};

export type Effort =
  | "low"
  | "medium"
  | "high"
  | "xhigh"
  | "max";

export type ErrorBody = {
  code: ErrorCode;
  message: string;
};

export type ErrorCode =
  | "invalid"
  | "refused"
  | "buzz"
  | "leak"
  | "internals"
  | "recovering"
  | "reloading"
  | "replaced"
  | "too_large";

export type Fact =
  | { fact: "head" } & {
      head: string;
    }
  | { fact: "join-owed" } & {
      base: string;
      tip: string;
      asked: boolean;
    }
  | { fact: "base-ahead" } & {
      base: string;
      commits: number;
    }
  | { fact: "overlap" } & {
      card: CardId;
      files: number;
    }
  | { fact: "mode" } & {
      mode: Mode;
    }
  | { fact: "run" } & {
      run: number;
    }
  | { fact: "carries" } & {
      cards: Array<CardId>;
    };

export type FailureRate = {
  turns: number;
  calls: number;
  failed: number;
  percent: number | null;
};

export type Fault =
  | "none"
  | "foreman"
  | "builder"
  | "review";

export type FieldChange = {
  read: ConfigValue;
  value: ConfigValue;
};

export type FileRow = {
  name: string;
  description: string;
  reads: number;
  last_read_ms: number | null;
};

export type Finding = {
  file: string;
  line: number;
  summary: string;
  proof: string;
};

export type FindingRow = {
  group: QualityGroup;
  lens: string;
  counts: Precision;
};

export type FindingState =
  | "open"
  | "resolved"
  | "declined"
  | "dropped";

export type FindingView = {
  n: number;
  round: number;
  by: string;
  file: string;
  line: number;
  summary: string;
  state: FindingState;
  proof?: string;
};

export type FirstPass = {
  verified: number;
  first_pass: number;
  first_pass_percent: number | null;
  landed: number;
  median_rounds: number | null;
};

export type FoldedReview = {
  card: CardId;
  round: number;
  foreman?: AgentRow;
  reviewers: Array<AgentRow>;
  others?: Array<AgentRow>;
};

export type Frame =
  | HelloLine
  | {
      event: WatchEvent;
    }
  | Answer;

export type HandView = {
  seq: number;
  message_place: PlaceId;
  headline: string;
  ask: AskId;
  place: PlaceId;
  card: CardId | null;
  role: Role | null;
  kind: AskKind;
  color: Color;
  words: string;
  raised_ms: number;
  offers: Array<Offer>;
  given?: boolean;
  unnotified?: boolean;
  design?: boolean;
  cold_at_ms?: number;
  decisions?: Array<string>;
  choices?: Choices;
  brief?: BriefView;
  door?: DoorCommand;
};

export type HandoffFile = {
  path: string;
  bytes: number;
};

export type Hello = {
  build: string;
  dirty: boolean;
  protocol: number;
  state_version: number | null;
  home: string;
};

export type HelloLine = {
  hello: Hello;
};

export type HistoryAnswer = {
  history: HistoryPage;
};

export type HistoryPage = {
  place: PlaceId;
  messages: Array<MessageView>;
  earlier: number;
  turns?: Array<ChatTurn>;
};

export type ImageView = {
  path: string;
  url?: string;
};

export type Intent =
  | "request"
  | "response"
  | "update";

export type JobId = string;

export type LastView = {
  date: string;
  ended_ms: number;
  commits: number | null;
};

export type LimitView = {
  cli: Cli;
  account: Account | null;
  bucket: string;
  window: string;
  name: string;
  percent: number | null;
  resets_at: number | null;
  reached: boolean;
  seen_ms: number;
  length_ms: number | null;
  source: string;
  age_ms: number;
  unknown: string | null;
};

export type LineKind =
  | "marker"
  | "engine"
  | "operator"
  | "agent";

export type ListStep = {
  id: string;
  words: string;
  status: StepStatus;
};

export type LiveMarks = {
  light: Color | null;
  stage: string;
  working: Array<Role>;
  progress: number;
  slot?: SlotState;
};

export type LiveRow = {
  name: string;
  topic?: string;
  words: string;
  working?: boolean;
  under?: boolean;
  seat?: boolean;
  start_ms?: number;
  end_ms?: number;
  progress?: SuiteProgress;
};

export type LookbackRead =
  | "pulse"
  | "deep-sweep";

export type Master =
  | { is: "unknown" }
  | { is: "equal" }
  | { is: "ahead" } & {
      commits: number;
    };

export type MemoryView = {
  tally: Tally;
  reviewed: string | null;
  files: Array<FileRow>;
};

export type MergeQueue = {
  base: string;
  slot: [BoardRow, string] | null;
  waiting: Array<[BoardRow, number]>;
  in_line: number;
};

export type MessageView = {
  pending?: boolean;
  seq: number;
  time_ms: number;
  from: Author;
  to: string | null;
  kind: LineKind;
  intent?: Intent;
  headline: string;
  text: string;
  cut: boolean;
  number: number | null;
  hand: ReplyHand | null;
  findings: Array<Finding>;
  images?: Array<ImageView>;
  open_ask?: AskId;
  choice?: number;
};

export type MessagesView = {
  place: PlaceId;
  revision: number;
  messages: Array<MessageView>;
  earlier: number;
  pinned?: Array<MessageView>;
};

export type Mode =
  | "full"
  | "light"
  | "report"
  | "review";

export type ModelCache = {
  cli: string;
  model: string;
  cache_hit_percent?: number;
};

export type ModelChoice = {
  cli: Cli;
  model: string;
  label: string;
};

export type NewNote =
  | "feedback"
  | "lesson"
  | "smell"
  | "proposal";

export type Note = {
  id: number;
  project: ProjectId | null;
  card: CardId | null;
  seat: AgentKey | null;
  time: number;
} & NoteWhat;

export type NoteWhat =
  | { kind: "survey" } & {
      from: string;
      text: string;
    }
  | { kind: "smell" } & {
      file: string;
      line: number;
      what: string;
      why: string;
    }
  | { kind: "feedback" } & {
      text: string;
    }
  | { kind: "lesson" } & {
      text: string;
    }
  | { kind: "proposal" } & {
      title: string;
      text: string;
      files: Array<string>;
    }
  | { kind: "handoff" } & {
      run: number;
      dir: string;
      files: Array<HandoffFile>;
      skipped: Array<string>;
    };

export type Offer = {
  label: string;
  command: Command;
};

export type OverviewDeliverable = {
  n: number;
  pick?: SessionPick;
};

export type OverviewStage = {
  kind: OverviewStageKind;
  label: string;
  at: OverviewStageAt;
  start_ms: number;
  end_ms?: number;
  summary?: string;
  round?: RoundView;
  deliverable?: OverviewDeliverable;
  seats?: Array<AgentKey>;
};

export type OverviewStageAt =
  | "passed"
  | "failed"
  | "base-moved"
  | "closed"
  | "current"
  | "to-come";

export type OverviewStageKind =
  | "spec"
  | "build"
  | "verify"
  | "land"
  | "report"
  | "review"
  | "deliverable"
  | "fix";

export type OverviewView = {
  stages: Array<OverviewStage>;
  live?: Array<LiveRow>;
};

export type Phase =
  | { is: "ready" }
  | { is: "recovering" } & {
      doing: string;
    }
  | { is: "reloading" } & {
      short: string;
    };

export type Pick =
  | number
  | string;

export type PinLine = {
  pin: string | null;
  master: Master;
  ready: boolean;
  update?: Update;
};

export type PlaceId = string;

export type PlaceKind =
  | { is: "main" }
  | { is: "card" } & {
      card: CardId;
    }
  | { is: "spec" } & {
      card: CardId;
    }
  | { is: "challenge" } & {
      card: CardId;
    }
  | { is: "dm" } & {
      card: CardId;
      role: Role;
    }
  | { is: "child" } & {
      card: CardId;
      role?: Role;
      agent: AgentKey;
    }
  | { is: "other" };

export type PlaceView = {
  unread?: Array<[number, boolean]>;
  decisions?: Array<string>;
  start?: StartDefaults;
  place: PlaceId;
  kind: PlaceKind;
  revision: number;
  card: CardHeader | null;
  agents: Array<AgentRow>;
  messages: Array<MessageView>;
  earlier: number;
  turns?: Array<ChatTurn>;
  pinned?: Array<MessageView>;
  offers: Array<Offer>;
  input_to: string;
  plan?: PlanView;
  notes?: Array<string>;
  sessions?: Array<AgentRow>;
  lists?: Array<AgentList>;
  summaries?: Array<Summary>;
  review?: FoldedReview;
  triage?: TriageView;
  overview?: OverviewView;
};

export type PlanView = {
  current: number;
  deliverables: Array<DeliverableView>;
};

export type PoolView = {
  id: string;
  name: string;
  stance?: Stance;
  until_ms?: number;
  reset_ms?: number;
  early_reset_ms?: number;
  feed_reset?: ResetEntry;
  can_reset: boolean;
  unread: boolean;
  auth?: ClaudeAuth;
  vibe_auth?: VibeAuth;
  vibe_budget?: VibeBudgetView;
  vibe_issue?: string;
};

export type Precision = {
  findings: number;
  fixed: number;
  declined: number;
  covered: number;
  stalled: number;
  fixed_percent: number | null;
  declined_percent: number | null;
  stalemate_percent: number | null;
};

export type PreviewControl = {
  on: boolean;
  url: string;
  enabled: boolean;
};

export type ProjectId = string;

export type ProjectNotes = {
  project: ProjectId;
  notes: Array<Note>;
};

export type ProjectView = {
  project: ProjectId;
  rows: Array<ReadView>;
};

export type Quality = {
  since_ms: number;
  builders: Array<BuilderRow>;
  findings: Array<FindingRow>;
  spend: Array<SpendRow>;
  tools: Array<ToolRow>;
};

export type QualityAnswer = {
  quality: Quality;
  leaderboard: QualityLeaderboard;
  projects: Array<string>;
};

export type QualityGroup = {
  project: string;
  role: string;
  model: string;
  effort: string;
};

export type QualityInterval = {
  mean: number;
  low: number;
  high: number;
  weight: number;
};

export type QualityLeaderboard = {
  foremen: Array<RankedQuality>;
  builders: Array<RankedQuality>;
  reviewers: Array<ReviewerRanking>;
  picks: Array<QualityPick>;
};

export type QualityPick = {
  seq: number;
  time_ms: number;
  agent: string;
  mode: string;
  pick: Arm | null;
  launched: Arm | null;
};

export type QualitySpend = {
  cards: number;
  average_dollars: number;
  unknown: boolean;
};

export type Ram = {
  used_mib: number;
  total_mib: number;
};

export type RankedQuality = {
  arm: Arm;
  rate: QualityInterval;
};

export type RankedReviewer = {
  arm: Arm;
  catch_rate: QualityInterval;
  precision: QualityInterval;
};

export type ReadPoint = {
  seq: number;
  step: number;
};

export type ReadView = {
  mode: Trigger;
  read: LookbackRead;
  last: LastView | null;
  unfinished_ms?: number;
  running: CardId | null;
  auto?: AutoView;
};

export type RecentBurn = {
  since_ms: number;
  total_cents: number;
  unknown: boolean;
  roles: Array<RoleBurn>;
  ended_cards: number;
  average_cents?: number;
  cache_by_model: Array<ModelCache>;
  cards_left?: CardsLeft;
  daily?: Array<DayBurn>;
};

export type ReplyHand = {
  color: Color;
  headline: string;
  message: string;
  ask: boolean;
  design?: boolean;
  withdraw_ask?: boolean;
  images?: Array<string>;
  options?: Array<string>;
  pick?: number;
  reason?: string;
  changes?: Array<string>;
  code_shape?: Array<string>;
};

export type Request = {
  id: number;
  cmd: unknown;
  as?: string;
};

export type ResetEntry = {
  at_ms: number;
  note?: string;
  url?: string;
};

export type Resources = {
  cpu_percent: number | null;
  ram: Ram | null;
};

export type ReviewSection =
  | "memories"
  | "notes";

export type ReviewerCounts = {
  reported: number;
  kept?: number;
};

export type ReviewerRanking = {
  lens: string | null;
  rows: Array<RankedReviewer>;
};

export type Risk =
  | "money"
  | "permissions"
  | "schema"
  | "security";

export type Role =
  | "builder"
  | "foreman"
  | "reviewer"
  | "researcher";

export type RoleBurn = {
  role: string;
  cents: number;
  unknown: boolean;
};

export type RoomDecide = {
  room: string;
  decision: string;
  text: string;
  point?: string;
  message?: string;
  project?: ProjectId;
  source?: RoomSource;
};

export type RoomDraft = {
  room: string;
  base: number;
  text: string;
  point?: string;
  selection?: RoomSelection;
  quotes?: Array<RoomQuote>;
  references?: Array<RoomReference>;
};

export type RoomEnd = {
  room: string;
  outcome: RoomOutcome;
  requests: Array<string>;
};

export type RoomList =
  | "messages"
  | "requests"
  | "points"
  | "decisions"
  | "entries"
  | "drafts";

export type RoomOpen = {
  room: string;
  title: string;
  projects: Array<ProjectId>;
};

export type RoomOutcome =
  | "completed"
  | "interrupted";

export type RoomPoint = {
  room: string;
  point: string;
  text: string;
  project?: ProjectId;
  source?: RoomSource;
};

export type RoomQuote = {
  message: string;
  text: string;
};

export type RoomReading = {
  room: string;
  message: string;
  offset: number;
  following?: boolean;
};

export type RoomReference = {
  project: ProjectId;
  card: CardId;
  finding?: number;
};

export type RoomReply = {
  room: string;
  message: string;
  text: string;
  requests?: Array<string>;
  entries?: Array<string>;
};

export type RoomRow = {
  place: PlaceId;
  kind: PlaceKind;
  light: Color | null;
  stage: string;
  paused: boolean;
  squares: Array<AgentLight>;
  topic?: string;
  under?: Under;
};

export type RoomSelection = {
  start: number;
  end: number;
  direction: SelectionDirection;
};

export type RoomSend = {
  room: string;
  message: string;
  text: string;
  draft?: number;
  point?: string;
  project?: ProjectId;
  quotes?: Array<RoomQuote>;
  references?: Array<RoomReference>;
};

export type RoomShow = {
  room: string;
  list?: RoomList;
  before?: number;
  after?: number;
  at?: number;
  count?: number;
};

export type RoomSource =
  | { is: "card" } & {
      card: CardId;
      finding?: number;
    }
  | { is: "ask" } & {
      ask: AskId;
    }
  | { is: "message" } & {
      place: PlaceId;
      seq: number;
    };

export type RoomTake = {
  room: string;
  request: string;
};

export type RoundView = {
  n: number;
  commit: string;
  verdict: string;
  findings: Array<FindingView>;
  reviewers?: Record<string, ReviewerCounts>;
};

export type Screen = {
  revision: number;
  now_ms: number;
  tz_offset_min: number;
  top: TopLine;
  rooms: Array<RoomRow>;
  hands: Array<HandView>;
  boards: Array<BoardView>;
  tunnels?: Array<TunnelView>;
  memories: Array<MemoryView>;
  notes?: Array<ProjectNotes>;
  projects?: Array<ProjectView>;
};

export type SeatCost = {
  agent: AgentKey;
  cost_cents: number;
  unknown: boolean;
  tokens: Tokens;
};

export type SelectionDirection =
  | "forward"
  | "backward"
  | "none";

export type Sender =
  | "operator"
  | { agent: AgentKey }
  | "engine"
  | { orchestrator: ProjectId }
  | "pa";

export type SessionPick = {
  label: string;
  effort: string;
  difficulty?: Difficulty;
};

export type Setting = {
  model: ModelChoice;
  effort: Effort;
  account?: AccountChoice;
};

export type Sha = string;

export type Share = {
  pool_id: string;
  cli: string;
  window: string;
  percent: number | null;
  reached: boolean;
  stale: boolean;
  reset_ms: number | null;
  length_ms?: number;
  early_reset_ms?: number;
  ends_percent: number | null;
  signed_out: boolean;
  read_ago: string | null;
};

export type SlotState =
  | "waiting"
  | "running";

export type SpendRow = {
  group: QualityGroup;
  spend: QualitySpend;
};

export type Stage =
  | "starting"
  | "brief"
  | "build"
  | "checks"
  | "review"
  | "second"
  | "ready"
  | "merging"
  | "report"
  | "done"
  | "closed";

export type StageAt =
  | "passed"
  | "current"
  | "to-come";

export type StageKind =
  | "spec"
  | "build"
  | "verify"
  | "land"
  | "report"
  | "review"
  | "done";

export type StageMark = {
  kind: StageKind;
  label: string;
  at: StageAt;
  runs: number;
  count?: string;
  sub?: string;
};

export type Stance =
  | "burn"
  | "save"
  | "skip";

export type StartDefaults = {
  visual: boolean;
  carries: Array<CardId>;
  modes: StartModes;
};

export type StartModes = {
  full: boolean;
  report: boolean;
};

export type StepStatus =
  | "pending"
  | "in-progress"
  | "completed"
  | "skipped"
  | "failed";

export type StepView = {
  id: string;
  words: string;
  failed: boolean;
  command?: CommandView;
  details?: Array<Detail>;
  start_ms?: number;
  end_ms?: number;
  thought_ms?: number;
};

export type SuiteProgress = {
  passed: number;
  failed: number;
  latest?: string;
};

export type Summary = {
  card: CardId;
  title: string;
  text: string;
};

export type Switch = {
  name: string;
  position: number;
  positions: Array<SwitchPosition>;
};

export type SwitchPosition = {
  label: string;
  command?: Command;
};

export type Tally = {
  memory: string;
  written: number;
  read: number;
  deleted: number;
  reviewed_ms: number | null;
  new_files?: Array<string>;
};

export type TextList =
  | string
  | Array<string>;

export type Times = {
  stages: Array<[string, number]>;
  waiting_on_you: number;
  paused: number;
};

export type Tokens = {
  input: number;
  cache_read: number;
  cache_write: number;
  output: number;
};

export type ToolRow = {
  group: QualityGroup;
  counts: FailureRate;
};

export type TopLine = {
  pin: PinLine;
  usage: Array<Share>;
  pools?: Array<PoolView>;
  phase: Phase;
  resources?: Resources;
};

export type TriageFindingView = {
  n: number;
  by: string;
  file: string;
  line: number;
  summary: string;
  proof: string;
};

export type TriageView = {
  ask: AskId;
  review: CardId;
  round: number;
  stalemate?: boolean;
  findings: Array<TriageFindingView>;
};

export type Trigger =
  | "manual"
  | "scheduled"
  | "auto";

export type TunnelStatus =
  | "closed"
  | "opening"
  | "open"
  | "closing"
  | { failed: string }
  | { dropped: string };

export type TunnelView = {
  name: string;
  url: string | null;
  status: TunnelStatus;
};

export type TurnView = {
  job: JobId;
  steps: Array<StepView>;
  read?: Array<ReadPoint>;
  after?: Array<Detail>;
  cut?: boolean;
  thought_ms?: number;
  thinking_since?: number;
  retry?: string;
};

export type Under = {
  project: string;
  card: CardId;
  review?: boolean;
  detail?: string;
  mode?: Mode;
};

export type Update =
  | { is: "preparing" } & {
      short: string;
    }
  | { is: "build-failed" } & {
      short: string;
      retry: Command;
    }
  | { is: "not-pinned" } & {
      short: string;
      retry: Command;
    };

export type UsageAnswer = {
  usage: UsageView;
};

export type UsageView = {
  by_pool: Array<string>;
  pools: Array<PoolView>;
  limits: Array<LimitView>;
  contexts: Array<ContextView>;
  recent_burn: RecentBurn;
};

export type VibeAuth =
  | "ready"
  | "missing"
  | "expired"
  | "unavailable"
  | "not-pro"
  | "payg-blocked"
  | "identity-changed";

export type VibeBudgetView = {
  amount: number;
  currency?: string;
  points_per_dollar?: number;
};

export type WatchEvent =
  | { screen: Screen }
  | { view: WatchedPlace };

export type WatchedPlace =
  | PlaceView
  | MessagesView;
