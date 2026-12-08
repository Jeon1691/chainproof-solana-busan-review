"use client";

import {useEffect, useRef, useState, type MouseEvent, type ReactNode} from "react";
import {
  Activity, ArrowRightLeft, Building2, ChevronDown, ChevronRight, CircleUserRound, FileCheck2,
  KeyRound, Landmark, PanelLeftClose, PanelLeftOpen, ShieldAlert, ShieldCheck,
} from "lucide-react";
import {keepDialogFocus} from "@/lib/dialog-focus";

export const consoleNav = [
  {id: "dashboard", label: "모니터링", icon: Activity},
  {id: "flow", label: "자금흐름", icon: ArrowRightLeft},
  {id: "issuance", label: "발행 통제", icon: Landmark},
  {id: "alerts", label: "경보 검토", icon: ShieldAlert},
  {id: "evidence", label: "감사 증빙", icon: FileCheck2},
  {id: "operations", label: "기관 운영", icon: Building2},
] as const;

export type ConsoleView = typeof consoleNav[number]["id"];

type SidebarProps = {
  view: ConsoleView; onNavigate: (view: ConsoleView) => void; projectName: string; organizationName: string; onProject: () => void;
  userName: string; userRole: string; onIdentity: () => void; networkName: string; slot?: string | null;
  alertCount: number; mobileOpen: boolean; onMobileClose: () => void;
};

function measureExpanded() {
  const preference = document.documentElement.dataset.sidebar;
  return preference === "expanded" || (preference !== "rail" && window.matchMedia("(width >= 1280px)").matches);
}

