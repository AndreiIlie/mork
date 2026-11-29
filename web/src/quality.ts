import { useEffect, useState } from "react";
import { requestCommand } from "./bridge";
import type { QualityAnswer } from "./types";

export function useQuality(live: boolean) {
  const [picked, setPicked] = useState<string>();
  const [snapshot, setSnapshot] = useState<{ project: string; data: QualityAnswer } | null>(null);
  const [failure, setFailure] = useState<{ project: string; error: string } | null>(null);
  const projects = snapshot?.data.projects ?? [];
  const project = picked ?? projects[0] ?? "";

  useEffect(() => {
    if (!live) return;
    let active = true;
    let pending = false;
    async function load() {
      if (pending) return;
      pending = true;
      try {
        const raw = (await requestCommand({ quality: project === "" ? {} : { project } })) as QualityAnswer | null;
        if (!raw?.quality || !raw.leaderboard) throw new Error("Quality returned no figures.");
        if (active) {
          setSnapshot({ project, data: raw });
          setFailure(null);
        }
      } catch (e) {
        if (active) setFailure({ project, error: e instanceof Error ? e.message : String(e) });
      } finally {
        pending = false;
      }
    }
    void load();
    const timer = window.setInterval(load, 60_000);
    return () => {
      active = false;
      window.clearInterval(timer);
    };
  }, [live, project]);

  return {
    data: snapshot?.project === project ? snapshot.data : null,
    error: failure?.project === project ? failure.error : null,
    projects: project !== "" && !projects.includes(project) ? [...projects, project] : projects,
    project,
    setPicked,
  };
}
