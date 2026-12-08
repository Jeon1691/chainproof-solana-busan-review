"use client";

import {useEffect, useRef, useState, type FormEvent} from "react";
import type {components} from "@/lib/api.generated";
import {Building2, ClipboardList, KeyRound, LogIn, ShieldCheck, UsersRound} from "lucide-react";
import {api, ApiError, DEMO, formatTime, projectBase, shortAddress, type Organization, type Project, type Session} from "@/lib/model";
import {base64, importTestWallet, testWalletChain, type BrowserWallet, type ImportedWallet} from "@/lib/wallet";
import type {ControlConfig} from "@/lib/controls";
import {EmptyState, PanelTitle, Status} from "./dashboard";
import {roleLabels} from "./identity";
import {MultisigBuilder} from "./multisig-builder";
import {ControlForm} from "./control-form";

type Team = {id?: string; teamId?: string; name: string; parentId?: string | null};
type Member = {id?: string; userId?: string; name?: string; active?: boolean; endedAt?: string | null};
type Grant = {id?: string; grantId?: string; userId?: string | null; subjectUserId?: string | null; teamId?: string | null; subjectTeamId?: string | null; scopeTeamId?: string | null; projectId?: string | null; role: string; startsAt?: string | null; endsAt?: string | null; revokedAt?: string | null; status?: string; reason?: string | null};
type Change = {id?: string; requestId?: string; reason?: string; status?: string; requestedBy?: string; approvedBy?: string; action?: string; change?: {kind?: string}; createdAt?: string; appliedAt?: string; requestedAt?: string};
type Audit = {id?: string; requestId?: string; action?: string; actorId?: string; userId?: string; createdAt?: string; occurredAt?: string; reason?: string; result?: string; onchainStatus?: string; details?: unknown};
type Administration = {
  teams: Team[];
  members: Member[];
  projects: (Project | string)[];
  teamMemberships?: {teamId: string; userId: string; active?: boolean; endedAt?: string | null}[];
  projectTeams?: {projectId: string; teamId: string; active?: boolean}[];
  roleGrants: Grant[];
  changes: Change[];
  audit: Audit[];
};
type Scope = {org: Organization; project: Project};

const permissionChanges = {
  createTeam: "팀 등록",
  organizationMembership: "조직 소속 변경",
  teamMembership: "팀 소속 변경",
  projectTeam: "프로젝트 담당 팀 변경",
  grantRole: "역할 부여 요청",
  revokeRole: "역할 회수 요청",
};
type ChangeKind = keyof typeof permissionChanges;

function readProject(value: Project | string): Project {
  const project = typeof value === "string" ? {id: value} : value;
  const id = project.id || project.projectId || "";
  const defaultName = id === DEMO.projectId ? DEMO.name : id === "busan-practice" ? "심사위원 연습 사업" : id;
  return {...project, id, name: project.name || defaultName};
}

