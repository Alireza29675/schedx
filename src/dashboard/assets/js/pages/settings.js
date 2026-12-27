import { api, get, post, url } from '../api.js';
import { changeDetector, h, replace } from '../dom.js';
import { sentence, words } from '../format.js';
import { action } from '../job-actions.js';
import { badge, button, confirm, pageHeader, panel, table } from '../widgets.js';

export function settingsPage() {
  const settings = h('div');
  const agents = h('div');
  const about = h('p', { class: 'muted' });
  const fields = new Map();
  const changed = { agents: changeDetector(), about: changeDetector() };
  return {
    title: 'Settings',
    element: h(
      'div',
      {},
      pageHeader('Settings'),
      panel('General', settings),
      panel('Agents for prompt jobs', agents, agentForm()),
      about,
    ),
    async refresh() {
      const [currentSettings, currentAgents, meta] = await Promise.all([get('settings'), get('agents'), get('meta')]);
      if (fields.size === 0) {
        for (const setting of currentSettings) fields.set(setting.key, settingField(setting, meta.read_only));
        replace(settings, [...fields.values()].map((field) => field.element));
      }
      for (const { key, value } of currentSettings) fields.get(key).show(value);
      if (changed.agents(currentAgents)) replace(agents, agentTable(currentAgents));
      const text = `schedx ${meta.version}, data in ${meta.home}`;
      if (changed.about(text)) replace(about, text);
    },
  };
}

const save = (key, value) =>
  action(() => api('PATCH', 'settings', { [key]: value }), `Saved ${words(key)}`)();

/** One setting: `element`, and `show` to update its value in place. */
function settingField({ key, kind, description }, disabled) {
  const id = `setting-${key}`;
  const property = kind.type === 'boolean' ? 'checked' : 'value';
  let saved;
  const input = settingInput(kind, {
    id,
    disabled,
    onchange: async () => {
      // Do not go on showing a value that was refused.
      if (!(await save(key, input[property]))) input[property] = saved;
    },
  });
  const show = (value) => {
    saved = value ?? '';
    // Leave alone what is being typed.
    if (property === 'checked' || input !== document.activeElement) input[property] = saved;
  };
  const label = h('label', { for: id }, sentence(key), h('small', {}, description));
  return { show, element: h('div', { class: 'setting' }, label, input) };
}

function settingInput(kind, attributes) {
  switch (kind.type) {
    case 'boolean':
      return h('input', { ...attributes, type: 'checkbox' });
    case 'choice':
      return h('select', attributes, kind.options.map((option) => h('option', { value: option }, option)));
    case 'integer':
      return h('input', { ...attributes, type: 'number', min: kind.min, max: kind.max });
    default:
      return h('input', { ...attributes, type: 'text', placeholder: 'not set' });
  }
}

function agentTable(agents) {
  const rows = agents.map((agent) => [
    agent.name,
    h('code', {}, [agent.bin, ...agent.args].join(' ')),
    [agent.is_default && badge('active', 'default'), ' ', !agent.available && badge('warn', 'not found')],
    h(
      'div',
      { class: 'row-actions change' },
      !agent.is_default && button('Make default', () => save('default_agent', agent.name)),
      button('Remove', action(() => removeAgent(agent.name), `Removed ${agent.name}`), { kind: 'danger' }),
    ),
  ]);
  return table('Agents', ['Name', 'Command', '', ''], rows, 'No agents yet.');
}

async function removeAgent(name) {
  const agreed = await confirm(`Remove ${name}?`, 'Prompt jobs that use this agent will fail.', 'Remove');
  return agreed && api('DELETE', url(['agents', name]));
}

function agentForm() {
  const input = (name, label, placeholder, required) =>
    h('label', { class: 'field' }, label, h('input', { name, placeholder, required, autocomplete: 'off' }));
  const add = (event) => {
    event.preventDefault();
    const form = event.target;
    const { name, bin, args, stdin } = Object.fromEntries(new FormData(form));
    const agent = { name, bin, args: args.split(/\s+/).filter(Boolean), prompt_stdin: stdin === 'on' };
    action(async () => {
      await post('agents', agent);
      form.reset();
    }, `Added ${name}`)();
  };
  return h(
    'div',
    { class: 'change' },
    button('Find installed agents', action(() => post('agents/detect'), 'Looked for installed agents')),
    h(
      'details',
      {},
      h('summary', {}, 'Add another agent'),
      h(
        'form',
        { class: 'inline-form', onsubmit: add },
        input('name', 'Name', 'my-agent', true),
        input('bin', 'Program', '/usr/local/bin/my-agent', true),
        input('args', 'Arguments in front of the prompt', '--print'),
        h('label', { class: 'field toggle' }, h('input', { type: 'checkbox', name: 'stdin' }), ' Pass the prompt via stdin'),
        h('button', { type: 'submit', class: 'button' }, 'Add agent'),
      ),
    ),
  );
}
