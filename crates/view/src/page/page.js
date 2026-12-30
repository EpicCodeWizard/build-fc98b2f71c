'use strict';
// Text only ever goes in as textContent: it can come from an agent, and from the names of its apps.
const $ = id => document.getElementById(id);
const canvas = $('picture'), pen = canvas.getContext('2d', { alpha: false });
const token = document.querySelector('meta[name=token]').content;
const SILENT = 4000, LINES = 200;
const WHY = {
  off: ['No picture', 'No iPhone is ready for it. An agent can tell you what is missing.'],
  starting: ['Waiting for the picture', 'This can take a few seconds.'],
  lost: ['The picture stopped coming', 'The iPhone sends none any more. Check its cable or Screen Mirroring.'],
  black: ['Black screen', 'The display is off, or the app hides its screen.'],
  locked: ['Locked', 'Nothing of a locked iPhone is shown.'],
  unsure: ['Not shown', 'The iPhone does not say yet whether it is locked.'],
  private: ['Not shown', 'Spotlight, the app switcher or another private screen may be open.'],
};
let now = '', stream = null, heard = 0, open = [], over = false, epoch = 0, drawing = 0;

function hide(head, more) {
  // a picture that is still being decoded must not come back
  epoch++;
  canvas.hidden = true;
  canvas.width = canvas.height = 1;
  $('why-head').textContent = head;
  $('why-more').textContent = more;
  $('why').hidden = false;
}

function title(state, words) {
  $('state').dataset.state = state;
  $('state').textContent = words;
  document.title = words + ' - iPhone';
}

function buttons(on) {
  for (const id of ['pause', 'drop']) $(id).disabled = !on.includes(id);
}

function show(s) {
  const who = s.client || 'An agent';
  title(s.state, {
    ready: s.client ? who + ' has the iPhone' : 'Nobody uses the iPhone',
    working: who + ' is working',
    paused: 'Paused: nobody uses the iPhone',
    yours: Hands.mine ? 'You have the iPhone' : 'The user has the iPhone on another page',
    dropped: 'Dropped',
    stopped: 'Stopped',
  }[s.state]);
  $('how').hidden = s.state !== 'paused';
  if (s.state === 'dropped' || s.state === 'stopped') {
    over = true;
    Hands.back();
    hands();
    buttons([]);
    return s.state === 'dropped'
      ? hide('Let go of the iPhone', 'Nothing is sent, and no agent can start it again until you run iphone-mcp start in a terminal. You can close this page.')
      : hide('Ended', 'The background process of iphone-mcp has ended. Run iphone-mcp view in a terminal to open a new page.');
  }
  now = s.state;
  hands();
  buttons(s.state === 'paused' || s.state === 'yours' ? ['drop'] : ['pause', 'drop']);
  if (s.state === 'yours' && !Hands.mine) return hide('Not shown', 'The iPhone is in the user\u2019s own hands. Only their page shows it.');
  if (s.hidden) return hide(...WHY[s.hidden]);
  if (!s.picture) return hide(...WHY.starting);
}

function hands() {
  const b = $('hands');
  b.hidden = !Hands.word || over;
  b.textContent = Hands.mine ? 'Give back' : Hands.asked ? 'Cancel' : 'Take control';
  // while the user has the iPhone no AI is at work
  $('word').hidden = !Hands.word || over || Hands.mine;
  b.title = Hands.mine ? 'The AI stays paused until you run iphone-mcp resume' : 'Pauses the AI and gives the iPhone to you';
}

Hands.tell(why => {
  hands();
  $('said').hidden = !why;
  $('said').textContent = why;
  $('screen').classList.toggle('mine', Hands.mine);
  $('pad').hidden = !Hands.mine;
  if (now === 'yours') title('yours', Hands.mine ? 'You have the iPhone' : 'Giving back');
});
$('hands').addEventListener('click', () => Hands.mine || Hands.asked ? Hands.back() : Hands.take());

async function draw(part) {
  const at = epoch, n = ++drawing, v = new DataView(part.buffer, part.byteOffset);
  const [w, h] = [v.getUint32(0), v.getUint32(4)];
  let b;
  try {
    b = await createImageBitmap(new Blob([part.subarray(8)], { type: 'image/jpeg' }));
  } catch {
    return;
  }
  if (at === epoch && n === drawing) {
    if (canvas.width !== w || canvas.height !== h) [canvas.width, canvas.height] = [w, h];
    pen.drawImage(b, 0, 0);
    canvas.hidden = false;
    $('why').hidden = true;
  }
  b.close();
}

function cell(tag, name, text) {
  const e = document.createElement(tag);
  if (name) e.className = name;
  e.textContent = text;
  return e;
}

function add(lines) {
  const list = $('activity');
  for (const a of lines) {
    const li = document.createElement('li');
    if (a.result.startsWith('failed')) li.className = 'failed';
    const took = a.ms < 10000 ? (a.ms / 1000).toFixed(1) + ' s' : Math.round(a.ms / 1000) + ' s';
    const what = a.action.replaceAll('_', ' ') + (a.target ? ' ' + a.target : '');
    li.append(cell('time', '', new Date(a.at).toLocaleTimeString([], { hour: '2-digit', minute: '2-digit', second: '2-digit', hour12: false })), cell('span', 'what', what), cell('span', 'took', took), cell('span', 'more', a.result.replaceAll('_', ' ') + ', ' + a.client));
    list.prepend(li);
  }
  while (list.children.length > LINES) list.lastChild.remove();
  $('none').hidden = list.children.length > 0;
}