export function Operations({session, orgId, projectId, scoped, wallet, changeScope, openIdentity, refreshSession, ledgerActivity}: {
  session: Session | null; orgId: string; projectId: string; scoped: boolean; wallet: BrowserWallet | null;
  changeScope: (scope: Scope | null) => void; openIdentity: () => void; refreshSession: () => void; ledgerActivity?: string;
}) {
  const [organizationId, setOrganizationId] = useState("");
  const [organizationSession, setOrganizationSession] = useState<{orgId: string; session: Session}>();
  const [projectChoice, setProjectChoice] = useState("");
  const [administration, setAdministration] = useState<{orgId: string; data: Administration}>();
  const [adminError, setAdminError] = useState("");
  const [scopeMessage, setScopeMessage] = useState("");
  const [refresh, setRefresh] = useState(0);
  const selected = session?.organizations.find((item) => item.id === (organizationId || orgId)) || session?.organizations[0];
  const selectedId = selected?.id;
  const localSession = organizationSession?.orgId === selectedId ? organizationSession?.session : undefined;
  const canAdmin = Boolean(localSession?.permissions.includes("admin") || (scoped && selectedId === orgId && session?.permissions.includes("admin")));
  const canAudit = Boolean(scoped && selectedId === orgId && session?.permissions.includes("audit"));
  const [projectAudit, setProjectAudit] = useState<{key: string; data: Audit[]; error?: string}>();
  const projectAuditKey = `${orgId}/${projectId}`;
  const admin = administration?.orgId === selectedId ? administration?.data : undefined;
  const projects = (localSession?.projects || []).map(readProject);
  const selectedProject = projects.find((project) => project.id === (projectChoice || projectId)) || projects[0];

  useEffect(() => {
    if (!selectedId || !session) return;
    const abort = new AbortController();
    const orgBase = `/api/organizations/${encodeURIComponent(selectedId)}`;
    api<Session>(`/api/session?orgId=${encodeURIComponent(selectedId)}`, {signal: abort.signal})
      .then((data) => {setOrganizationSession({orgId: selectedId, session: data}); setScopeMessage("");})
      .catch((error: Error) => {
        if (abort.signal.aborted) return;
        setOrganizationSession(undefined);
        setScopeMessage(error.message);
      });
    if (canAdmin) {
      api<Administration>(`${orgBase}/administration`, {signal: abort.signal})
        .then((data) => {setAdministration({orgId: selectedId, data}); setAdminError("");})
        .catch((error: Error) => {if (!abort.signal.aborted) setAdminError(error.message);});
    }
    return () => abort.abort();
  }, [selectedId, session, canAdmin, refresh]);

  useEffect(() => {
    if (!canAudit) return;
    const abort = new AbortController();
    api<{audit: Audit[]}>(`/api/organizations/${encodeURIComponent(orgId)}/projects/${encodeURIComponent(projectId)}/audit`, {signal: abort.signal})
      .then((response) => setProjectAudit({key: projectAuditKey, data: response.audit}))
      .catch((error: Error) => {if (!abort.signal.aborted) setProjectAudit({key: projectAuditKey, data: [], error: error.message});});
    return () => abort.abort();
  }, [canAudit, orgId, projectId, projectAuditKey, refresh, ledgerActivity]);

  const roles = scoped && selectedId === orgId && session?.roles.length ? session.roles : localSession?.roles || [];
  const hasControls = session?.permissions.some((permission) => ["request", "approve", "execute", "review"].includes(permission));
  if (!session) return <section className="panel operations-panel">
    <PanelTitle title="기관 워크스페이스"/>
    <div className="operations-login"><span className="metric-icon mint"><Building2 size={21}/></span><div><h3>기관 운영과 심사 체험</h3><p>기관 계정으로 업무를 관리하거나 별도 실습 사업에서 기안·결재를 체험하세요.</p></div><a className="button primary" href="/judge">체험 시작</a><button className="button" onClick={openIdentity}><LogIn size={16}/> 운영자 로그인</button></div>
  </section>;

  return <>
    <section className="panel operations-panel">
      <PanelTitle title="조직 및 프로젝트 선택" description="선택한 범위로 집계·증빙·실시간 구독이 전환됩니다."/>
      <div className="scope-form">
        <label>조직<select value={selectedId || ""} onChange={(event) => {setOrganizationId(event.target.value); setProjectChoice(""); setScopeMessage("");}}>
          {session.organizations.map((org) => <option value={org.id} key={org.id}>{org.name}</option>)}
        </select></label>
        <label>프로젝트<select value={selectedProject?.id || ""} onChange={(event) => setProjectChoice(event.target.value)}>
          {!projects.length && <option value="">선택 가능한 프로젝트 없음</option>}
          {projects.map((project) => <option value={project.id} key={project.id}>{project.name}</option>)}
        </select></label>
        <button className="button primary" disabled={!selected || !selectedProject} onClick={() => {
          if (selected && selectedProject) changeScope({org: selected, project: selectedProject});
        }}><Building2 size={16}/> 프로젝트 열기</button>
        {scoped && <button className="button" onClick={() => changeScope(null)}>공개 시연 열기</button>}
      </div>
      {scopeMessage && <p className="form-feedback" role="status">{scopeMessage}</p>}
      {roles.length > 0 && <div className="role-badges operations-roles">{roles.map((role) => <span className="label-tag data-arrival" key={`${selectedId}:${projectId}:${role}`}>{roleLabels[role] || role}</span>)}</div>}
    </section>
    {scoped && hasControls && <OperatorWorkspace key={JSON.stringify([orgId, projectId, session.userId])} {...{orgId, projectId, session, wallet, openIdentity, refreshSession}}/>}
    {canAdmin && selectedId && (admin
      ? <AdministrationPanel key={selectedId} orgId={selectedId} data={admin} session={localSession || session} canAdmin={canAdmin} refresh={() => {setRefresh((count) => count + 1); refreshSession();}}/>
      : <section className="panel"><EmptyState icon={UsersRound}>{adminError || "조직 운영 현황을 불러오는 중입니다."}</EmptyState></section>)}
    {canAdmin && <details className="panel operations-multisig">
      <summary>멀티시그 만들기</summary>
      <p>서명자와 승인 기준을 정하고 내 Phantom 지갑으로 Devnet에 등록합니다.</p>
      <MultisigBuilder/>
    </details>}
    {canAudit && <AuditPanel title="프로젝트 감사 이력" audit={projectAudit?.key === projectAuditKey ? projectAudit.data : []} message={projectAudit?.error}/>}
    {canAudit && session && <RoleFollowups key={projectAuditKey} base={projectBase(projectId, orgId)} csrf={session.csrfToken}/>}
  </>;
}

