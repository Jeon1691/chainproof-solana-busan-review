"use client";

import {useEffect, useRef, useState, type FormEvent} from "react";
import {ArrowUpRight, ClipboardCheck, KeyRound, ShieldCheck, Wallet} from "lucide-react";
import type {components} from "@/lib/api.generated";
import {api, ApiError, categoryLabel, explorerLink, projectBase, shortAddress, type Session} from "@/lib/model";
import type {Action, ControlConfig, ControlInput} from "@/lib/controls";
import type {BrowserWallet} from "@/lib/wallet";
import {PanelTitle} from "./dashboard";
import {roleLabels} from "./identity";

const actions: Record<Action, {name: string; permission: string; role: keyof NonNullable<ControlConfig["roles"]>}> = {
  propose_issuance: {name: "발행 기안", permission: "request", role: "requester"},
  approve_issuance: {name: "발행 결재", permission: "approve", role: "approver"},
  issue: {name: "발행 실행", permission: "execute", role: "requester"},
  propose_payment: {name: "지급 기안", permission: "request", role: "requester"},
  approve_payment: {name: "지급 결재", permission: "approve", role: "approver"},
  pay: {name: "지급 집행", permission: "execute", role: "executor"},
  cancel_payment: {name: "지급 취소", permission: "review", role: "auditor"},
  propose_role_update: {name: "온체인 역할 교체 기안", permission: "request", role: "requester"},
  approve_role_update: {name: "온체인 역할 교체 결재", permission: "approve", role: "approver"},
  update_role: {name: "온체인 역할 교체 실행", permission: "execute", role: "requester"},
};

type ReceiptRequest = components["schemas"]["ReceiptRequest"];
type ControlReceipt = components["schemas"]["ControlReceipt"];

function readPendingReceipts(key: string): ReceiptRequest[] | undefined {
  try {
    const data: unknown = JSON.parse(sessionStorage.getItem(key) || "[]");
    if (Array.isArray(data)) {
      return data.filter((entry): entry is ReceiptRequest => entry && typeof entry.requestId === "string" && typeof entry.signature === "string");
    }
  } catch {
    // A browser may disable session storage.
  }
}

