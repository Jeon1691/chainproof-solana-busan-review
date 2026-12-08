import {expect, test} from "@playwright/test";
import proofs from "../../../demo/fixtures/devnet-judge-proofs.json";

test("judges can complete, reset and reject payments in independent browser sessions", async ({browser, page}) => {
  await page.goto("/");
  await page.getByRole("link", {name: /심사위원 체험/}).click();
  await expect(page.getByRole("heading", {name: "심사위원 체험"})).toBeVisible();
  await expect(page.getByText("브라우저에서 모의 거래를 진행합니다.", {exact: false})).toBeVisible();

  const otherContext = await browser.newContext();
  try {
    const visitor = await otherContext.newPage();
    await visitor.goto(new URL("/judge", page.url()).href);
    const status = page.getByRole("status");
    const visitorStatus = visitor.getByRole("status");
    const forwarding: string[] = [];
    page.on("request", request => {
      if (request.method() !== "GET") forwarding.push(request.url());
    });
    await page.getByRole("button", {name: "지급 기안"}).click();
    await expect(page.locator(".judge-current")).toContainText("결재자");
    await page.getByRole("button", {name: "별도 결재"}).click();
    await expect(status).toContainText("실행 대기");
    await expect(page.getByRole("button", {name: "지급 집행"})).toHaveCount(0);
    await expect(visitorStatus).toHaveText("기안 전");
    await page.getByRole("button", {name: "대기 슬롯 진행"}).click();
    await page.getByRole("button", {name: "지급 집행"}).click();
    await expect(status).toHaveText("지급 확정");
    await expect(page.locator(".judge-metrics dd").first()).toContainText("8,000");
    await expect(visitor.locator(".judge-metrics dd").first()).toContainText("20,000");
    await page.getByRole("button", {name: "초기화"}).click();
    await expect(page.locator(".judge-metrics dd").first()).toContainText("20,000");

    const scenarios = page.getByRole("combobox", {name: "시나리오"});
    await scenarios.selectOption("limit");
    for (const name of ["지급 기안", "별도 결재", "대기 슬롯 진행", "지급 집행"]) {
      await page.getByRole("button", {name, exact: true}).click();
    }
    await expect(status).toHaveText("항목 한도 초과로 거부");
    await expect(page.locator(".judge-metrics dd").first()).toContainText("5,000");

    await scenarios.selectOption("cancel");
    await page.getByRole("button", {name: "지급 기안"}).click();
    await page.getByRole("button", {name: "별도 결재"}).click();
    await page.getByRole("button", {name: "감사자 취소"}).click();
    await expect(status).toHaveText("감사자 취소");
    await expect(page.getByRole("button", {name: "지급 집행"})).toHaveCount(0);
    for (const [scenario, actions] of [
      ["selfApproval", ["지급 기안", "본인 키로 결재 시도"]],
      ["allowlist", ["지급 기안"]],
      ["reuse", ["지급 기안", "별도 결재", "대기 슬롯 진행", "지급 집행", "같은 승인으로 다시 집행"]],
    ] as const) {
      await scenarios.selectOption(scenario);
      for (const name of actions) await page.getByRole("button", {name, exact:true}).click();
      const proof = proofs.scenarios[scenario];
      await expect(page.locator(".judge-proof")).toContainText(String(proof.error));
      await expect(page.getByRole("link", {name:"확정 거래 보기"})).toHaveAttribute("href", new RegExp(proof.signature));
    }
    const roleKeys = async (target: typeof page) => target.locator(".judge-role-list code").evaluateAll(keys => keys.map(key => key.getAttribute("title")));
    const keys = await roleKeys(page);
    expect(new Set(keys).size).toBe(4);
    expect(keys.some(key => (key ?? "").length < 32)).toBe(false);
    expect((await roleKeys(visitor)).some(key => keys.includes(key))).toBe(false);
    expect(forwarding).toEqual([]);
    await expect(page.getByRole("link", {name: "검토용 소스 다운로드"})).toHaveAttribute("href", "/review/source.tar.gz");
    await page.getByRole("link", {name: "업그레이드 거버넌스"}).click();
    await expect(page.getByRole("heading", {name: "업그레이드 거버넌스"})).toBeVisible();
  } finally {
    await otherContext.close();
  }
});
