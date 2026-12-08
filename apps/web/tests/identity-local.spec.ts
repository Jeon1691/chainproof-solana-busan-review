import {randomUUID} from "node:crypto";
import {expect, test as base, type Locator, type Page} from "@playwright/test";
import type {components} from "../lib/api.generated";
import {demoOrganization, otherOrganization, operatorContext, passwords, requireLoopback, type DemoActor, type OperatorContext} from "./support/local";

type Session = components["schemas"]["SessionResponse"];
const demoProject = "busan-demo";
const otherProject = "busan-private";
const projectPath = (organization: string, project: string) => `/api/organizations/${organization}/projects/${project}`;
const sessionPath = (organization: string, project: string) => `/api/session?orgId=${organization}&projectId=${project}`;
const scoped = projectPath(demoOrganization, demoProject);
const adminPath = `/api/organizations/${demoOrganization}`;

const test = base.extend<{
  app: string;
  login: (actor: DemoActor, organization?: string) => Promise<OperatorContext>;
}>({
  app: async ({}, use) => {
    const url = process.env.CHAINPROOF_WEB_TEST_URL;
    if (!url) throw new Error("Run with the isolated Localnet identity smoke harness.");
    await use(requireLoopback(url));
  },
  login: async ({app, browser}, use) => {
    const file = process.env.CHAINPROOF_DEMO_CREDENTIALS;
    if (!file) throw new Error("Localnet browser credentials are required.");
    const contexts: OperatorContext[] = [];
    try {
      await use(async (actor, organization = demoOrganization) => {
        const password = await passwords(file, organization);
        const result = await operatorContext(browser, app, actor, password(actor), organization);
        contexts.push(result);
        return result;
      });
    } finally {
      await Promise.all(contexts.map(({context}) => context.close()));
    }
  },
});

async function readSession(page: Page, origin: string, organization = demoOrganization, project = demoProject): Promise<Session> {
  const response = await page.request.get(origin + sessionPath(organization, project));
  expect(response.status()).toBe(200);
  return response.json();
}

const csrf = (app: string, session: Session) => ({Origin: app, "X-CSRF-Token": session.csrfToken});

async function openProject(page: Page, project = demoProject) {
  await page.getByRole("combobox", {name: "프로젝트", exact: true}).selectOption(project);
  await page.getByRole("button", {name: "프로젝트 열기"}).click();
}

for (const [organization, project, foreignOrganization, foreignProject] of [
  [demoOrganization, demoProject, otherOrganization, otherProject],
  [otherOrganization, otherProject, demoOrganization, demoProject],
] as const) {
  test(`${organization} Keycloak login scopes reads and logout invalidates the old session`, async ({app, login, request}) => {
    const {context, page} = await login("auditor", organization);
    const session = await readSession(page, app, organization, project);
    expect(session.userId).toBe(`${organization}-auditor`);
    expect(session.roles).toEqual(["auditor"]);
    expect(session.projects).toContain(project);
    expect(session.projects).not.toContain(foreignProject);
    expect(session.permissions).toContain("evidence");
    const own = projectPath(organization, project);
    const other = projectPath(foreignOrganization, foreignProject);
    expect((await page.request.get(app + own + "/snapshot")).status()).toBe(200);
    for (const suffix of ["snapshot", "evidence", "events/unknown", "stream", "audit"]) {
      expect((await page.request.get(app + other + "/" + suffix)).status()).toBe(404);
    }
    expect((await request.get(app + own + "/snapshot")).status()).toBe(401);
    expect((await request.get(app + "/api/projects/" + otherProject + "/snapshot")).status()).toBe(404);

    const cookie = (await context.cookies(app)).find(item => item.name === "chainproof_session");
    if (!cookie) throw new Error("Keycloak callback did not set a session cookie.");
    expect(cookie.httpOnly).toBe(true);
    expect(cookie.sameSite).toBe("Lax");

    await page.getByRole("banner").getByRole("button", {name: "계정 및 지갑"}).click();
    const logout = page.waitForResponse(response => new URL(response.url()).pathname === "/auth/logout");
    await page.getByRole("dialog").getByRole("button", {name: "로그아웃", exact: true}).click();
    expect((await logout).status()).toBe(204);
    await expect(page.getByRole("banner").getByRole("button", {name: "운영자 로그인"})).toBeVisible();
    expect((await request.get(app + "/api/session", {headers: {Cookie: `${cookie.name}=${cookie.value}`}})).status()).toBe(401);
  });
}

