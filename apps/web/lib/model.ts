import type {components} from "./api.generated";

type Schema = components["schemas"];
export type Mode = Schema["Mode"];
export type ReviewStatus = Schema["ReviewStatus"];
export type ReviewRequest = Schema["ReviewRequest"];
export type ReviewReceipt = Schema["ReviewReceipt"];
export type TokenAmount = Schema["TokenAmount"];
export type EventDetail = Schema["EventDetail"];
export type Alert = Schema["Alert"];
export type FlowEdge = Schema["FlowEdge"];
export type ProjectSnapshot = Schema["ProjectSnapshot"];

export type Organization = Schema["Organization"];
export type Project = {id: string; name?: string; projectId?: string; orgId?: string};
export type Session = Omit<Schema["SessionResponse"], "projects"> & {projects?: (Project | string)[]};

export const DEMO = {organizationId: "chainproof-demo", projectId: "busan-demo", name: "부산 물류센터 에너지 개선"};
export const numberFormatter = new Intl.NumberFormat("ko-KR");
const shortTime = new Intl.DateTimeFormat("ko-KR", {timeZone: "Asia/Seoul", hour: "2-digit", minute: "2-digit", hourCycle: "h23"});
const clockTime = new Intl.DateTimeFormat("ko-KR", {timeZone: "Asia/Seoul", hour: "2-digit", minute: "2-digit", second: "2-digit", hourCycle: "h23"});
const fullTime = new Intl.DateTimeFormat("ko-KR", {timeZone: "Asia/Seoul", month: "short", day: "numeric", hour: "2-digit", minute: "2-digit", second: "2-digit", hourCycle: "h23"});
const shortDate = new Intl.DateTimeFormat("ko-KR", {timeZone: "Asia/Seoul", month: "numeric", day: "numeric"});

export function formatTime(value: string | null | undefined, format: "long" | "short" | "date" | "clock" = "long") {
  if (!value) return "확인 필요";
  const date = new Date(value);
  if (!Number.isFinite(+date)) return "확인 필요";
  return (format === "long" ? fullTime : format === "date" ? shortDate : format === "clock" ? clockTime : shortTime).format(date);
}

export function formatAmount(value: TokenAmount | null | undefined) {
  if (!value) return "—";
  const scaled = 10n ** BigInt(value.decimals);
  const amount = BigInt(value.amountRaw);
  const magnitude = amount < 0n ? -amount : amount;
  const fractional = (magnitude % scaled).toString().padStart(value.decimals, "0").replace(/0+$/, "");
  return `${amount < 0n ? "−" : ""}${numberFormatter.format(magnitude / scaled)}${fractional ? "." + fractional : ""}`;
}

export function shortAddress(value: string | null | undefined) {
  if (!value) return "확인 필요";
  return value.length > 15 ? `${value.slice(0, 6)}…${value.slice(-5)}` : value;
}

export function categoryLabel(category: string | null | undefined) {
  if (category === "installation" || category === "0") return "설치비";
  if (["metering", "measurement", "1"].includes(category || "")) return "계측비";
  return category || "미분류";
}

export function eventUnit(event: EventDetail) {
  return event.kind === "issuance" || (event.kind === "approval" && !event.categoryId) ? "RWA" : "TEST-USD";
}

export function eventLabel(event: EventDetail) {
  if (event.kind === "funding") return "사업비 입금";
  if (event.kind === "payment") return event.categoryId ? `${categoryLabel(event.categoryId)} 지급` : "미분류 금고 출금";
  if (event.kind === "issuance") return "RWA 토큰 발행";
  if (event.kind === "approval") return event.categoryId ? `${categoryLabel(event.categoryId)} 승인` : "발행 승인";
  if (event.kind === "cancellation") return "지급 취소";
  if (event.kind === "authority_change") return "권한 변경";
  return "거래";
}

