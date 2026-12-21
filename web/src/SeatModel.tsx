import { Fragment, useEffect, useRef, useState } from "react";
import { sendCommand } from "./bridge";
import { agentSeatName, modelTakesEffort, settingWords } from "./format";
import { RefusalLine } from "./offers";
import type { AccountChoice, AgentRow, ModelChoice, Setting } from "./types";

const VENDOR: Record<string, string> = { claude: "Claude", codex: "Codex", agy: "agy", vibe: "Vibe" };
const SEGMENTS = "inline-flex flex-wrap divide-x divide-gray-400 border border-gray-400";
const LEFT = "w-[64px] shrink-0 text-label-12 text-gray-700";

function Segment({
  on,
  label,
  disabled,
  onPick,
}: {
  on: boolean;
  label: string;
  disabled: boolean;
  onPick: () => void;
}) {
  return (
    <button
      type="button"
      aria-pressed={on}
      disabled={disabled}
      onClick={onPick}
      className={`h-[calc(var(--spacing-control)-2px)] cursor-pointer whitespace-nowrap px-3 text-label-13 transition-colors disabled:cursor-not-allowed disabled:opacity-50 ${
        on ? "bg-gray-100 text-gray-1000" : "text-gray-900 hover:text-gray-1000"
      }`}
    >
      {label}
    </button>
  );
}

function useEscape(active: boolean, onEscape: () => void) {
  useEffect(() => {
    if (!active) return;
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === "Escape") onEscape();
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [active, onEscape]);
}

function usePickSender(agent: string | null, live: boolean, onClearDraft: () => void) {
  const [sending, setSending] = useState(false);
  const [refusal, setRefusal] = useState<string | null>(null);
  const agentRef = useRef<string | null>(agent);

  useEffect(() => {
    agentRef.current = agent;
  }, [agent]);

  const sendPick = (command: unknown, clearDraft: boolean) => {
    if (!live || sending || agent === null) return;
    const target = agent;
    setSending(true);
    setRefusal(null);
    sendCommand(command)
      .then(() => {
        if (clearDraft && agentRef.current === target) onClearDraft();
      })
      .catch((e: unknown) => {
        if (agentRef.current === target) setRefusal(e instanceof Error ? e.message : String(e));
      })
      .finally(() => setSending(false));
  };

  return { sending, refusal, setRefusal, sendPick };
}

// A pick being put together: its model, then an account or an effort when the model needs one first.
interface Draft {
  model: ModelChoice;
  account: string | null;
  effort: string | null;
}

export function eligibleAccounts(model: ModelChoice | null, accounts: AccountChoice[]): AccountChoice[] {
  return model?.cli === "claude" ? accounts.filter((a) => !a.exclude_models.includes(model.model)) : [];
}

export function visibleModels(seat: Pick<AgentRow, "choices"> | undefined, accounts: AccountChoice[]): ModelChoice[] {
  return (seat?.choices ?? []).filter((c) => c.cli !== "claude" || eligibleAccounts(c, accounts).length > 0);
}

// An incompatible current account requires an explicit switch, even when only one other account allows the model.
export function draftAccount(d: Draft, next: Setting | undefined, accounts: AccountChoice[]): string | null {
  const eligible = eligibleAccounts(d.model, accounts);
  const current = next?.account?.name;
  const requested = d.account ?? accounts.find((a) => a.name === current)?.name;
  if (requested !== undefined) return eligible.find((a) => a.name === requested)?.name ?? null;
  return eligible.length === 1 ? eligible[0].name : null;
}

function missingOf(d: Draft, next: Setting | undefined, accounts: AccountChoice[]): "account" | "effort" | null {
  if (d.model.cli === "claude" && draftAccount(d, next, accounts) === null) return "account";
  const fits = next !== undefined && modelTakesEffort(d.model.cli, d.model.model, next.effort);
  return d.effort === null && !fits ? "effort" : null;
}

/** State and `pick` command handling for the dock's folded model, account and effort strip. */
export function useSeatModel(seat: AgentRow | undefined, live: boolean) {
  const agent = seat?.agent ?? null;
  const [prevAgent, setPrevAgent] = useState<string | null>(agent);
  const [open, setOpen] = useState(false);
  const [savedDraft, setDraft] = useState<Draft | null>(null);
  const { sending, refusal, setRefusal, sendPick } = usePickSender(agent, live, () => setDraft(null));

  if (prevAgent !== agent) {
    setPrevAgent(agent);
    setOpen(false);
    setDraft(null);
    setRefusal(null);
  }

  useEscape(open, () => {
    setOpen(false);
    setDraft(null);
    setRefusal(null);
  });

  const toggle = () => {
    setOpen((v) => !v);
    setDraft(null);
    setRefusal(null);
  };
  const next = seat?.pending ?? seat?.setting;
  const accounts = seat?.accounts ?? [];
  const choices = visibleModels(seat, accounts);
  const draft = choices.some((c) => c.cli === savedDraft?.model.cli && c.model === savedDraft.model.model) ? savedDraft : null;
  const missing = draft === null ? null : missingOf(draft, next, accounts);

  // A complete pick is sent at once; one still missing its account or effort waits as the draft.
  const advance = (d: Draft, keep: boolean) => {
    if (seat === undefined) return;
    setRefusal(null);
    const complete = missingOf(d, next, accounts) === null;
    if (!complete || keep) setDraft(d);
    if (!complete) return;
    const body: Record<string, string> = { agent: seat.agent, model: d.model.model, cli: d.model.cli };
    if (d.account !== null) body.account = d.account;
    if (d.effort !== null) body.effort = d.effort;
    sendPick({ pick: body }, true);
  };
  const pickModel = (c: ModelChoice) => advance({ model: c, account: null, effort: null }, false);
  const pickAccount = (account: string) => {
    if (seat === undefined) return;
    if (draft !== null) advance({ ...draft, account }, true);
    else sendPick({ pick: { agent: seat.agent, account } }, false);
  };
  const pickEffort = (effort: string) => {
    if (seat === undefined) return;
    if (draft !== null) advance({ ...draft, effort }, true);
    else sendPick({ pick: { agent: seat.agent, effort } }, false);
  };

  return {
    seat, next, choices, accounts, open, toggle, draft, missing, sending, refusal, live, pickModel, pickAccount, pickEffort,
  };
}

