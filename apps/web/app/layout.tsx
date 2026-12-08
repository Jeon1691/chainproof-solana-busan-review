import type { Metadata } from "next";
import {headers} from "next/headers";
import "pretendard/dist/web/variable/pretendardvariable-dynamic-subset.css";
import "@fontsource/gowun-batang/700.css";
import "./globals.css";

export const metadata: Metadata = {
  title: "ChainProof | Solana RWA 통제 콘솔",
  description: "Solana Devnet에서 발행 승인과 사업 금고의 지급을 모니터링하고 감사 증빙을 확인합니다.",
  icons: {icon: "/icon.svg"},
};

const sidebarBootstrap = 'try{var p=localStorage.getItem("chainproof.sidebar");if(p==="expanded"||p==="rail")document.documentElement.dataset.sidebar=p}catch{}';

export default async function Layout({ children }: Readonly<{ children: React.ReactNode }>) {
  const nonce = (await headers()).get("x-chainproof-sidebar-nonce");
  return <html lang="ko" suppressHydrationWarning>
    <head>{nonce && <script id="sidebar-preference" nonce={nonce} dangerouslySetInnerHTML={{__html: sidebarBootstrap}}/>}</head>
    <body>{children}</body>
  </html>;
}