export function ConsoleSidebar(props: SidebarProps) {
  const [expanded, setExpanded] = useState<boolean>();
  const [hint, setHint] = useState<{text: string; y: number; x: number}>();
  const mobile = useRef<HTMLDialogElement>(null);

  useEffect(() => {
    const desktop = window.matchMedia("(width >= 1280px)");
    const update = () => {setExpanded(measureExpanded()); setHint(undefined);};
    update();
    desktop.addEventListener("change", update);
    return () => desktop.removeEventListener("change", update);
  }, []);

  useEffect(() => {
    if (!props.mobileOpen) return;
    const dialog = mobile.current;
    dialog?.showModal();
    dialog?.querySelector<HTMLElement>("[data-first-menu]")?.focus();
    return () => dialog?.close();
  }, [props.mobileOpen]);

  function toggle() {
    const next = !measureExpanded();
    const preference = next ? "expanded" : "rail";
    document.documentElement.dataset.sidebar = preference;
    try {window.localStorage.setItem("chainproof.sidebar", preference);} catch {}
    setHint(undefined);
    setExpanded(next);
  }

  function showHint(element: HTMLElement, label: string) {
    if (measureExpanded() || window.matchMedia("(width < 920px)").matches) return;
    const rect = element.getBoundingClientRect();
    setHint({text: label, x: rect.right + 9, y: Math.max(22, Math.min(window.innerHeight - 22, rect.top + rect.height / 2))});
  }

  function withHint(label: string) {
    return {
      onPointerEnter: (event: React.PointerEvent<HTMLElement>) => showHint(event.currentTarget, label),
      onPointerLeave: (event: React.PointerEvent<HTMLElement>) => {
        if (!event.currentTarget.matches(":focus-visible")) setHint(undefined);
      },
      onFocus: (event: React.FocusEvent<HTMLElement>) => showHint(event.currentTarget, label),
      onBlur: () => setHint(undefined),
    };
  }

  function content(isMobile: boolean, control?: ReactNode) {
    const hintFor = (label: string) => isMobile ? {} : withHint(label);
    const compact = !isMobile && expanded !== true;
    const initial = props.projectName.trim().slice(0, 2);
    const user = `${props.userName} · ${props.userRole}`;
    const badge = props.alertCount > 9 ? "9+" : props.alertCount;
    function followHome(event: MouseEvent<HTMLAnchorElement>) {
      if (event.metaKey || event.ctrlKey || event.shiftKey || event.altKey) return;
      event.preventDefault();
      props.onNavigate("dashboard");
    }
    return <>
      <div className="sidebar-top">
        <a href="#dashboard" className="brand" onClick={followHome} aria-label="ChainProof 모니터링" {...hintFor("ChainProof 모니터링")}>
          <span className="brand-icon"><ShieldCheck size={19} strokeWidth={1.7} aria-hidden="true"/></span><strong className="sidebar-caption">ChainProof</strong>
        </a>
        {control}
      </div>
      <div className="side-divider"/>
      <button className="project-switch sidebar-entry" type="button" onClick={props.onProject} aria-label={compact ? `사업 선택 · ${props.projectName}` : undefined} {...hintFor(props.projectName)}>
        <span className="project-initial sidebar-rail-mark" aria-hidden="true">{initial}</span>
        <span className="sidebar-caption"><small>{props.organizationName}</small><strong>{props.projectName}</strong></span>
        <ChevronDown className="sidebar-caption" size={13} aria-hidden="true"/>
      </button>
      <nav aria-label="콘솔 메뉴"><div className="nav-label sidebar-caption">장부</div>
        {consoleNav.map(({id, label, icon: Icon}, index) => <button key={id} type="button"
          data-first-menu={index === 0 || undefined} onClick={() => props.onNavigate(id)} aria-label={compact ? (id === "alerts" && badge ? `${label} ${badge}` : label) : undefined}
          aria-description={id === "alerts" && props.alertCount ? `미해결 ${props.alertCount}건` : undefined}
          aria-current={props.view === id ? "page" : undefined} className={props.view === id ? "nav-active sidebar-entry" : "sidebar-entry"} {...hintFor(label)}>
          <Icon className="sidebar-rail-mark" size={20} strokeWidth={1.75} aria-hidden="true"/><span className="sidebar-caption">{label}</span>
          {id === "alerts" && props.alertCount > 0 && <small className="nav-count" aria-hidden="true">{badge}</small>}
        </button>)}
        <a href="/governance" aria-label="멀티시그 만들기" className="sidebar-entry" {...hintFor("멀티시그 만들기")} onClick={isMobile ? props.onMobileClose : undefined}>
          <KeyRound className="sidebar-rail-mark" size={20} strokeWidth={1.75} aria-hidden="true"/><span className="sidebar-caption">멀티시그 만들기</span>
        </a>
      </nav>
      <div className="side-bottom">
        {!isMobile && <div className="network-card"><strong>{props.networkName}</strong>
          <div className="network-slot"><span>기준 슬롯</span><code>{props.slot || "—"}</code></div>
        </div>}
        <button className="user-button sidebar-entry" type="button" onClick={props.onIdentity} aria-label={compact ? user : undefined} {...hintFor(user)}>
          <CircleUserRound className="sidebar-rail-mark" size={20} strokeWidth={1.75} aria-hidden="true"/>
          <span className="sidebar-caption"><strong>{props.userName}</strong><small>{props.userRole}</small></span>
          <ChevronRight className="sidebar-caption" size={14} aria-hidden="true"/>
        </button>
      </div>
    </>;
  }

  return <>
    <aside id="chainproof-sidebar" aria-label="콘솔 사이드바" className="sidebar sidebar-desktop" onScroll={() => setHint(undefined)}>
      {content(false, <button className="icon-button sidebar-toggle" type="button" aria-label={expanded === false ? "메뉴 펼치기" : "메뉴 접기"}
        aria-expanded={expanded} aria-controls="chainproof-sidebar" onClick={toggle}>
        <PanelLeftClose className="sidebar-caption" size={20} strokeWidth={1.75} aria-hidden="true"/>
        <PanelLeftOpen className="sidebar-rail-mark" size={20} strokeWidth={1.75} aria-hidden="true"/>
      </button>)}
      {hint && <span role="tooltip" className="sidebar-tooltip" style={{left: hint.x, top: hint.y}}>{hint.text}</span>}
    </aside>
    <dialog ref={mobile} id="chainproof-mobile-menu" className="sidebar-dialog" role="dialog" aria-modal="true" aria-label="주 메뉴"
      onKeyDown={keepDialogFocus} onCancel={event => {event.preventDefault(); props.onMobileClose();}}
      onClick={event => {if (event.target === event.currentTarget) props.onMobileClose();}}>
      {props.mobileOpen && <div className="sidebar sidebar-mobile">{content(true)}</div>}
    </dialog>
  </>;
}
