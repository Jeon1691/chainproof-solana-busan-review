"use client";

import {useEffect, useMemo, useRef, useState} from "react";
import {
  Activity, AlertTriangle, ArrowDownToLine, ArrowLeft, ArrowRight, CalendarDays, ChevronDown, ChevronLeft, ChevronRight,
  CircleDot, Clock3, FileCheck2, LogIn, Menu, Pause, Play, Radio, RotateCcw, ShieldCheck, Wallet, X,
} from "lucide-react";
import {api, ApiError, coverageLabel, DEMO, formatAmount, formatTime, projectBase, type Alert, type EventDetail, type FlowEdge, type Mode, type Organization, type Project, type ProjectSnapshot, type Session, type TokenAmount} from "@/lib/model";
import type {BrowserWallet} from "@/lib/wallet";
import {AlertList, CashChart, Coverage, EventTable, EvidenceDownloads, FlowGraph, FlowSummary, LimitTable, PanelTitle, Summary} from "./dashboard";
import {EventDrawer} from "./event-drawer";
import {IdentityDialog, roleLabels} from "./identity";
import {Operations} from "./operations";
import {ConsoleSidebar, consoleNav as nav, type ConsoleView as View} from "./console-sidebar";
import {VaultComparison} from "./vault-comparison";

type Range = {label: string; from: string; to: string};
type Selection = {eventId?: string; alertId?: string};
type Scope = {org: Organization; project: Project};
type Result = {key: string; data: ProjectSnapshot | null; error: string};

function timestampRange(delta: number, snapshot: ProjectSnapshot | null): Range {
  const step = snapshot?.replaySteps.find((item) => item.replayStep === snapshot.replayStep);
  const until = +(new Date(step?.observedAt || new Date())) + 1_000;
  return {label: delta === 1 ? "최근 24시간" : "최근 7일", from: new Date(until - delta * 86_400_000).toISOString(), to: new Date(until).toISOString()};
}

function readView(fallback: View): View {
  const selected = window.location.hash.slice(1);
  return nav.find((item) => item.id === selected)?.id || fallback;
}

