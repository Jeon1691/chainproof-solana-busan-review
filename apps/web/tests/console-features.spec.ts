import {readFile} from "node:fs/promises";
import {expect, test, type Page} from "@playwright/test";
import type {components} from "../lib/api.generated";

type Snapshot = components["schemas"]["ProjectSnapshot"];

const publicProject = "/api/projects/busan-demo";
const menu = (page: Page) => page.getByRole("navigation", {name: "콘솔 메뉴"});
const timeline = (page: Page) => page.locator(".event-panel");
const flow = (page: Page) => page.locator(".flow-panel");
const replay = (page: Page) => page.getByRole("combobox", {name: "재생 위치"});

async function download(page: Page, filename: string, link = false) {
  const artifact = page.waitForEvent("download");
  await page.getByRole(link ? "link" : "button", {name: link ? "증빙 JSON" : filename, exact: true}).click();
  const file = await artifact;
  expect(file.suggestedFilename()).toBe(filename);
  return readFile((await file.path())!, "utf8");
}

test("the chart and category filters lead to exact transactions and the account filter can be cleared", async ({page}) => {
  await page.goto("/");
  await expect(page.getByRole("heading", {name: "모니터링"})).toBeVisible();
  const chart = page.getByRole("button", {name: /거래 보기\. 입금 20,000,/});
  await chart.click();
  await expect(page.getByRole("heading", {name: "사업비 흐름"})).toBeVisible();
  await expect(page.getByText("거래 범위 적용됨")).toBeVisible();
  await expect(timeline(page).getByRole("row", {name: /사업비 입금/})).toHaveCount(1);
  await expect(timeline(page).getByRole("row", {name: /설치비 지급/})).toHaveCount(0);
  await page.getByRole("button", {name: "필터 지우기"}).click();
  await expect(timeline(page).getByRole("row", {name: /설치비 지급/})).toHaveCount(1);

  await menu(page).getByRole("button", {name: "모니터링", exact: true}).click();
  await page.getByRole("button", {name: "계측비", exact: true}).click();
  await expect(timeline(page).getByRole("row", {name: /계측비 지급/})).toHaveCount(2);
  await expect(timeline(page).getByRole("row", {name: /설치비 지급/})).toHaveCount(0);

  const recipient = flow(page).getByRole("button", {name: /설치업체/});
  await recipient.click();
  await expect(recipient).toHaveAttribute("aria-pressed", "true");
  await expect(timeline(page).getByRole("row", {name: /설치비 지급/})).toHaveCount(1);
  await expect(timeline(page).getByRole("row", {name: /계측비 지급/})).toHaveCount(0);

  await flow(page).getByRole("button", {name: /12,000 TEST-USD/}).click();
  const drawer = page.getByRole("dialog");
  await expect(drawer.getByRole("heading", {name: "승인 및 청구 대사"})).toBeVisible();
  await expect(drawer).toContainText("12,000 TEST-USD");
  await expect(drawer.getByText("문서 해시", {exact: true})).toBeVisible();
  await drawer.getByText("거래 원본 JSON", {exact: true}).click();
  await expect(drawer.locator("pre")).toContainText("transferChecked");
  await page.keyboard.press("Escape");
  await expect(drawer).toHaveCount(0);
});

test("replay controls and issuance details preserve the selected step and the approval evidence", async ({page}) => {
  await page.goto("/");
  await replay(page).selectOption("1");
  await page.getByRole("button", {name: "다음 관측"}).click();
  await expect(replay(page)).toHaveValue("2");
  await page.getByRole("button", {name: "이전 관측"}).click();
  await expect(replay(page)).toHaveValue("1");
  await page.getByRole("button", {name: "재생 시작"}).click();
  await expect(replay(page)).toHaveValue("2");
  await page.getByRole("button", {name: "일시 정지", exact: true}).click();
  await expect(page.getByRole("button", {name: "재생 시작"})).toBeVisible();
  await menu(page).getByRole("button", {name: "발행 통제", exact: true}).click();
  await expect(replay(page)).toHaveValue("2");
  await expect(page.locator(".issuance-panel").getByText("1,000 RWA", {exact: true})).toBeVisible();

  const issue = timeline(page).getByRole("row", {name: /RWA 토큰 발행.*1,200/});
  await issue.getByRole("button", {name: "RWA 토큰 발행 상세 보기"}).click();
  const drawer = page.getByRole("dialog");
  await expect(drawer).toContainText("실행 수량과 금액은 승인 기록과 일치해야 함");
  await expect(drawer).toContainText("1,000 RWA");
  await expect(drawer.getByText("승인 계정", {exact: true})).toBeVisible();
  await expect(drawer.getByText("결재자", {exact: true})).toBeVisible();
});