test("a real SIWS challenge is used once and the temporary wallet can be unlinked", async ({app, login}) => {
  const {page} = await login("viewer");
  const session = await readSession(page, app);
  await page.getByRole("banner").getByRole("button", {name: "계정 및 지갑"}).click();
  const dialog = page.getByRole("dialog");
  const challenge = page.waitForRequest(request => new URL(request.url()).pathname === "/api/wallets/challenge" && request.method() === "POST");
  const link = page.waitForResponse(response => new URL(response.url()).pathname === "/api/wallets/link");
  await dialog.getByRole("button", {name: "임시 테스트 지갑"}).click();
  const address = (await challenge).postDataJSON().address as string;
  const linked = await link;
  expect(linked.status()).toBe(200);
  await expect(dialog.getByText("SIWS 서명을 확인하고 지갑을 연결했습니다.")).toBeVisible();
  await expect.poll(async () => (await readSession(page, app)).wallets.includes(address)).toBe(true);
  expect((await page.request.post(app + "/api/wallets/challenge", {
    headers: {Origin: app}, data: {orgId: demoOrganization, address},
  })).status()).toBe(403);
  expect((await page.request.post(app + "/api/wallets/link", {
    headers: csrf(app, session), data: linked.request().postDataJSON(),
  })).status()).toBe(403);

  const item = dialog.locator(".wallet-list li").filter({has: page.getByTitle(address)});
  await item.getByRole("button", {name: "연결 해제"}).click();
  await expect(dialog.getByText("지갑 연결을 해제했습니다.")).toBeVisible();
  await expect.poll(async () => (await readSession(page, app)).wallets.includes(address)).toBe(false);
});

test("a scoped CLI record is idempotent and the real auditor reviews it in the console", async ({app, login, request}) => {
  const {page: requester} = await login("requester");
  const session = await readSession(requester, app);
  const grant = await requester.request.post(app + scoped + "/service-tokens", {headers: csrf(app, session)});
  expect(grant.status()).toBe(200);
  const {token, expiresAt} = await grant.json();
  expect(Date.parse(expiresAt)).toBeGreaterThan(Date.now());
  const headers = {Authorization: `Bearer ${token}`};
  const input = {requestId: randomUUID(), approvalId: randomUUID(), kind: "payment", reasonCode: "amount_mismatch", observedAt: new Date().toISOString()};
  const route = app + scoped + "/control-attempts";
  expect((await request.post(route, {data: input})).status()).toBe(401);
  expect((await request.post(app + projectPath(otherOrganization, otherProject) + "/control-attempts", {headers, data: input})).status()).toBe(404);
  const first = await request.post(route, {headers, data: input});
  expect(first.status()).toBe(200);
  const event = await first.json();
  expect(event).toMatchObject({source: "preflight", transaction: null, reasonCode: "amount_mismatch"});
  const retry = await request.post(route, {headers, data: input});
  expect(retry.status()).toBe(200);
  expect((await retry.json()).eventId).toBe(event.eventId);
  expect((await request.post(route, {headers, data: {...input, reasonCode: "approval_consumed"}})).status()).toBe(409);

  const {page: auditor} = await login("auditor");
  await openProject(auditor);
  await auditor.getByRole("navigation", {name: "콘솔 메뉴"}).getByRole("button", {name: /^경보 검토/}).click();
  await auditor.locator(".alert-row").filter({hasText: "승인 수량·금액 불일치"}).click();
  const drawer = auditor.getByRole("dialog");
  await expect(drawer).toContainText("온체인 미제출");
  await expect(drawer).toContainText(input.approvalId);
  for (const [next, reason] of [["검토 중", "승인 범위와 사전 확인 기록 대조"], ["해결", "실제 전송이 없음을 확인"]] as const) {
    await expect(drawer.getByLabel("변경할 상태")).toHaveValue(next);
    await drawer.getByLabel("검토 사유", {exact: true}).fill(reason);
    await drawer.getByRole("button", {name: "검토 기록 저장"}).click();
    await expect(drawer.getByText(reason, {exact: true})).toBeVisible();
  }
  await expect(drawer.getByRole("button", {name: "검토 기록 저장"})).toHaveCount(0);

  expect((await requester.request.post(app + scoped + "/service-tokens/revoke", {headers: csrf(app, session)})).status()).toBe(204);
  expect((await request.post(route, {headers, data: {...input, requestId: randomUUID()}})).status()).toBe(404);
});