type Role = keyof NonNullable<ControlConfig["roles"]>;
type SelectedKey = {wallet: ImportedWallet; cluster: "devnet" | "localnet"; role: Role; active: boolean};
const allowedRolePermissions: Record<Role, string[]> = {
  requester: ["request", "execute"],
  approver: ["approve"],
  executor: ["execute"],
  auditor: ["review"],
};

function OperatorWorkspace({orgId, projectId, session, wallet, openIdentity, refreshSession}: {
  orgId: string; projectId: string; session: Session; wallet: BrowserWallet | null; openIdentity: () => void; refreshSession: () => void;
}) {
  const [selected, setSelected] = useState<SelectedKey>();
  const [busy, setBusy] = useState(false);
  const [feedback, setFeedback] = useState("");
  const pending = useRef<AbortController>(null);
  const activeKey = useRef<ImportedWallet>(null);
  const base = projectBase(projectId, orgId);
  useEffect(() => () => {
    pending.current?.abort();
    activeKey.current?.release();
  }, []);

  function clearKey() {
    activeKey.current?.release();
    activeKey.current = null;
    setSelected(undefined);
  }

  async function selectKey(file?: File) {
    if (!file || pending.current) return;
    clearKey();
    setFeedback("");
    setBusy(true);
    const request = new AbortController();
    pending.current = request;
    let imported: ImportedWallet | undefined;
    try {
      const config = await api<Pick<ControlConfig, "cluster" | "roles">>(`${base}/controls/config`, {signal: request.signal});
      const chain = testWalletChain(config.cluster);
      if (!chain) throw new Error("Devnet 또는 로컬 주소의 Localnet 프로젝트에서 테스트 키를 가져올 수 있습니다.");
      if (!config.roles) throw new Error("프로젝트의 온체인 역할을 확인할 수 없습니다.");
      imported = await importTestWallet(file, chain);
      request.signal.throwIfAborted();
      const roleMatches = (Object.keys(allowedRolePermissions) as Role[]).filter((role) => config.roles?.[role] === imported?.address);
      const [role] = roleMatches;
      if (roleMatches.length !== 1 || !allowedRolePermissions[role].some((permission) => session.permissions.includes(permission))) {
        throw new Error("현재 계정에 배정된 온체인 역할의 테스트 키를 선택하세요.");
      }
      activeKey.current = imported;
      const cluster = chain === "solana:devnet" ? "devnet" : "localnet";
      setSelected({wallet: imported, role, cluster, active: false});
    } catch (error) {
      imported?.release();
      if (!request.signal.aborted) setFeedback(error instanceof Error ? error.message : "테스트 키를 확인하지 못했습니다.");
    } finally {
      pending.current = null;
      if (!request.signal.aborted) setBusy(false);
    }
  }

  async function connectKey() {
    if (!selected || pending.current || activeKey.current !== selected.wallet) return;
    setFeedback("");
    setBusy(true);
    const request = new AbortController();
    pending.current = request;
    try {
      const address = selected.wallet.address;
      if (!session.wallets.includes(address)) {
        const challenge = await api<{challengeId: string; message: string}>("/api/wallets/challenge", {
          csrf: session.csrfToken, body: {orgId, address}, signal: request.signal,
        });
        const signature = await selected.wallet.signMessage(new TextEncoder().encode(challenge.message));
        request.signal.throwIfAborted();
        await api("/api/wallets/link", {
          csrf: session.csrfToken, body: {orgId, challengeId: challenge.challengeId, signature: base64(signature)}, signal: request.signal,
        });
        request.signal.throwIfAborted();
        refreshSession();
      }
      setSelected({...selected, active: true});
      setFeedback("현재 프로젝트에 테스트 지갑을 연결했습니다.");
    } catch (error) {
      if (request.signal.aborted) return;
      const duplicate = error instanceof ApiError && error.status === 409;
      setFeedback(duplicate ? "이 조직에서 이미 다른 계정에 연결된 지갑입니다. 현재 역할에 배정된 별도 테스트 키를 사용하세요."
        : error instanceof Error ? error.message : "테스트 지갑을 연결하지 못했습니다.");
    } finally {
      pending.current = null;
      if (!request.signal.aborted) setBusy(false);
    }
  }

  return <>
    <section className="panel operations-panel" aria-label="테스트 키 파일 가져오기">
      <PanelTitle title="테스트 키 파일 가져오기" description="Devnet·Localnet 전용입니다. 역할별로 배정된 테스트 키를 사용하세요."/>
      <div className="evidence-meta">
        <span>키 파일은 현재 탭에서 읽습니다. 연결 시 공개 주소와 SIWS 서명만 서버로 전달합니다.</span>
        <span>운영 화면을 닫거나 계정·조직·프로젝트를 바꾸면 키를 다시 선택합니다.</span>
      </div>
      <div className="scope-form admin-form">
        <label>Solana 테스트 키 JSON<input type="file" accept=".json,application/json" disabled={busy} onChange={(event) => {
          const file = event.currentTarget.files?.[0];
          event.currentTarget.value = "";
          void selectKey(file);
        }}/></label>
        {selected && <>
          <span className="label-tag">{selected.cluster === "devnet" ? "Devnet" : "Localnet"} · {roleLabels[selected.role]} · <code title={selected.wallet.address}>{shortAddress(selected.wallet.address)}</code></span>
          {!selected.active && <button className="button primary" disabled={busy} onClick={() => void connectKey()}>테스트 지갑 연결</button>}
          <button className="button" disabled={busy} onClick={() => {clearKey(); setFeedback("현재 탭에서 테스트 키 보관을 끝냈습니다.");}}>테스트 키 비활성화</button>
        </>}
      </div>
      {feedback && <p className="form-feedback" role="status">{feedback}</p>}
    </section>
    <ControlForm {...{orgId, projectId, session, openIdentity}} wallet={selected ? selected.active ? selected.wallet : null : wallet}/>
  </>;
}

