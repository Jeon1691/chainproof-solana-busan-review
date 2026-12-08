import {readFile} from "node:fs/promises";
import {expect, type Browser, type BrowserContext, type Page} from "@playwright/test";

export const demoOrganization = "chainproof-demo";
export const otherOrganization = "harbor-demo";
export const rpcOrigin = "http://127.0.0.1:18899";
export const identityOrigin = "http://localhost:8180";
export type DemoActor = "requester" | "approver" | "executor" | "auditor" | "viewer" | "admin" | "review-admin";
export type OperatorContext = {context: BrowserContext; page: Page};

export function requireLoopback(value: string) {
  const url = new URL(value);
  if (!["http:", "https:"].includes(url.protocol) || !["127.0.0.1", "localhost", "[::1]"].includes(url.hostname)
      || url.username || url.password || url.pathname !== "/" || url.search || url.hash) {
    throw new Error("Operator test requires a loopback origin.");
  }
  return url.origin;
}

export async function operatorContext(browser: Browser, app: string, actor: DemoActor, password: string, organization = demoOrganization): Promise<OperatorContext> {
  const context = await browser.newContext({serviceWorkers: "block", timezoneId: "UTC"});
  context.setDefaultTimeout(12_000);
  context.setDefaultNavigationTimeout(20_000);
  const allowed = new Set([app, requireLoopback(identityOrigin), requireLoopback(rpcOrigin)]);
  await context.route("**/*", (route) => {
    if (allowed.has(new URL(route.request().url()).origin)) return route.continue();
    return route.abort("blockedbyclient");
  });
  const page = await context.newPage();
  try {
    await page.goto(`${app}/operations`);
    const start = page.getByRole("banner").getByRole("button", {name: "운영자 로그인"});
    await start.click();
    const dialog = page.getByRole("dialog");
    await dialog.getByLabel("로그인 기관").selectOption(organization);
    await dialog.getByRole("link", {name: "기관 계정으로 로그인"}).click();
    await page.waitForURL((url) => url.origin === identityOrigin);
    await page.locator("#username").fill(actor);
    const secret = page.locator("#password");
    await expect(secret).toBeVisible();
    await secret.evaluate((input, value) => {
      (input as HTMLInputElement).value = value;
    }, password);
    await page.locator("#kc-login").click();
    await page.waitForURL((url) => url.origin === app && url.pathname === "/operations");
    await expect(page.getByRole("heading", {name: "조직 및 프로젝트 선택"})).toBeVisible();
    return {context, page};
  } catch (error) {
    await context.close();
    throw error;
  }
}

export async function passwords(file: string, organization = demoOrganization) {
  let credentials: Record<string, Partial<Record<DemoActor, string>>>;
  try {
    credentials = JSON.parse(await readFile(file, "utf8"));
  } catch {
    throw new Error("Cannot read the demo credentials JSON.");
  }
  return (actor: DemoActor) => {
    const password = credentials[organization]?.[actor];
    if (typeof password !== "string") throw new Error(`Demo ${actor} credentials are required.`);
    return password;
  };
}
