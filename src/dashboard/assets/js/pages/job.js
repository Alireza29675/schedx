import { get, url } from '../api.js';
import { durationChart } from '../charts.js';
import { changeDetector, h, replace } from '../dom.js';
import { formatCount, formatDateTime, formatDuration, formatSuccessRate } from '../format.js';
import {
  deleteButton,
  editButton,
  jobName,
  pauseButton,
  runButton,
  runLink,
  skipButtons,
} from '../job-actions.js';
import { runTable } from '../run-table.js';
import { badge, details, panel, relativeTime, tile } from '../widgets.js';

const LISTED_RUNS = 25;
const CHARTED_RUNS = 50;

export function jobPage(id) {
  const top = h('div');
  const chart = h('div');
  const runList = h('div');
  const changed = { job: changeDetector(), runs: changeDetector() };

  return {
    title: 'Job',
    element: h('div', {}, top, chart, runList),
    async refresh() {
      const job = await get(url(['jobs', id]));
      const { runs, total } = await get(url(['runs'], { job: job.id, limit: CHARTED_RUNS }));
      const { next_run_readable, last_run_at_readable, ...shown } = job;
      if (changed.job(shown)) {
        document.title = `${jobName(job)} · schedx`;
        replace(top, header(job), problems(job), tiles(job), definition(job));
      }
      if (changed.runs(runs)) {
        replace(chart, durations(runs));
        replace(
          runList,
          panel(
            'Runs',
            runTable('Runs of this job', runs.slice(0, LISTED_RUNS), { withJob: false }),
            total > LISTED_RUNS && h('p', {}, h('a', { href: `#/${url(['runs'], { job: job.id })}` }, `All ${total} runs`)),
          ),
        );
      }
    },
  };
}

function header(job) {
  const leave = () => location.assign('#/jobs');
  return [
    h('nav', { class: 'breadcrumb', 'aria-label': 'Breadcrumb' }, h('a', { href: '#/jobs' }, 'Jobs')),
    h(
      'header',
      { class: 'page-header' },
      h('h1', {}, jobName(job), ' ', badge(job.status), job.running && [' ', badge('running')]),
      h('div', { class: 'actions change' }, runButton(job), pauseButton(job), skipButtons(job), editButton(job), deleteButton(job, leave)),
    ),
    job.running &&
      h('p', { class: 'callout info' }, 'Running since ', relativeTime(job.running.started_at), '. ', h('a', { href: runLink(job.id, job.running.run_id) }, 'Watch the output')),
  ];
}

function problems(job) {
  return job.problems.map((problem) =>
    h('div', { class: 'callout warning' }, h('strong', {}, problem.message), h('div', {}, problem.hint)),
  );
}

function tiles({ stats, ...job }) {
  return h(
    'div',
    { class: 'tiles' },
    tile('Success rate', formatSuccessRate(stats), formatCount(stats.finished, 'run')),
    tile('Failures in a row', job.consecutive_failures.toLocaleString(), job.last_run_at ? ['Last run ', relativeTime(job.last_run_at)] : 'Never ran'),
    tile('Usual duration', stats.median_duration_ms === null ? '–' : formatDuration(stats.median_duration_ms), 'Median of successful runs'),
    tile('Next run', job.next_run ? relativeTime(job.next_run) : '–', job.next_run ? formatDateTime(job.next_run) : `The job is ${job.status}`),
  );
}

function durations(runs) {
  const actual = runs.filter((run) => run.trigger !== 'fallback' && run.status !== 'skipped_overlap');
  if (actual.length < 2) return null;
  return panel('Duration of the latest runs', durationChart(actual.reverse(), (run) => runLink(run.job_id, run.run_id)));
}

function definition(job) {
  const code = (text) => text && h('pre', { class: 'code' }, text);
  const lines = (pairs, separator) => pairs.length > 0 && code(pairs.map((pair) => pair.join(separator)).join('\n'));
  const { action } = job;
  return h(
    'div',
    { class: 'columns' },
    panel(
      'What it does',
      details([
        ['Command', code(action.command)],
        ['Shell', action.type === 'run' ? (action.shell ? 'yes' : 'no') : null],
        ['Prompt', code(action.text)],
        ['Agent', action.type === 'prompt' ? (action.agent ?? 'default') : null],
        ['Request', action.url && code(`${action.method} ${action.url}`)],
        ['Headers', lines(action.headers ?? [], ': ') || null],
        ['Body', code(action.body)],
        ['Directory', action.type === 'webhook' ? null : (action.workdir ?? 'home directory')],
        ['Environment', lines(Object.entries(job.env), '=') || null],
        ['Time limit', job.timeout_seconds ? formatDuration(job.timeout_seconds * 1000) : 'none'],
        ['Retries', job.retries ? `${job.retries}, the first after ${formatDuration(job.retry_delay_seconds * 1000)}` : null],
        ['On failure', code(job.on_failure)],
        ['Tags', job.tags.join(', ')],
        ['Manifest', job.managed_by && h('a', { href: '#/manifests' }, job.managed_by)],
        ['Id', h('code', {}, job.id)],
      ]),
    ),
    panel(
      'Schedule',
      details([
        ['Runs', job.schedule],
        ['Written as', job.schedule === job.schedule_input ? null : h('code', {}, job.schedule_input)],
        ['Skipping', job.skip_remaining ? `the next ${formatCount(job.skip_remaining, 'run')}` : null],
      ]),
      job.next_runs.length > 0
        ? h('ul', { class: 'list' }, job.next_runs.map((time) => h('li', {}, formatDateTime(time), h('span', { class: 'muted' }, relativeTime(time)))))
        : h('p', { class: 'empty' }, `No runs ahead: the job is ${job.status}.`),
    ),
  );
}
