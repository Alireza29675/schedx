// Turning values into text for people.

const MINUTE = 60;
const HOUR = 60 * MINUTE;
const DAY = 24 * HOUR;

const dateTime = new Intl.DateTimeFormat(undefined, { dateStyle: 'medium', timeStyle: 'medium' });
const shortDateTime = new Intl.DateTimeFormat(undefined, {
  weekday: 'short',
  month: 'short',
  day: 'numeric',
  hour: '2-digit',
  minute: '2-digit',
});

export const formatDateTime = (time) => dateTime.format(new Date(time));
export const formatShortDateTime = (time) => shortDateTime.format(new Date(time));

/** 'in 5 min', '3 h ago'. */
export function formatRelative(time, now = Date.now()) {
  const seconds = Math.round((new Date(time) - now) / 1000);
  const size = Math.abs(seconds);
  if (size < 2) return 'now';
  const text = formatSpan(size);
  return seconds > 0 ? `in ${text}` : `${text} ago`;
}

function formatSpan(seconds) {
  if (seconds < MINUTE) return `${seconds} s`;
  if (seconds < HOUR) return `${Math.floor(seconds / MINUTE)} min`;
  if (seconds < DAY) {
    const minutes = Math.floor((seconds % HOUR) / MINUTE);
    return `${Math.floor(seconds / HOUR)} h${minutes ? ` ${minutes} min` : ''}`;
  }
  const days = Math.floor(seconds / DAY);
  return `${days} ${days === 1 ? 'day' : 'days'}`;
}

/** How long a run took: '0.4 s', '12 s', '3 min 5 s'. */
export function formatDuration(milliseconds) {
  const seconds = milliseconds / 1000;
  if (milliseconds > 0 && seconds < 0.1) return '< 0.1 s';
  if (seconds < 10) return `${Math.round(seconds * 10) / 10} s`;
  const whole = Math.round(seconds);
  if (whole < MINUTE) return `${whole} s`;
  if (whole < HOUR) return joinUnits(whole, MINUTE, 'min', 1, 's');
  return joinUnits(whole, HOUR, 'h', MINUTE, 'min');
}

function joinUnits(seconds, large, largeName, small, smallName) {
  const rest = Math.floor((seconds % large) / small);
  return `${Math.floor(seconds / large)} ${largeName}${rest ? ` ${rest} ${smallName}` : ''}`;
}

export const formatCount = (count, noun) => `${count.toLocaleString()} ${noun}${count === 1 ? '' : 's'}`;

/** Share of runs that succeeded; a dash when there were none. */
export function formatSuccessRate({ finished, succeeded }) {
  if (!finished) return '–';
  const percent = (100 * succeeded) / finished;
  // Never round a failure away.
  return `${percent > 99 && percent < 100 ? '99.9' : Math.round(percent)}%`;
}

export const words = (identifier) => identifier.replaceAll('_', ' ');

export function sentence(identifier) {
  const text = words(identifier);
  return text[0].toUpperCase() + text.slice(1);
}
