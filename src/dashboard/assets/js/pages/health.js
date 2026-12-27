import { get, post } from '../api.js';
import { changeDetector, h, replace } from '../dom.js';
import { action, jobLink } from '../job-actions.js';
import { badge, button, pageHeader, panel } from '../widgets.js';

export function healthPage() {
  const list = h('div');
  const fixed = h('div', { 'aria-live': 'polite' });
  const changed = changeDetector();
  const fix = async () => {
    const report = await post('health/fix');
    replace(fixed, panel('What was done', h('ul', {}, report.fixed.map((line) => h('li', {}, line)))));
  };
  return {
    title: 'Health',
    element: h(
      'div',
      {},
      pageHeader('Health', button('Fix problems', action(fix), { kind: 'primary change' })),
      fixed,
      list,
    ),
    async refresh() {
      const findings = await get('health');
      if (changed(findings)) replace(list, h('ul', { class: 'findings' }, findings.map(finding)));
    },
  };
}

function finding({ severity, message, hint, job_id: jobId }) {
  return h(
    'li',
    { class: 'panel' },
    badge(severity, severity === 'warn' ? 'warning' : severity),
    h(
      'div',
      {},
      h('div', {}, message),
      hint && h('div', { class: 'muted' }, hint),
      jobId && h('a', { href: jobLink(jobId) }, 'Open job'),
    ),
  );
}
