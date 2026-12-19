import { spawn } from 'node:child_process';
import { readFile } from 'node:fs/promises';
import { chromium } from 'playwright';

const PORT = 4321;
const SESSION = 7;
const CASES = 8;
const URL = `http://localhost:${PORT}/?session=${SESSION}`;
const WAIT = { timeout: 120000 };

function startServer() {
  return spawn(
    'pnpm',
    ['exec', 'vite', '--port', String(PORT), '--strictPort'],
    {
      detached: true,
      stdio: ['ignore', 'pipe', 'pipe'],
    },
  );
}

function listening(server) {
  const said = [];
  server.stderr.on('data', (chunk) => said.push(String(chunk)));
  return new Promise((resolve, reject) => {
    const timer = setTimeout(
      () => reject(new Error(`vite did not start: ${said.join('')}`)),
      60000,
    );
    const fail = (error) => {
      clearTimeout(timer);
      reject(error);
    };
    server.stdout.on('data', (chunk) => {
      if (String(chunk).includes(String(PORT))) {
        clearTimeout(timer);
        resolve();
      }
    });
    server.on('error', fail);
    server.on('exit', (code) =>
      fail(new Error(`vite exited with ${code}: ${said.join('')}`)),
    );
  });
}

function stopServer(server) {
  if (server?.pid === undefined) {
    return;
  }
  try {
    process.kill(-server.pid, 'SIGTERM');
  } catch {
  }
}

function expect(condition, message) {
  if (!condition) {
    throw new Error(message);
  }
}

async function text(page, selector) {
  return ((await page.textContent(selector)) ?? '').trim();
}

async function progress(page, wanted) {
  await page.waitForFunction(
    (w) => document.querySelector('.progress')?.textContent?.trim() === w,
    wanted,
    WAIT,
  );
}

async function ruleShown(page) {
  const line = await text(page, '.rule-line');
  const found = line.match(/^Right (\S+) · wrong (\S+) · not sure (\S+)$/);
  expect(found !== null, `the points rule is not shown whole: ${line}`);
  return { right: found[1], unsure: found[3], wrong: found[2] };
}

async function question(page) {
  await page.waitForSelector('pre.case', WAIT);
  const programs = await page.locator('.program').count();
  expect(programs > 0, 'the question shows no program');
  for (const source of await page.locator('pre.case').allTextContents()) {
    expect(
      source.includes('function') ||
        source.includes('class') ||
        source.includes('type ') ||
        source.includes('implement '),
      `a program does not look like BAML source: ${source.slice(0, 120)}`,
    );
  }
  expect(
    await page.locator('pre.case .hljs-keyword').first().isVisible(),
    'the programs are not highlighted: no token spans',
  );
  const buttons = (
    await page.locator('.question .choices button').allTextContents()
  ).map((b) => b.trim());
  const wanted =
    programs > 1
      ? ['The first compiles', 'The second compiles']
      : ['It compiles', 'It is rejected'];
  for (const word of [...wanted, 'Not sure']) {
    expect(buttons.includes(word), `no "${word}" button among ${buttons}`);
  }
  return { buttons: wanted, programs };
}

