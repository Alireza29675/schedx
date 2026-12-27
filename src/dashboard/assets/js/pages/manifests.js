import { get, post, url } from '../api.js';
import { changeDetector, h, replace } from '../dom.js';
import { formatCount } from '../format.js';
import { action } from '../job-actions.js';
import { button, confirm, details, pageHeader, panel, relativeTime } from '../widgets.js';

/** Groups of an `up` report with the words for them. */
const CHANGES = [
  ['created', '+ create'],
  ['recreated', '↻ recreate'],
  ['updated', '~ update'],
  ['drift_corrected', '! undo changes to'],
  ['removed', '- remove'],
];

export function manifestsPage() {
  const list = h('div');
  const changed = changeDetector();
  return {
    title: 'Manifests',
    element: h(
      'div',
      {},
      pageHeader('Manifests'),
      h('p', { class: 'muted' }, 'Jobs that are described in a schedx.yaml and applied with ', h('code', {}, 'schedx up'), '.'),
      list,
    ),
    async refresh() {
      const manifests = await get('manifests');
      if (!changed(manifests)) return;
      replace(
        list,
        manifests.length
          ? manifests.map(manifestPanel)
          : h('p', { class: 'empty' }, 'No manifest has been applied. Run ', h('code', {}, 'schedx up'), ' in a directory with a schedx.yaml.'),
      );
    },
  };
}

function manifestPanel(manifest) {
  const plan = h('div', { 'aria-live': 'polite' });
  const path = (command) => url(['manifests', manifest.name, command]);
  const preview = async () => {
    replace(plan, planText(await post(path('up'), { dry_run: true })));
  };
  const apply = async () => {
    await post(path('up'));
    replace(plan);
  };
  const remove = async () => {
    const agreed = await confirm(
      `Remove all jobs of ${manifest.name}?`,
      `${formatCount(manifest.jobs.length, 'job')} will be deleted. The file stays, so it can be applied again.`,
      'Remove',
    );
    return agreed && post(path('down'));
  };
  return panel(
    manifest.name,
    !manifest.file_exists && h('p', { class: 'callout warning' }, 'The file does not exist any more.'),
    details([
      ['File', h('code', {}, manifest.path)],
      ['Applied', relativeTime(manifest.applied_at)],
      ['Jobs', manifest.jobs.join(', ')],
    ]),
    h(
      'div',
      { class: 'actions change' },
      manifest.file_exists && [
        button('Show changes', action(preview)),
        button('Apply', action(apply, `Applied ${manifest.name}`), { kind: 'primary' }),
      ],
      button('Remove', action(remove, `Removed the jobs of ${manifest.name}`), { kind: 'danger' }),
    ),
    plan,
  );
}

function planText(report) {
  const lines = CHANGES.flatMap(([key, verb]) => report[key].map((job) => `${verb} ${job.name}`));
  return h('pre', { class: 'code' }, lines.join('\n') || 'No changes: the jobs match the file.');
}
