import {ArrowLeft, ArrowUpRight, FileCheck2, ShieldCheck} from "lucide-react";
import {JudgeLab} from "@/components/judge-lab";

export default function JudgePage() {
  return <main className="judge-shell">
    <header className="judge-header">
      <a className="text-button" href="/"><ArrowLeft size={17} aria-hidden="true"/> ChainProof 콘솔</a>
      <span className="devnet-badge"><i/> 체험용</span>
    </header>
    <section className="judge-intro">
      <span className="eyebrow"><ShieldCheck size={16} aria-hidden="true"/> ChainProof RWA Control</span>
      <h1>심사위원 체험</h1>
      <p>가상의 사업 금고에서 기안, 결재, 실행 대기와 거부를 직접 확인합니다. 이 탭의 실습 상태는 방문자마다 독립적이며 언제든 초기화할 수 있습니다.</p>
    </section>
    <JudgeLab/>
    <section className="panel judge-review">
      <div className="panel-header"><div><h2>실제 Devnet과 검토 자료</h2><p>공개 콘솔에서 실제 거래와 감사 증빙을 열어 대조할 수 있습니다.</p></div></div>
      <div className="judge-links">
        <a className="button" href="/#flow">Devnet 자금흐름 <ArrowUpRight size={15} aria-hidden="true"/></a>
        <a className="button" href="/#evidence">Devnet 감사 증빙 <ArrowUpRight size={15} aria-hidden="true"/></a>
        <a className="button" href="/governance">업그레이드 거버넌스 <ArrowUpRight size={15} aria-hidden="true"/></a>
        <a className="button" href="/review/source.tar.gz" download>검토용 소스 다운로드 <FileCheck2 size={15} aria-hidden="true"/></a>
        <a className="button" href="/review/audit.txt">자체 감사 기록</a>
        <a className="text-button" href="/review/SHA256SUMS">파일 해시</a>
      </div>
    </section>
  </main>;
}
