import { chromium } from 'playwright-core';

const URL = process.env.URL || 'http://localhost:18723';
const OUT = process.env.OUT || '/tmp/shot.png';

const browser = await chromium.launch({
  channel: 'chrome',
  executablePath: '/usr/bin/google-chrome',
  headless: true,
  args: ['--no-sandbox'],
});
const page = await browser.newPage({ viewport: { width: 1280, height: 1600 } });
page.on('console', (m) => console.log('PAGE:', m.text()));
await page.goto(URL, { waitUntil: 'domcontentloaded' });
await page.waitForTimeout(1200);

// Go to Accounts page
const acctNav = page.getByText('账号', { exact: false }).first();
if (await acctNav.count()) { await acctNav.click().catch(() => {}); await page.waitForTimeout(600); }

// Open first account editor (click a card)
const editBtn = page.getByText('mteam', { exact: false }).first();
if (await editBtn.count()) { await editBtn.click().catch(() => {}); await page.waitForTimeout(800); }

// Open the downloader editor via its 编辑 button
const dlBtn = page.getByRole('button', { name: '编辑' }).first();
if (await dlBtn.count()) { await dlBtn.click().catch(() => {}); await page.waitForTimeout(900); }

await page.screenshot({ path: OUT, fullPage: true });
console.log('saved', OUT);
await browser.close();
