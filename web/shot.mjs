import { chromium } from 'playwright-core';

const BASE = process.env.BASE || 'http://127.0.0.1:8080/';
const OUT = '/tmp/autopt-shots';
import { mkdirSync } from 'fs';
mkdirSync(OUT, { recursive: true });

const errors = [];
const browser = await chromium.launch({
  executablePath: '/usr/bin/google-chrome',
  headless: true,
  args: ['--no-sandbox', '--disable-gpu'],
});

async function newPage(vp) {
  const ctx = await browser.newContext({ viewport: vp, deviceScaleFactor: 1 });
  const page = await ctx.newPage();
  page.on('console', (m) => { if (m.type() === 'error') errors.push(`[console] ${m.text()}`); });
  page.on('pageerror', (e) => errors.push(`[pageerror] ${e.message}`));
  return { ctx, page };
}

async function clickNav(page, label) {
  // 尝试点击包含文字的导航项
  const el = page.locator(`text=${label}`).first();
  if (await el.count()) { await el.click({ timeout: 3000 }).catch(() => {}); }
  await page.waitForTimeout(900);
}

// 桌面端
{
  const { page } = await newPage({ width: 1440, height: 900 });
  await page.goto(BASE, { waitUntil: 'networkidle', timeout: 20000 }).catch(() => {});
  await page.waitForTimeout(1500);
  await page.screenshot({ path: `${OUT}/desktop-1-dashboard.png` });
  for (const [i, label] of [['2','在管种子'], ['3','规则'], ['4','配置']]) {
    await clickNav(page, label);
    await page.screenshot({ path: `${OUT}/desktop-${i}-${label}.png` });
  }
}

// 移动端
{
  const { page } = await newPage({ width: 390, height: 844 });
  await page.goto(BASE, { waitUntil: 'networkidle', timeout: 20000 }).catch(() => {});
  await page.waitForTimeout(1500);
  await page.screenshot({ path: `${OUT}/mobile-1-dashboard.png` });
  // 打开抽屉（点 hamburger：找按钮）
  const burger = page.locator('button[aria-label*="菜单"], button[aria-label*="menu"], header button').first();
  if (await burger.count()) { await burger.click({ timeout: 3000 }).catch(() => {}); await page.waitForTimeout(700); }
  await page.screenshot({ path: `${OUT}/mobile-2-drawer.png` });
}

await browser.close();
console.log('SHOTS_DONE');
console.log('CONSOLE_ERRORS:', errors.length);
errors.slice(0, 20).forEach((e) => console.log('  ' + e));