export function Console({initialView = "dashboard"}: {initialView?: View}) {
  const [view, setView] = useState<View>(initialView);
  const [scope, setScope] = useState<Scope | null>(null);
  const [session, setSession] = useState<Session | null>(null);
  const [authFailure, setAuthFailure] = useState<string>();
  const [sessionRefresh, setSessionRefresh] = useState(0);
  const [identity, setIdentity] = useState(false);
  const [wallet, setWallet] = useState<BrowserWallet | null>(null);
  const [mode, setMode] = useState<Mode | "auto">("auto");
  const [step, setStep] = useState<number>();
  const [scenario, setScenario] = useState<string>();
  const [playing, setPlaying] = useState(false);
  const [range, setRange] = useState<Range>();
  const [category, setCategory] = useState<string>();
  const [edge, setEdge] = useState<FlowEdge>();
  const [account, setAccount] = useState<string>();
  const [selection, setSelection] = useState<Selection>();
  const drawerTrigger = useRef<HTMLElement | null>(null);
  const [detail, setDetail] = useState<{target: string; url: string; event: EventDetail | null; error?: string}>();
  const eventRequests = useRef(new Map<string, Promise<EventDetail>>());
  const [result, setResult] = useState<Result>();
  const loadedSnapshot = useRef<{key: string; refresh: number; revision: bigint} | null>(null);
  const [streamState, setStreamState] = useState("갱신 연결 중");
  const [refresh, setRefresh] = useState(0);
  const [feedback, setFeedback] = useState("");
  const [menuOpen, setMenuOpen] = useState(false);
  const mobileMenuTrigger = useRef<HTMLButtonElement>(null);
  const [motionPaused, setMotionPaused] = useState(false);

  const projectId = scope?.project.id || DEMO.projectId;
  const scopeOrgId = scope?.org.id;
  const activeOrganization = session?.organizations.find((item) => item.id === DEMO.organizationId) || session?.organizations[0];
  const orgId = scopeOrgId || activeOrganization?.id || DEMO.organizationId;
  const projectName = scope?.project.name || (projectId === DEMO.projectId ? DEMO.name : projectId);
  const base = projectBase(projectId, scope?.org.id);
  const activeRange = view === "flow" ? range : undefined;
  const query = useMemo(() => {
    const params = new URLSearchParams();
    if (mode !== "auto") params.set("mode", mode);
    if (mode === "replay") {
      if (scenario) params.set("scenarioId", scenario);
      if (step !== undefined) params.set("replayStep", String(step));
    }
    if (activeRange) {
      params.set("from", activeRange.from);
      params.set("to", activeRange.to);
    }
    return params.toString();
  }, [mode, activeRange, scenario, step]);
  const snapshotKey = `${base}?${query}`;
  const snapshot = result?.key === snapshotKey ? result.data : null;
  const activeNav = nav.find((item) => item.id === view) ?? nav[0];
  const derivedMode = snapshot?.mode || (mode === "auto" ? undefined : mode);
  const live = derivedMode === "live";
  const network = snapshot?.cluster || "devnet";
  const feedState = derivedMode === "replay" ? "replay"
    : live && streamState === "실시간 연결" && snapshot?.coverage.status === "healthy" ? "live" : "waiting";
  const feedLabel = feedState === "live" ? "실시간 연결" : feedState === "replay" ? "기록 재생"
    : snapshot?.coverage.status === "healthy" ? streamState : snapshot ? coverageLabel(snapshot) : "수집 확인 중";

  useEffect(() => {
    const onHash = () => setView(readView(initialView));
    onHash();
    window.addEventListener("hashchange", onHash);
    return () => window.removeEventListener("hashchange", onHash);
  }, [initialView]);

  useEffect(() => {
    const abort = new AbortController();
    function resetScope() {
      setScope(null);
      setWallet(null);
      setSelection(undefined);
      setRange(undefined);
      setMode("auto");
      setScenario(undefined);
      setStep(undefined);
    }
    const params = scopeOrgId ? `?${new URLSearchParams({orgId: scopeOrgId, projectId})}` : "";
    api<Session>(`/api/session${params}`, {signal: abort.signal}).then(async (data) => {
      if (!data?.userId) {
        setSession(null);
        return;
      }
      const organization = data.organizations.find((item) => item.id === DEMO.organizationId) || data.organizations[0];
      const current = !scopeOrgId && organization
        ? await api<Session>(`/api/session?orgId=${encodeURIComponent(organization.id)}`, {signal: abort.signal}) : data;
      if (abort.signal.aborted) return;
      setSession(current);
      setAuthFailure(undefined);
    }).catch((error: Error) => {
      if (abort.signal.aborted) return;
      if (error instanceof ApiError && error.status === 401) {
        setSession(null);
        if (scopeOrgId) resetScope();
      } else {
        if (scopeOrgId && error instanceof ApiError && [403, 404].includes(error.status)) {
          resetScope();
          setSession((previous) => previous ? {...previous, roles: [], permissions: [], wallets: []} : null);
        }
        setAuthFailure(error.message);
      }
    });
    return () => abort.abort();
  }, [scopeOrgId, projectId, sessionRefresh]);

  useEffect(() => {
    const abort = new AbortController();
    const cached = loadedSnapshot.current;
    let requestNumber = 0;
    let acceptedNumber = 0;
    let acceptedRevision = cached?.key === snapshotKey ? cached.revision : null;
    let requestedRevision: bigint | null = null;
    let inFlight = false;
    let connected = false;
    let stream: EventSource | undefined;
    let lastStreamRetry = 0;
    let checkingReplay = false;
    async function load() {
      if (inFlight || abort.signal.aborted) return;
      inFlight = true;
      const current = ++requestNumber;
      try {
        const url = `${base}/snapshot${query ? `?${query}` : ""}`;
        const data = await api<ProjectSnapshot>(url, {signal: abort.signal});
        if (abort.signal.aborted || current < acceptedNumber) return;
        const revision = BigInt(data.revision);
        if (acceptedRevision !== null && revision < acceptedRevision) return;
        acceptedNumber = current;
        acceptedRevision = revision;
        loadedSnapshot.current = {key: snapshotKey, refresh, revision};
        setResult((previous) => previous?.key === snapshotKey && previous.data && BigInt(previous.data.revision) > revision
          ? previous : {key: snapshotKey, data, error: ""});

        if (mode === "auto" && data.mode === "live" && data.coverage.status === "delayed" && !checkingReplay) {
          checkingReplay = true;
          try {
            const fallback = await api<ProjectSnapshot>(base + "/snapshot?mode=replay", {signal: abort.signal});
            if (!abort.signal.aborted && current === acceptedNumber && fallback.mode === "replay") {
              setRange(undefined);
              setSelection(undefined);
              setStep(undefined);
              setScenario(fallback.scenarioId || undefined);
              setMode("replay");
              setFeedback("RPC 수집이 지연되어 저장된 관측 기록을 재생합니다.");
            }
          } catch {
            // A live-only project keeps showing the last verified snapshot.
          } finally {
            checkingReplay = false;
          }
        }
      } catch (error) {
        if (abort.signal.aborted || current < acceptedNumber) return;
        acceptedNumber = current;
        const accessDenied = error instanceof ApiError && [401, 403, 404].includes(error.status);
        const message = error instanceof Error ? error.message : "스냅샷을 불러올 수 없습니다.";
        if (accessDenied && scopeOrgId) setSessionRefresh((count) => count + 1);
        setResult((previous) => ({key: snapshotKey, data: !accessDenied && previous?.key === snapshotKey ? previous.data : null, error: message}));
      } finally {
        inFlight = false;
        if (!abort.signal.aborted && requestedRevision !== null && (acceptedRevision === null || requestedRevision > acceptedRevision)) {
          requestedRevision = null;
          void load();
        }
      }
    }
    if (!live || cached?.key !== snapshotKey || cached.refresh !== refresh) void load();
    if (live) {
      setStreamState("갱신 연결 중");
      stream = new EventSource(`${base}/stream`);
      stream.onopen = () => {
        connected = true;
        setStreamState("실시간 연결");
      };
      stream.addEventListener("revision", (message: MessageEvent<string>) => {
        connected = true;
        setStreamState("실시간 연결");
        try {
          const data = JSON.parse(message.data) as {revision?: string};
          if (!data.revision || !/^\d+$/.test(data.revision)) return;
          const revision = BigInt(data.revision);
          if (acceptedRevision !== null && revision <= acceptedRevision) return;
          if (requestedRevision === null || revision > requestedRevision) requestedRevision = revision;
          void load();
        } catch {
          // A malformed stream frame does not invalidate the last snapshot.
        }
      });
      stream.addEventListener("heartbeat", (message: MessageEvent<string>) => {
        try {
          const {revision, lastVerifiedSlot, lastRpcSuccessAt} = JSON.parse(message.data) as {
            revision: string; lastVerifiedSlot: string; lastRpcSuccessAt?: string | null;
          };
          if (!/^\d+$/.test(lastVerifiedSlot)) return;
          setResult(previous => {
            const data = previous?.data;
            if (!data || previous.key !== snapshotKey || data.mode !== "live" || data.revision !== revision ||
                (data.asOfSlot && BigInt(data.asOfSlot) > BigInt(lastVerifiedSlot))) return previous;
            return {...previous, data: {...data, asOfSlot: lastVerifiedSlot,
              coverage: {...data.coverage, lastVerifiedSlot, lastRpcSuccessAt}}};
          });
        } catch {
          // Wait for the next valid heartbeat.
        }
      });
      stream.onerror = () => {
        connected = false;
        setStreamState("갱신 연결 복구 중");
        if (Date.now() - lastStreamRetry > 5_000) {
          lastStreamRetry = Date.now();
          void load();
        }
      };
    }
    const interval = live ? window.setInterval(() => {if (!connected) void load();}, 30_000) : undefined;
    return () => {
      abort.abort();
      stream?.close();
      if (interval !== undefined) window.clearInterval(interval);
    };
  }, [base, live, mode, query, refresh, scopeOrgId, snapshotKey]);

  const dialogKey = selection ? `${base}:${selection.alertId || selection.eventId}` : "";
  const selectedEventId = selection?.eventId;
  const snapshotEvent = snapshot?.events.find((item) => item.eventId === selectedEventId);
  const replayScenario = snapshot?.mode === "replay" ? snapshot.scenarioId : undefined;
  const detailStep = snapshot?.mode === "replay" ? snapshot.replayStep : undefined;
  const detailParams = snapshot?.mode === "replay"
    ? new URLSearchParams({mode: "replay", ...(replayScenario ? {scenarioId: replayScenario} : {}),
      ...(detailStep != null ? {replayStep: String(detailStep)} : {})})
    : new URLSearchParams({mode: "live"});
  const detailUrl = snapshot && selectedEventId ? `${base}/events/${encodeURIComponent(selectedEventId)}?${detailParams}` : "";
  const detailTarget = detailUrl ? `${session?.userId || ""}:${detailUrl}` : "";
  const eventKey = detailTarget ? `${detailTarget}:${snapshotEvent?.finality || "unobserved"}` : "";
  const selectedAlert = snapshot?.alerts.find((item) => item.alertId === selection?.alertId) || null;

  useEffect(() => {
    if (!eventKey) return;
    let subscribed = true;
    const requests = eventRequests.current;
    let request = requests.get(eventKey);
    if (!request) {
      if (requests.size >= 60) requests.delete(requests.keys().next().value!);
      request = api<EventDetail>(detailUrl);
      requests.set(eventKey, request);
    }
    request.then((event) => {
      if (subscribed) setDetail({target: detailTarget, url: eventKey, event});
    })
      .catch((error: Error) => {
        if (requests.get(eventKey) === request) requests.delete(eventKey);
        if (subscribed) setDetail(previous => ({target: detailTarget, url: eventKey,
          event: previous?.target === detailTarget && !(error instanceof ApiError && [401, 403, 404].includes(error.status)) ? previous.event : null,
          error: error.message}));
      });
    return () => {subscribed = false;};
  }, [detailTarget, detailUrl, eventKey]);

  const replayStep = snapshot?.replayStep ?? step;
  const replaySteps = snapshot?.replaySteps || (result?.key.startsWith(`${base}?`) && result.data?.mode === "replay" ? result.data.replaySteps : []);
  const lastStep = replaySteps.at(-1)?.replayStep;
  const visibleReplayStep = replaySteps.find(item => item.replayStep === replayStep);
  const previousStep = replaySteps.filter((item) => item.replayStep < (replayStep ?? 0)).at(-1);
  const nextStep = replaySteps.find((item) => item.replayStep > (replayStep ?? -1));
  const nextReplayStep = nextStep?.replayStep;

  useEffect(() => {
    if (!playing || derivedMode !== "replay" || !snapshot) return;
    const timeout = window.setTimeout(() => {
      if (nextReplayStep === undefined) {
        setPlaying(false);
        return;
      }
      setSelection(undefined);
      setEdge(undefined);
      setMode("replay");
      setScenario(replayScenario || undefined);
      setStep(nextReplayStep);
    }, 1300);
    return () => window.clearTimeout(timeout);
  }, [derivedMode, nextReplayStep, playing, replayScenario, snapshot]);

  function closeMobileMenu() {
    if (!menuOpen) return;
    setMenuOpen(false);
    window.requestAnimationFrame(() => mobileMenuTrigger.current?.focus({preventScroll: true}));
  }

  useEffect(() => {
    if (!menuOpen) return;
    const wide = window.matchMedia("(width >= 920px)");
    const closeWhenWide = () => {if (wide.matches) setMenuOpen(false);};
    wide.addEventListener("change", closeWhenWide);
    return () => wide.removeEventListener("change", closeWhenWide);
  }, [menuOpen]);

  function navigate(next: View) {
    setView(next);
    closeMobileMenu();
    if (next !== "flow") resetFlow();
    window.location.hash = next;
    window.scrollTo({top: 0, behavior: "instant"});
  }

  function resetFlow() {
    setCategory(undefined);
    setEdge(undefined);
    setAccount(undefined);
  }

  function changeScope(next: Scope | null) {
    setScope(next);
    setSession((previous) => previous ? {...previous, roles: [], permissions: [], wallets: []} : null);
    if ((next?.org.id || activeOrganization?.id) !== orgId) setWallet(null);
    setMode("auto");
    setRange(undefined);
    setStep(undefined);
    setScenario(undefined);
    setPlaying(false);
    setSelection(undefined);
    resetFlow();
    setFeedback("");
  }

  function switchMode(next: Mode) {
    setFeedback("");
    setMode(next);
    setRange(undefined);
    setSelection(undefined);
    setPlaying(false);
    if (next === "live") setStreamState("갱신 연결 중");
    if (next === "replay") {
      setStep(0);
      setScenario(undefined);
    }
  }

  function move(step: number) {
    setMode("replay");
    setScenario(replayScenario || scenario);
    setPlaying(false);
    setStep(step);
    setSelection(undefined);
    resetFlow();
  }

  function rememberDrawerTrigger(trigger?: HTMLElement) {
    drawerTrigger.current = trigger ?? (document.activeElement instanceof HTMLElement ? document.activeElement : null);
  }

  function openEvent(eventId: string, trigger?: HTMLElement) {
    rememberDrawerTrigger(trigger);
    setSelection({eventId});
  }

  function openAlert(alert: Alert, trigger: HTMLElement) {
    rememberDrawerTrigger(trigger);
    setSelection({eventId: alert.eventId || undefined, alertId: alert.alertId});
  }

  function closeDrawer() {
    const trigger = drawerTrigger.current;
    drawerTrigger.current = null;
    setSelection(undefined);
    window.requestAnimationFrame(() => {
      (trigger?.isConnected ? trigger : document.getElementById("main-content"))?.focus({preventScroll: true});
    });
  }

  function openCategory(categoryId: string) {
    navigate("flow");
    setCategory(categoryId);
    setEdge(undefined);
    setAccount(undefined);
  }

  function openRange(from: string, to: string) {
    setRange({label: `${formatTime(from, "clock")}–${formatTime(to, "clock")} KST`, from, to});
    resetFlow();
    navigate("flow");
  }

  function selectEdge(next: FlowEdge) {
    const choice = edge?.edgeId === next.edgeId ? undefined : next;
    setEdge(choice);
    setAccount(undefined);
    setCategory(undefined);
    if (choice?.eventIds.length === 1) openEvent(choice.eventIds[0]);
  }

  function selectAccount(next: string) {
    setAccount(account === next ? undefined : next);
    setCategory(undefined);
    setEdge(undefined);
  }

  async function download(format: "json" | "csv") {
    if (!snapshot || !snapshot.asOfSlot) {
      setFeedback("내보낼 기준 슬롯이 아직 확인되지 않았습니다.");
      return;
    }
    setFeedback("");
    const params = new URLSearchParams({format, mode: snapshot.mode});
    if (snapshot.mode === "replay" && snapshot.replayStep != null) params.set("replayStep", String(snapshot.replayStep));
    else params.set("asOfSlot", snapshot.asOfSlot);
    if (snapshot.mode === "replay" && snapshot.scenarioId) {
      params.set("mode", "replay");
      params.set("scenarioId", snapshot.scenarioId);
    }
    try {
      const response = await fetch(`${base}/evidence?${params}`, {cache: "no-store"});
      if (!response.ok) throw new Error("이 스냅샷의 증빙을 내보낼 수 없습니다.");
      const url = URL.createObjectURL(await response.blob());
      const anchor = document.createElement("a");
      anchor.href = url;
      anchor.download = format === "json" ? "evidence.json" : "review.csv";
      anchor.click();
      window.setTimeout(() => URL.revokeObjectURL(url), 1000);
    } catch (error) {
      setFeedback(error instanceof Error ? error.message : "증빙을 내보낼 수 없습니다.");
    }
  }

  const filteredEvents = snapshot?.events.filter((event) => {
    if (event.kind === "issuance" || (event.kind === "approval" && !event.categoryId)) return false;
    if (category && category !== event.categoryId) return false;
    if (edge && event.eventId !== selection?.eventId && !edge.eventIds.includes(event.eventId)) return false;
    if (account && account !== event.sourceAccount && account !== event.recipientAccount) return false;
    return true;
  }) || [];
  const issuanceEvents = snapshot?.events.filter((event) => event.kind === "issuance" || (event.kind === "approval" && !event.categoryId)) || [];
  const minted = new Map<string, TokenAmount>();
  for (const item of issuanceEvents) {
    if (item.kind !== "issuance" || item.status !== "finalized" || !item.amount) continue;
    const prior = minted.get(item.amount.mint)?.amountRaw || "0";
    minted.set(item.amount.mint, {...item.amount, amountRaw: (BigInt(prior) + BigInt(item.amount.amountRaw)).toString()});
  }
  const recordedDetail = detail?.target === detailTarget ? detail.event : null;
  const event = snapshotEvent ? {...recordedDetail, ...snapshotEvent, rawTransaction: recordedDetail?.rawTransaction ?? snapshotEvent.rawTransaction}
    : recordedDetail;
  const error = result?.key === snapshotKey ? result.error : "";
  const openOrganization = () => navigate("operations");
  const sessionReload = () => setSessionRefresh((count) => count + 1);

  return <div className="app-shell" data-motion={motionPaused ? "paused" : "playing"}>
    <a className="skip-link" href="#main-content" onClick={(event) => {
      event.preventDefault();
      document.getElementById("main-content")?.focus();
    }}>본문으로 이동</a>
    <ConsoleSidebar view={view} onNavigate={navigate} projectName={projectName} organizationName={scope?.org.name || "공개 프로젝트"}
      onProject={openOrganization} userName={session?.userId || "공개 방문자"}
      userRole={session ? session.roles.map(role => roleLabels[role] || role).join(" · ") || "로그인됨" : "읽기 전용"}
      onIdentity={() => {closeMobileMenu(); setIdentity(true);}} networkName={`Solana ${network === "devnet" ? "Devnet" : network}`}
      slot={snapshot?.asOfSlot} alertCount={snapshot?.summary.openAlertCount || 0} mobileOpen={menuOpen} onMobileClose={closeMobileMenu}/>
    <div className="main-layout">
      <header className="topbar">
        <div className="breadcrumb"><button ref={mobileMenuTrigger} className="icon-button mobile-menu" type="button" aria-label="메뉴 열기"
          aria-expanded={menuOpen} aria-controls="chainproof-mobile-menu" onClick={() => setMenuOpen(true)}><Menu size={20} aria-hidden="true"/></button>
          <span className="desktop-crumb">ChainProof</span><ChevronRight size={13} className="desktop-crumb"/><strong>{activeNav.label}</strong></div>
        <div className="top-actions">
          <div className="top-network">
            <div className="top-network-status"><span className="devnet-badge">{network === "devnet" ? "Devnet" : network === "localnet" ? "Localnet" : network}</span>
              <span className="feed-indicator" data-feed={feedState} role="status" title={feedLabel}><i aria-hidden="true"/><span>{feedLabel}</span></span>
            </div>
            <div className="top-network-slot"><span>기준 슬롯</span><code>{snapshot?.asOfSlot || "—"}</code></div>
          </div>
          <button className="icon-button motion-toggle" type="button" aria-label={motionPaused ? "화면 애니메이션 재생" : "화면 애니메이션 일시 정지"} aria-pressed={motionPaused}
            title={motionPaused ? "화면 애니메이션 재생" : "화면 애니메이션 일시 정지"} onClick={() => setMotionPaused(value => !value)}>
            {motionPaused ? <Play size={15} fill="currentColor" aria-hidden="true"/> : <Pause size={15} fill="currentColor" aria-hidden="true"/>}
          </button>
          <button className="button top-button" onClick={() => setIdentity(true)}>{session ? <Wallet size={16}/> : <LogIn size={16}/>}<span>{session ? "계정 및 지갑" : "운영자 로그인"}</span></button>
        </div>
      </header>
      <main id="main-content" className="main-content" tabIndex={-1}>
        {view !== "operations" && derivedMode === "replay" && <div className="replay-banner">
          <Play size={16} aria-hidden="true"/><strong>기록 재생</strong>
          {visibleReplayStep && <span>{formatTime(visibleReplayStep.observedAt)} KST 시점 · {visibleReplayStep.label}</span>}
        </div>}
        <div className="page-heading">
          <div><p className="page-project">{projectName}</p><h1 className={view === "evidence" ? "evidence-title" : undefined}>{activeNav.label}</h1></div>
          {view !== "operations" && <div className="heading-actions">
            {view === "flow" && <label className="period-control"><CalendarDays size={16}/><span className="sr-only">조회 기간</span><select value={range?.label || ""} onChange={(event) => setRange(event.target.value ? timestampRange(event.target.value === "최근 24시간" ? 1 : 7, snapshot) : undefined)}>
              <option value="">전체 기간</option><option>최근 24시간</option><option>최근 7일</option>
              {range && !["최근 24시간", "최근 7일"].includes(range.label) && <option value={range.label}>{range.label}</option>}
            </select><ChevronDown size={14}/></label>}
            <button className="button primary" onClick={() => view === "evidence" ? void download("json") : navigate("evidence")}><ArrowDownToLine size={16}/> 증빙 내보내기</button>
          </div>}
        </div>
        {view === "dashboard" && <a className="judge-entry" href="/judge">
          <strong>심사위원 체험 시작</strong><span>단일 키 금고 비교 · 독립 결재 · 감사 취소</span><ArrowRight size={16} aria-hidden="true"/>
        </a>}
        {view !== "operations" && <section className="mode-strip" aria-label="스냅샷 모드">
          <div className="mode-info"><span className={`mode-icon ${derivedMode || "automatic"}`}>{derivedMode === "replay" ? <Play size={16} fill="currentColor"/> : <Radio size={17}/>}</span><div><strong>{snapshot ? coverageLabel(snapshot) : derivedMode === "replay" ? "시나리오 재생" : live ? "실시간 조회" : "수집 상태 확인 중"}</strong><span>{derivedMode === "replay" ? (replaySteps.find((item) => item.replayStep === replayStep)?.label || "부산 물류센터 시연") : live ? `마지막 정상 RPC 응답 · ${formatTime(snapshot?.coverage.lastRpcSuccessAt)} KST` : "사용 가능한 자료를 확인합니다."}</span></div></div>
          <div className="mode-actions">
            {derivedMode === "replay" && replaySteps.length > 0 && <div className="replay-controls">
              <button className="icon-button" onClick={() => previousStep && move(previousStep.replayStep)} disabled={!previousStep || playing} aria-label="이전 관측"><ChevronLeft size={15}/></button>
              <button className="icon-button" aria-label={playing ? "일시 정지" : "재생 시작"} onClick={() => {
                if (playing) {setPlaying(false); return;}
                if (replayStep === lastStep) {
                  setMode("replay");
                  setScenario(replayScenario || undefined);
                  setStep(replaySteps[0].replayStep);
                }
                setPlaying(true);
                setSelection(undefined);
              }}>{playing ? <Pause size={13} fill="currentColor"/> : <Play size={13} fill="currentColor"/>}</button>
              <label className="replay-step"><span className="sr-only">재생 위치</span><select value={replayStep ?? lastStep ?? ""} onChange={(event) => move(Number(event.target.value))}>
                {replaySteps.map((item, index) => <option value={item.replayStep} key={item.replayStep}>{index + 1} / {replaySteps.length} · {item.label}</option>)}
              </select><ChevronDown size={14}/></label>
              <button className="icon-button" onClick={() => nextStep && move(nextStep.replayStep)} disabled={!nextStep || playing} aria-label="다음 관측"><ChevronRight size={15}/></button>
            </div>}
            {(derivedMode || error) && <button className="button mode-toggle" onClick={() => switchMode(derivedMode === "replay" ? "live" : "replay")}>{derivedMode === "replay" ? <Radio size={15}/> : <RotateCcw size={15}/>} {derivedMode === "replay" ? "실시간으로" : "재생으로"}</button>}
          </div>
        </section>}
        {feedback && <p className="form-feedback page-feedback" role="status">{feedback}</p>}
        {view !== "operations" && error && <div className="load-error" role="status"><AlertTriangle size={18}/><span>{error}{snapshot && " 마지막으로 읽은 값을 표시합니다."}</span><button className="button" onClick={() => setRefresh((value) => value + 1)}>다시 읽기</button></div>}
        {view !== "operations" && !snapshot && !error && <div className="snapshot-loading" role="status"><span className="spinner"/> 스냅샷을 읽는 중입니다.</div>}
        {snapshot && view === "dashboard" && <>
          <Summary snapshot={snapshot} onAlerts={() => navigate("alerts")}/>
          {snapshot.summary.pendingOutflow && BigInt(snapshot.summary.pendingOutflow.amountRaw) > 0n && <div className="pending-banner data-arrival" key={snapshot.summary.pendingOutflow.amountRaw}><Clock3 size={15}/> 확인 중 지급 <strong>{formatAmount(snapshot.summary.pendingOutflow)} TEST-USD</strong></div>}
          <section className="dashboard-middle"><CashChart snapshot={snapshot} onRange={openRange} onFlow={() => navigate("flow")}/><AlertList snapshot={snapshot} onAlert={openAlert} onAll={() => navigate("alerts")} compact/></section>
          <LimitTable snapshot={snapshot} onCategory={openCategory}/>
          <Coverage snapshot={snapshot} onRefresh={() => setRefresh((value) => value + 1)} stream={streamState}/>
        </>}
        {snapshot && view === "flow" && <>
          <FlowSummary snapshot={snapshot} filtered={Boolean(activeRange)}/>
          <FlowGraph snapshot={snapshot} liveConnected={feedState === "live"} selectedEdge={edge?.edgeId} selectedAccount={account} onEdge={selectEdge} onAccount={selectAccount}/>
          {(category || edge || account || activeRange) && <div className="filter-strip"><Activity size={16}/><span>{activeRange ? `거래 범위 적용됨 · ${activeRange.label}` : "거래 범위 적용됨"}</span><button className="text-button" onClick={() => {resetFlow(); setRange(undefined);}}>필터 지우기 <X size={14}/></button></div>}
          <EventTable snapshot={snapshot} events={filteredEvents} onEvent={openEvent} selectedId={selectedEventId} clearPeriod={activeRange ? () => setRange(undefined) : undefined}/>
        </>}
        {snapshot && view === "issuance" && <>
          <section className="panel issuance-panel"><PanelTitle title="RWA 발행 통제"/>
            <div className="issuance-route"><span><FileCheck2 size={21}/> 발행 승인</span><ArrowRight size={17}/><span><CircleDot size={21}/> RWA 테스트 mint</span><ArrowRight size={17}/><span><Wallet size={21}/> 수취 토큰 계정</span></div>
            <div className="evidence-meta"><span>확정 발행 <strong>{issuanceEvents.filter((item) => item.kind === "issuance" && item.status === "finalized").length}건</strong></span>{Array.from(minted.values(), (amount) => <span key={amount.mint}>확정 수량 <strong className="data-arrival" key={amount.amountRaw} title={amount.mint}>{formatAmount(amount)} RWA</strong></span>)}<span>실행 거부 <strong>{issuanceEvents.filter((item) => item.status === "rejected").length}건</strong></span>{snapshot.programs.map((program) => <span key={program.address}>프로그램 <code>{program.address}</code></span>)}</div>
          </section>
          <EventTable snapshot={snapshot} title="발행 승인 및 실행 내역" events={issuanceEvents} onEvent={openEvent} selectedId={selectedEventId}/>
        </>}
        {snapshot && view === "alerts" && <AlertList snapshot={snapshot} onAlert={openAlert}/>}
        {snapshot && view === "evidence" && <article className="evidence-sheet" aria-label="감사 기록">
          <EvidenceDownloads snapshot={snapshot} download={(format) => void download(format)}/>
          {snapshot.mode === "replay" && <VaultComparison/>}
          <EventTable snapshot={snapshot} title="증빙이 연결된 거래" events={snapshot.events.filter((item) => item.transaction || item.evidence.approvalAccount || item.evidence.documentHash)} onEvent={openEvent}/>
        </article>}
        {view === "operations" && <Operations
          session={session} orgId={orgId} projectId={projectId} scoped={Boolean(scope)} wallet={wallet}
          ledgerActivity={live && scope ? snapshot?.events.map(({eventId, status}) => `${eventId}:${status}`).join("|") : undefined}
          changeScope={changeScope} openIdentity={() => setIdentity(true)} refreshSession={sessionReload}/>}
        <footer className="main-footer"><span><ShieldCheck size={14}/> ChainProof</span><span><Clock3 size={14}/> {snapshot?.asOfSlot ? `슬롯 ${snapshot.asOfSlot} · KST` : "Solana Devnet"}</span></footer>
      </main>
    </div>
    {identity && <IdentityDialog close={() => setIdentity(false)} session={session} orgId={orgId} onRecorded={sessionReload} wallet={wallet} setWallet={setWallet} authFailure={authFailure}/>}
    {selection && snapshot && <EventDrawer key={dialogKey} event={event} alert={selectedAlert} snapshot={snapshot}
      loading={Boolean(eventKey) && detail?.url !== eventKey} error={detail?.url === eventKey ? detail.error || null : null} close={closeDrawer}
      review={session && scope && session.permissions.includes("review") ? {session, base, reload: () => setRefresh((value) => value + 1)} : undefined}/>}
  </div>;
}
