import AxeBuilder from "@axe-core/playwright";
import {expect, test} from "@playwright/test";

const menu = ["모니터링", "자금흐름", "발행 통제", "경보 검토", "감사 증빙", "기관 운영", "멀티시그 만들기"];
const sidebar = "#chainproof-sidebar";
const drawer = "#chainproof-mobile-menu";

test("the console uses the expected sidebar at all seven widths", async ({page}, testInfo) => {
  for (const width of [1440, 1280, 1279, 1000, 920, 919, 390]) {
    await page.setViewportSize({width, height: 900});
    await page.goto("/");
    await expect(page.getByText("확정 집행액", {exact:true})).toBeVisible();
    const rail = page.locator(sidebar);
    const slot = page.locator(".top-network-slot code");
    const open = page.getByRole("button", {name:"메뉴 열기",exact:true});
    if (width >= 920) {
      await expect(rail).toBeVisible();
      const expanded = width >= 1280;
      await expect.poll(async () => Math.round((await rail.boundingBox())?.width || 0)).toBe(expanded ? 210 : 56);
      await expect(open).toBeHidden();
      if (expanded) {
        await expect(rail.locator("nav button .sidebar-caption").first()).toBeVisible();
        await expect(slot).toBeHidden();
        await expect(rail.locator(".network-slot code")).not.toHaveText("—");
      } else {
        await expect(slot).toBeVisible();
        await expect(slot).not.toHaveText("—");
      }
    } else {
      await expect(rail).toBeHidden();
      await expect(open).toBeVisible();
      await expect(slot).toBeVisible();
      await expect(slot).not.toHaveText("—");
    }
    expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBe(width);
    await page.screenshot({path:testInfo.outputPath(`sidebar-${width}.png`), animations:"disabled"});
    if (width < 920) {
      await open.click();
      await expect(page.getByRole("dialog",{name:"주 메뉴"})).toBeVisible();
      await page.screenshot({path:testInfo.outputPath(`sidebar-${width}-open.png`), animations:"disabled"});
      await page.keyboard.press("Escape");
      await expect(open).toBeFocused();
    }
  }
});

test("the rail exposes every menu label, alert count and current location to the keyboard", async ({page}) => {
  const api = await page.request.get("/api/projects/busan-demo/snapshot?mode=replay");
  const base = await api.json();
  await page.route("**/api/projects/busan-demo/snapshot*", route => route.fulfill({json:{...base, summary:{...base.summary, openAlertCount:14}}}));
  await page.setViewportSize({width:1000,height:900});
  await page.goto("/");
  const rail = page.locator(sidebar);
  const items = rail.getByRole("navigation").locator("button, a");
  await expect(items).toHaveCount(7);
  await expect(rail.getByRole("button",{name:"모니터링"})).toHaveAttribute("aria-current","page");
  const alert = rail.getByRole("button",{name:/^경보 검토 9/});
  await expect(alert.locator(".nav-count")).toHaveText("9+");
  await expect(alert).toHaveAttribute("aria-description","미해결 14건");
  const project = rail.getByRole("button",{name:/사업 선택/});
  await project.hover();
  await expect(page.getByRole("tooltip")).toHaveText("부산 물류센터 에너지 개선");
  await rail.getByRole("link",{name:"ChainProof 모니터링"}).focus();
  await page.keyboard.press("Tab");
  await expect(rail.getByRole("button",{name:"메뉴 펼치기"})).toBeFocused();
  await page.keyboard.press("Tab");
  await expect(project).toBeFocused();
  for (const label of menu) {
    await page.keyboard.press("Tab");
    const item = rail.getByRole(label === "멀티시그 만들기" ? "link" : "button",{name:label === "경보 검토" ? /^경보 검토 9/ : label,exact:true});
    await expect(item).toBeFocused();
    await expect(page.getByRole("tooltip")).toHaveText(label);
    await expect(item.locator("svg")).toHaveAttribute("width","20");
  }
  await page.keyboard.press("Tab");
  await expect(rail.getByRole("button",{name:"공개 방문자 · 읽기 전용"})).toBeFocused();
  await expect(page.getByRole("tooltip")).toHaveText("공개 방문자 · 읽기 전용");
  const report = await new AxeBuilder({page}).include(sidebar).include(".top-actions").analyze();
  expect(report.violations).toEqual([]);
});

