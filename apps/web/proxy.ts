import {NextRequest, NextResponse} from "next/server";

export function proxy(request: NextRequest) {
  const nonce = Buffer.from(crypto.randomUUID()).toString("base64");
  const dev = process.env.NODE_ENV === "development";
  const loopback = ["localhost", "127.0.0.1", "[::1]"].includes(request.nextUrl.hostname);
  const developmentSocket = dev && loopback ? ` ws://${request.nextUrl.host}` : "";
  const policy = [
    "default-src 'self'",
    `script-src 'self' 'nonce-${nonce}' 'strict-dynamic'${dev ? " 'unsafe-eval'" : ""}`,
    "script-src-attr 'none'",
    "style-src 'self' 'unsafe-inline'",
    "img-src 'self' data: blob:",
    "font-src 'self'",
    `connect-src 'self' https://api.devnet.solana.com${loopback ? " http://127.0.0.1:18899" : ""}${developmentSocket}`,
    "object-src 'none'",
    "base-uri 'none'",
    "form-action 'self'",
    "frame-ancestors 'none'",
  ].join("; ");
  const headers = new Headers(request.headers);
  headers.set("Content-Security-Policy", policy);
  headers.delete("x-chainproof-sidebar-nonce");
  if (request.nextUrl.pathname === "/" || request.nextUrl.pathname === "/operations") {
    headers.set("x-chainproof-sidebar-nonce", nonce);
  }
  const response = NextResponse.next({request: {headers}});
  response.headers.set("Content-Security-Policy", policy);
  response.headers.set("Cache-Control", "private, no-store, no-transform");
  return response;
}

export const config = {matcher: ["/", "/operations", "/judge", "/governance"]};