async function reveal(page, asked, said, rule) {
  await page.waitForSelector('.reveal', WAIT);
  const verdict = await text(page, '.mark');
  const points = await text(page, '.mark .points');

  const labels = await page.locator('.program .label').allTextContents();
  let accepted = null;
  if (asked.programs > 1) {
    expect(
      labels.length === asked.programs,
      `${asked.programs} programs but ${labels.length} labelled`,
    );
    const compiling = labels.filter((l) => l.includes('compiles'));
    expect(
      compiling.length === 1,
      `exactly one of two programs should compile, but the labels read ${labels}`,
    );
    accepted = labels.findIndex((l) => l.includes('compiles'));
    const named = accepted === 0 ? 'the first' : 'the second';
    expect(
      verdict.includes(`accepts ${named}`),
      `the labels say ${named} compiles, but the reveal says: ${verdict}`,
    );
    const panels = await page.locator('.program .compiler').allTextContents();
    expect(
      panels.length === 2,
      `both programs should carry what the compiler said, got ${panels.length}`,
    );
    expect(
      panels[1 - accepted].includes('E0'),
      `the rejected program carries no diagnostic: ${panels[1 - accepted]}`,
    );
  } else {
    accepted = verdict.includes('It compiles.') ? 0 : -1;
    expect(
      verdict.includes('It compiles.') ||
        verdict.includes('The compiler rejects it.'),
      `the reveal does not say what the compiler did: ${verdict}`,
    );
  }

  if (said === 'Not sure') {
    expect(
      verdict.startsWith('You held back.'),
      `held back, but the reveal says: ${verdict}`,
    );
    expect(points === rule.unsure, `held back, but the points read ${points}`);
    return;
  }
  const marked = verdict.startsWith('Right.');
  expect(
    marked || verdict.startsWith('Wrong.'),
    `the reveal does not mark the answer: ${verdict}`,
  );
  const chose = asked.buttons.indexOf(said);
  const agreed =
    asked.programs > 1
      ? chose === accepted
      : (chose === 0) === (accepted === 0);
  expect(
    marked === agreed,
    `answered "${said}" and the compiler accepts ${accepted}, but the reveal says: ${verdict}`,
  );
  const wanted = marked ? rule.right : rule.wrong;
  expect(points === wanted, `marked ${verdict} but the points read ${points}`);

  const claims = await page.locator('.claims li').count();
  expect(claims > 0, 'the reveal shows no claims');
  const spans = await page.locator('.claims code').count();
  expect(spans > 0, 'no type in the claims is set as code');
  const literal = await text(page, '.question');
  expect(!literal.includes('`'), `a backtick reached the page: ${literal}`);
}

