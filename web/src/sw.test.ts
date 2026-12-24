// @ts-nocheck
import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import vm from 'node:vm';

const source = readFileSync(new URL('../public/sw.js', import.meta.url), 'utf8');
const payload = { kind: 'question', job: 'job/1', title: 'Build', body: 'Choose a tool', url: '/j/job%2F1', options: ['One', 'Two', 'Three'] };
const question = { id: 'q1', text: 'Choose a tool', state: 'open', options: [{ label: 'One' }, { label: 'Two' }, { label: 'Three' }] };

function worker() {
  const handlers = {}, shown = [], opened = [], requests = [];
  let windows = [], responder = async () => ({ ok: true, json: async () => ({ job: { chat_id: 'chat/1', question } }) });
  const clients = { claim: async () => {}, matchAll: async () => windows, openWindow: async url => opened.push(url) };
  const registration = { showNotification: async (title, options) => shown.push({ title, options }), pushManager: {} };
  const self = { addEventListener: (name, cb) => { handlers[name] = cb; }, clients, registration, location: { origin: 'https://covalent.test' }, skipWaiting: async () => {} };
  vm.runInNewContext(source, { self, URL, fetch: async (...args) => { requests.push(args); return responder(...args); } });
  async function fire(name, props = {}) {
    let promise;
    handlers[name]({ ...props, waitUntil: p => { promise = p; } });
    await promise;
  }
  async function click(data, action = '') {
    let closed = false;
    await fire('notificationclick', { action, notification: { data, close: () => { closed = true; } } });
    assert.equal(closed, true);
  }
  return { shown, opened, requests, fire, click, registration, setWindows: value => { windows = value; }, setFetch: value => { responder = value; } };
}

test('push shows options and has a visible fallback for invalid data', async () => {
  const w = worker();
  await w.fire('push', { data: { json: () => payload } });
  assert.equal(w.shown[0].title, 'Build');
  const options = w.shown[0].options;
  assert.equal(options.tag, 'job/1'); assert.equal(options.renotify, true); assert.equal(options.icon, '/icon-192.png');
  assert.deepEqual(JSON.parse(JSON.stringify(options.actions)), [{ action: '0', title: 'One' }, { action: '1', title: 'Two' }]);
  await w.fire('push', { data: { json: () => { throw Error('bad'); } } });
  assert.equal(w.shown[1].title, 'Covalent'); assert.ok(w.shown[1].options.body);
  await w.fire('push', { data: { json: () => ({ ...payload, kind: 'ended' }) } });
  assert.equal(w.shown[2].options.actions, undefined);
});

test('both action buttons answer only the same open question, including truncated strings', async () => {
  for (const action of ['0', '1']) {
    const w = worker();
    await w.click({ ...payload, body: 'Choose…', options: ['O…', 'Two', 'Three'] }, action);
    assert.equal(w.requests.length, 2);
    assert.equal(w.requests[0][0], '/api/jobs/job%2F1');
    assert.equal(w.requests[0][1].credentials, 'same-origin');
    assert.equal(w.requests[1][0], '/api/chats/chat%2F1/jobs/job%2F1/answer');
    assert.deepEqual(JSON.parse(w.requests[1][1].body), { question_id: 'q1', option: Number(action) });
    assert.equal(w.opened.length, 0);
  }
});

test('refused, stale, malformed and offline answers open the job without claiming success', async () => {
  const responders = [
    async () => { throw Error('offline'); },
    async () => ({ ok: false }),
    async () => ({ ok: true, json: async () => { throw Error('bad json'); } }),
    async () => ({ ok: true, json: async () => ({ job: { chat_id: 'c', question: { ...question, state: 'answered' } } }) }),
    async () => ({ ok: true, json: async () => ({ job: { chat_id: 'c', question: { ...question, text: 'Different' } } }) }),
    async () => ({ ok: true, json: async () => ({ job: { chat_id: 'c', question: { ...question, options: [{ label: 'Different' }] } } }) }),
    async (_url, init) => init.method === 'POST' ? { ok: false, status: 409 } : { ok: true, json: async () => ({ job: { chat_id: 'c', question } }) },
  ];
  for (const responder of responders) {
    const w = worker(); w.setFetch(responder); await w.click(payload, '0');
    assert.deepEqual(w.opened, ['https://covalent.test/j/job%2F1']);
  }
  const w = worker(); await w.click(payload, 'unknown');
  assert.equal(w.requests.length, 0); assert.equal(w.opened.length, 1);
});

test('plain click focuses an existing window and navigates only if needed', async () => {
  const w = worker(), calls = [];
  const client = { url: 'https://covalent.test/work', navigate: async url => { calls.push(['navigate', url]); return client; }, focus: async () => { calls.push(['focus']); } };
  w.setWindows([client]); await w.click(payload);
  assert.deepEqual(calls, [['navigate', 'https://covalent.test/j/job%2F1'], ['focus']]);
  calls.length = 0; client.url = 'https://covalent.test/j/job%2F1'; await w.click(payload);
  assert.deepEqual(calls, [['focus']]); assert.equal(w.opened.length, 0);
  client.navigate = async () => { throw Error('closed'); }; client.url = 'https://covalent.test/work';
  await w.click({ ...payload, url: '//evil.test/path' });
  assert.deepEqual(w.opened, ['https://covalent.test/']);
});

test('subscription change renews with the old key and registers it', async () => {
  const w = worker(), key = new Uint8Array([1, 2]); let options;
  w.registration.pushManager.subscribe = async value => { options = value; return { toJSON: () => ({ endpoint: 'https://push.test/' }) }; };
  await w.fire('pushsubscriptionchange', { oldSubscription: { options: { applicationServerKey: key } } });
  assert.equal(options.applicationServerKey, key); assert.equal(options.userVisibleOnly, true);
  assert.equal(w.requests[0][0], '/api/push/subscriptions');
  assert.deepEqual(JSON.parse(w.requests[0][1].body), { endpoint: 'https://push.test/' });
});
