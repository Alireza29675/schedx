// What can be done with a job, for the job list and the job page.

import { api, post, url } from './api.js';
import { openJobForm } from './job-form.js';
import { button, confirm, toast } from './widgets.js';

export const jobName = (job) => job.name ?? job.id;
export const jobLink = (id) => `#/jobs/${encodeURIComponent(id)}`;
export const runLink = (jobId, runId) =>
  `#/runs/${encodeURIComponent(jobId)}/${encodeURIComponent(runId)}`;

/**
 * Wrap an action for use as an event handler: block its button meanwhile, and
 * report how it went. The handler resolves to whether it worked.
 */
export function action(perform, message) {
  return async (event) => {
    const source = event?.currentTarget;
    if (source) source.disabled = true;
    try {
      const result = await perform();
      if (result !== false && message) toast(message);
      return true;
    } catch (error) {
      toast(error.message, true);
      return false;
    } finally {
      if (source) source.disabled = false;
    }
  };
}

const command = (job, name) => () => post(url(['jobs', job.id, name]));

export function runButton(job) {
  return job.running
    ? button('Stop', action(command(job, 'stop'), `Stopped ${jobName(job)}`), {
        'data-focus': `run-${job.id}`,
        'aria-label': `Stop ${jobName(job)}`,
      })
    : button('Run now', action(command(job, 'run'), `Started ${jobName(job)}`), {
        'data-focus': `run-${job.id}`,
        'aria-label': `Run ${jobName(job)} now`,
      });
}

export function pauseButton(job) {
  const name = jobName(job);
  const properties = { 'data-focus': `pause-${job.id}` };
  if (job.status === 'active') {
    return button('Pause', action(command(job, 'pause'), `Paused ${name}`), {
      ...properties,
      'aria-label': `Pause ${name}`,
    });
  }
  if (job.status === 'paused') {
    return button('Resume', action(command(job, 'resume'), `Resumed ${name}`), {
      ...properties,
      'aria-label': `Resume ${name}`,
    });
  }
  return null;
}

export function skipButtons(job) {
  if (job.status !== 'active' || job.one_shot) return null;
  return [
    button('Skip next run', action(command(job, 'skip'), 'The next run will be skipped')),
    job.skip_remaining > 0 &&
      button('Skip none', action(command(job, 'unskip'), 'No run will be skipped')),
  ];
}

export const editButton = (job) => button('Edit', () => openJobForm(job));

export function deleteButton(job, ondeleted) {
  const remove = async () => {
    const agreed = await confirm(
      `Delete ${jobName(job)}?`,
      'The job will not run any more. This cannot be undone. Its past runs stay in the history.',
      'Delete',
    );
    if (!agreed) return false;
    await api('DELETE', url(['jobs', job.id]));
    ondeleted();
    return true;
  };
  return button('Delete', action(remove, `Deleted ${jobName(job)}`), { kind: 'danger' });
}
