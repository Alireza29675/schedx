import { get, newestOnly } from '../api.js';
import { runMarks } from '../charts.js';
import { changeDetector, h, replace } from '../dom.js';
import { jobLink, jobName, pauseButton, runButton, runLink } from '../job-actions.js';
import { openJobForm } from '../job-form.js';
import { badge, button, pageHeader, relativeTime, segmented, select, table } from '../widgets.js';

const STATUS_FILTERS = [
  ['current', 'Current'],
  ['active', 'Active'],
  ['paused', 'Paused'],
  ['done', 'Done'],
];

const isDone = (job) => job.status === 'completed' || job.status === 'archived';

const STATUS_TESTS = {
  current: (job) => !isDone(job),
  active: (job) => job.status === 'active',
  paused: (job) => job.status === 'paused',
  done: isDone,
};

/** Comparable values; `null` sorts last. */
const SORT_KEYS = {
  next: (job) => job.next_run,
  name: (job) => jobName(job).toLowerCase(),
  last: (job) => job.last_run_at && -new Date(job.last_run_at),
  failures: (job) => -job.consecutive_failures,
};
const SORT_OPTIONS = [
  ['next', 'Next run first'],
  ['name', 'By name'],
  ['last', 'Last run first'],
  ['failures', 'Failing first'],
];

// Kept while moving between pages.
const filter = { text: '', status: 'current', tag: '', sort: 'next' };

export function jobsPage() {
  let jobs = [];
  const list = h('div');
  const tags = h('span');
  const changed = changeDetector();

  const render = () => {
    const known = [...new Set(jobs.flatMap((job) => job.tags))].sort();
    // Its last job may have gone, and the choice with it.
    if (!known.includes(filter.tag)) filter.tag = '';
    replace(
      tags,
      known.length > 0 &&
        select('Tag', [['', 'All tags'], ...known.map((tag) => [tag, tag])], filter.tag, setFilter('tag')),
    );
    replace(list, jobTable(jobs.filter(matchesFilter).sort(compareJobs), jobs.length));
  };
  const setFilter = (name) => (value) => {
    filter[name] = value;
    render();
  };

  return {
    title: 'Jobs',
    element: h(
      'div',
      {},
      pageHeader('Jobs', button('New job', () => openJobForm(), { kind: 'primary change' })),
      h(
        'div',
        { class: 'filters' },
        h('input', {
          type: 'search',
          placeholder: 'Search jobs',
          'aria-label': 'Search jobs',
          value: filter.text,
          oninput: (event) => setFilter('text')(event.target.value),
        }),
        segmented('Status', STATUS_FILTERS, filter.status, setFilter('status')),
        tags,
        select('Order', SORT_OPTIONS, filter.sort, setFilter('sort')),
      ),
      list,
    ),
    refresh: newestOnly(
      () => get('jobs'),
      (loaded) => {
        if (!changed(loaded)) return;
        jobs = loaded;
        render();
      },
    ),
  };
}

function actionSummary({ type, command, text, method, url }) {
  if (type === 'run') return command;
  return type === 'prompt' ? text : `${method} ${url}`;
}

function matchesFilter(job) {
  const text = [job.id, job.name, job.schedule, actionSummary(job.action), ...job.tags].join(' ');
  return (
    STATUS_TESTS[filter.status](job) &&
    (!filter.tag || job.tags.includes(filter.tag)) &&
    text.toLowerCase().includes(filter.text.trim().toLowerCase())
  );
}

function compareJobs(a, b) {
  const [x, y] = [a, b].map(SORT_KEYS[filter.sort]);
  if (x === y) return 0;
  if (x === null) return 1;
  if (y === null) return -1;
  return x < y ? -1 : 1;
}

function jobTable(jobs, total) {
  const rows = jobs.map((job) => [
    h(
      'div',
      { class: 'job-cell' },
      h('a', { href: jobLink(job.id) }, jobName(job)),
      h('span', { class: 'summary' }, actionSummary(job.action)),
      job.tags.length > 0 && h('span', {}, job.tags.map((tag) => h('span', { class: 'tag' }, tag))),
    ),
    badge(job.running ? 'running' : job.status),
    job.schedule,
    nextRun(job),
    job.last_run_at
      ? [badge(job.last_run_status), ' ', h('span', { class: 'muted' }, relativeTime(job.last_run_at))]
      : h('span', { class: 'muted' }, 'never'),
    runMarks(job.recent_runs, (run) => runLink(job.id, run.run_id)),
    h('div', { class: 'row-actions change' }, runButton(job), pauseButton(job)),
  ]);
  return table(
    'Jobs',
    ['Job', 'Status', 'Schedule', 'Next run', 'Last run', 'Recent runs', ''],
    rows,
    total ? 'No job matches the filter.' : 'No jobs yet. Add the first one with "New job".',
  );
}

function nextRun(job) {
  if (!job.next_run) return h('span', { class: 'muted' }, '–');
  const skips = job.skip_remaining > 0 && h('span', { class: 'muted' }, ` after skipping ${job.skip_remaining}`);
  return [relativeTime(job.next_run), skips];
}
