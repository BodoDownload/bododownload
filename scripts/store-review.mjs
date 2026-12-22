// A status check must never upload, change a listing, commit a Play edit or submit an app.
import { appendFileSync } from 'node:fs';
import { appleReviews, connect } from './apple-review.mjs';
import { chromeReview } from './chrome-review.mjs';
import { microsoftReview } from './microsoft-store.mjs';
import { playReviews, publisher } from './play-upload.mjs';
import { latestPublished } from './whats-new.mjs';

// Every check is strict by default. Only the scheduled Stores run asks for `resume`, to finish the
// App Store draft that an interrupted run left for the latest public release.
export async function checkReviews(store, env, resume = false, { api = connect, latest = latestPublished } = {}) {
  if (resume && store !== 'apple') throw new Error('Only Apple drafts can be resumed');
  switch (store) {
    case 'apple': return appleReviews(api(env), resume ? (await latest(env))?.slice(1) : undefined);
    case 'microsoft': return [await microsoftReview(env)];
    case 'chrome': return [await chromeReview(env.CHROME_ACCESS_TOKEN)];
    case 'play': return playReviews(publisher(env.PLAY_ACCESS_TOKEN));
    default: throw new Error('Unknown store');
  }
}

// Hold unless every report is clear or is a draft this run may finish.
export function verdict(checks) {
  const lines = checks.map(check => {
    const text = (check.store + ' — ' + check.state).replace(/[^A-Za-z0-9 —_,.-]/g, '?').slice(0, 200);
    return (check.clear ? 'Clear' : check.resume ? 'Resume' : 'Hold') + ' · ' + text;
  });
  return {
    lines, resume: checks.filter(check => check.resume).map(check => check.resume),
    held: !checks.length || checks.some(check => check.clear !== true && !check.resume),
  };
}

if (import.meta.main) {
  const [store, option, ...rest] = process.argv.slice(2);
  try {
    if (rest.length || (option && option !== '--resume-draft')) throw new Error('Unknown option');
    const { lines, resume, held } = verdict(await checkReviews(store, process.env, !!option));
    const { GITHUB_OUTPUT, GITHUB_STEP_SUMMARY } = process.env;
    for (const line of lines) {
      console.log(line);
      if (GITHUB_STEP_SUMMARY) appendFileSync(GITHUB_STEP_SUMMARY, '- ' + line + '\n');
    }
    if (held) process.exitCode = 1;
    else if (resume.length && GITHUB_OUTPUT) appendFileSync(GITHUB_OUTPUT, 'resume=' + JSON.stringify(resume) + '\n');
  } catch (error) {
    // Provider error bodies can contain credentials, request data and review details.
    const code = /(?:HTTP |returned )(\d{3})\b/.exec(error.message)?.[1];
    console.error('::error::Review status unavailable for ' + store + (code ? ' (HTTP ' + code + ')' : '') +
      '. Production held. Check store access, the listing and API availability.');
    process.exitCode = 1;
  }
}
