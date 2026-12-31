import { existsSync } from 'node:fs';
import { lstat, readdir, readFile, realpath } from 'node:fs/promises';
import { createServer } from 'node:http';
import { homedir } from 'node:os';
import { join, resolve } from 'node:path';

function findResultsDir() {
  if (process.env.SPEEDTEST_RESULTS_DIR) {
    return resolve(process.env.SPEEDTEST_RESULTS_DIR);
  }
  return join(homedir(), '.speedtest');
}

const RESULTS_DIR = findResultsDir();

async function loadRuns() {
  const runs = new Map();
  const refs = [];

  const runsDir = join(RESULTS_DIR, 'runs');
  if (existsSync(runsDir)) {
    const items = await readdir(runsDir, { withFileTypes: true });
    for (const item of items) {
      if (!item.isDirectory()) continue;
      const metaPath = join(runsDir, item.name, 'meta.json');
      if (!existsSync(metaPath)) continue;
      try {
        const data = JSON.parse(await readFile(metaPath, 'utf-8'));
        runs.set(item.name, { ...data, run_id: item.name });
      } catch {}
    }
  }

  const blDir = join(RESULTS_DIR, 'baselines');
  if (existsSync(blDir)) {
    const branches = await readdir(blDir, { withFileTypes: true });
    for (const branchEntry of branches) {
      if (!branchEntry.isDirectory()) continue;
      const branch = branchEntry.name;
      const branchPath = join(blDir, branch);
      const tags = await readdir(branchPath, { withFileTypes: true });
      for (const tagEntry of tags) {
        const tagPath = join(branchPath, tagEntry.name);
        let runId = null;
        try {
          const stat = await lstat(tagPath);
          if (stat.isSymbolicLink()) {
            const real = await realpath(tagPath);
            runId = real.split('/').pop();
          } else if (tagEntry.isDirectory()) {
            const metaPath = join(tagPath, 'meta.json');
            if (existsSync(metaPath)) {
              const data = JSON.parse(await readFile(metaPath, 'utf-8'));
              runId = data.id || tagEntry.name;
              if (!runs.has(runId)) {
                runs.set(runId, { ...data, run_id: runId });
              }
            }
          }
        } catch {
          continue;
        }

        if (runId) {
          refs.push({
            branch,
            ref: `${branch}/${tagEntry.name}`,
            run_id: runId,
            tag: tagEntry.name,
          });
        }
      }
    }
  }

  const runsArray = [...runs.values()].sort((a, b) =>
    (b.timestamp ?? '').localeCompare(a.timestamp ?? ''),
  );

  return { refs, runs: runsArray };
}

const API_PORT = Number(process.env.SPEEDTEST_API_PORT) || 4444;

const server = createServer(async (req, res) => {
  if (req.url === '/api/runs') {
    const data = await loadRuns();
    res.writeHead(200, { 'Content-Type': 'application/json' });
    res.end(JSON.stringify(data));
  } else {
    res.writeHead(404);
    res.end('Not found');
  }
});

server.listen(API_PORT, () => {
  console.log(`speedtest API: http://localhost:${API_PORT}`);
  console.log(`Results dir:   ${RESULTS_DIR}`);
});
