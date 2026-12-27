import { api, get, post, url } from '../api.js';
import { changeDetector, h, replace } from '../dom.js';
import { sentence, words } from '../format.js';
import { action } from '../job-actions.js';
import { badge, button, confirm, pageHeader, panel, table } from '../widgets.js';

export function settingsPage() {
  const settings = h('div');
  const agents = h('div');
  const about = h('p', { class: 'muted' });
  const changed = { settings: changeDetector(), agents: changeDetector(), about: changeDetector() };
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
      if (changed.settings(currentSettings)) {
        replace(settings, currentSettings.map((setting) => settingField(setting, meta.read_only)));
      }
      if (changed.agents(currentAgents)) replace(agents, agentTable(currentAgents));
      const text = `schedx ${meta.version}, data in ${meta.home}`;
      if (changed.about(text)) replace(about, text);
    },
  };
}

const save = (key, value) =>
  action(() => api('PATCH', 'settings', { [key]: value }), `Saved ${words(key)}`)();

function settingField(setting, disabled) {
  const { key, description } = setting;
  const id = `setting-${key}`;
  return h(
    'div',
    { class: 'setting' },
    h('label', { for: id }, sentence(key), h('small', {}, description)),
    settingInput(setting, { id, disabled, 'data-focus': id }),
  );
}

function settingInput({ key, kind, value }, attributes) {
  if (kind.type === 'boolean') {
    const onchange = (event) => save(key, event.target.checked);
    return h('input', { ...attributes, type: 'checkbox', checked: value, onchange });
  }

  const onchange = async (event) => {
    // Do not go on showing a value that was refused.
    if (!(await save(key, event.target.value))) event.target.value = value ?? '';
  };
  if (kind.type === 'choice') {
    const options = kind.options.map((option) => h('option', { value: option, selected: option === value }, option));
    return h('select', { ...attributes, onchange }, options);
  }
  const type = kind.type === 'integer' ? { type: 'number', min: kind.min, max: kind.max } : { type: 'text', placeholder: 'not set' };
  return h('input', { ...attributes, ...type, value: value ?? '', onchange });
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
