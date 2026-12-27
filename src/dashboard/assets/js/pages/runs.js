import { get, newestOnly, url } from '../api.js';
import { changeDetector, h, replace } from '../dom.js';
import { formatCount } from '../format.js';
import { jobName } from '../job-actions.js';
import { runTable } from '../run-table.js';
import { button, pageHeader, segmented, select } from '../widgets.js';

const STATUS_FILTERS = [
  ['', 'All'],
  ['problem', 'Failed'],
  ['success', 'Succeeded'],
  ['cancelled', 'Cancelled'],
  ['skipped_overlap', 'Skipped'],
];
const PAGE_SIZE = 50;
const MAX_RUNS = 500;

/** `query` may preset the filters, as in #/runs?status=problem. */
export function runsPage(query) {
  const filter = {
    status: query.get('status') ?? '',
    job: query.get('job') ?? '',
    limit: PAGE_SIZE,
  };
  const jobSelect = h('span');
  const list = h('div');
  const changed = { jobs: changeDetector(), runs: changeDetector() };

  const load = () => Promise.all([get('jobs'), get(url(['runs'], filter))]);
  const show = ([jobs, answer]) => {
    const options = jobs.map((job) => [job.id, jobName(job)]);
    options.sort(([, a], [, b]) => a.localeCompare(b));
    if (changed.jobs(options)) {
      replace(jobSelect, select('Job', [['', 'All jobs'], ...options], filter.job, setFilter('job')));
    }
    if (changed.runs(answer)) replace(list, content(answer));
  };
  const refresh = newestOnly(load, show);
  const setFilter = (name) => (value) => {
    Object.assign(filter, { limit: PAGE_SIZE, [name]: value });
    refresh();
  };
  const showMore = () => {
    filter.limit = Math.min(filter.limit + PAGE_SIZE, MAX_RUNS);
    refresh();
  };
  const content = ({ runs, total }) => [
    h('p', { class: 'muted' }, formatCount(total, 'run')),
    runTable('Runs', runs, { emptyText: 'No runs match the filter.' }),
    runs.length < Math.min(total, MAX_RUNS) && button('Show more', showMore),
  ];

  return {
    title: 'Runs',
    element: h(
      'div',
      {},
      pageHeader('Runs'),
      h('div', { class: 'filters' }, segmented('Status', STATUS_FILTERS, filter.status, setFilter('status')), jobSelect),
      list,
    ),
    refresh,
  };
}
