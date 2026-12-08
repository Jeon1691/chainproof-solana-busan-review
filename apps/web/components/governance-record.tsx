"use client";

import {useEffect, useState} from "react";
import {api, DEMO, projectBase, type ProjectSnapshot} from "@/lib/model";
import {UpgradeGovernance} from "./upgrade-governance";

export function GovernanceRecord() {
  const [snapshot, setSnapshot] = useState<ProjectSnapshot>();
  const [error, setError] = useState(false);
  const [refresh, setRefresh] = useState(0);
  useEffect(() => {
    const controller = new AbortController();
    const load = async () => {
      try {
        const snapshot = await api<ProjectSnapshot>(`${projectBase(DEMO.projectId)}/snapshot?mode=live`, {signal: controller.signal});
        setSnapshot(snapshot);
        setError(false);
      } catch {
        if (!controller.signal.aborted) setError(true);
      }
    };
    void load();
    const interval = window.setInterval(load, 30_000);
    return () => {controller.abort(); window.clearInterval(interval);};
  }, [refresh]);
  return <>
    {snapshot && <article className="evidence-sheet" aria-label="업그레이드 거버넌스 구성"><UpgradeGovernance snapshot={snapshot} showProposals/></article>}
    {error ? <div role="status"><p>Devnet 구성을 다시 읽어 주세요.</p><button className="button" type="button" onClick={() => setRefresh(count => count + 1)}>다시 읽기</button></div>
      : !snapshot && <p role="status">Devnet 구성을 읽는 중입니다.</p>}
  </>;
}
