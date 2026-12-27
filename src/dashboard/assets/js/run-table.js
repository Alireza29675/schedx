// Lists of runs, as shown on several pages.

import { h } from './dom.js';
import { formatDuration, words } from './format.js';
import { jobLink, runLink } from './job-actions.js';
import { badge, relativeTime, table } from './widgets.js';

const TRIGGERS = { scheduled: 'schedule', manual: 'by hand', fallback: 'on failure' };

/** What there is to say about a run that went wrong or took several tries. */
export function runNote(run) {
  const notes = [];
  if (run.error_message) notes.push(run.error_message);
  else if (run.exit_code) notes.push(`exit code ${run.exit_code}`);
  if (run.attempts > 1) notes.push(`${run.attempts} attempts`);
  return notes.join(', ');
}

export function runTable(caption, runs, { withJob = true, emptyText = 'No runs yet.' } = {}) {
  const columns = ['Status', withJob && 'Job', 'Finished', '>Duration', 'Started by', 'Note', ''];
  const rows = runs.map((run) =>
    [
      badge(run.status),
      withJob && h('a', { href: jobLink(run.job_id) }, run.job_name ?? run.job_id),
      relativeTime(run.finished_at),
      formatDuration(run.duration_ms),
      TRIGGERS[run.trigger] ?? words(run.trigger),
      h('span', { class: 'note', title: runNote(run) }, runNote(run)),
      run.has_log && h('a', { href: runLink(run.job_id, run.run_id) }, 'Output'),
    ].filter((_, i) => columns[i] !== false),
  );
  return table(caption, columns.filter((column) => column !== false), rows, emptyText);
}
