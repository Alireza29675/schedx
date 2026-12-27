import { activityChart } from '../charts.js';
import { get, newestOnly, url } from '../api.js';
import { changeDetector, h, replace } from '../dom.js';
import { formatCount, formatSuccessRate } from '../format.js';
import { jobLink, runLink } from '../job-actions.js';
import { openJobForm } from '../job-form.js';
import { runTable } from '../run-table.js';
import { badge, button, pageHeader, panel, relativeTime, segmented, tile } from '../widgets.js';

const RANGES = [
  ['24h', '24 hours'],
  ['7d', '7 days'],
  ['30d', '30 days'],
];
const RECENT_RUNS = 8;

export function overviewPage() {
  let range = '24h';
  const notice = h('div');
  const tiles = h('div', { class: 'tiles' });
  const chart = h('div');
  const lists = h('div', { class: 'columns' });
  const recent = h('div');
  const changed = { overview: changeDetector(), chart: changeDetector(), recent: changeDetector() };

  const load = () =>
    Promise.all([
      get(url(['overview'], { range })),
      get(url(['runs'], { limit: RECENT_RUNS })),
      range,
    ]);
  const show = ([{ now, activity, ...overview }, { runs }, shownRange]) => {
    if (changed.overview(overview)) {
      replace(notice, schedulerNotice(overview));
      replace(tiles, overviewTiles(overview));
      replace(lists, attentionPanel(overview), upcomingPanel(overview));
    }
    if (changed.chart(activity)) replace(chart, activityChart(activity, shownRange));
    if (changed.recent(runs)) {
      replace(recent, runTable('Latest runs', runs, { emptyText: 'Runs will show up here.' }));
    }
  };
  const refresh = newestOnly(load, show);

  const chooseRange = (value) => {
    range = value;
    refresh();
  };
  return {
    title: 'Overview',
    element: h(
      'div',
      {},
      pageHeader('Overview', button('New job', () => openJobForm(), { kind: 'primary change' })),
      notice,
      tiles,
      h(
        'section',
        { class: 'panel' },
        h('div', { class: 'panel-header' }, h('h2', {}, 'Activity'), segmented('Time span', RANGES, range, chooseRange)),
        chart,
      ),
      lists,
      panel('Latest runs', recent, h('p', {}, h('a', { href: '#/runs' }, 'All runs'))),
    ),
    refresh,
  };
}

function schedulerNotice({ scheduler, jobs }) {
  if (scheduler?.alive) return null;
  const consequence = jobs.active
    ? `${formatCount(jobs.active, 'active job')} will not run.`
    : 'Jobs will not run until it does.';
  return h(
    'div',
    { class: 'callout critical', role: 'alert' },
    h('strong', {}, 'The scheduler is not running. '),
    consequence,
    ' ',
    h('a', { href: '#/health' }, 'Find out why and fix it'),
  );
}

function overviewTiles({ jobs, last_24h: day, upcoming }) {
  const next = upcoming[0];
  return [
    tile('Success rate, 24 hours', formatSuccessRate(day), formatCount(day.finished, 'run')),
    tile('Failed, 24 hours', day.failed.toLocaleString(), day.failed ? h('a', { href: '#/runs?status=problem' }, 'See runs') : 'All good'),
    tile('Active jobs', jobs.active.toLocaleString(), jobs.paused ? `${jobs.paused} paused` : 'None paused'),
    tile(
      'Next run',
      next ? relativeTime(next.at) : '–',
      next ? h('a', { href: jobLink(next.job_id) }, next.job_name) : 'Nothing is scheduled',
    ),
  ];
}

/** What is going on, and what goes wrong. */
function attentionPanel({ running, failing }) {
  const items = [
    ...running.map((run) =>
      h('li', {}, badge('running'), h('a', { href: runLink(run.job_id, run.run_id) }, run.job_name), h('span', { class: 'muted' }, relativeTime(run.started_at))),
    ),
    ...failing.map((job) =>
      h('li', {}, badge('failed', 'failing'), h('a', { href: jobLink(job.job_id) }, job.job_name), h('span', { class: 'muted' }, `${job.consecutive_failures} times in a row`)),
    ),
  ];
  return panel(
    'Right now',
    items.length
      ? h('ul', { class: 'list' }, items)
      : h('p', { class: 'empty' }, 'Nothing is running, and no job keeps failing.'),
  );
}

function upcomingPanel({ upcoming }) {
  return panel(
    'Coming up',
    upcoming.length
      ? h(
          'ul',
          { class: 'list' },
          upcoming.slice(0, 6).map((run) =>
            h('li', {}, h('a', { href: jobLink(run.job_id) }, run.job_name), h('span', { class: 'muted' }, relativeTime(run.at))),
          ),
        )
      : h('p', { class: 'empty' }, 'Nothing is scheduled.'),
  );
}
