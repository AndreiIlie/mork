import { useState, type ReactNode } from "react";
import type { Editor } from "../config";
import { EffortRow, VENDOR, VendorRow } from "../SeatModel";
import type { ConfigField, ModelChoice, PickModel } from "../types";
import { Button } from "../ui/Button";
import { List, Row } from "../ui/List";
import { Section, Withheld } from "./Fields";

const listNames: Record<string, [string, string]> = {
  researcher: ["Researchers", "What a foreman may give a researcher."],
  "reviewer.inside": ["Reviewers, our work", "What a review foreman may give a reviewer of our own cards."],
  "reviewer.outside": ["Reviewers, outside work", "The same, for colleagues' pull requests and branches."],
};

function sameModel(a: Pick<ModelChoice, "cli" | "model">, b: Pick<ModelChoice, "cli" | "model">) {
  return a.cli === b.cli && a.model === b.model;
}

function Panel({ children, top = true }: { children: ReactNode; top?: boolean }) {
  return <div className={(top ? "border-t border-gray-400 " : "") + "bg-background-200 py-3 pl-[calc(var(--spacing-edge)+24px)] pr-edge"}>
    <div className="flex flex-col gap-2">{children}</div></div>;
}

function Models({ choices, lit, select }: {
  choices: PickModel[]; lit: ModelChoice | null; select: (pick: PickModel) => void;
}) {
  return <>{[...new Set(choices.map(c => c.cli))].map(cli =>
    <VendorRow key={cli} cli={cli} choices={choices.filter(c => c.cli === cli)} lit={lit} fresh={false} disabled={false}
      onPick={c => { const model = choices.find(m => sameModel(m, c)); if (model) select(model); }} />)}</>;
}

function PickRows({ editor, field, open, toggle }: { editor: Editor; field: ConfigField; open: boolean; toggle: () => void }) {
  const v = editor.value(field.key);
  const picks = v && "picks" in v ? v.picks : null;
  const [title, words] = listNames[field.key];
  const edit = (picks: PickModel[]) => editor.edit(field.key, { picks }, title);
  const remaining = field.offers.filter(m => !picks?.some(p => sameModel(m, p)));
  return <div className="mb-4">
    <div className="mb-2 flex min-h-control flex-wrap items-center gap-x-3 gap-y-1">
      <h3 className="text-label-14 text-gray-1000">{title}</h3>
      <span className="text-label-12 text-gray-700">{words}</span>
      <span className="ml-auto">{picks ? <Button tier="secondary" size="sm" pressed={open}
        disabled={!remaining.length} onClick={toggle}>Add model</Button> : <Withheld />}</span>
    </div>
    {picks && <List>
      {open && <Panel top={false}><Models choices={remaining} lit={null} select={m => {
        edit([...picks, { ...m, efforts: m.efforts.includes("high") ? ["high"] : m.efforts.slice(0, 1) }]); toggle();
      }} /></Panel>}
      {!picks.length && <Row><span className="text-label-12 text-gray-700">None listed: nothing may be chosen here.</span></Row>}
      {picks.map((pick, index) => {
        const offered = field.offers.find(m => sameModel(m, pick))?.efforts ?? [];
        const efforts = [...new Set([...offered, ...pick.efforts])];
        return <Row key={index} actions={<>
          <EffortRow caption={false} efforts={efforts} selected={pick.efforts} onPick={e => edit(picks.map((p, i) =>
            i === index ? { ...p, efforts: p.efforts.includes(e) ? p.efforts.filter(x => x !== e) : [...p.efforts, e] } : p))} />
          <Button tier="ghost" size="sm" onClick={() => edit(picks.filter((_, i) => i !== index))}>Remove</Button>
        </>}>
          <span className="w-[56px] shrink-0 text-label-12 text-gray-700">{VENDOR[pick.cli] ?? pick.cli}</span>
          <span className="text-label-14 text-gray-1000">{pick.label}</span>
        </Row>;
      })}
    </List>}
  </div>;
}

export function SeatSettings({ editor }: { editor: Editor }) {
  const [open, setOpen] = useState("");
  const rows = editor.section.fields.map(field => <PickRows key={field.key} editor={editor} field={field}
    open={open === field.key} toggle={() => setOpen(open === field.key ? "" : field.key)} />);
  return <Section editor={editor} title="Model picks"
    note="what may be chosen for a child seat, and at which efforts">
    {rows}
  </Section>;
}
