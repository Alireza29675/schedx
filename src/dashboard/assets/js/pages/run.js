import { get, post, url } from '../api.js';
import { h, replace } from '../dom.js';
import { formatDateTime, formatDuration, words } from '../format.js';
import { action, jobLink } from '../job-actions.js';
import { runNote } from '../run-table.js';
import { badge, button, details, pageHeader, panel, relativeTime } from '../widgets.js';

const FOLLOW_MS = 700;

/** One run with its output, live while it is in progress. */
export function runPage(jobId, runId) {
  const top = h('div');
  const output = h('pre', { class: 'log', tabindex: 0, 'aria-label': 'Output of the run' });
  const earlier = h('p', { class: 'muted', hidden: true }, 'Earlier output is not shown. See all of it with ', h('code', {}, `schedx logs ${jobId} --run ${runId}`));
  const element = h('div', {}, top, panel('Output', earlier, output));
  let status;
  let follower;

  const refresh = async () => {
    if (status && status !== 'running') return;
    const run = await get(url(['runs', jobId, runId]));
    if (run.status !== status) {
      status = run.status;
      replace(top, summary(run));
    }
    follower ??= followLog(url(['runs', jobId, runId, 'log']), output, earlier, element).then(refresh);
  };
  return { title: 'Run', element, refresh };
}

/** Append output until the run has ended or the page is left. */
async function followLog(path, output, earlier, page) {
  const pause = () => new Promise((resolve) => setTimeout(resolve, FOLLOW_MS));
  let position;
  while (position === undefined || page.isConnected) {
    let piece;
    try {
      piece = await get(position === undefined ? path : `${path}?offset=${position}`);
    } catch (error) {
      if (error.code !== 'offline') {
        output.append(error.message);
        return;
      }
      // Go on where we were, once the server is back.
      await pause();
      continue;
    }
    if (position === undefined) earlier.hidden = piece.start === 0;
    // schedx cut the log because it became too long; it starts over.
    if (position !== undefined && piece.start < position) output.textContent = '';
    position = piece.end;
    if (piece.content) {
      const atEnd = output.scrollTop + output.clientHeight >= output.scrollHeight - 8;
      output.append(piece.content);
      if (atEnd) output.scrollTop = output.scrollHeight;
    }
    if (piece.more) continue;
    if (!piece.running) break;
    await pause();
  }
  if (!output.textContent) replace(output, h('span', { class: 'muted' }, 'The run printed nothing.'));
}

function summary(run) {
  const running = run.status === 'running';
  const stop = action(() => post(url(['jobs', run.job_id, 'stop'])), 'Stopped');
  return [
    h(
      'nav',
      { class: 'breadcrumb', 'aria-label': 'Breadcrumb' },
      h('a', { href: '#/jobs' }, 'Jobs'),
      ' / ',
      h('a', { href: jobLink(run.job_id) }, run.job_name ?? run.job_id),
    ),
    pageHeader(['Run ', badge(run.status)], running && button('Stop', stop, { kind: 'change' })),
    panel(
      null,
      details([
        ['Started', [formatDateTime(run.started_at), running && [' (', relativeTime(run.started_at), ')']]],
        ['Duration', running ? null : formatDuration(run.duration_ms)],
        ['Scheduled for', run.trigger === 'scheduled' && run.scheduled_for ? formatDateTime(run.scheduled_for) : null],
        ['Started by', words(run.trigger)],
        ['Exit code', run.exit_code],
        ['Note', running ? null : runNote(run)],
        ['Id', h('code', {}, run.run_id)],
      ]),
    ),
  ];
}
