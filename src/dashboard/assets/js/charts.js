// Charts made of plain elements, so that they resize by themselves.
// Every bar tells its numbers on hover and focus, and charts can also be
// read as a table.

import { h } from './dom.js';
import { formatDateTime, formatDuration, words } from './format.js';
import { table, withTooltip } from './widgets.js';

const FAILURES = new Set(['failed', 'timeout', 'internal_error']);

const SERIES = [
  { key: 'succeeded', label: 'Succeeded' },
  { key: 'failed', label: 'Failed' },
  { key: 'other', label: 'Cancelled or skipped' },
];

function statusSeries(status) {
  if (status === 'success') return 'succeeded';
  return FAILURES.has(status) ? 'failed' : 'other';
}

/** A round number at or above `value`, for the top of an axis. */
function niceCeiling(value) {
  const magnitude = 10 ** Math.floor(Math.log10(value));
  // With whole halves, since half of it is shown as well.
  return [1, 2, 4, 6, 10].map((step) => step * magnitude).find((candidate) => candidate >= value);
}

function legend(series) {
  return h(
    'ul',
    { class: 'legend' },
    series.map(({ key, label }) => h('li', {}, h('span', { class: `swatch ${key}` }), label)),
  );
}

function tooltipContent(title, lines) {
  return [
    h('strong', {}, title),
    lines.map(([label, value, key]) =>
      h('div', { class: 'tooltip-line' }, key && h('span', { class: `swatch ${key}` }), `${label}: ${value}`),
    ),
  ];
}

/**
 * Stacked bars. Each of `bars` has a label, a tooltip title, segments
 * (series key and value), and optionally a link.
 */
function barChart({ bars, max, formatValue, summary, describe }) {
  const top = max > 0 ? niceCeiling(max) : 1;
  const ticks = max > 0 ? [top, top / 2, 0] : [0];
  // Few labels, evenly spread, so that they never touch.
  const labelEvery = Math.ceil(bars.length / 8);
  return h(
    'div',
    { class: 'chart', role: 'group', 'aria-label': summary },
    h(
      'div',
      { class: 'plot' },
      ticks.map((tick) =>
        h(
          'div',
          { class: 'gridline', style: { bottom: `${(100 * tick) / top}%` } },
          h('span', {}, formatValue(tick)),
        ),
      ),
      h(
        'div',
        { class: 'bars' },
        bars.map((bar) => barColumn(bar, top, describe(bar))),
      ),
    ),
    h(
      'div',
      { class: 'x-axis', 'aria-hidden': 'true' },
      bars.map((bar, i) => {
        const position = (bars.length - 1 - i) / labelEvery;
        if (!Number.isInteger(position)) return h('span');
        // Narrow screens have room for every other label only.
        return h('span', { class: position % 2 === 1 && 'minor' }, bar.label);
      }),
    ),
  );
}

function barColumn(bar, top, lines) {
  const segments = bar.segments.filter((segment) => segment.value > 0);
  const column = h(
    bar.href ? 'a' : 'div',
    {
      class: 'bar',
      href: bar.href,
      tabindex: segments.length ? 0 : undefined,
      role: bar.href ? undefined : 'img',
      'aria-label': `${bar.title}: ${lines.map(([label, value]) => `${label} ${value}`).join(', ')}`,
    },
    segments
      .map(({ key, value }) =>
        h('span', { class: `segment ${key}`, style: { height: `${(100 * value) / top}%` } }),
      )
      .reverse(),
  );
  return withTooltip(column, () => tooltipContent(bar.title, lines));
}

function asTable(caption, columns, rows) {
  return h('details', { class: 'as-table' }, h('summary', {}, 'Show as table'), table(caption, columns, rows, ''));
}

/** Runs per hour or day, by how they ended. */
export function activityChart(buckets, range) {
  const hourly = range === '24h';
  const label = new Intl.DateTimeFormat(
    undefined,
    hourly ? { hour: '2-digit', minute: '2-digit' } : { month: 'short', day: 'numeric' },
  );
  const title = new Intl.DateTimeFormat(
    undefined,
    hourly
      ? { weekday: 'short', hour: '2-digit', minute: '2-digit' }
      : { weekday: 'long', month: 'short', day: 'numeric' },
  );
  const bars = buckets.map((bucket) => {
    const start = new Date(bucket.date ? `${bucket.date}T00:00` : bucket.start);
    const values = {
      ...bucket,
      other: bucket.finished - bucket.succeeded - bucket.failed + bucket.skipped,
    };
    return {
      label: label.format(start),
      title: title.format(start),
      segments: SERIES.map(({ key }) => ({ key, value: values[key] })),
    };
  });
  const total = (bar) => bar.segments.reduce((sum, segment) => sum + segment.value, 0);
  const lines = (bar) =>
    SERIES.map(({ key, label: name }, i) => [name, bar.segments[i].value, key]);
  return [
    legend(SERIES),
    barChart({
      bars,
      max: Math.max(2, ...bars.map(total)),
      formatValue: (value) => value.toLocaleString(),
      summary: hourly ? 'Runs per hour' : 'Runs per day',
      describe: lines,
    }),
    asTable(
      'Runs over time',
      ['Time', ...SERIES.map((series) => `>${series.label}`)],
      bars.map((bar) => [bar.title, ...bar.segments.map((segment) => segment.value)]),
    ),
  ];
}

/** How long the latest runs of one job took. `runs` are oldest first. */
export function durationChart(runs, linkTo) {
  const bars = runs.map((run) => ({
    run,
    label: '',
    title: formatDateTime(run.finished_at),
    href: linkTo(run),
    // Even an instant run must show.
    segments: [{ key: statusSeries(run.status), value: Math.max(run.duration_ms, 1) }],
  }));
  const present = SERIES.filter(({ key }) => bars.some((bar) => bar.segments[0].key === key));
  const lines = ({ run }) => [
    ['Status', words(run.status), statusSeries(run.status)],
    ['Duration', formatDuration(run.duration_ms)],
  ];
  return [
    legend(present),
    barChart({
      bars,
      max: Math.max(...runs.map((run) => run.duration_ms), 100),
      formatValue: formatDuration,
      summary: 'Duration of the latest runs',
      describe: lines,
    }),
  ];
}

/** The latest runs as a row of small marks. */
export function runMarks(runs, linkTo) {
  if (runs.length === 0) return h('span', { class: 'muted' }, 'no runs');
  return h(
    'span',
    { class: 'run-marks' },
    runs.map((run) =>
      withTooltip(
        h('a', {
          class: `run-mark ${statusSeries(run.status)}`,
          href: linkTo(run),
          'aria-label': `${words(run.status)}, ${formatDateTime(run.finished_at)}`,
        }),
        () =>
          tooltipContent(formatDateTime(run.finished_at), [
            ['Status', words(run.status), statusSeries(run.status)],
            ['Duration', formatDuration(run.duration_ms)],
          ]),
      ),
    ),
  );
}
