// Talking to the server.

const TOKEN_KEY = 'schedx-token';

export class ApiError extends Error {
  constructor(code, message) {
    super(message);
    this.code = code;
  }
}

/** Sent to the document after every request that may have changed something. */
export const DATA_CHANGED = 'schedx:data-changed';

/** `body` is sent as JSON. Resolves to the decoded answer. */
export async function api(method, path, body) {
  try {
    return await request(method, path, body);
  } finally {
    if (method !== 'GET') document.dispatchEvent(new Event(DATA_CHANGED));
  }
}

async function request(method, path, body) {
  let response;
  let answer;
  try {
    response = await fetch(`/api/${path}`, {
      method,
      headers: { Authorization: `Bearer ${localStorage.getItem(TOKEN_KEY) ?? ''}` },
      body: body === undefined ? undefined : JSON.stringify(body),
    });
    answer = await response.json();
  } catch {
    throw new ApiError('offline', 'The dashboard server does not answer. Is it still running?');
  }
  if (!response.ok) throw new ApiError(answer.error.code, answer.error.message);
  return answer;
}

export const get = (path) => api('GET', path);
export const post = (path, body = {}) => api('POST', path, body);

/**
 * Combine loading and showing, so that a slow answer does not replace the
 * answer to a later question.
 */
export function newestOnly(load, show) {
  let latest = 0;
  return async () => {
    const request = ++latest;
    const answer = await load();
    if (request === latest) show(answer);
  };
}

/** Build a path from parts and query parameters; empty ones are left out. */
export function url(parts, query = {}) {
  const given = Object.entries(query).filter(([, value]) => value !== '' && value !== undefined);
  const search = new URLSearchParams(given).toString();
  return parts.map(encodeURIComponent).join('/') + (search && `?${search}`);
}

/**
 * Take the token, or a code to exchange for it, out of the address bar.
 * `schedx dashboard` opens the page with one of them.
 */
export async function signIn() {
  const [, kind, secret] = location.hash.match(/^#(token|code)=(\w+)$/) ?? [];
  if (!kind) return;
  history.replaceState(null, '', '#/');
  if (kind === 'token') {
    localStorage.setItem(TOKEN_KEY, secret);
    return;
  }
  try {
    const { token } = await request('POST', 'login', { code: secret });
    localStorage.setItem(TOKEN_KEY, token);
  } catch (error) {
    // An old link does no harm when this browser is signed in already.
    if (!localStorage.getItem(TOKEN_KEY)) throw error;
  }
}
