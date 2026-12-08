import {gateway} from "@/lib/gateway";

type Context = { params: Promise<{path: string[]}> };

export async function GET(request: Request, context: Context) {
  return gateway(request, "auth", (await context.params).path);
}

export const POST = GET;
