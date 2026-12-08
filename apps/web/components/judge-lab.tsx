"use client";

import {useEffect, useState} from "react";
import {Keypair} from "@solana/web3.js";
import {ArrowUpRight, Check, Circle, Clock3, RotateCcw, ShieldAlert, ShieldCheck} from "lucide-react";
import proofs from "../../../demo/fixtures/devnet-judge-proofs.json";
import {explorerLink, shortAddress} from "@/lib/model";

const scenarios = {
  payment: {label: "정상 설치비 지급", amount: 12_000, limit: 12_000, balance: 20_000, recipient: "설치업체"},
  limit: {label: "계측 한도 초과", amount: 500, limit: 0, balance: 5_000, recipient: "계측업체"},
  cancel: {label: "대기 중 감사 취소", amount: 100, limit: 0, balance: 5_000, recipient: "계측업체"},
  selfApproval: {label: "자기 결재", amount: 12_000, limit: 12_000, balance: 20_000, recipient: "설치업체"},
  allowlist: {label: "허용 목록 밖 수취인", amount: 1, limit: 12_000, balance: 20_000, recipient: "설치비 수취인으로 등록되지 않은 계정"},
  reuse: {label: "승인 재사용", amount: 12_000, limit: 12_000, balance: 20_000, recipient: "설치업체"},
};

type Scenario = keyof typeof scenarios;
type Stage = "ready" | "drafted" | "waiting" | "eligible" | "paid" | "rejected" | "cancelled";
const roles = ["기안자", "결재자", "집행자", "감사자"] as const;
type Role = typeof roles[number];

const stageNames: Record<Stage, string> = {
  ready: "기안 전", drafted: "기안됨", waiting: "결재됨 · 실행 대기", eligible: "실행 가능",
  paid: "지급 확정", rejected: "거부", cancelled: "감사자 취소",
};

const rejectMessages: Partial<Record<Scenario, string>> = {
  limit: "항목 한도 초과로 거부",
  selfApproval: "기안자 본인의 결재 거부",
  allowlist: "허용 목록 밖 수취인으로 기안 거부",
  reuse: "이미 사용한 승인으로 집행 거부",
};

const amount = (value: number) => new Intl.NumberFormat("ko-KR").format(value);

function DevnetProof({scenario}: {scenario: Scenario}) {
  const proof = proofs.scenarios[scenario];
  const href = explorerLink("tx", proof.signature, proofs.network);
  return <p className="judge-proof">
    <strong>실제 Devnet 증거</strong>
    <a className="text-button" href={href || undefined} target="_blank" rel="noreferrer">확정 거래 보기 <ArrowUpRight size={13} aria-hidden="true"/></a>
    <span>슬롯 <code>{proof.slot}</code>{proof.error == null ? " · 성공" : <> · 프로그램 오류 <code>{proof.error}</code></>}</span>
  </p>;
}