export type SeatModelState = ReturnType<typeof useSeatModel>;

function VendorRow({
  cli,
  choices,
  lit,
  fresh,
  disabled,
  onPick,
}: {
  cli: string;
  choices: ModelChoice[];
  lit: Pick<ModelChoice, "cli" | "model"> | null;
  fresh: boolean;
  disabled: boolean;
  onPick: (c: ModelChoice) => void;
}) {
  return (
    <div className="flex flex-wrap items-center gap-3">
      <span className={LEFT}>{VENDOR[cli] ?? cli}</span>
      <div className={SEGMENTS}>
        {choices.map((c) => (
          <Segment
            key={`${c.cli}:${c.model}`}
            on={c.cli === lit?.cli && c.model === lit.model}
            label={c.label}
            disabled={disabled}
            onPick={() => onPick(c)}
          />
        ))}
      </div>
      {fresh && <span className="text-label-12 text-gray-700">starts a fresh session</span>}
    </div>
  );
}

function AccountRow({ accounts, lit, fresh, disabled, onPick }: {
  accounts: AccountChoice[]; lit: string | null; fresh: boolean; disabled: boolean; onPick: (name: string) => void;
}) {
  return (
    <div className="flex flex-wrap items-center gap-3">
      <span className={LEFT}>Account</span>
      <div className={SEGMENTS}>
        {accounts.map((a) => (
          <Segment key={a.name} on={a.name === lit} label={a.label} disabled={disabled} onPick={() => onPick(a.name)} />
        ))}
      </div>
      {fresh && <span className="text-label-12 text-gray-700">switching starts a fresh session</span>}
    </div>
  );
}

function sameSetting(a: Setting, b: Setting): boolean {
  return a.model.cli === b.model.cli && a.model.model === b.model.model && a.effort === b.effort && a.account?.name === b.account?.name;
}

function footWords(m: SeatModelState, runs: Setting | undefined): string {
  const { next, draft, missing } = m;
  if (missing === "account") return "Choose an account.";
  if (next === undefined || runs === undefined) return draft === null ? "Choose a model." : "Choose an effort.";
  if (draft !== null && missing === "effort") return `${draft.model.label} takes no ${next.effort}: choose an effort.`;
  const name = m.seat === undefined ? "" : agentSeatName(m.seat.agent);
  return sameSetting(runs, next)
    ? `${name} runs ${settingWords(runs)}. A change applies from its next turn.`
    : `${name} runs ${settingWords(runs)} now, and ${settingWords(next)} from its next turn.`;
}

function EffortRow<T extends string>({ efforts, selected, disabled, onPick }: {
  efforts: readonly T[]; selected: readonly string[]; disabled: boolean; onPick: (e: T) => void;
}) {
  return <div className="flex flex-wrap items-center gap-3">
    <span className={LEFT}>Effort</span>
    <div className={SEGMENTS}>{efforts.map(e => <Segment key={e} on={selected.includes(e)} label={e}
      disabled={disabled} onPick={() => onPick(e)} />)}</div>
  </div>;
}

/** Unfolded strip over the composer: segmented model rows per vendor, Claude's pools, valid efforts, and next-turn summary. */
export function SeatModelPanel({ m }: { m: SeatModelState }) {
  const { seat, next, choices, accounts, draft, missing } = m;
  if (!m.open || seat === undefined || choices.length === 0) return null;
  const runs = seat.setting ?? next;
  const clis = [...new Set(choices.map((c) => c.cli))].sort(
    (x, y) => Number(x !== runs?.model.cli) - Number(y !== runs?.model.cli),
  );
  const lit = draft?.model ?? next?.model ?? null;
  const eligible = eligibleAccounts(lit, accounts);
  const litAccount = draft === null ? (next?.account?.name ?? null) : draftAccount(draft, next, accounts);
  const efforts = (seat.efforts ?? []).filter((e) => lit !== null && modelTakesEffort(lit.cli, lit.model, e));
  const litEffort = draft === null ? next?.effort : (draft.effort ?? (missing === "effort" ? undefined : next?.effort));
  const disabled = !m.live || m.sending;

  return (
    <div className="border-t border-gray-400 px-gutter py-3">
      <div className="flex flex-col gap-2">
        {clis.map((cli) => (
          <Fragment key={cli}>
            <VendorRow
              cli={cli}
              choices={choices.filter((c) => c.cli === cli)}
              lit={lit}
              fresh={cli !== runs?.model.cli}
              disabled={disabled}
              onPick={m.pickModel}
            />
            {cli === "claude" && eligible.length > 0 && (
              <AccountRow
                accounts={eligible}
                lit={litAccount}
                fresh={runs?.model.cli === "claude" && eligible.some((a) => a.name !== runs.account?.name)}
                disabled={disabled}
                onPick={m.pickAccount}
              />
            )}
          </Fragment>
        ))}
        <EffortRow efforts={efforts} selected={litEffort === undefined ? [] : [litEffort]}
          disabled={disabled} onPick={m.pickEffort} />
      </div>
      <p className="mt-3 text-label-12 text-gray-900">{footWords(m, runs)}</p>
      <RefusalLine refusal={m.refusal} className="mt-2" />
    </div>
  );
}
