// The dialog to create or change a job.

import { api, get, newestOnly, post, url } from './api.js';
import { h, replace } from './dom.js';
import { formatShortDateTime } from './format.js';
import { button, segmented, toast } from './widgets.js';

const SCHEDULE_EXAMPLES = [
  'every 15m',
  'hourly',
  'every day at 9am',
  'weekdays at 18:00',
  'every monday at 10am',
  'in 2h',
];

const KINDS = [
  ['run', 'Command'],
  ['prompt', 'AI prompt'],
  ['webhook', 'Webhook'],
];

const PREVIEW_DELAY_MS = 250;

/** 'KEY=value' lines and back. A line without a separator is a mistake. */
const environment = {
  toText: (env) => Object.entries(env).map(([key, value]) => `${key}=${quote(value)}`).join('\n'),
  parse: (text) => Object.fromEntries(parseLines(text, '=').map(([key, value]) => [key, unquote(value)])),
};
const headerLines = {
  toText: (headers) => headers.map(([key, value]) => `${key}: ${value}`).join('\n'),
  parse: (text) => parseLines(text, ':').map(([key, value]) => [key, value.trim()]),
};
const tagList = {
  toText: (tags) => tags.join(', '),
  parse: (text) => text.split(',').map((tag) => tag.trim()).filter(Boolean),
};
const asNumber = {
  toText: String,
  parse: (text) => {
    if (!text) throw new Error('Enter a number instead of leaving the field empty.');
    return Number(text);
  },
};
const asText = { toText: (value) => value ?? '', parse: (text) => text };