const reasons: Record<string, [string, string]> = {
  vault_balance_mismatch: ["금고 잔액 대사 불일치", "같은 확정 슬롯의 원장 잔액과 RPC 금고 잔액을 확인하세요."],
  category_cap_exceeded: ["항목 한도 초과", "요청 금액이 항목의 잔여 한도를 초과했습니다."],
  category_limit_exceeded: ["항목 한도 초과", "요청 금액이 항목의 잔여 한도를 초과했습니다."],
  project_cap_exceeded: ["사업 한도 초과", "요청 금액이 사업 전체의 잔여 한도를 초과했습니다."],
  project_limit_exceeded: ["사업 한도 초과", "요청 금액이 사업 전체의 잔여 한도를 초과했습니다."],
  amount_mismatch: ["승인 수량·금액 불일치", "요청한 수량 또는 금액이 승인 범위와 일치하지 않습니다."],
  issuance_amount_mismatch: ["발행 수량 불일치", "요청 수량이 승인된 발행 수량과 일치하지 않습니다."],
  approval_used: ["승인 재사용", "이미 사용된 승인은 한 번 더 실행할 수 없습니다."],
  approval_consumed: ["승인 재사용", "이미 사용된 승인은 한 번 더 실행할 수 없습니다."],
  approval_expired: ["승인 만료", "승인의 실행 가능 기간이 끝났습니다."],
  recipient_mismatch: ["수취인 불일치", "수취 토큰 계정을 승인 기록과 대조하세요."],
  recipient_not_allowed: ["미등록 수취인", "수취 토큰 계정이 승인된 목록에 없습니다."],
  missing_invoice: ["청구 근거 누락", "토큰 출금에 대응하는 등록 청구서를 찾을 수 없습니다."],
  missing_approval: ["승인 근거 누락", "관련 승인 기록을 검증해야 합니다."],
  mismatch: ["청구 정보 불일치", "청구 기록과 거래의 금액 또는 수취 계정을 대조하세요."],
  invoice_hash_reused: ["청구서 중복 사용", "서로 다른 지급 기안에 같은 청구서 해시가 기록됐습니다. 합계와 청구 범위를 대조하세요."],
  self_approval: ["자기 결재", "기안자와 결재자는 서로 다른 서명자여야 합니다."],
  squads_policy_changed: ["Squads 업그레이드 정책 변경", "확정 슬롯의 서명자, 정족수, 대기 시간과 별도 설정 권한을 대조하세요."],
  duplicate_payment: ["중복 지급", "같은 지급 ID의 출금이 한 건 이상 관측되었습니다."],
  unreconciled_outflow: ["미대사 출금", "확정 출금과 청구 근거 사이의 차이를 확인하세요."],
  collector_delayed: ["수집 지연", "마지막 정상 RPC 응답과 검증 슬롯을 확인하세요."],
  coverage_delayed: ["수집 지연", "마지막 정상 RPC 응답과 검증 슬롯을 확인하세요."],
  collection_delayed: ["수집 지연", "마지막 정상 RPC 응답과 검증 슬롯을 확인하세요."],
  collection_recovering: ["수집 범위 복구 중", "마지막으로 확인한 슬롯부터 확정 거래를 대조하고 있습니다."],
  execution_wait: ["실행 대기 지급", "실행 가능 슬롯과 승인 범위를 확인하세요."],
  payment_waiting: ["실행 대기 지급", "실행에 필요한 슬롯이 지날 때까지 지급은 대기합니다."],
  timelocked: ["실행 가능 슬롯 대기", "실행에 필요한 슬롯이 지날 때까지 지급은 대기합니다."],
  authority_change: ["권한·설정 변경", "변경 주체, 대상 키, 승인 이력을 함께 확인하세요."],
  program_upgrade_authority_transferred: ["프로그램 업그레이드 권한 이전", "기존 업그레이드 권한과 새 Squads Vault PDA를 확정 거래에서 대조하세요."],
};

export function reasonText(reason: string | null | undefined): [string, string] {
  if (!reason) return ["확인 필요", "판정 근거를 확인하세요."];
  return reasons[reason.toLowerCase()] || [reason, "관련 판정과 거래 기록을 확인하세요."];
}

export function statusLabel(status: string) {
  return ({
    approved: "승인됨", pending: "확인 중", finalized: "확정", rejected: "거부", needs_review: "검토 필요",
    observed: "관측", confirmed: "확인 중", processed: "처리됨", acknowledged: "검토 중", in_review: "검토 중",
    auto_cleared: "자동 해소", closed_by_auditor: "감사 취소로 종결", resolved: "해결", unacknowledged: "미확인", open: "미확인", new: "미확인",
    matched: "대사 완료", unreconciled: "미대사", cancelled: "취소됨", canceled: "취소됨",
    active: "활성", ended: "종료", expired: "만료", revoked: "회수됨", submitted: "제출됨", proposed: "기안됨",
    execution_wait: "실행 대기", approved_workflow: "결재됨", executed: "집행됨", not_applicable: "해당 없음",
  } as Record<string,string>)[status] || reasonText(status)[0];
}