function AdministrationPanel({orgId, data, session, canAdmin, refresh}: {orgId: string; data: Administration; session: Session; canAdmin: boolean; refresh: () => void}) {
  const [kind, setKind] = useState<ChangeKind>("createTeam");
  const [message, setMessage] = useState("");
  const [busy, setBusy] = useState(false);
  const base = `/api/organizations/${encodeURIComponent(orgId)}/changes`;

  async function submit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (busy) return;
    const form = event.currentTarget;
    const fields = new FormData(form);
    const values: Record<string, FormDataEntryValue | boolean> = Object.fromEntries([...fields.entries()].filter(([key, value]) => key !== "reason" && value !== ""));
    if ("active" in values) values.active = values.active === "true";
    for (const key of ["startsAt", "endsAt"]) {
      if (typeof values[key] === "string") values[key] = new Date(values[key]).toISOString();
    }
    setBusy(true);
    setMessage("");
    try {
      await api(base, {csrf: session.csrfToken, body: {requestId: crypto.randomUUID(), reason: fields.get("reason"), change: {kind, ...values}}});
      form.reset();
      refresh();
      setMessage("변경 요청을 기록했습니다.");
    } catch (error) {
      setMessage(error instanceof Error ? error.message : "변경 요청을 기록할 수 없습니다.");
    } finally {
      setBusy(false);
    }
  }

  async function approve(id: string) {
    if (busy) return;
    setBusy(true);
    setMessage("");
    try {
      await api(`${base}/${encodeURIComponent(id)}/approve`, {csrf: session.csrfToken, body: {}});
      refresh();
      setMessage("권한 변경 승인을 기록했습니다.");
    } catch (error) {
      setMessage(error instanceof Error ? error.message : "변경 요청을 승인할 수 없습니다.");
    } finally {
      setBusy(false);
    }
  }

  const teamOptions = data.teams.map((team) => <option value={team.id || team.teamId} key={team.id || team.teamId}>{team.name}</option>);
  const userOptions = data.members.map((member) => <option value={member.userId || member.id} key={member.userId || member.id}>{member.name || member.userId || member.id}</option>);
  const projectOptions = data.projects.map(readProject).map((project) => <option value={project.id} key={project.id}>{project.name}</option>);
  return <>
    <section className="panel operations-panel">
      <PanelTitle title="팀 및 구성원"/>
      {data.teams.length ? <div className="table-scroll"><table>
        <thead><tr><th>팀</th><th>상위 팀</th><th>활성 구성원</th><th>담당 프로젝트</th></tr></thead>
        <tbody>{data.teams.map((team) => {
          const id = team.id || team.teamId;
          return <tr key={id}><th scope="row">{team.name}</th><td>{data.teams.find((item) => (item.id || item.teamId) === team.parentId)?.name || "—"}</td>
            <td>{data.teamMemberships?.filter((item) => item.teamId === id && item.active !== false && !item.endedAt).map((item) => data.members.find((member) => (member.userId || member.id) === item.userId)?.name || item.userId).join(", ") || "—"}</td>
            <td>{data.projectTeams?.filter((item) => item.teamId === id && item.active !== false).map((item) => data.projects.map(readProject).find((project) => project.id === item.projectId)?.name || item.projectId).join(", ") || "—"}</td></tr>;
        })}</tbody>
      </table></div> : <EmptyState icon={UsersRound}>등록된 팀이 없습니다.</EmptyState>}
      {data.members.length > 0 && <div className="role-badges operations-roles">{data.members.map((member) => <span className="label-tag" key={member.userId || member.id}>{member.name || member.userId || member.id}{(member.active === false || member.endedAt) && " · 소속 종료"}</span>)}</div>}
    </section>
    <section className="panel operations-panel">
      <PanelTitle title="유효 권한과 변경 요청"/>
      {data.roleGrants.length ? <div className="table-scroll"><table>
        <thead><tr><th>대상</th><th>역할</th><th>범위</th><th>유효 기간</th><th>상태</th></tr></thead>
        <tbody>{data.roleGrants.map((grant) => <tr key={grant.id || grant.grantId}>
          <td>{grant.userId || grant.subjectUserId || grant.teamId || grant.subjectTeamId || "확인 필요"}</td><td>{roleLabels[grant.role] || grant.role}</td><td>{grant.projectId || grant.scopeTeamId || "조직"}</td>
          <td>{grant.startsAt ? formatTime(grant.startsAt) : "즉시"} – {grant.endsAt ? formatTime(grant.endsAt) : "기간 제한 없음"}</td>
          <td><Status status={grant.status || (grant.revokedAt ? "revoked" : grant.endsAt && +new Date(grant.endsAt) <= Date.now() ? "expired" : "active")}/></td>
        </tr>)}</tbody>
      </table></div> : <EmptyState icon={KeyRound}>등록된 역할 부여가 없습니다.</EmptyState>}
      {canAdmin && <form className="scope-form admin-form" onSubmit={submit}>
        <label>변경 유형<select value={kind} onChange={(event) => setKind(event.target.value as ChangeKind)}>{Object.entries(permissionChanges).map(([key, label]) => <option key={key} value={key}>{label}</option>)}</select></label>
        {kind === "createTeam" && <>
          <label>팀 ID<input name="teamId" required pattern="[a-zA-Z0-9_-]+" placeholder="energy-operations"/></label>
          <label>팀 이름<input name="name" required maxLength={120}/></label>
          <label>상위 팀<select name="parentId"><option value="">상위 팀 없음</option>{teamOptions}</select></label>
        </>}
        {["organizationMembership", "teamMembership", "grantRole"].includes(kind) && <label>사용자
          {kind === "organizationMembership" ? <input name="userId" required/> : <select name="userId" required={kind === "teamMembership"}><option value="">사용자 선택</option>{userOptions}</select>}
        </label>}
        {["teamMembership", "projectTeam", "grantRole"].includes(kind) && <label>팀<select name="teamId" required={kind !== "grantRole"}><option value="">팀 선택</option>{teamOptions}</select></label>}
        {["projectTeam", "grantRole"].includes(kind) && <label>프로젝트<select name="projectId" required={kind === "projectTeam"}><option value="">{kind === "grantRole" ? "조직 또는 팀 범위" : "프로젝트 선택"}</option>{projectOptions}</select></label>}
        {kind === "grantRole" && <>
          <label>권한 범위 팀<select name="scopeTeamId"><option value="">팀 범위 미지정</option>{teamOptions}</select></label>
          <label>역할<select name="role">{Object.entries(roleLabels).map(([key, label]) => <option key={key} value={key}>{label}</option>)}</select></label>
          <label>효력 시작<input type="datetime-local" name="startsAt"/></label><label>효력 종료<input type="datetime-local" name="endsAt"/></label>
        </>}
        {kind === "revokeRole" && <label>회수할 역할<select name="grantId" required><option value="">역할 선택</option>{data.roleGrants.filter((item) => !item.revokedAt).map((grant) => <option key={grant.id || grant.grantId} value={grant.id || grant.grantId}>{roleLabels[grant.role] || grant.role} · {grant.userId || grant.teamId || shortAddress(grant.id || grant.grantId)}</option>)}</select></label>}
        {["organizationMembership", "teamMembership", "projectTeam"].includes(kind) && <label>효력<select name="active"><option value="true">등록</option><option value="false">회수</option></select></label>}
        <label>사유<input name="reason" required minLength={2} maxLength={500}/></label>
        <button className="button primary" disabled={busy}>변경 요청 기록</button>
      </form>}
      {data.changes.length > 0 && <div className="table-scroll"><table>
        <thead><tr><th>변경 요청</th><th>요청자 / 승인자</th><th>사유</th><th>상태</th><th>처리</th></tr></thead>
        <tbody>{data.changes.map((change) => {
          const id = change.id || change.requestId || "";
          const action = change.change?.kind || change.action || "";
          const status = change.status || (change.appliedAt ? "approved" : "pending");
          return <tr key={id}><td>{permissionChanges[action as ChangeKind] || action || shortAddress(id)}</td><td>{change.requestedBy || "—"} / {change.approvedBy || "—"}</td><td>{change.reason || "—"}</td><td><Status status={status}/></td>
            <td>{canAdmin && ["pending", "proposed", "submitted"].includes(status) && change.requestedBy !== session.userId && <button className="text-button" onClick={() => void approve(id)} disabled={busy}>승인</button>}</td></tr>;
        })}</tbody>
      </table></div>}
      {message && <p className="form-feedback" role="status">{message}</p>}
    </section>
    <AuditPanel title="조직 권한 감사 이력" audit={data.audit}/>
  </>;
}

