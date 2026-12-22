// Google authorizes stores.yml on main. Dispatch its status-only path rather than
// granting the signing workflow publisher identities or trusting a cached verdict.
import { setTimeout as sleep } from 'node:timers/promises';

const repository = 'BodoDownload/bododownload';
const required = ['Review Apple and Microsoft', 'Review chrome', 'Review play'];
const active = ['queued', 'in_progress', 'waiting', 'pending', 'requested'];

async function github(path, body) {
  const response = await fetch('https://api.github.com/repos/' + repository + '/' + path, {
    method: body ? 'POST' : 'GET', redirect: 'error', signal: AbortSignal.timeout(15000),
    headers: {
      Authorization: 'Bearer ' + process.env.GH_TOKEN, 'X-GitHub-Api-Version': '2026-03-10',
      'Content-Type': 'application/json',
    },
    body: body && JSON.stringify(body),
  });
  if (!response.ok) throw new Error('GitHub ' + path + ' returned HTTP ' + response.status);
  return response.status === 201 || response.status === 204 ? {} : response.json();
}

async function currentMain(api, sha) {
  if (!/^[0-9a-f]{40}$/.test(sha) || (await api('git/ref/heads/main')).object?.sha !== sha) {
    throw new Error('Stale release. Only the current main commit can publish.');
  }
}

function sameRun(run, sha, file, event) {
  return run.repository?.full_name === repository && run.head_repository?.full_name === repository &&
    run.path === '.github/workflows/' + file + '.yml' && run.head_branch === 'main' &&
    run.head_sha === sha && run.event === event;
}

export async function checkMain(sha, force = false, api = github, wait = sleep) {
  await currentMain(api, sha);
  if (force) {
    console.log('::warning::Manual --force override for this release only. Store review checks bypassed.');
    return;
  }
  const { workflow_run_id: id } = await api('actions/workflows/stores.yml/dispatches', {
    ref: 'main', inputs: { only: 'status', force: false },
  });
  if (!Number.isSafeInteger(id) || id < 1) throw new Error('No Stores run ID. Holding production.');
  console.log('Checking https://github.com/' + repository + '/actions/runs/' + id);
  const path = 'actions/runs/' + id;
  for (let attempt = 0; attempt < 40; ++attempt) {
    const run = await api(path);
    if (run.id !== id || !sameRun(run, sha, 'stores', 'workflow_dispatch')) {
      throw new Error('Status run does not match this main commit.');
    }
    const { jobs } = await api(path + '/jobs?per_page=100');
    // A run waiting behind another one can have no jobs yet. A finished run needs all of them below.
    if (!Array.isArray(jobs)) throw new Error('Missing status jobs.');
    console.log('Stores ' + id, run.status, jobs.map(j =>
      j.name + '=' + (j.conclusion ?? j.steps?.find(s => s.status === 'in_progress')?.name ?? j.status)).join(' '));
    if (run.status === 'completed') {
      if (run.conclusion !== 'success' || !required.every(name => {
        const matches = jobs.filter(j => j.name === name);
        return matches.length === 1 && matches[0].conclusion === 'success';
      })) throw new Error('Production held. Check the individual store reports in the linked run.');
      await currentMain(api, sha);
      return;
    }
    if (!active.includes(run.status)) throw new Error('Unexpected status run state');
    await wait(10000);
  }
  throw new Error('Review check timed out. Holding production.');
}

// A scheduled retry can only replay a push whose sole failing step was the
// review gate. No inference from untagged commits, PRs, manual builds or tests.
export async function retryHeld(sha, api = github) {
  await currentMain(api, sha);
  const { workflow_runs: runs } = await api(
    'actions/workflows/release.yml/runs?event=push&branch=main&head_sha=' + sha + '&per_page=1');
  const run = runs?.[0];
  if (!run || !sameRun(run, sha, 'release', 'push') || !Number.isSafeInteger(run.id) ||
      run.status !== 'completed' || run.conclusion !== 'failure') {
    throw new Error('No failed release push for this main commit. No automatic retry.');
  }
  const path = 'actions/runs/' + run.id;
  const { jobs, total_count } = await api(path + '/jobs?per_page=100');
  if (jobs.length !== total_count) throw new Error('Incomplete release job history.');
  const failed = jobs.filter(j => j.conclusion === 'failure');
  const errors = failed.flatMap(j => j.steps?.filter(s => s.conclusion === 'failure') ?? []);
  if (failed.length !== 1 || !['reviews', 'publish'].includes(failed[0].name) ||
      errors.length !== 1 || errors[0].name !== 'Check store reviews' ||
      jobs.some(j => !['failure', 'success', 'skipped'].includes(j.conclusion))) {
    throw new Error('Release failed outside the review gate. Investigate before retrying.');
  }
  await currentMain(api, sha);
  await api(path + '/rerun', {});
  console.log('Queued original main release ' + run.id + ' for ' + sha);
}

if (import.meta.main) {
  const { GITHUB_REPOSITORY, GITHUB_REF, GITHUB_SHA, GITHUB_EVENT_NAME } = process.env;
  if (GITHUB_REPOSITORY !== repository || GITHUB_REF !== 'refs/heads/main') throw new Error('Expected main');
  const args = process.argv.slice(2).join(' ');
  if (args === 'retry' && GITHUB_EVENT_NAME === 'schedule') await retryHeld(GITHUB_SHA);
  else if (args === 'check') await checkMain(GITHUB_SHA);
  else if (args === 'check --force' && GITHUB_EVENT_NAME === 'workflow_dispatch') await checkMain(GITHUB_SHA, true);
  else throw new Error('Invalid release review request');
}
