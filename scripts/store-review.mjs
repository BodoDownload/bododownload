// A status check must never upload, change a listing, commit a Play edit or submit an app.
import { appendFileSync } from 'node:fs';
import { appleReviews, connect } from './apple-review.mjs';
import { chromeReview } from './chrome-review.mjs';
import { microsoftReview } from './microsoft-store.mjs';
import { playReviews, publisher } from './play-upload.mjs';

export async function checkReviews(store, env) {
  switch (store) {
    case 'apple': return appleReviews(connect(env));
    case 'microsoft': return [await microsoftReview(env)];
    case 'chrome': return [await chromeReview(env.CHROME_ACCESS_TOKEN)];
    case 'play': return playReviews(publisher(env.PLAY_ACCESS_TOKEN));
    default: throw new Error('Unknown store');
  }
}

if (import.meta.main) {
  const store = process.argv[2];
  try {
    const checks = await checkReviews(store, process.env);
    for (const check of checks) {
      const text = (check.store + ' — ' + check.state).replace(/[^A-Za-z0-9 —_,.-]/g, '?').slice(0, 200);
      const message = (check.clear ? 'Clear' : 'Hold') + ' · ' + text;
      console.log(message);
      if (process.env.GITHUB_STEP_SUMMARY) appendFileSync(process.env.GITHUB_STEP_SUMMARY, '- ' + message + '\n');
    }
    if (!checks.length || checks.some(check => check.clear !== true)) process.exitCode = 1;
  } catch (error) {
    // Provider error bodies can contain credentials, request data and review details.
    const code = /(?:HTTP |returned )(\d{3})\b/.exec(error.message)?.[1];
    console.error('::error::Review status unavailable for ' + store + (code ? ' (HTTP ' + code + ')' : '') +
      '. Production held. Check store access, the listing and API availability.');
    process.exitCode = 1;
  }
}