test("desktop preference applies before hydration, at either width and only in the console", async ({page}) => {
  const warnings: string[] = [];
  page.on("console", message => {if (/hydration|did not match|didn't match/i.test(message.text())) warnings.push(message.text());});
  await page.setViewportSize({width:1440,height:900});
  await page.goto("/");
  const rail = page.locator(sidebar);
  const toggle = rail.locator(".sidebar-toggle");
  await expect(toggle).toHaveAccessibleName("메뉴 접기");
  await toggle.click();
  await expect(toggle).toBeFocused();
  await expect(toggle).toHaveAccessibleName("메뉴 펼치기");
  await expect(toggle).toHaveAttribute("aria-expanded","false");
  expect(await page.evaluate(() => localStorage.getItem("chainproof.sidebar"))).toBe("rail");

  let allowHydration!: () => void;
  const release = new Promise<void>(resolve => {allowHydration = resolve;});
  const scripts = /\/_next\/static\/.*\.js(?:\?|$)/;
  await page.route(scripts, async route => {await release; await route.continue();});
  try {
    const response = await page.reload({waitUntil:"commit"});
    const nonce = response?.headers()["content-security-policy"]?.match(/'nonce-([^']+)'/)?.[1];
    expect(nonce).toBeTruthy();
    const bootstrap = page.locator("head #sidebar-preference");
    await expect(bootstrap).toHaveCount(1);
    expect(await bootstrap.evaluate(node => (node as HTMLScriptElement).nonce)).toBe(nonce);
    await expect(page.locator("html")).toHaveAttribute("data-sidebar","rail");
    await expect.poll(async () => Math.round((await rail.boundingBox())?.width || 0)).toBe(56);
  } finally {allowHydration();}
  await page.waitForLoadState("load");
  await page.unroute(scripts);
  await expect(toggle).toHaveAccessibleName("메뉴 펼치기");
  await page.setViewportSize({width:1000,height:900});
  await toggle.click();
  await expect(toggle).toBeFocused();
  await expect(toggle).toHaveAttribute("aria-expanded","true");
  await expect.poll(async () => Math.round((await rail.boundingBox())?.width || 0)).toBe(210);
  await page.reload();
  await expect(toggle).toHaveAccessibleName("메뉴 접기");
  await expect(page.locator("html")).toHaveAttribute("data-sidebar","expanded");
  const audit = await new AxeBuilder({page}).include(sidebar).include(".top-actions").analyze();
  expect(audit.violations).toEqual([]);
  for (const path of ["/judge", "/governance"]) {
    await page.goto(path);
    await expect(rail).toHaveCount(0);
    await expect(page.locator("#sidebar-preference")).toHaveCount(0);
    await expect(page.locator("html")).not.toHaveAttribute("data-sidebar");
  }
  expect(warnings).toEqual([]);
});

test("the mobile menu traps focus, closes three ways and passes accessibility checks", async ({page}) => {
  await page.setViewportSize({width:390,height:844});
  await page.emulateMedia({reducedMotion:"reduce"});
  await page.goto("/");
  const open = page.getByRole("button",{name:"메뉴 열기",exact:true});
  const modal = page.getByRole("dialog",{name:"주 메뉴"});
  await expect(open).toHaveAttribute("aria-controls","chainproof-mobile-menu");
  await open.click();
  await expect(modal).toHaveAttribute("aria-modal","true");
  await expect(modal).toHaveCSS("animation-name","none");
  await expect(modal.getByRole("button",{name:"모니터링",exact:true})).toBeFocused();
  for (const item of await modal.locator("button, a").all()) {
    expect((await item.boundingBox())?.height).toBeGreaterThanOrEqual(44);
  }
  const report = await new AxeBuilder({page}).include(drawer).analyze();
  expect(report.violations).toEqual([]);
  for (let i = 0; i < 14; i++) {
    await page.keyboard.press("Tab");
    expect(await page.evaluate(() => Boolean(document.activeElement?.closest("#chainproof-mobile-menu")))).toBe(true);
  }
  await page.keyboard.press("Escape");
  await expect(modal).toBeHidden();
  await expect(open).toBeFocused();

  await open.click();
  await expect(modal).toBeVisible();
  await page.mouse.click(370, 200);
  await expect(modal).toBeHidden();
  await expect(open).toBeFocused();

  await open.click();
  await modal.getByRole("button",{name:"자금흐름",exact:true}).click();
  await expect(modal).toBeHidden();
  await expect(open).toBeFocused();
  await expect(page).toHaveURL(/#flow$/);
});
