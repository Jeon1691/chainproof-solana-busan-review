"use client";

import {useId, useState} from "react";
import {
  Activity, AlertTriangle, ArrowRight, ArrowUpRight, Banknote, ChartNoAxesCombined,
  Check, ChevronRight, CircleDashed, Clock3, Database, Download, FileCheck2, GitFork, Landmark, Layers3,
  Radio, RotateCcw, ShieldAlert, ShieldCheck, Wallet, type LucideIcon,
} from "lucide-react";
import {
  type ProjectSnapshot, type Alert, type EventDetail, type FlowEdge, type TokenAmount,
  approvalKey, approvalOutcomes, categoryLabel, coverageLabel, eventLabel, eventStage, eventUnit, formatAmount, formatTime, numberFormatter, explorerLink, provenanceLabel, reasonText, shortAddress, statusLabel,
} from "@/lib/model";
import {UpgradeGovernance} from "./upgrade-governance";

type SnapshotProps = {snapshot: ProjectSnapshot};
type EventAction = (eventId: string, trigger?: HTMLElement) => void;
type AlertAction = (alert: Alert, trigger: HTMLElement) => void;

export function PanelTitle({title, description, children}: {title: string; description?: string; children?: React.ReactNode}) {
  return <div className="panel-header"><div><h2>{title}</h2>{description && <p>{description}</p>}</div>{children}</div>;
}

export function EmptyState({children, icon: Icon = CircleDashed}: {children: React.ReactNode; icon?: LucideIcon}) {
  return <div className="empty-state"><Icon aria-hidden="true" size={23}/><p>{children}</p></div>;
}

export function Status({status}: {status: string}) {
  const color = ["executed", "approved_workflow", "finalized", "matched", "resolved", "auto_cleared", "closed_by_auditor", "healthy", "active"].includes(status)
    ? "success"
    : ["pending", "confirmed", "execution_wait", "in_review", "approved", "needs_review", "acknowledged", "unreconciled"].includes(status)
      ? "warning"
      : ["rejected", "revoked"].includes(status) ? "danger" : "neutral";
  return <span className={`status-text status-${color}`}>{statusLabel(status)}</span>;
}

function LedgerFigure({label, value, unit}: {label: string; value: string; unit: string}) {
  return <>
    <span className="ledger-label"><span>{label}</span></span>
    <strong className="ledger-number data-arrival" key={value}>{value} <small>{unit}</small></strong>
  </>;
}

export function Summary({snapshot, onAlerts}: SnapshotProps & {onAlerts: () => void}) {
  const {summary, vaultVerification} = snapshot;
  return <section className="ledger-totals" aria-label="사업 금고 핵심 지표">
    <div className="ledger-figure ledger-primary"><LedgerFigure label="확정 집행액" value={formatAmount(summary.finalizedSpend)} unit="TEST-USD"/></div>
    <div className="ledger-figure"><LedgerFigure label="금고 잔액" value={formatAmount(summary.vaultBalance)} unit="TEST-USD"/></div>
    <div className="ledger-figure"><LedgerFigure label="미대사 출금" value={formatAmount(summary.unreconciledOutflow)} unit="TEST-USD"/></div>
    <button className={`ledger-figure ledger-issues${summary.openAlertCount ? " has-alerts" : ""}`} onClick={onAlerts}>
      <LedgerFigure label="미해결 경보" value={numberFormatter.format(summary.openAlertCount)} unit="건"/>
      <ArrowUpRight size={15} aria-hidden="true"/>
    </button>
    {vaultVerification && <div className="ledger-reconciliation">
      {vaultVerification.status === "matched" ? <Check size={16} aria-hidden="true"/> : <AlertTriangle size={16} aria-hidden="true"/>}
      <strong>{vaultVerification.status === "matched" ? "대사 일치" : "대사 검토 필요"}</strong>
      <span>원장 {formatAmount(vaultVerification.ledgerBalance)} {vaultVerification.status === "matched" ? "=" : "·"} 온체인 {formatAmount(vaultVerification.observedBalance)} <small>TEST-USD</small></span>
    </div>}
  </section>;
}

const cleanFinality = ["finalized", "needs_review"];

function chartEvents(snapshot: ProjectSnapshot) {
  const mint = snapshot.summary.vaultBalance?.mint || snapshot.summary.finalizedInflows?.mint;
  return snapshot.events.filter((item) => (item.kind === "funding" || item.kind === "payment")
    && cleanFinality.includes(item.status) && item.finality === "finalized" && item.amount?.mint === mint);
}

