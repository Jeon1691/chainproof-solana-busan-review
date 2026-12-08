import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { createRequire } from 'node:module';

const webRequire = createRequire(new URL('../../apps/web/package.json', import.meta.url));
const { chromium } = webRequire('@playwright/test');
const origin = process.env.CHAINPROOF_WEB_ORIGIN ?? 'http://localhost:3000';
const path = process.env.CHAINPROOF_DEMO_CREDENTIALS ?? '.deploy-secrets/demo-accounts.json';
const accounts = JSON.parse(await readFile(path, 'utf8'));

const browser = await chromium.launch({ headless: true, channel: process.env.PLAYWRIGHT_CHANNEL });
try {
  for (const [org, project, otherOrg, otherProject] of [
    ['chainproof-demo', 'busan-demo', 'harbor-demo', 'busan-private'],
    ['harbor-demo', 'busan-private', 'chainproof-demo', 'busan-demo'],
  ]) {
    const context = await browser.newContext();
    const page = await context.newPage();
    await page.goto(`${origin}/auth/login?orgId=${org}`);
    await page.locator('input[name=username]').fill('auditor');
    await page.locator('input[name=password]').fill(accounts[org].auditor);
    await Promise.all([
      page.waitForURL(`${origin}/operations`),
      page.locator('input[type=submit], button[type=submit]').first().click(),
    ]);
    const sessionResponse = await context.request.get(`${origin}/api/session?orgId=${org}&projectId=${project}`);
    assert.equal(sessionResponse.status(), 200, 'OIDC issued a usable session through Next');
    const session = await sessionResponse.json();
    assert.deepEqual(session.roles, ['auditor']);
    assert.ok(session.projects.includes(project));
    assert.ok(!session.projects.includes(otherProject));
    assert.ok(session.permissions.includes('evidence'));

    for (const action of ['snapshot', 'evidence', 'stream']) {
      const denied = await context.request.get(`${origin}/api/organizations/${otherOrg}/projects/${otherProject}/${action}`);
      assert.equal(denied.status(), 404);
    }

    const cookie = (await context.cookies(origin)).find(item => item.name.includes('chainproof_session'));
    assert.ok(cookie?.httpOnly);
    if (origin.startsWith('https:')) assert.equal(cookie.secure, true);
    assert.equal(cookie.sameSite, 'Lax');
    const logout = await context.request.post(`${origin}/auth/logout`, {
      headers: { Origin: origin, 'X-CSRF-Token': session.csrfToken },
    });
    assert.equal(logout.status(), 204);
    const revoked = await context.request.get(`${origin}/api/session`, {
      headers: { Cookie: `${cookie.name}=${cookie.value}` },
    });
    assert.equal(revoked.status(), 401);
    await context.close();
    console.log(`${org} OIDC, scoped session, cross-organization denial and logout verified`);
  }
} finally {
  await browser.close();
}
