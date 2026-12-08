"use client";

import {useState, type FormEvent} from "react";
import {ArrowUpRight, Check, Plus, ShieldCheck, Wallet, X} from "lucide-react";
import {testWalletChain, walletFromExtension, type BrowserWallet} from "@/lib/wallet";
import type {MultisigReceipt, PreparedMultisig} from "@/lib/squads-devnet";

const blank = ["", "", ""];
const explorer = "https://explorer.solana.com";
type Review = PreparedMultisig & {wallet: BrowserWallet};

function failure(error: unknown) {
  const message = error instanceof Error ? error.message : "";
  return /^[가-힣]/.test(message) || message.startsWith("Phantom")
    ? message
    : "지갑 또는 Devnet 응답을 확인할 수 없습니다. 지갑 연결과 네트워크 상태를 확인하고 다시 시도하세요.";
}

export function MultisigBuilder() {
  const [addresses, setAddresses] = useState(blank);
  const [threshold, setThreshold] = useState(2);
  const [hours, setHours] = useState("24");
  const [review, setReview] = useState<Review>();
  const [receipt, setReceipt] = useState<MultisigReceipt>();
  const [finalized, setFinalized] = useState(false);
  const [busy, setBusy] = useState("");
  const [error, setError] = useState("");

  function removeMember(index: number) {
    setAddresses(current => current.filter((_, i) => i !== index));
    setThreshold(current => Math.min(current, addresses.length - 1));
  }

  async function prepare(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    setError("");
    setBusy("Devnet 설정을 확인하는 중");
    try {
      const sdk = await import("@/lib/squads-devnet");
      const policy = sdk.validateMultisig(addresses, threshold, hours === "" ? NaN : Number(hours));
      const chain = testWalletChain("devnet");
      if (!chain) throw new Error("보안 연결에서 Devnet 지갑을 연결하세요.");
      const wallet = await walletFromExtension(chain);
      setReview({...await sdk.prepareMultisig(policy), wallet});
    } catch (cause) {
      setError(failure(cause));
    } finally {
      setBusy("");
    }
  }

  async function checkReceipt(item: MultisigReceipt, attempts: number) {
    const sdk = await import("@/lib/squads-devnet");
    for (let attempt = 0; attempt < attempts; attempt++) {
      if (attempt) await new Promise(resolve => setTimeout(resolve, 2500));
      const status = await sdk.verifyMultisig(item);
      if (status === "pending") continue;
      if (status === "finalized") {
        setFinalized(true);
        return;
      }
      setReceipt(undefined);
      setError(status === "expired" ? "거래가 확정되기 전에 만료되었습니다. 설정을 검토하고 다시 서명하세요." : "Devnet이 생성 거래를 거부했습니다. 지갑과 잔액을 확인하세요.");
      return;
    }
  }

  async function create() {
    if (!review) return;
    setError("");
    setBusy("Phantom에서 생성 거래 서명 대기 중");
    let signedReceipt: MultisigReceipt | undefined;
    try {
      const sdk = await import("@/lib/squads-devnet");
      const {bytes, receipt: signed} = await sdk.signMultisig(review, review.wallet);
      signedReceipt = signed;
      setReceipt(signed);
      setBusy("Devnet 거래 확정과 멀티시그 설정을 확인하는 중");
      await sdk.submitMultisig(bytes, signed.signature);
      await checkReceipt(signed, 8);
    } catch (cause) {
      setError(signedReceipt ? "RPC 응답이 중단되었습니다. 기존 거래 서명으로 확정 상태를 다시 확인하세요." : failure(cause));
    } finally {
      setBusy("");
    }
  }

  async function recheck() {
    if (!receipt) return;
    setError("");
    setBusy("기존 거래 확정 상태를 확인하는 중");
    try {
      await checkReceipt(receipt, 1);
    } catch (cause) {
      setError(failure(cause));
    } finally {
      setBusy("");
    }
  }

  return <section className="panel" aria-labelledby="multisig-setup-title">
    <div className="panel-header"><div><h2 id="multisig-setup-title">{receipt ? "Devnet 생성 결과" : review ? "생성 거래 검토" : "서명자 및 승인 규칙"}</h2></div></div>
    <div className="judge-lab-body">
      {receipt ? <>
        <div className="judge-state" role="status"><Check size={18} aria-hidden="true"/><strong>{finalized ? "Squads 멀티시그 생성 확정" : busy || "생성 거래 확정 대기"}</strong></div>
        <dl className="governance-addresses">
          <div><dt>멀티시그 주소</dt><dd><code>{receipt.multisig.toBase58()}</code></dd></div>
          <div><dt>Vault 주소 · 인덱스 0</dt><dd><code>{receipt.vault.toBase58()}</code></dd></div>
        </dl>
        <div className="judge-links">
          <a className="button" href={`${explorer}/tx/${receipt.signature}?cluster=devnet`} target="_blank" rel="noreferrer">Devnet 거래 보기 <ArrowUpRight size={15} aria-hidden="true"/></a>
          {!finalized && <button type="button" className="button" onClick={recheck} disabled={Boolean(busy)}>다시 확인</button>}
          {finalized && <button type="button" className="button" onClick={() => {setReview(undefined); setReceipt(undefined); setFinalized(false);}}>새 멀티시그 구성</button>}
        </div>
      </> : review ? <>
        <dl className="governance-addresses">
          <div><dt>비용을 내는 Devnet 지갑</dt><dd><code>{review.wallet.address}</code></dd></div>
          <div><dt>서명자</dt><dd><ol>{review.policy.members.map(key => <li key={key.toBase58()}><code>{key.toBase58()}</code></li>)}</ol></dd></div>
          <div><dt>정족수 및 실행 대기</dt><dd>{review.policy.members.length}명 중 {review.policy.threshold}명 · {review.policy.seconds / 3600}시간</dd></div>
          <div><dt>Squads 생성 비용</dt><dd>{review.creationFee} lamports · 거래 수수료와 계정 보증금 별도</dd></div>
        </dl>
        <div className="judge-links">
          <button type="button" className="button primary" onClick={create} disabled={Boolean(busy)}><Wallet size={17} aria-hidden="true"/> Phantom으로 서명하고 생성</button>
          <button type="button" className="button" disabled={Boolean(busy)} onClick={() => {setReview(undefined); setError("");}}>설정 수정</button>
        </div>
      </> : <form className="governance-form" onSubmit={prepare}>
        <fieldset disabled={Boolean(busy)}>
          <legend>서명자 공개 주소</legend>
          {addresses.map((address, index) => <div className="governance-member" key={index}>
            <label className="judge-field" htmlFor={`multisig-member-${index}`}>
              서명자 {index + 1}
              <input id={`multisig-member-${index}`} value={address} autoCapitalize="none" autoComplete="off" spellCheck={false} required
                onChange={event => setAddresses(current => current.map((value, i) => i === index ? event.target.value : value))}/>
            </label>
            {addresses.length > 2 && <button className="icon-button" type="button" aria-label={`서명자 ${index + 1} 삭제`} onClick={() => removeMember(index)}><X size={17} aria-hidden="true"/></button>}
          </div>)}
          {addresses.length < 6 && <button className="button" type="button" onClick={() => setAddresses(current => [...current, ""])}><Plus size={15} aria-hidden="true"/> 서명자 추가</button>}
        </fieldset>
        <div className="governance-settings">
          <label className="judge-field">필요한 서명 수
            <select value={threshold} onChange={event => setThreshold(Number(event.target.value))} disabled={Boolean(busy)}>
              {addresses.slice(1).map((_, index) => <option key={index} value={index + 2}>{index + 2}명</option>)}
            </select>
          </label>
          <label className="judge-field">실행 대기 시간 (시간)
            <input type="number" min="0" max="168" step="1" required value={hours} onChange={event => setHours(event.target.value)} disabled={Boolean(busy)}/>
          </label>
        </div>
        <p className="governance-note"><ShieldCheck size={17} aria-hidden="true"/> 모든 서명자는 제안·투표·실행 권한을 갖습니다. 설정 변경도 정족수 승인과 실행 대기 시간을 적용합니다.</p>
        <button type="submit" className="button primary" disabled={Boolean(busy)}><Wallet size={17} aria-hidden="true"/> Phantom 연결하고 검토</button>
      </form>}
      {!receipt && busy && <p className="judge-footnote" role="status">{busy}</p>}
      {error && <p className="governance-error" role="alert">{error}</p>}
    </div>
  </section>;
}