function compareBig(a: bigint, b: bigint) {
  return a > b ? a : b;
}

function chartPoints(snapshot: ProjectSnapshot) {
  const events = chartEvents(snapshot);
  const times = events.map((event) => +new Date(event.occurredAt || event.observedAt)).filter(Number.isFinite).sort((a, b) => a - b);
  if (!times.length) return {points: [], amount: null};
  const duration = times[times.length - 1] - times[0];
  const interval = duration <= 120_000 ? 15_000 : duration <= 300_000 ? 60_000 : duration <= 1_800_000 ? 300_000 : duration <= 21_600_000 ? 3_600_000 : Math.ceil(duration / (6 * 86_400_000)) * 86_400_000;
  const start = Math.floor(times[0] / interval) * interval;
  const length = Math.max(5, Math.ceil((times[times.length - 1] - start + 1) / interval));
  const points = Array.from({length}, (_, index) => ({time: start + interval * index, end: start + interval * (index + 1), funding: 0n, matched: 0n, unmatched: 0n, count: 0}));
  for (const event of events) {
    const point = points[Math.floor((+new Date(event.occurredAt || event.observedAt) - start) / interval)];
    if (!point || !event.amount) continue;
    const field = event.kind === "funding" ? "funding" : event.reconciliation === "matched" ? "matched" : "unmatched";
    point[field] += BigInt(event.amount.amountRaw);
    point.count++;
  }
  return {points, amount: events[0].amount, interval};
}

function chartHeight(value: bigint, max: bigint) {
  return `${max ? Number((value * 10_000n) / max) / 100 : 0}%`;
}

export function CashChart({snapshot, onRange, onFlow}: SnapshotProps & {onRange: (from: string, to: string) => void; onFlow: () => void}) {
  const {points, amount, interval} = chartPoints(snapshot);
  const [activePoint, setActivePoint] = useState<number>();
  const tooltipId = useId();
  const point = activePoint == null ? undefined : points[activePoint];
  const labelStride = Math.max(1, Math.ceil(points.length / 5));
  const max = points.reduce((acc, point) => compareBig(acc, compareBig(point.funding, point.matched + point.unmatched)), 0n);
  const step = (max + 3n) / 4n;
  const scale = step * 4n;
  const amountLabel = (raw: bigint) => formatAmount(amount ? {...amount, amountRaw: raw.toString()} : null);
  return <section className="panel chart-panel">
    <PanelTitle title="입출금 추이" description="확정 거래 · TEST-USD">
      <button className="text-button" onClick={onFlow}>자금흐름 <ArrowRight size={15}/></button>
    </PanelTitle>
    {points.length ? <>
      <div className="chart-frame">
        <div className="chart-ticks" aria-hidden="true">{[4n, 3n, 2n, 1n, 0n].map((tick) => <span key={String(tick)}>{amountLabel(tick * step)}</span>)}</div>
        <div className="chart-board">
          <div className="chart-lines" aria-hidden="true">{[0,1,2,3,4].map((line) => <span key={line}/>)}</div>
          <div className="chart-points">{points.map((point, index) => {
            const time = new Date(point.time).toISOString();
            const label = formatTime(time, interval && interval >= 86_400_000 ? "date" : interval && interval < 60_000 ? "clock" : "short");
            const values = `입금 ${amountLabel(point.funding)}, 대사 완료 출금 ${amountLabel(point.matched)}, 미대사 출금 ${amountLabel(point.unmatched)} TEST-USD`;
            return <button className="chart-point" key={time} aria-label={`${label} 거래 보기. ${values} · ${point.count}건`}
              aria-describedby={activePoint === index ? tooltipId : undefined}
              onPointerEnter={() => setActivePoint(index)} onPointerLeave={() => setActivePoint(item => item === index ? undefined : item)}
              onFocus={() => setActivePoint(index)} onBlur={() => setActivePoint(item => item === index ? undefined : item)}
              onClick={() => onRange(time, new Date(point.end).toISOString())}>
              <span className="chart-columns" aria-hidden="true"><span className="chart-column chart-funding" style={{height: chartHeight(point.funding, scale)}}/><span className="chart-column chart-outflow" style={{height: chartHeight(point.matched + point.unmatched, scale)}}><span className="chart-unmatched" style={{height: chartHeight(point.unmatched, point.matched + point.unmatched)}}/></span></span><span className="chart-time" aria-hidden="true">{index % labelStride === 0 ? label : ""}</span>
            </button>;
          })}</div>
          {point && <div className="chart-tooltip" id={tooltipId} role="tooltip">
            <strong>{formatTime(new Date(point.time).toISOString(), "clock")}–{formatTime(new Date(point.end).toISOString(), "clock")} KST · {point.count}건</strong>
            <span>입금 {amountLabel(point.funding)} · 출금 {amountLabel(point.matched + point.unmatched)} TEST-USD</span>
          </div>}
        </div>
      </div>
      <div className="chart-legend"><span><i className="legend-funding"/>입금</span><span><i className="legend-matched"/>대사 완료 출금</span><span><i className="legend-unmatched"/>미대사 출금</span><span className="chart-zone">KST</span></div>
    </> : <EmptyState icon={ChartNoAxesCombined}>선택한 기간에 확정 입출금이 없습니다.</EmptyState>}
  </section>;
}