const complaints = [];
let browser = null;
let failure = null;
let server = null;
try {
  server = startServer();
  await listening(server);
  browser = await chromium.launch();
  const page = await browser.newPage();
  page.on('console', (message) => {
    if (message.type() === 'error') {
      complaints.push(message.text());
    }
  });
  page.on('pageerror', (error) => complaints.push(String(error)));

  await page.goto(URL, { waitUntil: 'load' });

  await page.waitForSelector('button:has-text("New sitting")', WAIT);
  expect(
    (await page.locator('.slot').count()) === 3,
    'the home does not show three slots',
  );
  await page.locator('button:has-text("New sitting")').first().click();
  await page.click('label:has-text("Practice") input[type=radio]');
  await page.fill('label:has-text("Practice") input.count', String(CASES));
  await page.click('details summary');
  await page.selectOption(
    'label:has-text("Show two programs") select',
    String(1),
  );
  await page.waitForSelector('button:has-text("Start")', WAIT);
  await page.click('button:has-text("Start")');

  const seen = { choices: 0, held: 0, verdicts: 0 };
  let rule = null;
  for (let at = 1; at <= CASES; at++) {
    await progress(page, `Case ${at} of ${CASES}`);
    const asked = await question(page);
    const shown = await ruleShown(page);
    if (rule === null) {
      rule = shown;
      expect(
        rule.right === '+4' && rule.wrong === '−12' && rule.unsure === '0',
        `the default bar of 75% should read +4 / −12 / 0, not ${JSON.stringify(rule)}`,
      );
    }
    if (asked.programs > 1) {
      seen.choices += 1;
    } else {
      seen.verdicts += 1;
    }
    const said = at === 3 ? 'Not sure' : asked.buttons[0];
    if (at === 3) {
      seen.held += 1;
    }
    await page.click(`.question .choices button:text-is("${said}")`);
    await reveal(page, asked, said, shown);

    if (at === CASES - 1) {
      await page.reload({ waitUntil: 'load' });
      await page.waitForSelector('button:has-text("Continue")', WAIT);
      const held = await text(page, '.slot');
      expect(
        held.includes(`${at} answered`),
        `after ${at} answers the slot says: ${held}`,
      );
      expect(
        held.includes(`practice, ${CASES} cases`),
        `the slot does not say what it holds: ${held}`,
      );
      await page.click('button:has-text("Continue")');
    } else {
      await page.click('button:has-text("Next")');
    }
  }

  expect(
    seen.choices > 0 && seen.verdicts > 0,
    `a sitting of ${CASES} should ask both kinds of question, got ${JSON.stringify(seen)}`,
  );

  await page.waitForSelector('.done', WAIT);
  const readout = await text(page, '.readout');
  expect(
    readout.includes('rules mastered') && readout.includes('the bar asks for'),
    `the readout is missing mastery or calibration: ${readout}`,
  );
  expect(
    readout.includes(`${CASES} cases you asked for`),
    `the readout does not say why the sitting ended: ${readout}`,
  );
  const [download] = await Promise.all([
    page.waitForEvent('download', WAIT),
    page.click('button:has-text("Download the sitting")'),
  ]);
  const transcript = JSON.parse(await readFile(await download.path(), 'utf8'));
  expect(
    Array.isArray(transcript.exchanges) &&
      transcript.exchanges.length === CASES,
    `the transcript does not hold ${CASES} exchanges: ${JSON.stringify(transcript).slice(0, 200)}`,
  );
  expect(
    transcript.learner !== null && transcript.learner.knobs.practice === true,
    'the transcript does not carry what the model concluded',
  );
  expect(
    typeof transcript.built === 'string' &&
      /^[0-9a-f]{40}$/.test(transcript.built),
    `the transcript is not stamped with the toolchain commit: ${JSON.stringify(transcript.built)}`,
  );
  const held = transcript.exchanges.filter((e) => e.answer.said === null);
  expect(
    held.length === seen.held,
    `${seen.held} answers were held back but the transcript records ${held.length}`,
  );
  const chosen = transcript.exchanges.filter(
    (e) => e.question.posed.compiles !== undefined,
  );
  expect(
    chosen.length === seen.choices,
    `${seen.choices} questions showed two programs but the transcript records ${chosen.length}`,
  );

  await page.click('button:has-text("Back to the slots")');
  await page.waitForSelector('button:has-text("New sitting")', WAIT);
  await page.locator('button:has-text("New sitting")').first().click();
  await page.waitForSelector('button:has-text("Start")', WAIT);
  await page.click('button:has-text("Start")');
  await progress(page, 'Case 1');
  await question(page);
  await page.click('button:has-text("Leave")');
  await page.waitForSelector('button:has-text("New sitting")', WAIT);
  const second = await text(page, '.slot >> nth=1');
  expect(
    second.includes('0 answered') && second.includes('until mastered'),
    `the second slot does not hold the mastery sitting: ${second}`,
  );

  await page.locator('button:has-text("New sitting")').first().click();
  await page.waitForSelector('button:has-text("Start")', WAIT);
  const asks = page.locator('label.check:has-text("Ask why")');
  expect(
    (await asks.textContent()).includes('mark your own reasoning'),
    `with no key the learner should mark their own: ${await asks.textContent()}`,
  );
  expect(
    !(await asks.locator('input').isChecked()),
    "with no key, asking why should be the learner's to turn on",
  );

  await page.click('details:has-text("Judge") summary');
  await page.fill('label:has-text("API key") input', 'sk-ant-not-a-key');
  await page.waitForFunction(
    () =>
      document
        .querySelector('label.check')
        ?.textContent?.includes('have the judge mark') === true,
    undefined,
    WAIT,
  );
  expect(
    await asks.locator('input').isChecked(),
    'a key should turn on asking why, since reasons are what it reads',
  );
  const anthropic = await page.evaluate(() =>
    JSON.parse(window.sessionStorage.getItem('type-quiz/judge') ?? '{}'),
  );
  expect(
    anthropic.keys?.Anthropic === 'sk-ant-not-a-key',
    `the key is not held under its provider: ${JSON.stringify(anthropic)}`,
  );
  await page.selectOption('label:has-text("Model") select', 'gpt-5');
  expect(
    (await text(page, 'label:has-text("API key")')).includes('OpenAI'),
    'the key field does not follow the model to its provider',
  );
  expect(
    (await page.inputValue('label:has-text("API key") input')) === '',
    "the other provider's key is being shown for OpenAI",
  );

  await page.evaluate(() =>
    window.sessionStorage.setItem(
      'type-quiz/judge',
      JSON.stringify({ key: 'sk-ant-older-shape', model: 'claude-haiku-4-5' }),
    ),
  );
  await page.reload({ waitUntil: 'load' });
  await page.waitForSelector('button:has-text("New sitting")', WAIT);
  await page.locator('button:has-text("New sitting")').first().click();
  await page.waitForSelector('button:has-text("Start")', WAIT);
  const older = page.locator('label.check:has-text("Ask why")');
  expect(
    (await older.textContent()).includes('have the judge mark'),
    `a key saved in the older shape is not being read: ${await older.textContent()}`,
  );
  expect(
    await older.locator('input').isChecked(),
    'a key saved in the older shape should turn on asking why',
  );

  await page.evaluate(() =>
    window.sessionStorage.removeItem('type-quiz/judge'),
  );
  await page.reload({ waitUntil: 'load' });
  await page.waitForSelector('button:has-text("New sitting")', WAIT);
  await page.locator('button:has-text("New sitting")').first().click();
  await page.waitForSelector('button:has-text("Start")', WAIT);
  await page.click('label:has-text("Practice") input[type=radio]');
  await page.fill('label:has-text("Practice") input.count', '1.5');
  expect(
    (await page.inputValue('label:has-text("Practice") input.count')) === '1',
    'a fraction of a question reaches the engine',
  );
  await page.fill('label:has-text("Practice") input.count', '');
  expect(
    (await page.inputValue('label:has-text("Practice") input.count')) === '1',
    'an empty count reaches the engine, which ends the sitting before it starts',
  );
  await page.fill('label:has-text("Practice") input.count', '2');
  await page.locator('label.check:has-text("Ask why") input').check();
  await page.click('button:has-text("Start")');

  for (const at of [1, 2]) {
    const skipping = at === 1;
    await progress(page, `Case ${at} of 2`);
    const one = await question(page);
    const explains = one.programs > 1 ? one.buttons[0] : 'It is rejected';
    await page.click(`.question .choices button:text-is("${explains}")`);
    await page.waitForSelector('.why textarea', WAIT);
    const askedWhy = await text(page, 'label.why');
    expect(
      one.programs > 1
        ? askedWhy.includes('fail')
        : askedWhy.includes('reject'),
      `the reason asked for does not name what failed: ${askedWhy}`,
    );
    await page.fill('.why textarea', 'the argument is in a contravariant slot');
    await page.click(
      skipping
        ? 'button:text-is("Skip the reason")'
        : 'button:text-is("That is my reasoning")',
    );
    await page.waitForSelector('.reveal', WAIT);
    const markers = (
      await page.locator('.reveal .choices button').allTextContents()
    ).map((b) => b.trim());
    const marks = ['Sound', 'Partial', 'Wrong'];
    if (skipping) {
      expect(
        !marks.some((word) => markers.includes(word)),
        `a reason typed and then skipped is still being marked: ${markers}`,
      );
      await page.click('.reveal .choices button:text-is("Next")');
    } else {
      for (const word of marks) {
        expect(
          markers.includes(word),
          `with no key the reveal should ask the learner to mark: ${markers}`,
        );
      }
      expect(
        !markers.some((b) => b.includes('judge')),
        `with no key the reveal should not offer a judge: ${markers}`,
      );
      await page.click('.reveal .choices button:text-is("Sound")');
    }
  }
  await page.waitForSelector('.done', WAIT);

  const blocked = await browser.newPage();
  await blocked.addInitScript(() => {
    Object.defineProperty(window, 'localStorage', {
      configurable: true,
      get() {
        throw new Error('Access is denied for this document.');
      },
    });
  });
  await blocked.goto(URL, { waitUntil: 'load' });
  await blocked.waitForSelector('button:has-text("New sitting")', WAIT);
  expect(
    (await blocked.locator('button:has-text("New sitting")').count()) === 3,
    'storage was not actually blocked, so this proves nothing',
  );
  await blocked.close();

  const sessionless = await browser.newPage();
  await sessionless.addInitScript(() => {
    Object.defineProperty(window, 'sessionStorage', {
      configurable: true,
      get() {
        throw new Error('Access is denied for this document.');
      },
    });
  });
  await sessionless.goto(URL, { waitUntil: 'load' });
  await sessionless.waitForSelector('button:has-text("New sitting")', WAIT);
  await sessionless.locator('button:has-text("New sitting")').first().click();
  await sessionless.waitForSelector('button:has-text("Start")', WAIT);
  await sessionless.click('details:has-text("Judge") summary');
  await sessionless.fill('label:has-text("API key") input', 'sk-ant-not-a-key');
  await sessionless.click('button:has-text("Back")');
  await sessionless.waitForSelector('button:has-text("New sitting")', WAIT);
  await sessionless.locator('button:has-text("New sitting")').first().click();
  await sessionless.waitForSelector('button:has-text("Start")', WAIT);
  const kept = sessionless.locator('label.check:has-text("Ask why")');
  expect(
    (await kept.textContent()).includes('have the judge mark'),
    `a key typed without session storage was lost between one drawing of the panel and the next: ${await kept.textContent()}`,
  );
  await sessionless.close();

  const full = await browser.newPage();
  await full.addInitScript(() => {
    const write = Storage.prototype.setItem;
    let slotWrites = 0;
    Storage.prototype.setItem = function (key, value) {
      if (this === window.localStorage && key.startsWith('type-quiz/slot/')) {
        slotWrites += 1;
        if (slotWrites > 1) {
          throw new DOMException(
            'The quota has been exceeded.',
            'QuotaExceededError',
          );
        }
      }
      return write.call(this, key, value);
    };
  });
  await full.goto(URL, { waitUntil: 'load' });
  await full.waitForSelector('button:has-text("New sitting")', WAIT);
  await full.locator('button:has-text("New sitting")').first().click();
  await full.click('label:has-text("Practice") input[type=radio]');
  await full.fill('label:has-text("Practice") input.count', '3');
  await full.waitForSelector('button:has-text("Start")', WAIT);
  await full.click('button:has-text("Start")');
  await progress(full, 'Case 1 of 3');
  const first = await question(full);
  await full.click(`.question .choices button:text-is("${first.buttons[0]}")`);
  await full.waitForSelector('.reveal', WAIT);
  expect(
    ((await full.textContent('.notice')) ?? '').includes(
      'not keeping sittings',
    ),
    'a write the browser refused was not reported to the learner',
  );
  await full.click('.reveal .choices button:text-is("Next")');
  await progress(full, 'Case 2 of 3');
  await full.click('button:has-text("Leave")');
  await full.waitForSelector('.slot', WAIT);
  await full
    .locator('.slot')
    .first()
    .locator('button:text-is("Reset")')
    .click();
  await full
    .locator('.slot')
    .first()
    .locator('button:text-is("Really reset")')
    .click();
  await full.reload({ waitUntil: 'load' });
  await full.waitForSelector('.slot', WAIT);
  expect(
    ((await full.locator('.slot').first().textContent()) ?? '').includes(
      'Empty',
    ),
    `a slot reset after the quota filled came back on the next visit: ${await full.locator('.slot').first().textContent()}`,
  );
  await full.close();

  const starved = await browser.newPage();
  await starved.route('**/bridge_web_core_bg*.wasm', (route) => route.abort());
  await starved.goto(URL, { waitUntil: 'load' });
  await starved.waitForFunction(
    () =>
      document
        .getElementById('booting')
        ?.textContent?.includes('could not start') === true,
    undefined,
    WAIT,
  );
  const said = (await starved.textContent('#booting')) ?? '';
  expect(
    said.includes('WebAssembly'),
    `the page does not say why it could not start: ${said}`,
  );
  await starved.close();

  console.log(
    `smoke: a practice sitting of ${CASES} was sat across a reload — ${seen.verdicts} of one program and ${seen.choices} of two, ${seen.held} held back — the download carries the learner, a mastery sitting shows no total, a reason is asked only where there is one to give, skipped or marked by the learner when no judge is set, a browser that cannot start says why, and one that cannot keep a key or a sitting carries on without losing either`,
  );
} catch (error) {
  failure = error;
} finally {
  try {
    await browser?.close();
  } finally {
    stopServer(server);
  }
}

if (complaints.length > 0) {
  console.error('the page logged errors:');
  for (const complaint of complaints) {
    console.error(`  ${complaint}`);
  }
}
if (failure !== null) {
  console.error(`smoke: FAILED — ${failure.message}`);
  process.exit(1);
}
if (complaints.length > 0) {
  process.exit(1);
}
process.exit(0);