export function JudgeLab() {
  const [scenario, setScenario] = useState<Scenario>("payment");
  const [history, setHistory] = useState<Stage[]>(["ready"]);
  const [workspace, setWorkspace] = useState<{id: string; keys: Record<Role, string>}>();
  const [compared, setCompared] = useState(false);
  useEffect(() => {
    const keys = Object.fromEntries(roles.map(role => [role, Keypair.generate().publicKey.toBase58()])) as Record<Role, string>;
    setWorkspace({id: crypto.randomUUID().slice(0, 8), keys});
  }, []);
  const fixture = scenarios[scenario];
  const stage = history.at(-1)!;
  const paid = history.includes("paid") ? fixture.amount : 0;
  const status = (item: Stage) => item === "rejected" ? rejectMessages[scenario] || stageNames[item] : stageNames[item];
  function actor(item: Stage): Role | undefined {
    if (item === "eligible") return;
    if (item === "cancelled") return "감사자";
    if (item === "waiting") return "결재자";
    if (item === "drafted" || item === "ready" || (item === "rejected" && (scenario === "selfApproval" || scenario === "allowlist"))) return "기안자";
    return "집행자";
  }
  const action = stage === "ready" ? {label: "지급 기안", role: "기안자" as const, next: scenario === "allowlist" ? "rejected" : "drafted"}
    : stage === "drafted" ? {label: scenario === "selfApproval" ? "본인 키로 결재 시도" : "별도 결재", role: scenario === "selfApproval" ? "기안자" as const : "결재자" as const, next: scenario === "selfApproval" ? "rejected" : "waiting"}
    : stage === "waiting" && scenario !== "cancel" ? {label: "대기 슬롯 진행", role: undefined, next: "eligible"}
    : stage === "eligible" ? {label: "지급 집행", role: "집행자" as const, next: scenario === "limit" ? "rejected" : "paid"}
    : stage === "paid" && scenario === "reuse" ? {label: "같은 승인으로 다시 집행", role: "집행자" as const, next: "rejected"} : undefined;
  const currentRole = action?.role ?? (stage === "waiting" && scenario === "cancel" ? "감사자" : actor(stage));
  const actingRole = action && !action.role ? undefined : currentRole;
  const terminal = stage === "rejected" || stage === "cancelled" || stage === "paid" && scenario !== "reuse";
  const move = (next: Stage) => setHistory(current => [...current, next]);
  const keyLabel = (role: Role) => workspace && <code title={workspace.keys[role]}>{shortAddress(workspace.keys[role])}</code>;

  return <>
    <section className="panel judge-lab" aria-labelledby="comparison-heading">
      <div className="panel-header"><div><h2 id="comparison-heading">1. 단일 키 금고와 비교</h2><p>모의 금고 두 곳에 같은 단독 집행 요청을 보내 승인 규칙과 잔액을 비교하세요.</p></div></div>
      <div className="judge-lab-body">
        <div className="judge-comparison">
          <div><h3>단일 키 금고</h3><p>금고 소유자 1명이 승인하고 집행할 수 있습니다.</p><strong>{compared ? "0" : "20,000"} TEST-USD</strong>{compared && <p>단독 집행 승인 · 20,000 TEST-USD 출금</p>}</div>
          <div><h3>ChainProof 금고</h3><p>기안·결재·집행이 서로 다른 역할에 배정됩니다.</p><strong>20,000 TEST-USD</strong>{compared && <p>단독 집행 거부 · 별도 결재 기록 필요</p>}</div>
        </div>
        <div className="judge-links">
          <button className="button primary" type="button" onClick={() => setCompared(true)} disabled={!workspace || compared}><ShieldCheck size={16} aria-hidden="true"/> 키 하나가 탈취됐다면</button>
          {compared && <button className="button" type="button" onClick={() => setCompared(false)}>비교 초기화</button>}
        </div>
        {compared && <div aria-live="polite"><p className="judge-footnote">동일 지갑이 기안과 결재를 요청한 실제 Devnet 거부 사례입니다.</p><DevnetProof scenario="selfApproval"/></div>}
      </div>
    </section>
    <section className="panel judge-lab" aria-labelledby="practice-heading">
      <div className="panel-header">
        <div><h2 id="practice-heading">2. 사업 금고 실습</h2><p>브라우저에서 모의 거래를 진행합니다. 각 시나리오의 결과에서 실제 Devnet 증거를 대조할 수 있습니다.</p></div>
        <button className="button" type="button" onClick={() => setHistory(["ready"])}><RotateCcw size={15} aria-hidden="true"/> 초기화</button>
      </div>
      <div className="judge-lab-body">
        <p className="judge-footnote">체험 사업 <code>{workspace?.id || "준비 중"}</code> · 이 탭에서만 사용하는 역할별 모의 키입니다.</p>
        <dl className="judge-role-list">{roles.map(role => <div key={role}><dt>{role}</dt><dd>{keyLabel(role)}</dd></div>)}</dl>
        <label className="judge-field">시나리오
          <select value={scenario} onChange={event => {setScenario(event.target.value as Scenario); setHistory(["ready"]);}}>
            {Object.entries(scenarios).map(([key, item]) => <option key={key} value={key}>{item.label}</option>)}
          </select>
        </label>
        <dl className="judge-metrics">
          <div><dt>금고 잔액</dt><dd>{amount(fixture.balance - paid)} <small>TEST-USD</small></dd></div>
          <div><dt>항목 잔여 한도</dt><dd>{amount(fixture.limit - paid)} <small>TEST-USD</small></dd></div>
          <div><dt>요청 금액</dt><dd>{amount(fixture.amount)} <small>TEST-USD</small></dd></div>
          <div><dt>수취인</dt><dd>{fixture.recipient}</dd></div>
        </dl>
        <div className="judge-state" role="status" data-stage={stage}>
          {stage === "waiting" ? <Clock3 size={18} aria-hidden="true"/> : stage === "rejected" || stage === "cancelled" ? <ShieldAlert size={18} aria-hidden="true"/> : stage === "paid" ? <Check size={18} aria-hidden="true"/> : <Circle size={18} aria-hidden="true"/>}
          <strong>{status(stage)}</strong>
          {stage === "waiting" && <span>모의 대기 150 슬롯</span>}
        </div>
        {!terminal && <div className="judge-current" aria-live="polite" key={actingRole || "clock"}>
          <span className="role-avatar" aria-hidden="true">{actingRole?.slice(0, 2) || <Clock3 size={16}/>}</span>
          <div><strong>{actingRole ? `현재: ${actingRole}` : "실습 시계"}</strong> {actingRole && keyLabel(actingRole)}
          <small>{actingRole ? stage === "ready" ? "기안자 계정 준비됨" : `${actingRole} 계정으로 전환됨` : "대기 슬롯을 진행합니다."}</small></div>
        </div>}
        <div className="judge-links">
          {action && <button className="button primary" type="button" disabled={!workspace} onClick={() => move(action.next as Stage)}>{action.label}</button>}
          {stage === "waiting" && scenario === "cancel" && <button className="button" type="button" onClick={() => move("cancelled")}>감사자 취소</button>}
        </div>
        {stage === "paid" && scenario === "reuse" && <DevnetProof scenario="payment"/>}
        {terminal && <DevnetProof scenario={stage === "cancelled" ? "cancel" : scenario}/>}
        <ol className="judge-history" aria-label="처리 이력">
          {history.slice(1).map(item => {
            const role = actor(item);
            return <li key={item}><span>{status(item)}</span><small>{role || "실습 시계"} {role && keyLabel(role)}</small></li>;
          })}
        </ol>
      </div>
    </section>
  </>;
}