function alertIcon(alert: Alert, event?: EventDetail) {
  if ((alert.reviewStatus === "resolved" || alert.autoCleared)) return {icon: Check, color: "mint"};
  if (!alert.eventId) return {icon: Radio, color: "amber"};
  if (event?.status === "pending" || event?.status === "approved" || alert.reasonCode.includes("wait")) return {icon: Clock3, color: "amber"};
  if (event?.status === "rejected") return {icon: ShieldAlert, color: "rose"};
  return {icon: AlertTriangle, color: "amber"};
}

export function AlertList({snapshot, onAlert, onAll, compact}: SnapshotProps & {onAlert: AlertAction; onAll?: () => void; compact?: boolean}) {
  const closed = (alert: Alert) => Number(alert.autoCleared || alert.reviewStatus === "resolved");
  const alerts = snapshot.alerts.slice().sort((a, b) => (compact ? closed(a) - closed(b) : 0) || b.occurredAt.localeCompare(a.occurredAt));
  return <section className={`panel alerts-panel ${compact ? "compact" : ""}`}>
    <PanelTitle title={compact ? "최근 경보" : "경보 목록"}>
      {onAll && <button className="text-button" onClick={onAll}>전체 보기 <ArrowRight size={15}/></button>}
    </PanelTitle>
    {alerts.length ? <ul className="alert-list">
      {alerts.slice(0, compact ? 3 : undefined).map((alert) => {
        const event = snapshot.events.find((item) => item.eventId === alert.eventId);
        const {icon: Icon, color} = alertIcon(alert, event);
        const [label, description] = reasonText(alert.reasonCode);

        const closing = alert.cancellationTransaction;
        const closingUrl = closing && snapshot.provenance !== "synthetic" ? explorerLink("tx", closing.signature, snapshot.cluster) : null;
        return <li key={alert.alertId}><button className="alert-row" onClick={event => onAlert(alert, event.currentTarget)}>
          <span className={`alert-icon ${color} data-arrival`} key={`${alert.reasonCode}:${alert.reviewStatus}:${alert.autoCleared}`}><Icon size={17}/></span>
          <span className="alert-text"><strong>{label}</strong><span>{compact && event ? eventLabel(event) : description}{event?.amount && ` · ${formatAmount(event.amount)} ${eventUnit(event)}`}</span></span>
          <span className="alert-meta"><Status status={alert.cancellationTransaction ? "closed_by_auditor" : alert.autoCleared ? "auto_cleared" : alert.reviewStatus}/><small>{formatTime(alert.occurredAt, "short")}</small></span>
          {!compact && <ChevronRight size={16} className="soft-icon"/>}
        </button>
          {closing && closingUrl && <a className="alert-closure text-button" href={closingUrl} target="_blank" rel="noreferrer">감사 취소 거래 · {closing.signature.slice(0, 6)} <ArrowUpRight size={13} aria-hidden="true"/></a>}
        </li>;
      })}
    </ul> : <EmptyState icon={ShieldCheck}>선택한 범위에서 발생한 경보가 없습니다.</EmptyState>}
  </section>;
}