/** Values of several lines go on one, as "a\nb". */
const quote = (value) => (/^"|\n/.test(value) ? JSON.stringify(value) : value);

function unquote(value) {
  if (!/^".*"$/.test(value)) return value;
  try {
    return JSON.parse(value);
  } catch {
    return value;
  }
}

function parseLines(text, separator) {
  return text
    .split('\n')
    .filter((line) => line.trim())
    .map((line) => {
      const at = line.indexOf(separator);
      if (at < 1) throw new Error(`Write each line as name${separator} value: ${line}`);
      return [line.slice(0, at).trim(), line.slice(at + 1)];
    });
}

/**
 * All fields: the property sent to the server, its label, the kinds of job
 * it applies to, and how to edit it.
 */
const ACTION_FIELDS = [
  { name: 'command', label: 'Command', kinds: ['run'], lines: 2, required: true, placeholder: './backup.sh --all' },
  { name: 'shell', label: 'Run in a shell', kinds: ['run'], toggle: 'for pipes, &&, variables, and the like' },
  { name: 'prompt', label: 'Prompt', kinds: ['prompt'], lines: 5, required: true, placeholder: 'Summarize the new issues and write them to notes.md' },
  { name: 'agent', label: 'Agent', kinds: ['prompt'], agents: true },
  { name: 'url', label: 'URL', kinds: ['webhook'], required: true, placeholder: 'https://example.com/hook' },
  { name: 'method', label: 'Method', kinds: ['webhook'], choices: ['POST', 'GET', 'PUT', 'PATCH', 'DELETE'] },
  { name: 'headers', label: 'Headers', kinds: ['webhook'], lines: 2, format: headerLines, placeholder: 'Content-Type: application/json' },
  { name: 'body', label: 'Body', kinds: ['webhook'], lines: 3 },
  { name: 'workdir', label: 'Directory', kinds: ['run', 'prompt'], placeholder: '~ (home directory)' },
];

const MORE_FIELDS = [
  { name: 'timeout_seconds', label: 'Time limit in seconds', number: true, hint: '0 means no limit' },
  { name: 'retries', label: 'Retries after a failure', number: true },
  { name: 'retry_delay_seconds', label: 'Seconds before the first retry', number: true, hint: 'Doubles with each retry' },
  { name: 'env', label: 'Environment variables', kinds: ['run', 'prompt'], lines: 2, format: environment, placeholder: 'LOG_LEVEL=debug' },
  { name: 'on_failure', label: 'Command to run on failure', lines: 1, placeholder: 'notify-send "It failed"' },
  { name: 'on_failure_shell', label: 'Run the failure command in a shell', toggle: '' },
  { name: 'tags', label: 'Tags', format: tagList, placeholder: 'work, backup' },
];

/** The current values of a job, by field name. */
function valuesOf(job) {
  const { type, text, ...action } = job.action;
  return { ...job, ...action, prompt: text };
}

/** Open the form for a new job, or for changing the given one. */
export async function openJobForm(job) {
  const agents = await get('agents').catch(() => []);
  const state = { kind: job?.type ?? 'run' };
  const current = job && valuesOf(job);

  const actionFields = ACTION_FIELDS.map((field) => createField(field, current, agents));
  const moreFields = MORE_FIELDS.map((field) => createField(field, current, agents));
  const name = createField({ name: 'name', label: 'Name', placeholder: 'nightly-backup' }, current, agents);
  const schedule = createScheduleField(job);
  const fields = [name, schedule, ...actionFields, ...moreFields];

  const showFieldsOfKind = () => {
    for (const field of fields) {
      const applies = !field.kinds || field.kinds.includes(state.kind);
      field.element.hidden = !applies;
      field.input.disabled = !applies;
    }
  };
  showFieldsOfKind();

  const errorBox = h('div', { class: 'callout critical', role: 'alert', hidden: true });
  const submitButton = h('button', { type: 'submit', class: 'button primary' }, job ? 'Save' : 'Add job');
  const submit = async (event) => {
    event.preventDefault();
    errorBox.hidden = true;
    submitButton.disabled = true;
    try {
      const input = collectInput(fields, job);
      const saved = job
        ? await api('PATCH', url(['jobs', job.id]), input)
        : await post('jobs', input);
      dialog.close();
      toast(job ? 'Saved' : `Added ${saved.name ?? saved.id}`);
      for (const note of saved.notes) toast(note, true);
    } catch (error) {
      errorBox.textContent = error.message;
      errorBox.hidden = false;
      errorBox.scrollIntoView({ block: 'nearest' });
    } finally {
      submitButton.disabled = false;
    }
  };

  const dialog = h(
    'dialog',
    { class: 'dialog', 'aria-label': job ? 'Edit job' : 'New job', onclose: () => dialog.remove() },
    h(
      'form',
      { onsubmit: submit },
      h('h2', {}, job ? `Edit ${job.name ?? job.id}` : 'New job'),
      job?.managed_by &&
        h('p', { class: 'callout warning' }, `This job belongs to the manifest '${job.managed_by}'. Applying the manifest again undoes changes made here.`),
      !job &&
        segmented('Kind of job', KINDS, state.kind, (kind) => {
          state.kind = kind;
          showFieldsOfKind();
        }),
      actionFields.slice(0, -1).map((field) => field.element),
      schedule.element,
      name.element,
      actionFields.at(-1).element,
      h('details', {}, h('summary', {}, 'More options'), moreFields.map((field) => field.element)),
      errorBox,
      h(
        'div',
        { class: 'dialog-actions' },
        button('Cancel', () => dialog.close()),
        submitButton,
      ),
    ),
  );
  document.body.append(dialog);
  dialog.showModal();
}

/** Only what was changed: the rest keeps its value or default. */
function collectInput(fields, job) {
  const changed = fields.filter((field) => !field.input.disabled && field.read() !== field.initial);
  if (job && changed.length === 0) throw new Error('Nothing was changed.');
  return Object.fromEntries(changed.map((field) => [field.name, field.parse(field.read())]));
}

function createField(field, current, agents) {
  const format = field.format ?? (field.number ? asNumber : asText);
  const id = `field-${field.name}`;
  if (field.toggle !== undefined) {
    const input = h('input', { type: 'checkbox', id, checked: current?.[field.name] ?? false });
    return {
      ...field,
      input,
      initial: input.checked,
      read: () => input.checked,
      parse: (value) => value,
      element: h('label', { class: 'field toggle' }, input, ` ${field.label}`, field.toggle && h('small', {}, ` ${field.toggle}`)),
    };
  }

  const known = current?.[field.name];
  const input = createInput(field, id, known === undefined || known === null ? '' : format.toText(known), agents);
  return {
    ...field,
    input,
    initial: input.value,
    read: () => input.value,
    parse: format.parse,
    element: h(
      'div',
      { class: 'field' },
      h('label', { for: id }, field.label),
      input,
      field.hint && h('small', {}, field.hint),
    ),
  };
}

function createInput(field, id, value, agents) {
  const common = { id, placeholder: field.placeholder, required: field.required };
  if (field.agents) {
    const options = [['', 'Default agent'], ...agents.map((agent) => [agent.name, agent.name])];
    if (!options.some(([key]) => key === value)) options.push([value, `${value} (not found)`]);
    return h('select', { id }, options.map(([key, label]) => h('option', { value: key, selected: key === value }, label)));
  }
  if (field.choices) {
    return h('select', { id }, field.choices.map((choice) => h('option', { value: choice, selected: choice === value }, choice)));
  }
  if (field.lines) return h('textarea', { ...common, rows: field.lines, spellcheck: 'false', value });
  if (field.number) return h('input', { ...common, type: 'number', min: 0, value });
  return h('input', { ...common, type: 'text', autocomplete: 'off', value });
}

/** The schedule with a live preview of what it means. */
function createScheduleField(job) {
  const preview = h('div', { class: 'schedule-preview', 'aria-live': 'polite' });
  let timer;
  const describe = async () => {
    const text = input.value.trim();
    if (!text) return { message: 'In plain words or as a cron expression.' };
    try {
      const { schedule, next_runs: next } = await get(url(['preview'], { schedule: text }));
      const times = next.slice(0, 3).map(formatShortDateTime).join(' · ');
      return { message: `${schedule}. ${times ? `Next: ${times}` : 'This matches no date.'}` };
    } catch (error) {
      return { message: error.message, invalid: true };
    }
  };
  const showPreview = newestOnly(describe, ({ message, invalid = false }) => {
    preview.classList.toggle('invalid', invalid);
    replace(preview, message);
  });
  const schedulePreview = () => {
    clearTimeout(timer);
    timer = setTimeout(showPreview, PREVIEW_DELAY_MS);
  };
  const input = h('input', {
    id: 'field-schedule',
    type: 'text',
    autocomplete: 'off',
    required: true,
    placeholder: 'every day at 9am',
    value: job?.schedule_input ?? '',
    oninput: schedulePreview,
  });
  const examples = SCHEDULE_EXAMPLES.map((example) =>
    h(
      'button',
      {
        type: 'button',
        class: 'chip',
        onclick: () => {
          input.value = example;
          showPreview();
        },
      },
      example,
    ),
  );
  showPreview();
  return {
    name: 'schedule',
    input,
    initial: input.value,
    read: () => input.value,
    parse: (text) => text,
    element: h(
      'div',
      { class: 'field' },
      h('label', { for: 'field-schedule' }, 'Schedule'),
      input,
      preview,
      h('div', { class: 'chips' }, examples),
    ),
  };
}
