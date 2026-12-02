import { useState } from "react";
import { useConfig, useConfigSection } from "../config";
import { RefusalLine, useHandOffers } from "../offers";
import type { ConfigSection, TunnelView } from "../types";
import { Button } from "../ui/Button";
import { Dot } from "../ui/Dot";
import { List, Row } from "../ui/List";
import { Segmented } from "../ui/Segmented";
import { ConfigState, locked, type Config } from "./ConfigTabs";
import { Field, Withheld } from "./Fields";
import { SettingsPage } from "./Page";

const fields = [["name", "Name"], ["alias", "SSH alias"], ["port", "Local port"], ["remote_port", "Remote port"], ["url", "Browser URL"]] as const;
const colors = { closed: "grey", opening: "yellow", open: "green", closing: "grey", failed: "red", dropped: "red" } as const;

interface EditProps {
  tunnel: TunnelView;
  config: Config;
  live: boolean;
}

function TunnelEdit({ name, tunnel, config, live, section, close }: {
  name: string; tunnel?: TunnelView; config: Config; live: boolean; section: ConfigSection; close: () => void;
}) {
  const editor = useConfigSection(section, config.refresh);
  const auto = editor.value("auto_open");
  const connectionEdited = ["port", "remote_port", "alias"].some(key => {
    const saved = editor.fields.get(key)?.value;
    const value = editor.value(key);
    return saved && value && "text" in saved && "text" in value && saved.text !== value.text;
  });
  return <form className="border-t border-gray-400 bg-background-200 px-edge py-3"
    onSubmit={async event => { event.preventDefault(); if (tunnel && !locked(config, live) && editor.dirty && await editor.save()) close(); }}>
    <fieldset disabled={locked(config, live) || editor.busy} className="min-w-0 space-y-3">
      {fields.map(([key, label]) => <label key={key} className="flex max-w-[560px] flex-wrap items-center gap-x-3 gap-y-1">
        <span className="w-[116px] text-label-13 text-gray-900">{label}</span>
        <Field editor={editor} name={key} label={label} width={key === "port" || key === "remote_port" ? "sm" : "fill"} />
      </label>)}
      <div className="flex items-center gap-3"><span className="w-[116px] text-label-13 text-gray-900">Auto-open on boot</span>
        {auto && "text" in auto ? <Segmented compact options={["Off", "On"] as const} value={auto.text === "true" ? "On" : "Off"}
          onChange={choice => editor.edit("auto_open", {text: String(choice === "On")}, "Auto-open on boot")} /> : <Withheld />}
      </div>
      {connectionEdited && (tunnel?.status === "open" || tunnel?.status === "opening") &&
        <p className="text-label-12 text-gray-900">Saving reconnects {tunnel.name} and interrupts its current connections.</p>}
      {!tunnel && <RefusalLine refusal={`This draft no longer matches the tunnel named ${name}. Your edits are kept here.`} className="mt-1" />}
      <RefusalLine refusal={editor.refusal || null} className="mt-1" />
      <div className="flex items-center gap-2">
        <Button tier="primary" size="sm" type="submit" disabled={!editor.dirty || !tunnel}>Save</Button>
        <Button tier="ghost" size="sm" onClick={close}>Discard</Button>
      </div>
    </fieldset>
  </form>;
}

function TunnelRow({ tunnel, config, live, editing, edit }: EditProps & { editing: boolean; edit: () => void }) {
  const offers = useHandOffers();
  const {name, status, url} = tunnel;
  const flag = typeof status === "string" ? status : "failed" in status ? "failed" : "dropped";
  const error = typeof status === "string" ? null : "failed" in status ? status.failed : status.dropped;
  const disabled = !live || !!offers.pending.tunnel || flag === "closing";
  const action = (label: string, open: boolean) => <Button tier="secondary" size="sm" disabled={disabled}
    aria-label={label + " " + name} onClick={() => offers.press("tunnel", {label, command: {tunnel: {name, open}}})}>{label}</Button>;
  return <Row actions={<div className="flex flex-wrap items-center justify-end gap-2">
    <Button tier="ghost" size="sm" pressed={editing} disabled={locked(config, live)} onClick={edit} aria-label={"Edit " + name}>Edit</Button>
    {error !== null && action("Retry", true)}
    {flag === "closed" ? action("Open", true) : action("Close", false)}
  </div>}>
    <div className="min-w-0 flex-1">
      <div className="flex flex-wrap items-center gap-x-3 gap-y-1">
        <span className="break-all font-medium">{name}</span>
        <span className="flex items-center gap-1.5 font-mono text-label-12 text-gray-900"><Dot color={colors[flag]} />{flag[0].toUpperCase() + flag.slice(1)}</span>
      </div>
      <div className="mt-1 break-all font-mono text-label-12">{url && live && flag === "open" ?
        <a href={url} target="_blank" rel="noreferrer" className="text-gray-1000 underline decoration-gray-500 underline-offset-2 hover:decoration-gray-1000">{url}</a> :
        <span className="text-gray-700">{url ?? "URL withheld"}</span>}</div>
      <RefusalLine refusal={error} className="mt-1 break-words" />
      <RefusalLine refusal={offers.refusals.tunnel ?? null} className="mt-1 break-words" />
    </div>
  </Row>;
}

export function Tunnels({ tunnels, live }: { tunnels: TunnelView[]; live: boolean }) {
  const config = useConfig(live);
  const [editors, setEditors] = useState(new Map<string, ConfigSection>());
  const rows = new Map(tunnels.map(tunnel => [tunnel.tunnel_id, tunnel]));
  const ids = [...rows.keys(), ...Array.from(editors.keys()).filter(id => !rows.has(id))];
  async function edit(id: string) {
    const view = await config.refresh().catch(() => null);
    const section = view?.sections.find(s => s.tunnel_id === id);
    if (section) setEditors(current => new Map(current).set(id, section));
  }
  function close(id: string) {
    setEditors(current => {
      const next = new Map(current);
      next.delete(id);
      return next;
    });
  }
  return <SettingsPage title="Tunnels" words="SSH web forwards configured in mork.toml.">
    <ConfigState config={config} live={live} />
    {ids.length ? <List>{ids.map(id => {
      const tunnel = rows.get(id);
      const opened = editors.get(id);
      const section = opened && (config.view?.sections.find(s => s.tunnel_id === id) ?? opened);
      return <div key={id}>
        {tunnel && <TunnelRow tunnel={tunnel} live={live} config={config} editing={!!opened} edit={() => void edit(id)} />}
        {section && <TunnelEdit name={section.section.slice("tunnel.".length)} tunnel={tunnel} section={section} config={config} live={live} close={() => close(id)} />}
      </div>;
    })}</List> :
      <p className="text-label-13 text-gray-700">No configured tunnels.</p>}
  </SettingsPage>;
}
