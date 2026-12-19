const DATE_FMT = new Intl.DateTimeFormat('en-US', {
  day: 'numeric',
  month: 'short',
  timeZone: 'UTC',
  year: 'numeric',
});

const parse = (date: string) =>
  new Date(/^\d{4}-\d{2}-\d{2}$/.test(date) ? `${date}T00:00:00Z` : date);

export function formatPostDate(date: string) {
  return DATE_FMT.format(parse(date));
}

export function isoPostDate(date: string) {
  return parse(date).toISOString().slice(0, 10);
}