type RoleFollowup = components["schemas"]["RoleFollowup"];

function RoleFollowups({base, csrf}: {base: string; csrf: string}) {
  const [entries, setEntries] = useState<RoleFollowup[]>([]);
  const [message, setMessage] = useState("");
  const [verifying, setVerifying] = useState<string | null>(null);
  useEffect(() => {
    const controller = new AbortController();
    api<{followups: RoleFollowup[]}>(base + "/role-followups", {signal: controller.signal})
      .then((data) => setEntries(data.followups))
      .catch((error: Error) => {if (!controller.signal.aborted) setMessage(error.message);});
    return () => controller.abort();
  }, [base]);

  async function verify(entry: RoleFollowup) {
    setVerifying(entry.followupId);
    setMessage("");
    try {
      const next = await api<RoleFollowup>(base + "/role-followups/" + encodeURIComponent(entry.followupId) + "/verify", {
        body: {},
        csrf,
      });
      setEntries((previous) => previous.map((item) => item.followupId === next.followupId ? next : item));
    } catch (error) {
      setMessage(error instanceof Error ? error.message : "온체인 상태를 확인할 수 없습니다.");
    } finally {
      setVerifying(null);
    }
  }

  const labels = {
    pending_verification: "확정 키 확인 대기",
    rotation_required: "온체인 조치 대기",
    resolved: "교체 확인",
  };
  return <section className="panel operations-panel">
    <PanelTitle title="온체인 권한 회수" description="웹 권한을 회수한 뒤 사업 계정에 남은 역할 키를 확인합니다."/>
    {entries.length > 0 ? <div className="table-scroll"><table>
      <thead><tr><th>사용자</th><th>역할</th><th>회수 대상 지갑</th><th>확정 상태</th><th>검증</th></tr></thead>
      <tbody>{entries.map((entry) => <tr key={entry.followupId}>
        <td>{entry.userId}{entry.expiredAt && <small> · 임시 역할 만료 {formatTime(entry.expiredAt)}</small>}</td>
        <td>{roleLabels[entry.role] || entry.role}</td>
        <td><code title={entry.wallet}>{shortAddress(entry.wallet)}</code></td>
        <td>{labels[entry.status]}{entry.finalizedSlot && <span className="label-tag">슬롯 {entry.finalizedSlot}</span>}</td>
        <td><button className="button" disabled={verifying !== null || entry.status === "resolved"} onClick={() => void verify(entry)}>
          {verifying === entry.followupId ? "확인 중" : "확정 키 조회"}
        </button></td>
      </tr>)}</tbody>
    </table></div> : <EmptyState>회수 추적이 필요한 역할이 없습니다.</EmptyState>}
    {message && <p className="form-feedback" role="status">{message}</p>}
  </section>;
}