test("audit downloads use the selected slot and the comparison exposes the two original receipts", async ({page}) => {
  await page.goto("/");
  await replay(page).selectOption("4");
  await menu(page).getByRole("button", {name: "감사 증빙", exact: true}).click();

  const json = JSON.parse(await download(page, "evidence.json"));
  expect(json).toMatchObject({projectId: "busan-demo", mode: "replay", replayStep: 4});
  expect(json.events).toEqual(expect.arrayContaining([expect.objectContaining({reasonCode: "category_cap_exceeded"})]));
  const csv = await download(page, "review.csv");
  expect(csv.split("\n", 1)[0]).toMatch(/signature/);
  expect(csv).toContain("category_cap_exceeded");

  const comparison = page.locator(".panel").filter({has: page.getByRole("heading", {name: "금고 통제 비교"})});
  await comparison.getByRole("button", {name: "시험 결과 보기"}).click();
  await expect(comparison.getByText(/금고 잔액 20,000 TEST-USD → 0 TEST-USD/)).toBeVisible();
  await expect(comparison.getByText(/금고 잔액 20,000 TEST-USD → 20,000 TEST-USD/)).toBeVisible();
  const capture = JSON.parse(await download(page, "vault-comparison-localnet.json", true));
  expect(capture.singleOwner.error).toBeNull();
  expect(capture.controlled.error).toBeTruthy();
  expect(capture.singleOwner.signature).not.toBe(capture.controlled.signature);
  await comparison.getByRole("button", {name: "시험 결과 닫기"}).click();
  await expect(comparison.getByRole("link", {name: "증빙 JSON"})).toHaveCount(0);
});

test("public API preserves the read boundary, validates evidence selectors and returns the matching event", async ({request}) => {
  const response = await request.get(publicProject + "/snapshot?mode=replay&replayStep=4");
  expect(response.status()).toBe(200);
  const snapshot: Snapshot = await response.json();
  const rejected = snapshot.events.find(event => event.reasonCode === "category_cap_exceeded");
  expect(rejected).toBeDefined();

  const query = new URLSearchParams({mode: "replay", replayStep: "4", scenarioId: snapshot.scenarioId!});
  const detail = await request.get(publicProject + "/events/" + encodeURIComponent(rejected!.eventId) + "?" + query);
  expect(detail.status()).toBe(200);
  expect(await detail.json()).toMatchObject({eventId: rejected!.eventId, reasonCode: "category_cap_exceeded", status: "rejected"});
  expect((await request.get(publicProject + "/evidence?format=json")).status()).toBe(400);
  expect((await request.get("/api/projects/unknown/snapshot")).status()).toBe(404);
  expect((await request.post(publicProject + "/control-attempts", {data: {}})).status()).toBe(403);
});

test("the dashboard can recover from a snapshot response failure and renders a legitimate empty result", async ({page, request}) => {
  const row = await request.get(publicProject + "/snapshot?mode=replay");
  expect(row.status()).toBe(200);
  const snapshot: Snapshot = await row.json();
  await page.route("**" + publicProject + "/snapshot", route => route.fulfill({status: 503, json: {code: "TEMPORARILY_UNAVAILABLE"}}));
  await page.goto("/");
  await expect(page.getByText("서비스에 연결할 수 없습니다.")).toBeVisible();
  await page.unroute("**" + publicProject + "/snapshot");
  await page.getByRole("button", {name: "다시 읽기", exact: true}).click();
  await expect(page.getByText("확정 집행액", {exact: true}).locator("../..")).toContainText("15,000");

  await page.route("**" + publicProject + "/snapshot?*", route => route.fulfill({json: {...snapshot, events: [], flows: [], alerts: []}}));
  await menu(page).getByRole("button", {name: "자금흐름", exact: true}).click();
  await page.getByRole("combobox", {name: "조회 기간"}).selectOption("최근 24시간");
  await expect(page.getByText("선택한 기간의 사업비 흐름이 없습니다.")).toBeVisible();
  await expect(page.getByText("선택한 범위의 거래가 없습니다.")).toBeVisible();
  await expect(page.getByRole("button", {name:"기간 필터 해제"})).toBeVisible();
});