export function approvalKey(event: EventDetail) {
  return event.evidence.approvalAccount || event.approvalId || event.eventId;
}

export function eventStage(event: EventDetail, asOfSlot?: string | null, terminal?: "executed" | "cancelled") {
  if (event.kind === "approval") {
    if (terminal) return terminal;
    if (!event.evidence.approvalTransaction) return "proposed";
    const ready = event.evidence.executeAfterSlot;
    return ready && asOfSlot && BigInt(ready) > BigInt(asOfSlot) ? "execution_wait" : "approved_workflow";
  }
  if (event.kind === "cancellation" && event.finality === "finalized") return "cancelled";
  if ((event.kind === "payment" || event.kind === "issuance") && event.status === "finalized") return "executed";
  return event.status === "pending" || event.status === "finalized" ? "not_applicable" : event.status;
}

export function approvalOutcomes(events: EventDetail[]) {
  const outcomes = new Map<string, "executed" | "cancelled">();
  for (const event of events) {
    if (event.finality !== "finalized") continue;
    if (event.kind === "cancellation") outcomes.set(approvalKey(event), "cancelled");
    if ((event.kind === "payment" || event.kind === "issuance") && ["finalized", "needs_review"].includes(event.status)) {
      outcomes.set(approvalKey(event), "executed");
    }
  }
  return outcomes;
}

export function provenanceLabel(event: EventDetail) {
  if (event.sourceMetadata?.provenance === "synthetic") return "가상 관측 기록";
  if (event.source === "preflight") return "사전 확인";
  if (event.sourceMetadata?.provenance === "localnet_rpc") return "로컬 테스트 RPC";
  if (event.sourceMetadata?.provenance === "devnet_rpc" || event.source === "onchain") return "온체인 RPC";
  return "출처 확인 필요";
}

export function coverageLabel(snapshot: ProjectSnapshot) {
  if (snapshot.mode === "replay") return "시나리오 재생";
  return ({healthy: "정상 수집", delayed: "갱신 지연", recovering: "누락 구간 복구 중"} as Record<string,string>)[snapshot.coverage.status] || "수집 확인 필요";
}

export function explorerLink(type: "tx" | "address", value: string, cluster: string) {
  if (!/^[1-9A-HJ-NP-Za-km-z]+$/.test(value) || !["devnet", "testnet", "mainnet-beta"].includes(cluster)) return null;
  return `https://explorer.solana.com/${type}/${value}${cluster === "mainnet-beta" ? "" : "?cluster=" + encodeURIComponent(cluster)}`;
}

export function projectBase(projectId: string, orgId?: string) {
  const path = `projects/${encodeURIComponent(projectId)}`;
  return orgId ? `/api/organizations/${encodeURIComponent(orgId)}/${path}` : `/api/${path}`;
}

export async function api<T>(path: string, {csrf, body, signal}: {csrf?: string; body?: unknown; signal?: AbortSignal} = {}): Promise<T> {
  const headers: Record<string,string> = {accept: "application/json"};
  if (body !== undefined) headers["content-type"] = "application/json";
  if (csrf) headers["x-csrf-token"] = csrf;
  const response = await fetch(path, {method: body === undefined ? "GET" : "POST", headers, body: body === undefined ? undefined : JSON.stringify(body), cache: "no-store", signal});
  if (!response.ok) {
    const error = await response.json().catch(() => ({}));
    const messages: Record<number,string> = {
      400: "입력값이나 선택한 조회 범위를 확인하세요.", 401: "로그인이 필요합니다.", 403: "이 작업을 수행할 권한이 없습니다.",
      404: "이 범위의 자료를 찾을 수 없습니다.", 409: "상태가 변경되었습니다. 새로고침 후 확인하세요.", 503: "서비스에 연결할 수 없습니다.",
    };
    throw new ApiError(messages[response.status] || "요청을 처리하지 못했습니다.", response.status, error.code);
  }
  if (response.status === 204) return undefined as T;
  return response.json() as Promise<T>;
}

export class ApiError extends Error {
  constructor(message: string, readonly status: number, readonly code?: string) {
    super(message);
  }
}
