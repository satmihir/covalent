/* Push notifications deliberately do not cache or intercept page requests. */
self.addEventListener('install', event => event.waitUntil(self.skipWaiting()));
self.addEventListener('activate', event => event.waitUntil(self.clients.claim()));

self.addEventListener('push', event => {
  event.waitUntil((async () => {
    let payload;
    try { payload = event.data && event.data.json(); } catch { /* Show a fallback. */ }
    if (!payload || typeof payload !== 'object') payload = {};
    const options = Array.isArray(payload.options) ? payload.options.filter(x => typeof x === 'string') : [];
    const notification = {
      body: typeof payload.body === 'string' ? payload.body : 'Open Covalent to see what is happening.',
      tag: typeof payload.job === 'string' ? payload.job : 'covalent',
      renotify: true,
      icon: '/icon-192.png',
      data: { job: payload.job, url: payload.url, body: payload.body, options, kind: payload.kind },
    };
    if (payload.kind === 'question') notification.actions = options.slice(0, 2).map((title, i) => ({ action: String(i), title }));
    await self.registration.showNotification(typeof payload.title === 'string' && payload.title ? payload.title : 'Covalent', notification);
  })());
});

function sameText(actual, shown) {
  return typeof actual === 'string' && typeof shown === 'string' &&
    (shown.endsWith('…') ? actual.startsWith(shown.slice(0, -1)) : actual === shown);
}

function safeUrl(path) {
  if (typeof path !== 'string' || !path.startsWith('/') || path.startsWith('//') || path.includes('\\')) return '/';
  try {
    const url = new URL(path, self.location.origin);
    return url.origin === self.location.origin ? url.href : new URL('/', self.location.origin).href;
  } catch { return new URL('/', self.location.origin).href; }
}

async function openJob(path) {
  const url = safeUrl(path);
  const absolute = new URL(url, self.location.origin).href;
  try {
    const windows = await self.clients.matchAll({ type: 'window', includeUncontrolled: true });
    for (const client of windows) {
      try {
        if (new URL(client.url).origin !== self.location.origin) continue;
        let target = client;
        if (client.url !== absolute) target = await client.navigate(absolute);
        if (!target) continue;
        await target.focus();
        return;
      } catch { /* Try another window or open a new one. */ }
    }
  } catch { /* Open a new window. */ }
  await self.clients.openWindow(absolute);
}

async function answer(data, action) {
  if (!data || data.kind !== 'question' || !['0', '1'].includes(action) ||
      typeof data.job !== 'string' || !data.job || !Array.isArray(data.options) ||
      Number(action) >= data.options.length) return false;
  try {
    const jobId = encodeURIComponent(data.job);
    const response = await fetch(`/api/jobs/${jobId}`, { credentials: 'same-origin' });
    if (!response.ok) return false;
    const { job } = await response.json();
    const question = job && job.question;
    if (!question || question.state !== 'open' || !sameText(question.text, data.body) ||
        !Array.isArray(question.options) || question.options.length !== data.options.length ||
        !question.options.every((option, i) => sameText(option.label, data.options[i])) ||
        typeof job.chat_id !== 'string' || typeof question.id !== 'string') return false;
    const posted = await fetch(`/api/chats/${encodeURIComponent(job.chat_id)}/jobs/${jobId}/answer`, {
      method: 'POST', credentials: 'same-origin', headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ question_id: question.id, option: Number(action) }),
    });
    return posted.ok;
  } catch { return false; }
}

self.addEventListener('notificationclick', event => {
  event.notification.close();
  event.waitUntil((async () => {
    const data = event.notification.data || {};
    if (event.action && await answer(data, event.action)) return;
    await openJob(data.url);
  })());
});

self.addEventListener('pushsubscriptionchange', event => {
  event.waitUntil((async () => {
    const key = event.oldSubscription && event.oldSubscription.options.applicationServerKey;
    if (!key) return;
    const subscription = await self.registration.pushManager.subscribe({ userVisibleOnly: true, applicationServerKey: key });
    const response = await fetch('/api/push/subscriptions', {
      method: 'POST', credentials: 'same-origin', headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify(subscription.toJSON()),
    });
    if (!response.ok) throw new Error('Could not renew the push subscription');
  })());
});
