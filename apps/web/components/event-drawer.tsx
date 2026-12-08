"use client";

import {useEffect, useRef, useState, type FormEvent, type ReactNode} from "react";
import {ArrowUpRight, CircleHelp, Code2, FileCheck2, Shield, X} from "lucide-react";
import {ApiError, api, approvalKey, approvalOutcomes, categoryLabel, eventLabel, eventStage, eventUnit, explorerLink, formatAmount, formatTime, provenanceLabel, reasonText, shortAddress, type Alert, type EventDetail, type ProjectSnapshot, type ReviewRequest, type ReviewReceipt, type Session} from "@/lib/model";
import {keepDialogFocus} from "@/lib/dialog-focus";
import {EmptyState, Status} from "./dashboard";

function Field({name, children}: {name: string; children?: ReactNode}) {
  return <div><dt>{name}</dt><dd>{children ?? "확인 필요"}</dd></div>;
}

function TransactionAnchor({signature, cluster, synthetic, children}: {signature: string; cluster: string; synthetic: boolean; children?: ReactNode}) {
  const href = synthetic ? null : explorerLink("tx", signature, cluster);
  return href ? <a href={href} target="_blank" rel="noreferrer">{children || signature}<ArrowUpRight size={13}/></a> : <code>{signature}</code>;
}

const attemptRules: Record<string, [string, string]> = {
  self_approval: ["자신이 기안한 지급을 결재하려 함", "기안자와 결재자는 서로 달라야 함"],
  recipient_not_allowed: ["허용 목록 밖 수취인으로 지급을 기안하려 함", "지정 항목의 허용 목록에 포함된 수취인만 허용"],
  approval_consumed: ["사용이 끝난 승인으로 다시 실행하려 함", "하나의 승인은 한 번만 사용 가능"],
  category_cap_exceeded: ["항목 잔여 한도를 넘는 금액을 지급하려 함", "지급 요청액은 항목 잔여 한도 이하여야 함"],
  amount_mismatch: ["승인된 수량이나 금액과 다른 값으로 실행하려 함", "실행 수량과 금액은 승인 기록과 일치해야 함"],
};

type RawOutcome = {
  transaction?: {message?: {instructions?: {programId?: string; accounts?: string[]}[]; accountKeys?: {pubkey: string; signer: boolean}[]}};
  meta?: {err?: {InstructionError?: [number, {Custom?: number}]}};
};

function rejectionReceipt(event: EventDetail, snapshot: ProjectSnapshot) {
  const raw = event.rawTransaction as (RawOutcome & {result?: RawOutcome}) | null;
  const tx = raw?.result || raw;
  const index = event.transaction?.instructionIndex;
  if (index == null || event.transaction?.innerInstructionIndex != null) return;
  const failure = tx?.meta?.err?.InstructionError;
  const message = tx?.transaction?.message;
  const instruction = message?.instructions?.[index];
  if (failure?.[0] !== index || !instruction?.programId
      || !snapshot.programs.some(program => program.address === instruction.programId)) return;
  const listed = instruction.accounts?.[2];
  const actor = typeof listed === "string" && message?.accountKeys?.some(key => key.pubkey === listed && key.signer) ? listed : undefined;
  return {actor, error: failure[1]?.Custom};
}

