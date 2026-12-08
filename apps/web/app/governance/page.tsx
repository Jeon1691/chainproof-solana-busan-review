import {ArrowLeft} from "lucide-react";
import {GovernanceRecord} from "@/components/governance-record";

export default function GovernancePage() {
  return <main className="judge-shell">
    <header className="judge-header">
      <a className="text-button" href="/"><ArrowLeft size={17} aria-hidden="true"/> ChainProof 콘솔</a>
      <span className="devnet-badge">Devnet</span>
    </header>
    <section className="judge-intro">
      <h1>업그레이드 거버넌스</h1>
      <p>프로그램 업그레이드 권한, Squads의 현재 서명자와 대기 중인 제안을 확인합니다.</p>
    </section>
    <GovernanceRecord/>
    <a href="/operations" className="text-button">기관 운영에서 멀티시그 만들기</a>
  </main>;
}