test("an independent administrator applies team and project changes and the member loses the temporary grant on revocation", async ({app, login}) => {
  test.setTimeout(90_000);
  const {page: author} = await login("admin");
  const {page: reviewer} = await login("review-admin");
  const {page: member} = await login("viewer");
  const authorSession = await readSession(author, app);
  const team = `browser-${randomUUID().slice(0, 8)}`;
  const memberId = `${demoOrganization}-viewer`;
  const initialSession = await readSession(member, app);
  expect(initialSession.roles).toEqual(["viewer"]);

  async function change(kind: string, marker: string, fill: (form: Locator) => Promise<void>) {
    const type = author.getByRole("combobox", {name: "변경 유형", exact: true});
    const form = author.locator("form").filter({has: type});
    await type.selectOption(kind);
    await fill(form);
    const reason = `${team} ${marker}`;
    await form.getByLabel("사유", {exact: true}).fill(reason);
    const written = author.waitForResponse(response => new URL(response.url()).pathname === adminPath + "/changes" && response.request().method() === "POST");
    await form.getByRole("button", {name: "변경 요청 기록"}).click();
    const pending = await written;
    expect(pending.status()).toBe(202);
    const {requestId} = pending.request().postDataJSON();
    const ownRow = author.getByRole("row").filter({has: author.getByRole("cell", {name: reason, exact: true})});
    await expect(ownRow).toBeVisible();
    await expect(ownRow.getByRole("button", {name: "승인", exact: true})).toHaveCount(0);
    expect((await author.request.post(app + adminPath + "/changes/" + requestId + "/approve", {headers: csrf(app, authorSession), data: {}})).status()).toBe(403);
    await reviewer.reload();
    const reviewRow = reviewer.getByRole("row").filter({hasText: reason}).filter({has: reviewer.getByRole("button", {name: "승인", exact: true})});
    await reviewRow.getByRole("button", {name: "승인", exact: true}).click();
    await expect(reviewer.getByText("권한 변경 승인을 기록했습니다.")).toBeVisible();
    await author.reload();
    return requestId as string;
  }

  await change("createTeam", "조직 아래 팀 등록", async form => {
    await form.getByLabel("팀 ID", {exact: true}).fill(team);
    await form.getByLabel("팀 이름", {exact: true}).fill(team);
    await form.getByRole("combobox", {name: "상위 팀", exact: true}).selectOption("operations");
  });
  await expect(author.getByRole("row").filter({has: author.getByRole("rowheader", {name: team, exact: true})})).toContainText("사업 운영");
  await change("teamMembership", "팀 구성원 등록", async form => {
    await form.getByRole("combobox", {name: "사용자", exact: true}).selectOption(memberId);
    await form.getByRole("combobox", {name: "팀", exact: true}).selectOption(team);
  });
  await change("projectTeam", "사업 팀 등록", async form => {
    await form.getByRole("combobox", {name: "프로젝트", exact: true}).selectOption(demoProject);
    await form.getByRole("combobox", {name: "팀", exact: true}).selectOption(team);
  });
  const grantId = await change("grantRole", "팀의 임시 감사 권한 부여", async form => {
    await form.getByRole("combobox", {name: "팀", exact: true}).selectOption(team);
    await form.getByRole("combobox", {name: "프로젝트", exact: true}).selectOption(demoProject);
    await form.getByRole("combobox", {name: "역할", exact: true}).selectOption("auditor");
    await form.getByLabel("효력 종료", {exact: true}).fill(new Date(Date.now() + 3600_000).toISOString().slice(0, 16));
  });
  expect((await readSession(member, app)).roles).toEqual(["auditor", "viewer"]);
  await member.reload();
  await openProject(member);
  await expect(member.getByRole("heading", {name: "프로젝트 감사 이력"})).toBeVisible();
  expect((await member.request.get(app + scoped + "/audit")).status()).toBe(200);
  await change("revokeRole", "임시 감사 권한 회수", async form => {
    await form.getByRole("combobox", {name: "회수할 역할", exact: true}).selectOption(grantId);
  });
  expect((await readSession(member, app)).roles).toEqual(["viewer"]);
  expect((await member.request.get(app + scoped + "/audit")).status()).toBe(403);
  await change("teamMembership", "팀 소속 종료", async form => {
    await form.getByRole("combobox", {name: "사용자", exact: true}).selectOption(memberId);
    await form.getByRole("combobox", {name: "팀", exact: true}).selectOption(team);
    await form.getByRole("combobox", {name: "효력", exact: true}).selectOption("false");
  });

  for (const [active, marker] of [["false", "조직 접근 회수"], ["true", "조직 접근 복구"]] as const) {
    await change("organizationMembership", marker, async form => {
      await form.getByLabel("사용자", {exact: true}).fill(memberId);
      await form.getByRole("combobox", {name: "효력", exact: true}).selectOption(active);
    });
    if (active === "false") {
      expect((await member.request.get(app + scoped + "/snapshot")).status()).toBe(404);
    } else {
      expect((await readSession(member, app)).roles).toEqual([]);
    }
  }
  await change("grantRole", "조회 권한 재부여", async form => {
    await form.getByRole("combobox", {name: "사용자", exact: true}).selectOption(memberId);
    await form.getByRole("combobox", {name: "프로젝트", exact: true}).selectOption(demoProject);
    await form.getByRole("combobox", {name: "역할", exact: true}).selectOption("viewer");
  });
  expect((await readSession(member, app)).roles).toEqual(["viewer"]);

  const summary = await reviewer.request.get(app + adminPath + "/administration");
  expect(summary.status()).toBe(200);
  const {audit, roleGrants, teamMemberships} = await summary.json();
  expect(roleGrants).toEqual(expect.arrayContaining([expect.objectContaining({id: grantId, approvedBy: `${demoOrganization}-review-admin`, revokedAt: expect.any(String)})]));
  expect(teamMemberships).toEqual(expect.arrayContaining([expect.objectContaining({teamId: team, userId: memberId, active: false})]));
  expect(audit).toEqual(expect.arrayContaining([expect.objectContaining({subjectId: grantId, actorId: `${demoOrganization}-review-admin`})]));
});
