import {gateway} from "@/lib/gateway";

type Context = { params: Promise<{path: string[]}> };

export async function GET(request: Request, context: Context) {
  return gateway(request, "api", (await context.params).path);
}

export const HEAD = GET;
export const POST = GET;
export const PATCH = GET;
export const PUT = GET;
export const DELETE = GET;
