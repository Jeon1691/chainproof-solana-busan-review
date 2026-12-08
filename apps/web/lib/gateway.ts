const requestHeaders = ["accept", "authorization", "content-type", "cookie", "last-event-id", "origin", "x-csrf-token"];
const responseHeaders = ["cache-control", "content-disposition", "content-type", "location", "retry-after", "vary", "x-accel-buffering", "x-request-id"];

export function apiOrigin() {
  return new URL(process.env.CHAINPROOF_API_ORIGIN || "http://127.0.0.1:8080").origin;
}

export function unavailable() {
  return Response.json({code: "TEMPORARILY_UNAVAILABLE", message: "Rust API에 연결할 수 없습니다."}, {status: 503});
}

export async function gateway(request: Request, scope: "api" | "auth", path: string[]) {
  if (path.some((part) => part === "." || part === ".." || !/^[a-zA-Z0-9._~:-]+$/.test(part))) {
    return Response.json({code: "NOT_FOUND", message: "경로를 찾을 수 없습니다."}, {status: 404});
  }
  const url = new URL(`/${scope}/${path.map(encodeURIComponent).join("/")}`, apiOrigin());
  url.search = new URL(request.url).search;
  const headers = new Headers();
  for (const name of requestHeaders) {
    const value = request.headers.get(name);
    if (value !== null) headers.set(name, value);
  }

  try {
    const body = ["GET", "HEAD"].includes(request.method) ? undefined : await request.arrayBuffer();
    const stream = scope === "api" && path.at(-1) === "stream";
    const signal = stream ? request.signal : AbortSignal.any([request.signal, AbortSignal.timeout(12_000)]);
    const upstream = await fetch(url, {method: request.method, headers, body, redirect: "manual", cache: "no-store", signal});
    const forwarded = new Headers();
    for (const name of responseHeaders) {
      const value = upstream.headers.get(name);
      if (value !== null) forwarded.set(name, value);
    }
    for (const cookie of upstream.headers.getSetCookie()) forwarded.append("set-cookie", cookie);
    if (stream) {
      forwarded.set("cache-control", "no-cache, no-transform");
      forwarded.set("x-accel-buffering", "no");
    } else {
      forwarded.set("cache-control", "no-store");
    }
    return new Response(upstream.body, {status: upstream.status, headers: forwarded});
  } catch {
    return unavailable();
  }
}