export function ControlForm({orgId, projectId, session, wallet, openIdentity}: {orgId: string; projectId: string; session: Session; wallet: BrowserWallet | null; openIdentity: () => void}) {
  const [config, setConfig] = useState<ControlConfig>();
  const [configFailure, setConfigFailure] = useState("");
  const [action, setAction] = useState<Action>();
  const [approvalId, setApprovalId] = useState("");
  const [selectedCategory, setSelectedCategory] = useState("");
  const [busy, setBusy] = useState(false);
  const [feedback, setFeedback] = useState("");
  const [signature, setSignature] = useState("");
  const [pendingReceipts, setPendingReceipts] = useState<ReceiptRequest[]>([]);
  const receiptCheck = useRef<AbortController>(null);
  const base = projectBase(projectId, orgId);
  const receiptStorageKey = `chainproof:receipts:${JSON.stringify([session.userId, orgId, projectId])}`;
  const options = (Object.entries(actions) as [Action, typeof actions[Action]][]).filter(([key, item]) =>
    session.permissions.includes(item.permission) || (key === "cancel_payment" && session.permissions.includes("approve")));
  const chosen = action && options.some(([key]) => key === action) ? action : options[0]?.[0];
  const propose = chosen?.startsWith("propose_");
  const roleProposal = chosen === "propose_role_update";
  const needsRecipient = (propose && !roleProposal) || chosen === "issue" || chosen === "pay";
  const isIssuance = chosen?.endsWith("issuance") || chosen === "issue";
  const targetRole = chosen ? actions[chosen].role : undefined;
  const matchesRole = !!(wallet && config?.roles && targetRole && (
    config.roles[targetRole] === wallet.address || (chosen === "cancel_payment" && config.roles.approver === wallet.address)
  ));
  const isLinked = Boolean(wallet && session.wallets.includes(wallet.address));
  const currentCategory = config?.categories.find((item) => item.categoryId === selectedCategory) || config?.categories[0];

  useEffect(() => {
    const abort = new AbortController();
    api<ControlConfig>(`${base}/controls/config`, {signal: abort.signal})
      .then(setConfig).catch((error: Error) => {
        if (!abort.signal.aborted) setConfigFailure(error.message);
      });
    return () => abort.abort();
  }, [base]);

  useEffect(() => {
    setPendingReceipts(readPendingReceipts(receiptStorageKey) ?? []);
    return () => receiptCheck.current?.abort();
  }, [receiptStorageKey]);

  function randomApproval() {
    setApprovalId(Array.from(crypto.getRandomValues(new Uint8Array(32)), (byte) => byte.toString(16).padStart(2, "0")).join(""));
  }

  async function signDocument(file?: File) {
    if (!file) return;
    try {
      const hash = new Uint8Array(await crypto.subtle.digest("SHA-256", await file.arrayBuffer()));
      const input = document.getElementById("document-hash") as HTMLInputElement | null;
      if (input) input.value = Array.from(hash, (byte) => byte.toString(16).padStart(2, "0")).join("");
    } catch {
      setFeedback("파일에서 문서 해시를 계산하지 못했습니다.");
    }
  }

  function rememberReceipt(request: ReceiptRequest, keep: boolean) {
    const requests = readPendingReceipts(receiptStorageKey) ?? pendingReceipts;
    const updated = requests.filter((item) => item.requestId !== request.requestId);
    if (keep) updated.push(request);
    setPendingReceipts(updated);
    try {
      sessionStorage.setItem(receiptStorageKey, JSON.stringify(updated));
    } catch {
      // Keep the pending receipt in memory until this page closes.
    }
  }

  async function confirmReceipt(request: ReceiptRequest, signal: AbortSignal) {
    setFeedback("테스트 RPC에 제출했습니다. 확정 거래를 확인하고 있습니다.");
    for (let attempt = 0; attempt < 12; attempt++) {
      if (attempt) await new Promise((resolve) => setTimeout(resolve, 2500));
      if (signal.aborted) return;
      try {
        const receipt = await api<ControlReceipt>(`${base}/controls/receipt`, {csrf: session.csrfToken, body: request, signal});
        if (signal.aborted) return;
        if (receipt.status === "pending") continue;
        rememberReceipt(request, false);
        setFeedback(receipt.status === "succeeded"
          ? `확정 거래를 검증했습니다. 슬롯 ${receipt.slot}.`
          : `온체인에서 실패로 확정된 거래입니다. 슬롯 ${receipt.slot}.`);
        return;
      } catch (error) {
        if (signal.aborted) return;
        if (!(error instanceof TypeError) && !(error instanceof ApiError && error.status === 503)) throw error;
      }
    }
    setFeedback("확정 확인이 지연되고 있습니다. 다시 확인할 수 있습니다.");
  }

  async function retryReceipt(request: ReceiptRequest) {
    if (receiptCheck.current) return;
    const requestCheck = new AbortController();
    receiptCheck.current = requestCheck;
    setBusy(true);
    setSignature(request.signature);
    try {
      await confirmReceipt(request, requestCheck.signal);
    } catch (error) {
      setFeedback(error instanceof Error ? error.message : "확정 거래를 확인하지 못했습니다.");
    } finally {
      receiptCheck.current = null;
      setBusy(false);
    }
  }

  async function submit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (receiptCheck.current || !chosen || !config || !wallet || !matchesRole || !isLinked) return;
    const fields = new FormData(event.currentTarget);
    const input: ControlInput = {action: chosen, approvalId: approvalId.trim(),
      amount: String(fields.get("amount") || ""), documentHash: String(fields.get("documentHash") || ""),
      expiresAtSlot: String(fields.get("expiresAtSlot") || ""), recipient: String(fields.get("recipient") || ""),
      role: String(fields.get("role") || ""), replacement: String(fields.get("replacement") || ""),
      category: currentCategory?.categoryId === "installation" || currentCategory?.categoryId === "0" ? "0" : "1",
    };
    setBusy(true);
    setFeedback("");
    setSignature("");
    const requestCheck = new AbortController();
    receiptCheck.current = requestCheck;
    try {
      const {prepareControl} = await import("@/lib/controls");
      const prepared = await prepareControl(config, input, wallet);
      const requestId = crypto.randomUUID();
      const authorization: components["schemas"]["ControlRequest"] = {
        action: chosen, address: wallet.address, requestId, approvalId: input.approvalId, transactionMessage: prepared.transactionMessage,
      };
      const decision = await api<components["schemas"]["ControlAuthorization"]>(`${base}/controls/authorize`, {
        csrf: session.csrfToken, body: authorization, signal: requestCheck.signal,
      });
      if (!decision.authorized) throw new Error("이 거래의 권한 확인을 완료하지 못했습니다.");
      setFeedback("웹 권한을 확인했습니다. 테스트 네트워크 거래 서명을 요청하고 있습니다.");
      const submitted = await prepared.signAndSubmit();
      setSignature(submitted);
      const receipt = {requestId, signature: submitted};
      rememberReceipt(receipt, true);
      if (!requestCheck.signal.aborted) await confirmReceipt(receipt, requestCheck.signal);
    } catch (error) {
      setFeedback(error instanceof ApiError ? error.message : error instanceof Error ? error.message : "거래를 제출하지 못했습니다.");
    } finally {
      receiptCheck.current = null;
      setBusy(false);
    }
  }

  return <section className="panel operations-panel">
    <PanelTitle title="발행·지급 업무" description="기안, 독립 결재, 집행을 동일한 승인 ID로 연결합니다."><span className="label-tag"><ShieldCheck size={14}/> 테스트 네트워크</span></PanelTitle>
    {configFailure && <p className="form-feedback" role="status">{configFailure}</p>}
    {config && <div className="evidence-meta controls-meta"><span>사업 계정 <strong title={config.projectAccount || ""}>{shortAddress(config.projectAccount)}</strong></span><span>네트워크 <strong>{config.cluster}</strong></span><span>지급 실행 대기 <strong>{config.paymentDelaySlots} 슬롯</strong></span></div>}
    {!wallet && <div className="controls-wallet"><Wallet size={17}/><span>프로젝트의 온체인 역할에 등록된 지갑을 연결하세요.</span><button className="button" onClick={openIdentity}>지갑 연결</button></div>}
    {wallet && <div className="controls-wallet"><Wallet size={17}/><span>활성 지갑 <code>{shortAddress(wallet.address)}</code>{wallet.kind === "temporary" && " · 임시 테스트 키"}{(!matchesRole || !isLinked) && " · 작업의 등록 지갑과 일치하는지 확인하세요."}</span></div>}
    {chosen && <form className="scope-form admin-form control-form" onSubmit={submit}>
      <label>작업<select value={chosen} disabled={busy} onChange={(event) => setAction(event.target.value as Action)}>
        {options.map(([key, item]) => <option value={key} key={key}>{item.name}</option>)}
      </select></label>
      <label>승인 ID<span className="input-action"><input required pattern="[0-9a-f]{64}" autoComplete="off" value={approvalId} onChange={(event) => setApprovalId(event.target.value)} placeholder="32바이트 16진수"/>{propose && <button type="button" className="icon-button" onClick={randomApproval} title="승인 ID 만들기" aria-label="승인 ID 만들기"><KeyRound size={15}/></button>}</span></label>
      {needsRecipient && <label>{isIssuance ? "최소 단위 수량" : "최소 단위 금액"}<input name="amount" inputMode="numeric" pattern="[1-9][0-9]{0,19}" required placeholder={`decimals ${isIssuance ? config?.rwaDecimals ?? "—" : config?.paymentDecimals ?? "—"}`}/></label>}
      {chosen === "propose_payment" && <label>비용 항목<select name="category" value={currentCategory?.categoryId || ""} onChange={(event) => setSelectedCategory(event.target.value)}>
        {config?.categories.map((item) => <option key={item.categoryId} value={item.categoryId}>{categoryLabel(item.categoryId)}</option>)}
      </select></label>}
      {needsRecipient && <label>수취 토큰 계정
        {chosen === "propose_payment" && currentCategory?.recipients.length ? <select key={currentCategory.categoryId} name="recipient" required>{currentCategory.recipients.map((item) => <option key={item} value={item}>{item}</option>)}</select> : <input name="recipient" pattern="[1-9A-HJ-NP-Za-km-z]{32,44}" required/>}
      </label>}
      {propose && <label>만료 슬롯<input name="expiresAtSlot" inputMode="numeric" pattern="[1-9][0-9]{0,19}" required/></label>}
      {roleProposal && <>
        <label>교체할 온체인 역할<select name="role">{["requester", "approver", "executor", "auditor"].map((key, index) => <option value={index} key={key}>{roleLabels[key]}</option>)}</select></label>
        <label>새 지갑 주소<input name="replacement" pattern="[1-9A-HJ-NP-Za-km-z]{32,44}" required/></label>
      </>}
      {propose && !roleProposal && <>
        <label>근거 문서 해시<input id="document-hash" name="documentHash" required pattern="[0-9a-f]{64}" placeholder="SHA-256 · 32바이트 16진수"/></label>
        <label>문서 파일에서 해시 계산<input type="file" onChange={(event) => void signDocument(event.target.files?.[0])}/></label>
      </>}
      <button className="button primary" aria-busy={busy} disabled={busy || !matchesRole || !isLinked}>
        {busy ? <span className="spinner transaction-spinner" aria-hidden="true"/> : <ClipboardCheck size={16}/>}
        {busy ? "처리 중" : "지갑 서명 및 제출"}
      </button>
    </form>}
    {targetRole && <div className="evidence-meta"><span>요구 역할 <strong>{roleLabels[targetRole]}</strong></span>{config?.roles && <span>등록 지갑 <code title={config.roles[targetRole]}>{shortAddress(config.roles[targetRole])}</code></span>}</div>}
    <div role="status">{feedback && <p className="form-feedback data-arrival" key={feedback}>{feedback} {signature && (config?.cluster === "devnet"
      ? <a href={explorerLink("tx", signature, "devnet") || "#"} target="_blank" rel="noreferrer">Explorer에서 보기 <ArrowUpRight size={14}/></a>
      : <code>{signature}</code>)}</p>}</div>
    {!busy && pendingReceipts.map((request) => <button key={request.requestId} type="button" className="button" onClick={() => void retryReceipt(request)}>확정 다시 확인 <code>{shortAddress(request.signature)}</code></button>)}
  </section>;
}