export function EventDrawer({event, alert, snapshot, loading, error, close, review}: {
  event: EventDetail | null; alert: Alert | null; snapshot: ProjectSnapshot; loading: boolean; error: string | null; close: () => void;
  review?: {session: Session; base: string; reload: () => void};
}) {
  const dialog = useRef<HTMLDialogElement>(null);
  const [reason, setReason] = useState("");
  const [reviewFeedback, setReviewFeedback] = useState("");
  const [submitting, setSubmitting] = useState(false);
  useEffect(() => {
    const element = dialog.current;
    element?.showModal();
    return () => element?.close();
  }, []);
  const matches = event ? snapshot.spendLimits.find((limit) => limit.categoryId === event.categoryId) : null;
  const synthetic = event?.sourceMetadata?.provenance === "synthetic";
  const policy = alert?.reasonCode || event?.reasonCode;
  const mode = event ? eventUnit(event) : "";
  const stage = event && eventStage(event, snapshot.asOfSlot, approvalOutcomes(snapshot.events).get(approvalKey(event)));
  const approvalOnly = event?.kind === "approval";
  const attackRule = event?.status === "rejected" && policy ? attemptRules[policy] : undefined;
  const rejected = event?.status === "rejected";
  const receipt = event && rejected ? rejectionReceipt(event, snapshot) : undefined;
  const hasRelatedApproval = Boolean(event?.approvalId || event?.paymentId
    || event?.evidence.proposalTransaction || event?.evidence.approvalTransaction);
  const canReview = Boolean(review && alert && snapshot.mode === "live" && !alert.autoCleared && alert.reviewStatus !== "resolved");
  const defaultReviewStatus = alert?.reviewStatus === "open" ? "in_review" : "resolved";

  async function submitReview(submission: FormEvent<HTMLFormElement>) {
    submission.preventDefault();
    if (!canReview || !review || !alert || submitting) return;
    setSubmitting(true);
    setReviewFeedback("");
    try {
      const body: ReviewRequest = {requestId: crypto.randomUUID(), status: defaultReviewStatus, reason: reason.trim()};
      await api<ReviewReceipt>(`${review.base}/alerts/${encodeURIComponent(alert.alertId)}/reviews`, {csrf: review.session.csrfToken, body});
      setReason("");
      setReviewFeedback("검토 이력을 저장했습니다.");
      review.reload();
    } catch (error) {
      setReviewFeedback(error instanceof ApiError ? error.message : "검토 이력을 저장하지 못했습니다.");
    } finally {
      setSubmitting(false);
    }
  }

  return <dialog ref={dialog} className="drawer" role="dialog" aria-modal="true" aria-labelledby="drawer-heading" onKeyDown={keepDialogFocus} onCancel={(action) => {action.preventDefault(); close();}} onClick={(action) => {if (action.target === action.currentTarget) close();}}>
    <div className="drawer-content">
      <div className="drawer-head"><div><span className="eyebrow">{alert ? "경보 증빙" : "거래 증빙"}</span><h2 id="drawer-heading">{policy ? reasonText(policy)[0] : event ? eventLabel(event) : "거래 상세"}</h2></div><button className="icon-button" aria-label="상세 닫기" onClick={close} autoFocus><X size={20}/></button></div>
      {event && <>
        {attackRule ? <section className="rejection-summary" aria-label="거부 판정">
          <dl>
            <Field name="시도">{receipt?.actor && <><code title={receipt.actor}>{shortAddress(receipt.actor)}</code>{" 키가 "}</>}{attackRule[0]}</Field>
            <Field name="판정"><Status status="rejected"/>{" · 규칙 "} {attackRule[1]}{receipt?.error != null && <> · 오류 코드 <code>{receipt.error}</code></>}</Field>
            <Field name="영향">{receipt && event.finality === "finalized" ? "금고·한도 변화 없음" : event.source === "preflight" ? "온체인 미제출" : loading ? "원본에서 확인 중" : "확정 실패 근거 확인 필요"}</Field>
            {receipt?.actor && <Field name="시도 서명 키"><code>{receipt.actor}</code></Field>}
          </dl>
        </section> : <div className="drawer-summary">
          <div><span>{rejected ? "요청 금액·수량" : "거래 금액·수량"}</span><strong>{event.amount ? <>{formatAmount(event.amount)} <small>{mode}</small></> : "해당 없음"}</strong></div>
          <div className="drawer-stage"><span>업무 상태</span>{" "}<Status status={stage || "not_applicable"}/></div>
        </div>}
        {!attackRule && policy && <div className="callout warning-callout"><Shield size={17}/><div><strong>{reasonText(policy)[0]}</strong><p>{reasonText(policy)[1]}</p></div></div>}
        {loading && !event.rawTransaction && <p className="drawer-loading" role="status">원본 거래를 조회하는 중입니다.</p>}
        {error && <p className="drawer-loading" role="alert">{error}</p>}
        <section><h3>거래 정보</h3><dl>
          <Field name="기록 출처">{provenanceLabel(event)}{synthetic ? " · 테스트 데이터" : ""}</Field>
          <Field name="거래 시각 / 관측 시각">{event.occurredAt ? formatTime(event.occurredAt) : "해당 없음"} / {formatTime(event.observedAt)}</Field>
          <Field name="확정 상태">{event.finality ? <Status status={event.finality}/> : event.source === "preflight" ? "온체인 미제출" : "해당 없음"}</Field>
          <Field name="거래 서명">{event.transaction ? <TransactionAnchor signature={event.transaction.signature} cluster={snapshot.cluster} synthetic={synthetic}/> : event.source === "preflight" ? "온체인 미제출" : "해당 없음"}</Field>
          {event.transaction && <>
            <Field name="슬롯"><code>{event.transaction.slot}</code></Field>
            <Field name="명령 인덱스"><code>{event.transaction.instructionIndex}</code>{event.transaction.innerInstructionIndex != null && <> · 내부 명령 <code>{event.transaction.innerInstructionIndex}</code></>}</Field>
          </>}
          <Field name="송금 토큰 계정">{event.sourceAccount ? <code>{event.sourceAccount}</code> : approvalOnly || rejected ? "해당 없음" : undefined}</Field>
          <Field name="수취 토큰 계정">{event.recipientAccount ? <code>{event.recipientAccount}</code> : "해당 없음"}</Field>
          <Field name="Mint / 정수 금액">{event.amount ? <><code>{event.amount.mint}</code><br/><code>{event.amount.amountRaw}</code> · 소수 자릿수 {event.amount.decimals}</> : "해당 없음"}</Field>
          {event.categoryId && <Field name="비용 항목">{categoryLabel(event.categoryId)}</Field>}
          {matches && <Field name="스냅샷 한도 / 확정 사용 / 잔여">{formatAmount(matches.cap)} / {formatAmount(matches.finalizedUsed)} / {formatAmount(matches.remaining)} TEST-USD</Field>}
        </dl></section>
        {(!rejected || hasRelatedApproval) && <section><h3>{rejected ? "관련 승인 기록" : "승인 및 청구 대사"}</h3><dl>
          <Field name="승인 ID">{event.approvalId && <code>{event.approvalId}</code>}</Field>
          {event.paymentId && <Field name="지급 ID"><code>{event.paymentId}</code></Field>}
          <Field name="승인 수량·금액">{event.evidence?.approvedAmount && `${formatAmount(event.evidence.approvedAmount)} ${mode}`}</Field>
          {event.evidence?.expiresAtSlot && <Field name="만료 슬롯"><code>{event.evidence.expiresAtSlot}</code></Field>}
          {event.evidence?.executeAfterSlot && <Field name="실행 가능 슬롯"><code>{event.evidence.executeAfterSlot}</code>{snapshot.asOfSlot && BigInt(event.evidence.executeAfterSlot) > BigInt(snapshot.asOfSlot) && ` · ${BigInt(event.evidence.executeAfterSlot) - BigInt(snapshot.asOfSlot)} 슬롯 대기`}</Field>}
          <Field name="승인 계정">{event.evidence?.approvalAccount && <code>{event.evidence.approvalAccount}</code>}</Field>
          <Field name="문서 해시">{event.evidence?.documentHash && <code>{event.evidence.documentHash}</code>}</Field>
          <Field name="기안자">{event.evidence?.proposer && <code>{event.evidence.proposer}</code>}</Field>
          <Field name="결재자">{event.evidence?.approver && <code>{event.evidence.approver}</code>}</Field>
          {event.evidence?.proposalTransaction && <Field name="기안 거래"><TransactionAnchor signature={event.evidence.proposalTransaction.signature} cluster={snapshot.cluster} synthetic={synthetic}/></Field>}
          {event.evidence?.approvalTransaction && <Field name="결재 거래"><TransactionAnchor signature={event.evidence.approvalTransaction.signature} cluster={snapshot.cluster} synthetic={synthetic}/></Field>}
          <Field name="청구서 버전">{event.evidence?.invoiceVersion ?? (approvalOnly ? "해당 없음" : undefined)}</Field>
          <Field name="대사 결과">{event.reconciliation ? <Status status={event.reconciliation}/> : approvalOnly || rejected ? "해당 없음" : undefined}</Field>
          {event.evidence?.details?.length ? <Field name="판정 근거">{event.evidence.details.join(" · ")}</Field> : null}
        </dl></section>}
        <details className="raw-detail"><summary><Code2 size={16}/> 거래 원본 JSON</summary>{event.rawTransaction != null ? <pre>{JSON.stringify(event.rawTransaction, null, 2)}</pre> : <p>{loading ? "원본을 불러오고 있습니다." : "현재 범위에 저장된 원본 거래가 없습니다."}</p>}</details>
      </>}
      {!event && alert?.kind === "authority" && <section><h3>온체인 구성</h3><a className="text-button" href="/governance">업그레이드 거버넌스 보기 <ArrowUpRight size={13}/></a></section>}
      {!event && alert?.kind !== "authority" && <EmptyState icon={CircleHelp}>{loading ? "거래 상세를 불러오는 중입니다." : error || "연결된 거래를 확인할 수 없습니다."}</EmptyState>}
      {alert && <section className="review-section"><h3><FileCheck2 size={17}/> 경보 검토</h3><dl>
        <Field name="검토 상태"><Status status={alert.cancellationTransaction ? "closed_by_auditor" : alert.autoCleared ? "auto_cleared" : alert.reviewStatus}/></Field>
        {alert.cancellationTransaction && <Field name="종결 근거"><TransactionAnchor signature={alert.cancellationTransaction.signature} cluster={snapshot.cluster} synthetic={synthetic}>감사 취소 거래</TransactionAnchor></Field>}
        {alert.reviewReason && <Field name="검토 사유">{alert.reviewReason}</Field>}
        {alert.reviewedAt && <Field name="검토 시각">{formatTime(alert.reviewedAt)}</Field>}
      </dl>
      {canReview && <form onSubmit={submitReview} className="review-form">
        <label>변경할 상태<input value={defaultReviewStatus === "in_review" ? "검토 중" : "해결"} readOnly/></label>
        <label>검토 사유<textarea value={reason} onChange={(change) => setReason(change.target.value)} minLength={2} maxLength={500} required/></label>
        <button className="button primary" disabled={submitting}>검토 기록 저장</button>
      </form>}
      {reviewFeedback && <p className="form-feedback" role="status">{reviewFeedback}</p>}</section>}
    </div>
  </dialog>;
}
