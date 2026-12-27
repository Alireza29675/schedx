// Start-up, navigation, and keeping the open page up to date.

import { DATA_CHANGED, get, signIn } from './api.js';
import { h, replace } from './dom.js';
import { healthPage } from './pages/health.js';
import { jobPage } from './pages/job.js';
import { jobsPage } from './pages/jobs.js';
import { manifestsPage } from './pages/manifests.js';
import { overviewPage } from './pages/overview.js';
import { runPage } from './pages/run.js';
import { runsPage } from './pages/runs.js';
import { settingsPage } from './pages/settings.js';
import { relativeTime } from './widgets.js';

const REFRESH_MS = 3000;

/**
 * Path patterns. Parentheses become arguments of the page function; the last
 * argument holds the query parameters.
 */
const ROUTES = [
  [/^\/$/, overviewPage],
  [/^\/jobs$/, jobsPage],
  [/^\/jobs\/([^/]+)$/, jobPage],
  [/^\/runs$/, runsPage],
  [/^\/runs\/([^/]+)\/([^/]+)$/, runPage],
  [/^\/manifests$/, manifestsPage],
  [/^\/settings$/, settingsPage],
  [/^\/health$/, healthPage],
];

const NAVIGATION = [
  ['/', 'Overview'],
  ['/jobs', 'Jobs'],
  ['/runs', 'Runs'],
  ['/manifests', 'Manifests'],
  ['/health', 'Health'],
  ['/settings', 'Settings'],
];

const content = document.getElementById('content');

/**
 * The open page: `element` to show, `refresh` to load current data into it,
 * and `title` for the tab.
 */
let page;
let timer;
let failure;

function open() {
  const [path, query] = (location.hash.slice(1) || '/').split('?');
  const [pattern, create] = ROUTES.find(([route]) => route.test(path)) ?? [];
  if (!create) {
    location.replace('#/');
    return;
  }
  const parameters = path.match(pattern).slice(1).map(decodeURIComponent);
  page = create(...parameters, new URLSearchParams(query));
  document.title = `${page.title} · schedx`;
  document.getElementById('tooltip').hidden = true;
  failure = undefined;
  replace(content, page.element);
  renderNavigation(path);
  scrollTo(0, 0);
  // Keyboards and screen readers go on from the new page.
  content.focus({ preventScroll: true });
  refresh();
}

function renderNavigation(path) {
  const isCurrent = (target) => (target === '/' ? path === '/' : path.startsWith(target));
  replace(
    document.getElementById('nav'),
    NAVIGATION.map(([target, label]) =>
      h('a', { href: `#${target}`, 'aria-current': isCurrent(target) && 'page' }, label),
    ),
  );
}

/** Load the data of the open page now, and again in a while. */
async function refresh() {
  clearTimeout(timer);
  const refreshed = page;
  try {
    await Promise.all([refreshed.refresh(), refreshSurroundings()]);
    if (page === refreshed) showFailure(undefined);
  } catch (error) {
    if (page === refreshed) showFailure(error);
  }
  clearTimeout(timer);
  timer = setTimeout(() => (document.hidden ? undefined : refresh()), REFRESH_MS);
}

function showFailure(error) {
  if (failure?.message === error?.message) return;
  failure?.element.remove();
  failure = error && {
    message: error.message,
    element: h('div', { class: 'callout critical', role: 'alert' }, error.message),
  };
  if (failure) content.prepend(failure.element);
}

/** What every page shows around its content. */
async function refreshSurroundings() {
  const { scheduler, read_only: isReadOnly } = await get('meta');
  document.body.classList.toggle('read-only', isReadOnly);
  const alive = scheduler?.alive;
  replace(
    document.getElementById('scheduler-state'),
    h(
      'a',
      { href: '#/health', class: `scheduler-state ${alive ? 'good' : 'critical'}` },
      h('strong', {}, alive ? '● Scheduler running' : '✗ Scheduler not running'),
      scheduler && h('span', {}, `${scheduler.source}, last tick `, relativeTime(scheduler.last_tick_at)),
    ),
  );
}

async function start() {
  try {
    await signIn();
  } catch (error) {
    replace(content, h('div', { class: 'callout critical', role: 'alert' }, error.message));
    return;
  }
  addEventListener('hashchange', async () => {
    // A new link from `schedx dashboard`, opened in this tab.
    if (/^#(token|code)=/.test(location.hash)) await signIn().catch(() => undefined);
    open();
  });
  // As a plain link it would look like a page called 'content'.
  document.querySelector('.skip-link').addEventListener('click', (event) => {
    event.preventDefault();
    content.focus();
  });
  document.addEventListener(DATA_CHANGED, refresh);
  document.addEventListener('visibilitychange', () => document.hidden || refresh());
  open();
}

start();