export function LimitTable({snapshot, onCategory}: SnapshotProps & {onCategory: (categoryId: string) => void}) {
  return <section className="panel limits-panel">
    <PanelTitle title="항목별 집행 한도"><span className="unit-label">TEST-USD</span></PanelTitle>
    {snapshot.spendLimits.length ? <div className="table-scroll"><table role="table">
      <thead><tr><th>지출 항목</th><th>사용률</th><th className="tabular-value">집행 상한</th><th className="tabular-value">확정 사용량</th><th className="tabular-value">잔여 한도</th><th className="tabular-value">확인 중</th><th><span className="sr-only">상세</span></th></tr></thead>
      <tbody>{snapshot.spendLimits.map((limit) => {
        const cap = BigInt(limit.cap?.amountRaw || "0");
        const ratio = cap > 0n ? Number(BigInt(limit.finalizedUsed?.amountRaw || "0") * 1_000n / cap) / 10 : 0;
        return <tr key={limit.categoryId}>
          <th scope="row"><button className="table-primary" onClick={() => onCategory(limit.categoryId)}>{categoryLabel(limit.categoryId)}</button></th>
          <td data-label="사용률" className="utilization"><div className="usage"><span className={ratio >= 100 ? "full" : ""} style={{width: `${Math.max(0, Math.min(ratio, 100))}%`}}/></div><span>{ratio}%</span></td>
          <td data-label="집행 상한" className="tabular-value">{formatAmount(limit.cap)}</td>
          <td data-label="확정 사용량" className="tabular-value">{formatAmount(limit.finalizedUsed)}</td>
          <td data-label="잔여 한도" className="tabular-value"><strong>{formatAmount(limit.remaining)}</strong></td>
          <td data-label="확인 중" className="tabular-value">{formatAmount(limit.pending)}</td>
          <td className="event-open"><button className="icon-button small" aria-label={`${categoryLabel(limit.categoryId)} 거래 보기`} onClick={() => onCategory(limit.categoryId)}><ChevronRight size={16}/></button></td>
        </tr>;
      })}</tbody>
    </table></div> : <EmptyState icon={Layers3}>등록된 항목별 한도를 확인할 수 없습니다.</EmptyState>}
  </section>;
}

export function Coverage({snapshot, onRefresh, stream}: SnapshotProps & {onRefresh: () => void; stream: string}) {
  const vault = snapshot.vaultVerification;
  return <section className="panel coverage-panel" id="coverage" tabIndex={-1}>
    <PanelTitle title="수집 상태"><button className="icon-button" title="스냅샷 다시 읽기" onClick={onRefresh} aria-label="스냅샷 다시 읽기"><RotateCcw size={15}/></button></PanelTitle>
    <div className="coverage-grid">
      <div><Radio size={17}/><span>현재 상태<strong>{coverageLabel(snapshot)}</strong></span></div>
      <div><Database size={17}/><span>마지막 검증 슬롯<strong>{snapshot.coverage.lastVerifiedSlot || snapshot.asOfSlot || "확인 필요"}</strong></span></div>
      <div><Clock3 size={17}/><span>마지막 정상 RPC 응답<strong>{formatTime(snapshot.coverage.lastRpcSuccessAt)}</strong></span></div>
      <div><Activity size={17}/><span>적용 범위<strong>{snapshot.coverage.complete ? "검증 완료" : "일부 확인 필요"}{snapshot.mode === "live" && ` · ${stream}`}</strong></span></div>
    </div>
    {vault && <div className="evidence-meta">
      <span>금고 대사 <Status status={vault.status}/></span>
      <span>비교 슬롯 <strong>{vault.comparisonSlot}</strong></span>
      <span>원장 <strong>{formatAmount(vault.ledgerBalance)} TEST-USD</strong></span>
      <span>확정 RPC 잔액 <strong>{formatAmount(vault.observedBalance)} TEST-USD</strong></span>
    </div>}
  </section>;
}