function AuditPanel({title, audit, message}: {title: string; audit: Audit[]; message?: string}) {
  return <section className="panel operations-panel">
    <PanelTitle title={title}/>
    {audit.length > 0 ? <div className="table-scroll"><table>
      <thead><tr><th>작업</th><th>담당자</th><th>시각</th><th>결과</th></tr></thead>
      <tbody>{audit.map((entry, index) => {
        const details = entry.details as {reason?: string; onchainActionPending?: boolean} | undefined;
        const outcome = entry.onchainStatus === "pending" || details?.onchainActionPending ? "온체인 조치 대기" : entry.result || "기록됨";
        return <tr key={entry.id || `${entry.requestId}-${index}`}><td>{entry.action || "권한 변경"}<br/><small>{entry.reason || details?.reason}</small></td>
          <td>{entry.actorId || entry.userId || "—"}</td><td>{formatTime(entry.createdAt || entry.occurredAt)}</td>
          <td><span className="data-arrival" key={outcome}>{outcome}</span>{entry.details != null && <details><summary>변경 상세</summary><pre>{JSON.stringify(entry.details, null, 2)}</pre></details>}</td></tr>;
      })}</tbody>
    </table></div> : <EmptyState icon={ClipboardList}>{message || "기록된 감사 이력이 없습니다."}</EmptyState>}
    <div className="evidence-meta"><span><ShieldCheck size={14}/> 요청과 승인 주체를 각각 기록합니다.</span></div>
  </section>;
}
