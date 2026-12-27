// Building the page. Text always goes in as text, never as HTML, so nothing
// a job prints or is called can inject markup.

/**
 * Create an element: h('a', { class: 'x', href: '#', onclick: fn }, 'text').
 * Properties that are null, undefined, or false are left out.
 */
export function h(tag, properties = {}, ...children) {
  const element = document.createElement(tag);
  for (const [name, value] of Object.entries(properties)) {
    if (value === null || value === undefined || value === false) continue;
    if (name.startsWith('on')) {
      element.addEventListener(name.slice(2), value);
    } else if (name === 'value' || name === 'checked') {
      element[name] = value;
    } else if (name === 'style') {
      // Via the object model, since the content policy forbids the attribute.
      for (const [key, entry] of Object.entries(value)) element.style.setProperty(key, entry);
    } else {
      element.setAttribute(name, value === true ? '' : value);
    }
  }
  append(element, children);
  return element;
}

function append(element, children) {
  for (const child of children.flat(Infinity)) {
    if (child === null || child === undefined || child === false) continue;
    element.append(child instanceof Node ? child : String(child));
  }
}

/**
 * Replace the content of an element. An element inside that has the focus
 * hands it over to its successor with the same `data-focus`.
 */
export function replace(element, ...children) {
  const key = element.contains(document.activeElement)
    ? document.activeElement.dataset.focus
    : undefined;
  element.replaceChildren();
  append(element, children);
  if (key) element.querySelector(`[data-focus="${CSS.escape(key)}"]`)?.focus();
}

/** Returns a function that says whether a value differs from the last one. */
export function changeDetector() {
  let last;
  return (value) => {
    const current = JSON.stringify(value);
    const changed = current !== last;
    last = current;
    return changed;
  };
}