const ACT = { send: 'Send this?', call: 'Make this call?', buy: 'Buy this?', book: 'Book this?', allow: 'Allow this?', delete: 'Delete this?', other: 'Do this?' };

// shown only: an agent with a browser could press a button on this page
function ask(questions) {
  open = questions;
  $('questions').replaceChildren(...questions.map(q => {
    const box = cell('article', '', ''), list = document.createElement('dl');
    const rows = [['Step', q.what], ['To', q.to], ['Text', q.text], ['App', q.app], ['iPhone', q.phone], ['Asked by', q.client], ['Agent says', q.reason]];
    for (const [name, value] of rows) if (value) list.append(cell('dt', '', name), cell('dd', '', value));
    box.append(cell('h2', '', ACT[q.act] || ACT.other), list, cell('p', '', 'Answer in the window of your AI program, or run iphone-mcp approve in a terminal. This page only shows the question.'), cell('p', 'left', ''));
    return box;
  }));
  left();
}

function left() {
  document.querySelectorAll('.left').forEach((e, i) => {
    const s = Math.max(0, Math.round((open[i].until - Date.now()) / 1000));
    e.textContent = `Without an answer it counts as a no in ${Math.floor(s / 60)}:${String(s % 60).padStart(2, '0')}`;
  });
}

function take(kind, part) {
  if (kind === 'P') draw(part);
  else if (kind === 'S') show(JSON.parse(new TextDecoder().decode(part)));
  else if (kind === 'Q') ask(JSON.parse(new TextDecoder().decode(part)));
  else if (kind === 'A') add(JSON.parse(new TextDecoder().decode(part)));
}

async function look() {
  if (stream || over) return;
  const mine = stream = new AbortController();
  heard = Date.now();
  let since = 0;
  let why = ['Not connected', 'The background process of iphone-mcp does not answer. `iphone-mcp view` opens a new page.'];
  try {
    const r = await fetch('stream', { signal: mine.signal, cache: 'no-store', headers: Hands.word ? { 'X-Control': Hands.word } : {} });
    if (!r.ok) {
      why = ['Not connected', r.status === 503 ? await r.text() : 'This page has ended. `iphone-mcp view` opens a new one.'];
      throw new Error();
    }
    since = Date.now();
    // from here on, what was there before comes again
    $('activity').replaceChildren();
    const from = r.body.getReader();
    let have = new Uint8Array(0);
    for (;;) {
      const { done, value } = await from.read();
      if (done) break;
      heard = Date.now();
      const all = new Uint8Array(have.length + value.length);
      all.set(have);
      all.set(value, have.length);
      have = all;
      for (;;) {
        if (have.length < 5) break;
        const n = new DataView(have.buffer, have.byteOffset).getUint32(1);
        if (have.length < 5 + n) break;
        take(String.fromCharCode(have[0]), have.slice(5, 5 + n));
        have = have.subarray(5 + n);
      }
    }
  } catch { }
  if (stream !== mine) return;
  stream = null;
  if (over || document.hidden) return;
  title('none', 'Not connected');
  buttons([]);
  ask([]);
  // one that ran and broke off is there again in a moment
  const soon = since && Date.now() - since > 3000;
  if (soon) hide('Connecting again', '');
  else hide(...why);
  setTimeout(look, soon ? 200 : 3000);
}

function leave() {
  const s = stream;
  stream = null;
  if (s) s.abort();
}

for (const id of ['pause', 'drop']) {
  $(id).addEventListener('click', async () => {
    $('said').hidden = true;
    let bad = null;
    try {
      const r = await fetch(id, { method: 'POST', headers: { 'X-Token': token } });
      if (!r.ok) bad = await r.text();
    } catch {
      bad = 'The background process did not answer.';
    }
    if (bad !== null && !over) {
      $('said').textContent = `${$(id).textContent} did not work: ${bad} In a terminal: iphone-mcp ${id === 'drop' ? 'stop' : 'pause'}`;
      $('said').hidden = false;
    }
  });
}

// what the user wants the AI to know, and whether it has got it
let words = 0;
$('word').addEventListener('submit', async e => {
  e.preventDefault();
  const text = $('say').value.trim(), mine = ++words, tell = t => { if (mine === words) $('heard').textContent = t; };
  if (!text) return;
  const headers = { 'X-Control': Hands.word };
  tell('Sending');
  try {
    const r = await fetch('say', { method: 'POST', headers: { ...headers, 'X-Say': encodeURIComponent(text) } });
    const id = await r.text();
    if (!r.ok) return tell('Not sent: ' + id);
    if ($('say').value.trim() === text) $('say').value = '';
    tell('Waiting: the AI gets it with its next step.');
    while (mine === words && !over) {
      await new Promise(f => setTimeout(f, 1000));
      const now = await (await fetch('said?id=' + id, { headers, cache: 'no-store' })).text();
      if (now === 'received') return tell('The AI has got it.');
      if (now !== 'waiting') return tell('No AI has fetched it. Send it again if it still matters.');
    }
  } catch { tell('The background process did not answer.'); }
});

// nobody looks at a hidden page: then nothing is sent to it, and its picture must not wait there
document.addEventListener('visibilitychange', () => {
  if (document.hidden) {
    leave();
    if (!over) hide('Connecting', '');
  } else look();
});
setInterval(() => {
  left();
  if (stream && Date.now() - heard > SILENT) {
    leave();
    title('none', 'Not connected');
    buttons([]);
    ask([]);
    hide('Nothing heard any more', 'The background process of iphone-mcp does not answer, so no old picture is shown.');
    setTimeout(look, 3000);
  }
}, 1000);
buttons([]);
hands();
if (!document.hidden) look();
