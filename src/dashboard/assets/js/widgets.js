// Small building blocks that the pages share.

import { h, replace } from './dom.js';
import { formatDateTime, formatRelative, words } from './format.js';

/** How each state looks: always a symbol and a word, never color alone. */
const STATES = {
  success: ['✓', 'good'],
  ok: ['✓', 'good'],
  failed: ['✗', 'critical'],
  timeout: ['✗', 'critical'],
  internal_error: ['✗', 'critical'],
  error: ['✗', 'critical'],
  warn: ['!', 'warning'],
  running: ['▶', 'info'],
  active: ['●', 'info'],
  paused: ['‖', 'warning'],
  cancelled: ['–', 'neutral'],
  skipped_overlap: ['–', 'neutral'],
};

export function badge(state, text = words(state)) {
  const [symbol, tone] = STATES[state] ?? ['○', 'neutral'];
  return h(
    'span',
    { class: `badge ${tone}` },
    h('span', { 'aria-hidden': 'true' }, symbol),
    ` ${text}`,
  );
}

/** A time relative to now that keeps itself up to date. */
export function relativeTime(time) {
  return h(
    'time',
    { datetime: time, title: formatDateTime(time), 'data-relative': true },
    formatRelative(time),
  );
}

setInterval(() => {
  for (const element of document.querySelectorAll('time[data-relative]')) {
    const text = formatRelative(element.dateTime);
    if (element.textContent !== text) element.textContent = text;
  }
}, 1000);

export function button(label, onclick, { kind = '', ...properties } = {}) {
  return h('button', { type: 'button', class: `button ${kind}`, onclick, ...properties }, label);
}

export function pageHeader(title, ...actions) {
  return h('header', { class: 'page-header' }, h('h1', {}, title), h('div', { class: 'actions' }, actions));
}

export function panel(title, ...content) {
  return h('section', { class: 'panel' }, title && h('h2', {}, title), content);
}

export function tile(label, value, note) {
  return h(
    'div',
    { class: 'tile' },
    h('div', { class: 'tile-label' }, label),
    h('div', { class: 'tile-value' }, value),
    h('div', { class: 'tile-note' }, note),
  );
}

/** `columns` are titles; one that starts with '>' is right-aligned. */
export function table(caption, columns, rows, emptyText) {
  if (rows.length === 0) return h('p', { class: 'empty' }, emptyText);
  const isNumeric = columns.map((column) => column.startsWith('>'));
  const cellClass = (index) => isNumeric[index] && 'numeric';
  return h(
    'div',
    { class: 'table-scroll' },
    h(
      'table',
      {},
      h('caption', { class: 'visually-hidden' }, caption),
      h(
        'thead',
        {},
        h(
          'tr',
          {},
          columns.map((column, i) =>
            h('th', { scope: 'col', class: cellClass(i) }, column.replace('>', '')),
          ),
        ),
      ),
      h(
        'tbody',
        {},
        rows.map((cells) => h('tr', {}, cells.map((cell, i) => h('td', { class: cellClass(i) }, cell)))),
      ),
    ),
  );
}

/** Label and value pairs; pairs without a value are left out. */
export function details(pairs) {
  return h(
    'dl',
    { class: 'details' },
    pairs
      .filter(([, value]) => value !== null && value !== undefined && value !== '')
      .map(([label, value]) => [h('dt', {}, label), h('dd', {}, value)]),
  );
}

/** One of several options. `options` are pairs of value and label. */
export function segmented(label, options, selected, onselect) {
  const group = h('div', { class: 'segmented', role: 'group', 'aria-label': label });
  const render = (current) =>
    replace(
      group,
      options.map(([value, text]) =>
        h(
          'button',
          {
            type: 'button',
            'aria-pressed': String(value === current),
            'data-focus': `segment-${value}`,
            onclick: () => {
              render(value);
              onselect(value);
            },
          },
          text,
        ),
      ),
    );
  render(selected);
  return group;
}

export function select(label, options, selected, onselect) {
  return h(
    'select',
    { 'aria-label': label, onchange: (event) => onselect(event.target.value) },
    options.map(([value, text]) => h('option', { value, selected: value === selected }, text)),
  );
}

export function toast(message, isError = false) {
  const element = h('div', { class: `toast ${isError ? 'critical' : ''}` }, message);
  document.getElementById('toasts').append(element);
  setTimeout(() => element.remove(), isError ? 8000 : 4000);
}

/** Ask before something that cannot be undone. Resolves to true or false. */
export function confirm(question, explanation, actionLabel) {
  return new Promise((resolve) => {
    const dialog = h(
      'dialog',
      { class: 'dialog small', onclose: () => { dialog.remove(); resolve(dialog.returnValue === 'yes'); } },
      h('h2', {}, question),
      h('p', {}, explanation),
      h(
        'div',
        { class: 'dialog-actions' },
        button('Cancel', () => dialog.close('no')),
        button(actionLabel, () => dialog.close('yes'), { kind: 'danger' }),
      ),
    );
    document.body.append(dialog);
    dialog.showModal();
  });
}

/** Show `content` near an element while it is hovered or focused. */
export function withTooltip(element, content) {
  const tooltip = document.getElementById('tooltip');
  const show = () => {
    replace(tooltip, content());
    tooltip.hidden = false;
    const target = element.getBoundingClientRect();
    const own = tooltip.getBoundingClientRect();
    const center = target.left + target.width / 2 - own.width / 2;
    const left = Math.min(Math.max(8, center), innerWidth - own.width - 8);
    const above = target.top - own.height - 8;
    tooltip.style.left = `${left}px`;
    tooltip.style.top = `${above > 8 ? above : target.bottom + 8}px`;
  };
  const hide = () => { tooltip.hidden = true; };
  element.addEventListener('pointerenter', show);
  element.addEventListener('pointerleave', hide);
  element.addEventListener('focus', show);
  element.addEventListener('blur', hide);
  return element;
}
