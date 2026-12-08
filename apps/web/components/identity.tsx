"use client";

import {useEffect, useRef, useState} from "react";
import {ArrowUpRight, KeyRound, LogIn, LogOut, ShieldCheck, UserRound, Wallet, X} from "lucide-react";
import {api, DEMO, shortAddress, type Organization, type Session} from "@/lib/model";
import {base64, temporaryWallet, walletFromExtension, type BrowserWallet} from "@/lib/wallet";

export const roleLabels: Record<string, string> = {
  org_admin: "조직 관리자", team_admin: "팀 관리자", project_admin: "프로젝트 관리자",
  requester: "기안자", approver: "결재자", executor: "집행자", auditor: "감사자", viewer: "조회자",
};

export function IdentityDialog({close, session, orgId, onRecorded, wallet, setWallet, authFailure}: {
  close: () => void; session: Session | null; orgId: string; onRecorded: () => void;
  wallet: BrowserWallet | null; setWallet: (wallet: BrowserWallet | null) => void; authFailure?: string;
}) {
  const dialog = useRef<HTMLDialogElement>(null);
  const [organizations, setOrganizations] = useState<Organization[]>([]);
  const [loginOrg, setLoginOrg] = useState(DEMO.organizationId);
  const [message, setMessage] = useState("");
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    const element = dialog.current;
    element?.showModal();
    return () => element?.close();
  }, []);

  useEffect(() => {
    if (session) return;
    const abort = new AbortController();
    api<Organization[] | {organizations: Organization[]}>("/auth/organizations", {signal: abort.signal})
      .then((data) => {
        const items = Array.isArray(data) ? data : data.organizations;
        if (!items?.length) return;
        setOrganizations(items);
        setLoginOrg(items.find((item) => item.id === DEMO.organizationId)?.id || items[0].id);
      }).catch(() => {});
    return () => abort.abort();
  }, [session]);

  async function connect(kind: BrowserWallet["kind"]) {
    if (!session || busy) return;
    setBusy(true);
    setMessage("");
    try {
      const connected = kind === "extension" ? await walletFromExtension() : await temporaryWallet();
      if (session.wallets?.includes(connected.address)) {
        setWallet(connected);
        setMessage("연결된 지갑을 활성화했습니다.");
        return;
      }
      const challenge = await api<{challengeId: string; message: string; expiresAt: string}>("/api/wallets/challenge", {
        csrf: session.csrfToken, body: {orgId, address: connected.address},
      });
      const signature = await connected.signMessage(new TextEncoder().encode(challenge.message));
      await api("/api/wallets/link", {csrf: session.csrfToken, body: {orgId, challengeId: challenge.challengeId, signature: base64(signature)}});
      setWallet(connected);
      onRecorded();
      setMessage("SIWS 서명을 확인하고 지갑을 연결했습니다.");
    } catch (error) {
      setMessage(error instanceof Error ? error.message : "지갑을 연결할 수 없습니다.");
    } finally {
      setBusy(false);
    }
  }

  async function unlink(address: string) {
    if (busy || !session) return;
    setBusy(true);
    setMessage("");
    try {
      await api("/api/wallets/unlink", {csrf: session.csrfToken, body: {orgId, address}});
      if (wallet?.address === address) setWallet(null);
      onRecorded();
      setMessage("지갑 연결을 해제했습니다.");
    } catch (error) {
      setMessage(error instanceof Error ? error.message : "연결을 해제하지 못했습니다.");
    } finally {
      setBusy(false);
    }
  }

  async function logout() {
    if (busy || !session) return;
    setBusy(true);
    setMessage("");
    try {
      await api("/auth/logout", {csrf: session.csrfToken, body: {orgId}});
      setWallet(null);
      onRecorded();
      close();
    } catch (error) {
      setMessage(error instanceof Error ? error.message : "로그아웃할 수 없습니다.");
    } finally {
      setBusy(false);
    }
  }

  return <dialog ref={dialog} className="identity-dialog" aria-labelledby="identity-title" onCancel={(event) => {event.preventDefault(); close();}} onClick={(event) => {if (event.currentTarget === event.target) close();}}>
    <div className="identity-content">
      <div className="drawer-head"><div><span className="eyebrow">ChainProof 운영</span><h2 id="identity-title">{session ? "계정 및 지갑" : "운영자 로그인"}</h2></div><button className="icon-button" onClick={close} aria-label="계정 창 닫기"><X size={20}/></button></div>
      {session ? <>
        <div className="identity-account"><UserRound size={20}/><div><strong>{session.userId}</strong><p>{session.organizations.find((org) => org.id === orgId)?.name || orgId}</p></div></div>
        <div className="role-badges">{session.roles.map((role) => <span className="label-tag" key={role}>{roleLabels[role] || role}</span>)}</div>
        <section><h3><Wallet size={17}/> Solana 테스트 지갑</h3>
          {!!session.wallets?.length && <ul className="wallet-list">{session.wallets.map((address) => <li key={address}><code title={address}>{shortAddress(address)}</code>{wallet?.address === address && <span className="status-pill status-success">사용 중</span>}<button className="text-button" disabled={busy} onClick={() => void unlink(address)}>연결 해제</button></li>)}</ul>}
          <p>계정과 지갑을 연결하려면 일회성 메시지에 서명합니다.</p>
          <div className="identity-actions"><button className="button primary" disabled={busy} onClick={() => void connect("extension")}><Wallet size={16}/> Phantom 연결</button>
            {orgId === DEMO.organizationId && <button className="button" disabled={busy} onClick={() => void connect("temporary")}><KeyRound size={16}/> 임시 테스트 지갑</button>}
          </div>
          {orgId === DEMO.organizationId && <small>임시 키는 현재 브라우저 탭에만 보관됩니다.</small>}
        </section>
        <button className="button" disabled={busy} onClick={() => void logout()}><LogOut size={16}/> 로그아웃</button>
      </> : <>
        <p>소속 기관의 인증 계정으로 로그인해 배정된 프로젝트에 접근하세요.</p>
        {authFailure && <p className="form-feedback" role="status">{authFailure}</p>}
        <label>로그인 기관<select value={loginOrg} onChange={(event) => setLoginOrg(event.target.value)}>
          {(organizations.length ? organizations : [{id: DEMO.organizationId, name: "ChainProof 체험 조직"}]).map((org) => <option value={org.id} key={org.id}>{org.name}</option>)}
        </select></label>
        <a className="button primary" href={`/auth/login?orgId=${encodeURIComponent(loginOrg)}`}><LogIn size={16}/> 기관 계정으로 로그인 <ArrowUpRight size={14}/></a>
        <p className="identity-note"><ShieldCheck size={16}/> 공개 시연은 로그인 없이 열람할 수 있습니다.</p>
      </>}
      {message && <p className="form-feedback" role="status">{message}</p>}
    </div>
  </dialog>;
}
