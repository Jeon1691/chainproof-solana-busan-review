import {ArrowUpRight} from "lucide-react";
import transfer from "../../../demo/fixtures/devnet-governance.json";
import {explorerLink, formatTime, type ProjectSnapshot} from "@/lib/model";

const external = {target: "_blank", rel: "noreferrer"} as const;
const proposalStatus: Record<string, string> = {draft: "초안", active: "투표 중", approved: "승인됨 · 실행 대기", executing: "실행 중"};

function timelock(seconds: number) {
  if (seconds === 0) return "없음";
  if (seconds % 3600 === 0) return `${seconds / 3600}시간`;
  if (seconds % 60 === 0) return `${seconds / 60}분`;
  return `${seconds}초`;
}

export function UpgradeGovernance({snapshot, showProposals = false}: {snapshot: ProjectSnapshot; showProposals?: boolean}) {
  const authority = snapshot.programUpgradeAuthority;
  const squads = authority?.squads;
  const recordedVault = snapshot.mode === "live" && snapshot.cluster === transfer.network
    && authority?.program === transfer.programId && authority.programData === transfer.programData
    && authority.status === "upgradable" && authority.authority === transfer.vault;
  const transferEvent = snapshot.events.find(event => event.transaction?.signature === transfer.transferSignature);
  const observed = authority?.observedSlot;
  const label = authority?.status === "immutable" ? "권한 제거 확인"
    : squads || recordedVault ? "Squads Vault가 업그레이드 권한 보유"
    : authority?.status === "upgradable" ? "업그레이드 가능 · 권한 유형 미확인" : "확정 상태 미확인";

  return <section className="upgrade-governance" aria-labelledby="upgrade-heading">
    <h3 id="upgrade-heading">프로그램 업그레이드 권한</h3>
    <dl className="evidence-register governance-register">
      <div><dt>권한 상태</dt><dd><strong>{label}</strong></dd></div>
      {authority?.authority && <div className="address-record"><dt>{squads || recordedVault ? "Vault PDA · 인덱스 0" : "권한 계정"}</dt><dd><code>{authority.authority}</code></dd></div>}
      {squads && <>
        <div className="address-record"><dt>Multisig PDA</dt><dd><a href={explorerLink("address", squads.multisig, snapshot.cluster) || undefined} {...external}><code>{squads.multisig}</code></a></dd></div>
        <div><dt>현재 정족수</dt><dd>{squads.threshold}-of-{squads.members.length}</dd></div>
        <div><dt>현재 실행 대기</dt><dd>{timelock(squads.timeLockSeconds)}</dd></div>
        <div className="address-record"><dt>별도 설정 권한</dt><dd>{squads.configAuthority ? <code>{squads.configAuthority}</code> : "없음"}</dd></div>
      </>}
      {observed && <div><dt>구성 기록 슬롯</dt><dd>{observed}</dd></div>}
      {recordedVault && <div><dt>권한 이전</dt><dd>
        <a className="text-button" href={explorerLink("tx", transfer.transferSignature, transfer.network) || undefined} {...external}>권한 이전 거래 <ArrowUpRight size={13} aria-hidden="true"/></a>
        {transferEvent?.occurredAt && <span> · {formatTime(transferEvent.occurredAt)} KST</span>}
      </dd></div>}
    </dl>
    {recordedVault && !squads && <p className="status-text status-warning">현재 Squads 구성 조회 대기</p>}
    {showProposals && squads && <>
      <h3>현재 서명자</h3>
      <ul className="governance-members">{squads.members.map(member => <li key={member.address}>
        <code>{member.address}</code>
        <span>{[[1, "제안"], [2, "투표"], [4, "실행"]].filter(([permission]) => (member.permissionsMask & Number(permission)) !== 0).map(([, name]) => name).join(" · ") || "권한 없음"}</span>
      </li>)}</ul>
      <h3>대기 중인 제안</h3>
      {squads.proposals.length > 0 ? <ul className="governance-members">{squads.proposals.map(item => <li key={item.address}>
        <a className="text-button" href={explorerLink("address", item.address, snapshot.cluster) || undefined} {...external}>제안 {item.index} <ArrowUpRight size={13} aria-hidden="true"/></a>
        <span>{proposalStatus[item.status]}</span>
      </li>)}</ul> : <p>{squads.proposalsComplete ? "대기 중인 제안이 없습니다." : "조회한 범위에 대기 중인 제안이 없습니다."}</p>}
      {!squads.proposalsComplete && <p className="judge-footnote">최근 제안 인덱스 32개를 확인했습니다.</p>}
      <a className="text-button" href="https://docs.squads.so/main/navigating-your-squad/settings" {...external}>Squads 설정 안내 <ArrowUpRight size={13} aria-hidden="true"/></a>
    </>}
  </section>;
}