export function EventTable({events, snapshot, onEvent, title = "거래 타임라인", selectedId, clearPeriod}: SnapshotProps & {events: EventDetail[]; onEvent: EventAction; title?: string; selectedId?: string; clearPeriod?: () => void}) {
  const ordered = events.slice().sort((a, b) => (b.occurredAt || b.observedAt).localeCompare(a.occurredAt || a.observedAt));
  const approvals = new Map<string, EventDetail>();
  for (const event of ordered) {
    if (event.kind !== "approval") continue;
    const id = approvalKey(event);
    if (!approvals.has(id) || (event.evidence.approvalTransaction && event.transaction?.signature === event.evidence.approvalTransaction.signature)) {
      approvals.set(id, event);
    }
  }
  const sorted = ordered.filter(event => event.kind !== "approval" || approvals.get(approvalKey(event)) === event);
  const outcomes = approvalOutcomes(snapshot.events);
  return <section className="panel event-panel">
    <PanelTitle title={title}><span className="unit-label">{sorted.length}건</span></PanelTitle>
    {sorted.length ? <div className="table-scroll"><table role="table">
      <thead><tr><th>거래</th><th>처리 시각</th><th className="tabular-value">금액·수량</th><th>업무 상태</th><th>거래 확정</th><th>승인 서명자</th><th>근거 출처</th><th><span className="sr-only">상세</span></th></tr></thead>
      <tbody>{sorted.map((event) => {
        const stage = eventStage(event, snapshot.asOfSlot, outcomes.get(approvalKey(event)));
        const {proposer, approver} = event.evidence;
        return <tr key={event.kind === "approval" ? `approval:${approvalKey(event)}` : event.eventId} className={selectedId === event.eventId ? "selected" : undefined}>
          <th scope="row"><button className="table-primary" onClick={action => onEvent(event.eventId, action.currentTarget)}>{eventLabel(event)}<small>{event.approvalId ? shortAddress(event.approvalId) : shortAddress(event.transaction?.signature || event.eventId)}</small></button></th>
          <td data-label="처리 시각">{formatTime(event.occurredAt)}</td>
          <td data-label="금액·수량" className="tabular-value">{formatAmount(event.amount)} {event.amount && <small>{eventUnit(event)}</small>}</td>
          <td data-label="업무 상태"><span className="event-status data-arrival" key={stage}><Status status={stage}/></span></td>
          <td data-label="거래 확정">{event.finality ? <Status status={event.finality}/> : event.source === "preflight" ? "미제출" : "해당 없음"}</td>
          <td data-label="승인 서명자">{proposer || approver
            ? <span className="table-signers"><code title={proposer || undefined}>기안 {proposer ? shortAddress(proposer) : "—"}</code><code title={approver || undefined}>결재 {approver ? shortAddress(approver) : "미결재"}</code></span>
            : "해당 없음"}</td>
          <td data-label="근거 출처">{provenanceLabel(event)}</td>
          <td className="event-open"><button className="icon-button small" onClick={action => onEvent(event.eventId, action.currentTarget)} aria-label={`${eventLabel(event)} 상세 보기`}><ChevronRight size={16}/></button></td>
        </tr>;
      })}</tbody>
    </table></div> : <EmptyState icon={GitFork}>선택한 범위의 거래가 없습니다.{clearPeriod && <button className="text-button empty-period" type="button" onClick={clearPeriod}>기간 필터 해제</button>}</EmptyState>}
  </section>;
}

const flowLine = "M2 15 C50 15 98 9 150 9";

function FlowDirection({status, moving, observation}: {status: string; moving: boolean; observation: string}) {
  return <svg className="edge-line" aria-hidden="true" viewBox="0 0 160 24" preserveAspectRatio="none" data-status={status} data-moving={moving}>
    <path className="flow-track" d={flowLine} vectorEffect="non-scaling-stroke"/>
    <path className="flow-arrow" d="m147 5 5 4-5 4" vectorEffect="non-scaling-stroke"/>
    {moving && <path className="flow-runner" key={observation} d={flowLine} pathLength="100"/>}
  </svg>;
}

