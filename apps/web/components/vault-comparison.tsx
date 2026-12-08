import {useState} from "react";
import {Download, ShieldCheck, Wallet} from "lucide-react";
import {formatAmount, numberFormatter} from "@/lib/model";
import fixture from "../../../demo/fixtures/vault-comparison-localnet.json";
import {PanelTitle, Status} from "./dashboard";

function amount(amountRaw: string) {
  return `${formatAmount({amountRaw, decimals: fixture.decimals, mint: fixture.mint})} ${fixture.symbol}`;
}

const comparisons = [
  {
    title: "단일 키 금고", Icon: Wallet, description: "요청자 키가 소유한 SPL 토큰 계정",
    receipt: fixture.singleOwner, before: fixture.before.balances.singleOwner, after: fixture.afterOwner.balances.singleOwner,
    recipientBefore: fixture.before.balances.destination, recipientAfter: fixture.afterOwner.balances.destination,
  },
  {
    title: "ChainProof 사업 금고", Icon: ShieldCheck, description: "프로그램 PDA가 소유한 사업 금고",
    receipt: fixture.controlled, before: fixture.afterOwner.balances.controlled, after: fixture.afterControlled.balances.controlled,
    recipientBefore: fixture.afterOwner.balances.destination, recipientAfter: fixture.afterControlled.balances.destination,
  },
];

export function VaultComparison() {
  const [shown, setShown] = useState(false);
  return <section className="panel">
    <PanelTitle title="금고 통제 비교" description={`별도 Localnet 시험 프로젝트에서 같은 요청자 키로 같은 수취 계정에 ${amount(fixture.amountRaw)} 직접 이체를 요청한 거래를 재생합니다.`}>
      <button type="button" className="button" aria-expanded={shown} aria-controls="vault-comparison-results" onClick={() => setShown(value => !value)}>
        {shown ? "시험 결과 닫기" : "시험 결과 보기"}
      </button>
    </PanelTitle>
    <div className="comparison-grid" id="vault-comparison-results">
      {comparisons.map(({title, Icon, description, receipt, before, after, recipientBefore, recipientAfter}) => <div key={title}>
        <Icon size={18} aria-hidden="true"/><h3>{title}</h3>
        <p>{description}</p>
        {shown && <>
          <p><Status status={receipt.error ? "rejected" : "finalized"}/> {receipt.error ? "SPL 토큰 소유자 불일치" : "SPL 토큰 이체 완료"}</p>
          <p>금고 잔액 {amount(before)} → <strong>{amount(after)}</strong></p>
          <p>수취액 <strong>{amount(String(BigInt(recipientAfter) - BigInt(recipientBefore)))}</strong> · 확정 슬롯 {numberFormatter.format(receipt.slot)}</p>
          <details>
            <summary>거래 서명 및 RPC 응답</summary>
            <p>거래 서명 <code style={{overflowWrap: "anywhere"}}>{receipt.signature}</code></p>
            <pre>{JSON.stringify(JSON.parse(receipt.responseBody), null, 2)}</pre>
          </details>
        </>}
      </div>)}
    </div>
    {shown && <div className="panel-header">
      <p>Solana Localnet · 확정 거래 2건 · 거래 및 잔액 조회 원본</p>
      <a className="text-button" download="vault-comparison-localnet.json" href={`data:application/json;charset=utf-8,${encodeURIComponent(JSON.stringify(fixture, null, 2) + "\n")}`}>
        <Download size={14} aria-hidden="true"/> 증빙 JSON
      </a>
    </div>}
  </section>;
}
