import {expect, test} from "@playwright/test";
import type {components} from "../lib/api.generated";

test("role follow-up shows pending, rotation required, then a verified replacement", async ({page}) => {
  const organization = {id: "chainproof-demo", name: "체험 조직"};
  const project = "busan-demo";
  const scoped = `/api/organizations/${organization.id}/projects/${project}`;
  const state = {followupId: "scope-revocation-1", userId: "requester-under-review", role: "requester",
    wallet: "a-test-wallet-address", status: "pending_verification"} satisfies Partial<components["schemas"]["RoleFollowup"]>;
  const replay = await page.request.get("/api/projects/" + project + "/snapshot");
  const snapshot = await replay.json();
  await page.route(/\/api\/session(?:\?.*)?$/, route => route.fulfill({json: {
    userId: "test-auditor", organizations: [organization], roles: ["auditor"], wallets: [], projects: [project], csrfToken: "test-csrf",
    permissions: new URL(route.request().url()).searchParams.has("projectId") ? ["view", "audit"] : ["view"],
  }}));
  await page.route("**" + scoped + "/snapshot", route => route.fulfill({json: snapshot}));
  await page.route("**" + scoped + "/audit", route => route.fulfill({json: {audit: []}}));
  await page.route("**" + scoped + "/role-followups", route => route.fulfill({json: {followups: [state]}}));
  let requests = 0;
  await page.route("**" + scoped + "/role-followups/" + state.followupId + "/verify", route => {
    expect(route.request().method()).toBe("POST");
    expect(route.request().headers()["x-csrf-token"]).toBe("test-csrf");
    requests++;
    return route.fulfill({json: {...state, status: requests === 1 ? "rotation_required" : "resolved", finalizedSlot: String(700 + requests)}});
  });

  await page.goto("/operations");
  await page.getByRole("button", {name: "프로젝트 열기"}).click();
  const row = page.getByRole("row").filter({hasText: state.userId});
  const verify = row.getByRole("button", {name: "확정 키 조회"});
  await expect(row).toContainText("확정 키 확인 대기");
  await verify.click();
  await expect(row).toContainText("온체인 조치 대기");
  await expect(row).toContainText("슬롯 701");
  await verify.click();
  await expect(row).toContainText("교체 확인");
  await expect(row).toContainText("슬롯 702");
  await expect(verify).toBeDisabled();
});