export function FlowGraph({snapshot, liveConnected, selectedEdge, selectedAccount, onEdge, onAccount}: SnapshotProps & {
  liveConnected: boolean; selectedEdge?: string; selectedAccount?: string; onEdge: (edge: FlowEdge) => void; onAccount: (address: string) => void;
}) {
  const vault = snapshot.vaultAccount || snapshot.flows.find((edge) => edge.edgeId === "funding")?.destinationAccount;
  const incoming = snapshot.flows.filter((edge) => edge.destinationAccount === vault);
  const outgoing = snapshot.flows.filter((edge) => edge.sourceAccount === vault && edge.destinationAccount !== vault);
  const nodeButton = (name: string, account: string, Icon: LucideIcon) => <button className={`flow-node ${selectedAccount === account ? "is-selected" : ""}`} onClick={() => onAccount(account)} aria-pressed={selectedAccount === account}><Icon size={19}/><strong>{name}</strong><code>{shortAddress(account)}</code></button>;
  const moving = snapshot.mode === "replay" || liveConnected;
  const edgeButton = (edge: FlowEdge) => {
    const observation = `${edge.amount.amountRaw}:${edge.eventIds.join(",")}`;
    return <button className={`flow-edge ${selectedEdge === edge.edgeId ? "is-selected" : ""}`} onClick={() => onEdge(edge)} aria-pressed={selectedEdge === edge.edgeId}>
      <strong className="data-arrival" key={observation}>{formatAmount(edge.amount)} <span>TEST-USD</span></strong>
      <FlowDirection status={edge.status} moving={moving} observation={observation}/>
      <Status status={edge.status}/>
    </button>;
  };
  return <section className="panel flow-panel">
    <PanelTitle title="사업비 흐름" description="계정 또는 연결선을 선택하면 관련 거래를 볼 수 있습니다."/>
    {vault && (incoming.length || outgoing.length) ? <div className="flow-graph">
      <div className="flow-column">{incoming.map((edge) => <div className="flow-branch" key={edge.edgeId}>{nodeButton("입금 계정", edge.sourceAccount, Banknote)}{edgeButton(edge)}</div>)}</div>
      <div className="flow-center">{nodeButton("사업 전용 금고", vault, Landmark)}<div><strong className="data-arrival" key={snapshot.summary.vaultBalance?.amountRaw}>{formatAmount(snapshot.summary.vaultBalance)}</strong> TEST-USD</div></div>
      <div className="flow-column">{outgoing.map((edge) => {
        const event = snapshot.events.find((item) => edge.eventIds.includes(item.eventId));
        const label = event?.categoryId === "installation" ? "설치업체" : event?.categoryId ? "계측업체" : "미분류 수취인";
        return <div className="flow-branch" key={edge.edgeId}>{edgeButton(edge)}{nodeButton(label, edge.destinationAccount, Wallet)}</div>;
      })}</div>
    </div> : <EmptyState icon={GitFork}>선택한 기간의 사업비 흐름이 없습니다.</EmptyState>}
  </section>;
}

export function FlowSummary({snapshot, filtered}: SnapshotProps & {filtered?: boolean}) {
  const {summary} = snapshot;
  const metrics: [string, TokenAmount | null | undefined][] = [
    ["확정 유입", summary.finalizedInflows],
    ["대사 완료 지출", summary.finalizedSpend],
    ["미대사 출금", summary.unreconciledOutflow],
    [filtered && snapshot.mode === "live" ? "현재 잔액" : filtered ? "재생 시점 잔액" : "확정 잔액", summary.vaultBalance],
    ["확인 중 출금", summary.pendingOutflow],
  ];
  return <section className="mini-metrics" aria-label="자금흐름 합계">
    {metrics.map(([name, amount]) => <div key={name}><span>{name}</span><strong className="data-arrival" key={amount?.amountRaw}>{formatAmount(amount)} <small>TEST-USD</small></strong></div>)}
  </section>;
}

export function EvidenceDownloads({snapshot, download}: SnapshotProps & {download: (format: "json" | "csv") => void}) {
  return <section className="evidence-panel" aria-labelledby="evidence-record">
    <header className="evidence-heading"><h2 id="evidence-record">기록 기준</h2><span>{snapshot.mode === "live" ? "실시간 수집 기록" : "저장된 재생 기록"}</span></header>
    <dl className="evidence-register">
      <div><dt>네트워크</dt><dd>{snapshot.cluster}</dd></div>
      <div><dt>기준 슬롯</dt><dd><strong className="data-arrival" key={snapshot.asOfSlot}>{snapshot.asOfSlot || "확인 필요"}</strong></dd></div>
      <div><dt>리비전</dt><dd>{snapshot.revision}</dd></div>
      {snapshot.scenarioId && <div><dt>시나리오</dt><dd>{snapshot.scenarioId}</dd></div>}
    </dl>
    <UpgradeGovernance snapshot={snapshot}/>
    <h3>증빙 파일</h3>
    <ul className="evidence-files">
      <li><span>거래·승인·문서 해시</span><button className="button" onClick={() => download("json")}><Download size={15}/> evidence.json</button></li>
      <li><span>대사·판정·경보 검토</span><button className="button" onClick={() => download("csv")}><Download size={15}/> review.csv</button></li>
    </ul>
  </section>;
}
